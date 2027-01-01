use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use super::super::config_watch::{FileStamps, observe_config_files};
use super::super::dispatch::{DaemonTelemetryContext, handle_daemon_obs_event, handle_ipc_request};
use super::super::io_supervisor::IoReport;
use super::super::preview::PreviewHost;
use super::*;
use crate::config::{
    ChannelGroup, ConfigProfile, InputDevice, MixerSend, ObsSceneBinding, OutputDevice, SendTap,
    VoiceProfileConfig, VoxidConfig,
};
use crate::engine::{AudioGraph, EngineCommand, LiveCommitPayload, RuntimeMode};
use crate::mixer::InputId;

const FRAMES: usize = 128;

type Edit = fn(&mut VoxidConfig);

/// A daemon without its loop and without devices. The test holds the audio graph during a recovery
/// and decides what happens and when.
pub(in crate::host) struct Daemon {
    pub(in crate::host) dir: PathBuf,
    pub(in crate::host) path: PathBuf,
    pub(in crate::host) watch: ConfigWatch,
    pub(in crate::host) runtime: AudioEngineRuntime,
    pub(in crate::host) edits: UnsavedEdits,
    pub(in crate::host) waiting: Waiting,
    pub(in crate::host) preview: PreviewHost,
    pub(in crate::host) logger: DaemonLogger,
    /// The graph, while a recovery runs.
    away: Option<AudioGraph>,
    saves: u64,
    pub(in crate::host) now: Instant,
    /// What the requests are told about the I/O driver.
    pub(in crate::host) io: IoReport<'static>,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// `mic` and `line` sound on `main`. The scenes `mic`, `line`, and `both` set the gain of what they
/// are named after to -20 dB, `mute` mutes `line`, `off` turns `line` off, `on` has both ON, and
/// `profile` switches to a configuration profile in which `line` has a gain of -9 dB.
fn config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    for id in ["mic", "line"] {
        cfg.inputs.push(InputDevice::new(id, id));
        cfg.sends.push(MixerSend {
            input_id: id.to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    for name in ["mic", "line", "both", "mute", "off", "on"] {
        cfg.obs_websocket.scene_bindings.push(ObsSceneBinding {
            scene_name: name.to_string(),
            config_profile_id: None,
            snapshot_id: Some(name.to_string()),
            profile_id: None,
        });
    }
    cfg.obs_websocket.scene_bindings.push(ObsSceneBinding {
        scene_name: "voice".to_string(),
        config_profile_id: None,
        snapshot_id: None,
        profile_id: Some("voice".to_string()),
    });
    cfg.obs_websocket.scene_bindings.push(ObsSceneBinding {
        scene_name: "profile".to_string(),
        config_profile_id: Some("profile".to_string()),
        snapshot_id: None,
        profile_id: None,
    });
    cfg.normalized()
}

pub(in crate::host) fn input_mut<'a>(cfg: &'a mut VoxidConfig, id: &str) -> &'a mut InputDevice {
    cfg.inputs.iter_mut().find(|input| input.id == id).unwrap()
}

impl Daemon {
    fn new() -> Self {
        Self::with_config(config())
    }

    pub(in crate::host) fn with_config(cfg: VoxidConfig) -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "vx287-wait-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        crate::fs::save_config(&path, &cfg).unwrap();
        let scenes: [(&str, Edit); 6] = [
            ("mic", |cfg| input_mut(cfg, "mic").gain_db = -20.0),
            ("line", |cfg| input_mut(cfg, "line").gain_db = -20.0),
            ("both", |cfg| {
                input_mut(cfg, "mic").gain_db = -20.0;
                input_mut(cfg, "line").gain_db = -20.0;
            }),
            ("mute", |cfg| {
                input_mut(cfg, "line").mute = true;
                input_mut(cfg, "mic").gain_db = -20.0;
            }),
            ("off", |cfg| {
                input_mut(cfg, "line").enabled = false;
                input_mut(cfg, "mic").gain_db = -20.0;
            }),
            ("on", |cfg| {
                input_mut(cfg, "line").enabled = true;
                input_mut(cfg, "line").mute = false;
                input_mut(cfg, "mic").gain_db = -20.0;
            }),
        ];
        for (name, edit) in scenes {
            let mut scene = cfg.clone();
            edit(&mut scene);
            let snapshot = crate::edit::capture_snapshot(&scene, name, name).unwrap();
            crate::fs::save_snapshot(&path, &snapshot).unwrap();
        }
        let voice = VoiceProfileConfig {
            schema_version: crate::config::SCHEMA_VERSION,
            id: "voice".to_string(),
            name: "Voice".to_string(),
            description: None,
            mode: Default::default(),
            params: Default::default(),
            target_f0_hz: None,
            baseline: None,
            stages: Vec::new(),
        };
        crate::fs::save_profile(&path, &voice).unwrap();
        let mut profile = cfg.clone();
        input_mut(&mut profile, "line").gain_db = -9.0;
        input_mut(&mut profile, "line").enabled = true;
        crate::fs::save_config_profile(
            &crate::fs::ConfigLock::acquire(&path, Duration::ZERO).unwrap(),
            &ConfigProfile::from_config("profile", "Profile", None, false, &profile),
        )
        .unwrap();
        let runtime =
            AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
        Self {
            watch: ConfigWatch::new(FileStamps::read(&path, runtime.config())),
            edits: UnsavedEdits::new(runtime.config().clone()),
            waiting: Waiting::default(),
            preview: PreviewHost::new(),
            logger: DaemonLogger::open(&cfg, Some(&dir.join("logs"))),
            away: None,
            saves: 0,
            now: Instant::now(),
            io: IoReport::default(),
            dir,
            path,
            runtime,
        }
    }

    /// Starts a recovery during which the queue has room for `room` commands that are no stops.
    fn lose_the_graph(&mut self, room: usize) {
        self.play();
        self.away = self.runtime.take_graph();
        assert!(self.away.is_some());
        self.fill_queue(room);
    }

    fn fill_queue(&mut self, room: usize) {
        let mut probe =
            AudioEngineRuntime::new_in_process(config(), RuntimeMode::HeadlessDaemon).unwrap();
        let bypass = EngineCommand::SetMasterBypass(false);
        let mut places = 0;
        while probe.send_command(bypass.clone()).is_ok() {
            places += 1;
        }
        for _ in 0..places - room {
            self.runtime.send_command(bypass.clone()).unwrap();
        }
    }

    pub(in crate::host) fn fill_queue_up(&mut self) {
        let bypass = EngineCommand::SetMasterBypass(false);
        while self.runtime.send_command(bypass.clone()).is_ok() {}
    }

    /// Ends the recovery. The queue is still full.
    fn return_the_graph(&mut self) {
        self.runtime.restore_graph(self.away.take().unwrap());
    }

    /// One block of the audio thread, which empties the queue.
    fn play(&mut self) {
        let silence = [[0.0_f32; 2]; FRAMES];
        let inputs = vec![&silence[..]; self.runtime.config().inputs.len()];
        let (mut main, mut monitor) = ([[0.0_f32; 2]; FRAMES], [[0.0_f32; 2]; FRAMES]);
        self.runtime
            .process_block(&inputs, &mut [&mut main], &mut monitor, FRAMES);
    }

    pub(in crate::host) fn with_host<T>(
        &mut self,
        run: impl FnOnce(&mut Waiting, &mut Host<'_>) -> T,
    ) -> T {
        run(
            &mut self.waiting,
            &mut Host {
                path: &self.path,
                runtime: &mut self.runtime,
                watch: &mut self.watch,
                edits: &mut self.edits,
                recent_io_warnings: &mut VecDeque::new(),
                logger: &mut self.logger,
            },
        )
    }

    pub(in crate::host) fn observe(&mut self) {
        observe_config_files(
            &self.path,
            &mut self.watch,
            &mut self.runtime,
            &mut self.edits,
            &mut self.logger,
            self.now,
        );
    }

    /// One turn of the loop, `ms` after the last one.
    fn turn_after(&mut self, ms: u64) {
        self.now += Duration::from_millis(ms);
        self.observe();
        let (now, is_recovering) = (self.now, self.away.is_some());
        self.with_host(|waiting, host| waiting.run(host, None, is_recovering, now));
    }

    pub(in crate::host) fn request(&mut self, request: IpcRequest) -> IpcResponse {
        self.observe();
        let note = self.with_host(|waiting, host| waiting.before_request(&request, host));
        let history = crate::engine::TelemetryHistoryBuffer::new(1, 1);
        let answer = handle_ipc_request(
            &self.path,
            &mut self.runtime,
            None,
            request,
            &AtomicBool::new(false),
            &DaemonTelemetryContext {
                shm_name: None,
                stream_shm: None,
                history: &history,
            },
            &mut self.edits,
            self.now,
            &mut self.logger,
            &mut VecDeque::new(),
            self.io,
            &mut self.preview,
        );
        self.with_host(|waiting, host| waiting.after_request(note, &answer, host));
        answer
    }

    pub(in crate::host) fn accept(&mut self, request: IpcRequest) {
        let answer = self.request(request);
        assert!(
            !matches!(
                answer,
                IpcResponse::Error { .. } | IpcResponse::RevisionMismatch(_)
            ),
            "{answer:?}"
        );
    }

    /// A client sends its whole configuration with `edit`.
    pub(in crate::host) fn commit(&mut self, edit: impl FnOnce(&mut VoxidConfig)) {
        let mut cfg = self.runtime.config().clone();
        edit(&mut cfg);
        self.accept(IpcRequest::CommitConfig {
            config: Box::new(cfg),
        });
    }

    pub(in crate::host) fn command(&mut self, command: EngineCommand) {
        self.accept(IpcRequest::SendCommand(command));
    }

    pub(in crate::host) fn scene(&mut self, name: &str) {
        self.observe();
        let event = ObsInboundEvent::ProgramSceneChanged {
            scene_name: name.to_string(),
        };
        self.with_host(|waiting, host| handle_daemon_obs_event(host, None, event, waiting));
    }

    fn file(&self) -> VoxidConfig {
        VoxidConfig::from_toml_str(&fs::read_to_string(&self.path).unwrap()).unwrap()
    }

    /// Another program changes `config.toml`.
    pub(in crate::host) fn save(&mut self, edit: impl FnOnce(&mut VoxidConfig)) {
        let mut cfg = self.file();
        edit(&mut cfg);
        self.write(&cfg.to_toml_string().unwrap());
    }

    fn write(&mut self, text: &str) {
        fs::write(&self.path, text).unwrap();
        self.touch("config.toml");
    }

    /// Gives a file of the daemon a later time than any before.
    fn touch(&mut self, name: &str) {
        self.saves += 1;
        fs::File::options()
            .write(true)
            .open(self.dir.join(name))
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(self.saves))
            .unwrap();
    }

    pub(in crate::host) fn index(&self, id: &str) -> InputId {
        let inputs = &self.runtime.config().inputs;
        InputId(inputs.iter().position(|i| i.id == id).unwrap() as u32)
    }

    pub(in crate::host) fn input(&self, id: &str) -> &InputDevice {
        &self.runtime.config().inputs[self.index(id).0 as usize]
    }

    pub(in crate::host) fn gains(&self) -> (f32, f32) {
        (self.input("mic").gain_db, self.input("line").gain_db)
    }

    pub(in crate::host) fn is_on(&self, id: &str) -> bool {
        self.input(id).enabled
    }

    pub(in crate::host) fn log(&self) -> String {
        fs::read_dir(self.dir.join("logs"))
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect()
    }

    pub(in crate::host) fn count_in_log(&self, line: &str) -> usize {
        self.log().matches(line).count()
    }

    /// The recovery ends, and the audio thread empties the queue.
    fn recover(&mut self) {
        self.return_the_graph();
        self.turn_after(100);
        self.play();
        self.turn_after(10);
        self.play();
        self.turn_after(10);
    }
}

#[test]
fn adr0287_i5_only_the_last_refused_scene_is_applied() {
    let mut daemon = Daemon::new();
    daemon.lose_the_graph(0);
    daemon.scene("mic");
    daemon.scene("line");
    daemon.recover();
    assert_eq!(daemon.gains(), (0.0, -20.0));
    assert_eq!(daemon.runtime.config_revision(), 1);
    assert_eq!(
        daemon.count_in_log("scene `mic` waits for audio recovery"),
        1
    );
    assert_eq!(
        daemon.count_in_log("scene `line` waits for audio recovery"),
        1
    );
    assert_eq!(daemon.count_in_log("applied waiting scene"), 1);
    assert_eq!(daemon.count_in_log("applied waiting scene `line`"), 1);

    // A scene that is applied at once ends the wait of the one before.
    let mut daemon = Daemon::new();
    daemon.lose_the_graph(0);
    daemon.scene("mic");
    daemon.return_the_graph();
    daemon.play();
    daemon.scene("line");
    daemon.turn_after(10);
    assert_eq!(daemon.gains(), (0.0, -20.0));
    assert_eq!(daemon.runtime.config_revision(), 1);

    // An event that changes nothing does not.
    let mut daemon = Daemon::new();
    daemon.lose_the_graph(0);
    daemon.scene("mic");
    daemon.scene("unbound");
    daemon.recover();
    assert_eq!(daemon.gains(), (-20.0, 0.0));
}

#[test]
fn adr0287_i5_scene_is_retried_when_the_queue_has_room() {
    // The recovery has ended, but no block has emptied the queue.
    let full = || {
        let mut daemon = Daemon::new();
        daemon.lose_the_graph(0);
        daemon.scene("mic");
        daemon.return_the_graph();
        for _ in 0..5 {
            daemon.turn_after(10);
        }
        assert_eq!(daemon.runtime.config_revision(), 0);
        assert_eq!(daemon.gains(), (0.0, 0.0));
        daemon
    };
    let mut daemon = full();
    daemon.play();
    for _ in 0..5 {
        daemon.turn_after(10);
    }
    assert_eq!(daemon.gains(), (-20.0, 0.0));
    assert_eq!(daemon.runtime.config_revision(), 1);

    let mut daemon = full();
    daemon.scene("line");
    daemon.play();
    daemon.turn_after(10);
    assert_eq!(daemon.gains(), (0.0, -20.0));

    // The next recovery begins before there is room.
    let mut daemon = full();
    daemon.away = daemon.runtime.take_graph();
    daemon.turn_after(10);
    assert_eq!(daemon.gains(), (0.0, 0.0));
    daemon.recover();
    assert_eq!(daemon.gains(), (-20.0, 0.0));

    // The client of OBS is made anew, and gets the scene itself.
    let mut daemon = full();
    daemon.save(|cfg| cfg.obs_websocket.crossfade_ms += 1.0);
    daemon.play();
    daemon.turn_after(10);
    daemon.turn_after(100);
    assert_eq!(daemon.gains(), (0.0, 0.0));
}

#[test]
fn adr0287_i5_scene_that_never_fits_is_dropped() {
    let mut cfg = config();
    for n in 0..1100 {
        let mut group = ChannelGroup::new(format!("g{n:04}"), "G", crate::config::GroupKind::Dca);
        group.gain_db = -1.0;
        cfg.groups.push(group);
    }
    let mut daemon = Daemon::with_config(cfg);
    let mut scene = daemon.runtime.config().clone();
    for group in &mut scene.groups {
        group.gain_db = -2.0;
    }
    let snapshot = crate::edit::capture_snapshot(&scene, "mic", "mic").unwrap();
    crate::fs::save_snapshot(&daemon.path, &snapshot).unwrap();
    daemon.lose_the_graph(0);
    daemon.scene("mic");
    daemon.recover();
    for _ in 0..5 {
        daemon.play();
        daemon.turn_after(10);
    }
    assert_eq!(daemon.runtime.config().groups[0].gain_db, -1.0);
    assert_eq!(daemon.count_in_log("failed to apply OBS scene `mic`"), 1);
}

#[test]
fn adr0287_i7_scene_waits_while_the_worker_runs() {
    let mut daemon = Daemon::new();
    daemon.lose_the_graph(0);
    daemon.scene("mute");
    let mut expected = config();
    input_mut(&mut expected, "line").mute = true;
    for _ in 0..200 {
        daemon.turn_after(1000);
        assert_eq!(daemon.runtime.config(), &expected.normalized());
    }
    // There is room, but the devices are not back.
    let mut graph = daemon.away.take().unwrap();
    let (mut main, mut monitor) = ([[0.0_f32; 2]; FRAMES], [[0.0_f32; 2]; FRAMES]);
    let silence = [[0.0_f32; 2]; FRAMES];
    graph.process_block(
        &[&silence, &silence],
        &mut [&mut main],
        &mut monitor,
        FRAMES,
    );
    daemon.away = Some(graph);
    daemon.turn_after(10);
    assert_eq!(daemon.runtime.config(), &expected.normalized());
    daemon.recover();
    assert_eq!(daemon.gains(), (-20.0, 0.0));
    assert!(daemon.input("line").mute);
}

#[test]
fn adr0287_i6_stops_after_the_scene_stay() {
    // The client turns `line`, which is off, on and off again. The scene has it on.
    let mut cfg = config();
    input_mut(&mut cfg, "line").enabled = false;
    let mut daemon = Daemon::with_config(cfg);
    daemon.lose_the_graph(2);
    daemon.scene("on");
    daemon.commit(|cfg| input_mut(cfg, "line").enabled = true);
    daemon.commit(|cfg| input_mut(cfg, "line").enabled = false);
    daemon.recover();
    assert_eq!(daemon.gains(), (-20.0, 0.0));
    assert!(!daemon.is_on("line"));

    // Without the client, the scene turns it on.
    let mut cfg = config();
    input_mut(&mut cfg, "line").enabled = false;
    let mut daemon = Daemon::with_config(cfg);
    daemon.lose_the_graph(0);
    daemon.scene("on");
    daemon.recover();
    assert!(daemon.is_on("line"));

    // Another change after the scene stays too.
    let mut daemon = Daemon::new();
    daemon.lose_the_graph(1);
    daemon.scene("both");
    daemon.commit(|cfg| input_mut(cfg, "line").gain_db = -3.0);
    daemon.recover();
    assert_eq!(daemon.gains(), (-20.0, -3.0));

    // A command, which does not change the configuration.
    for name in ["on", "profile"] {
        let mut daemon = Daemon::new();
        daemon.lose_the_graph(0);
        daemon.scene(name);
        daemon.command(EngineCommand::SetInputEnabled {
            id: daemon.index("line"),
            enabled: false,
        });
        daemon.command(EngineCommand::SetInputMute {
            id: daemon.index("mic"),
            muted: true,
        });
        daemon.recover();
        assert!(!daemon.is_on("line"), "{name}");
        assert!(daemon.input("mic").mute, "{name}");
    }

    // A scene that switches the profile brings its own values, but no sound that was stopped.
    let mut daemon = Daemon::new();
    daemon.lose_the_graph(1);
    daemon.scene("profile");
    daemon.commit(|cfg| input_mut(cfg, "line").gain_db = -3.0);
    daemon.commit(|cfg| input_mut(cfg, "line").enabled = false);
    daemon.commit(|cfg| cfg.outputs[0].mute = true);
    daemon.recover();
    assert_eq!(daemon.gains(), (0.0, -9.0));
    assert!(!daemon.is_on("line"));
    assert!(daemon.runtime.config().outputs[0].mute);
}

#[test]
fn adr0287_i5_scene_and_file_apply_in_order() {
    // Without and with room in the queue for the scene.
    for room in [0, 200] {
        // The file comes first.
        let mut daemon = Daemon::new();
        daemon.lose_the_graph(room);
        daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        daemon.turn_after(10);
        daemon.scene("mic");
        daemon.turn_after(100);
        // Saved again, but its place does not change.
        daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -4.0);
        daemon.turn_after(10);
        daemon.recover();
        assert_eq!(daemon.gains(), (-20.0, 0.0), "room {room}");

        // What a client changes after the scene stays.
        let mut daemon = Daemon::new();
        daemon.lose_the_graph(room.max(1));
        daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        daemon.turn_after(10);
        daemon.scene("both");
        daemon.commit(|cfg| input_mut(cfg, "line").gain_db = -6.0);
        daemon.recover();
        assert_eq!(daemon.gains(), (-20.0, -6.0), "room {room}");

        // The profile of the scene, too.
        let mut daemon = Daemon::new();
        daemon.lose_the_graph(room);
        daemon.save(|cfg| input_mut(cfg, "line").gain_db = -3.0);
        daemon.turn_after(10);
        daemon.scene("profile");
        daemon.recover();
        assert_eq!(daemon.gains(), (0.0, -9.0), "room {room}");
        let profile = daemon.runtime.config().active_config_profile.as_deref();
        assert_eq!(profile, Some("profile"), "room {room}");

        // The scene comes first.
        let mut daemon = Daemon::new();
        daemon.lose_the_graph(room);
        daemon.scene("mic");
        daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        daemon.turn_after(10);
        daemon.recover();
        assert_eq!(daemon.gains(), (-3.0, 0.0), "room {room}");
        let applied = daemon.count_in_log("applied waiting scene `mic`");
        assert_eq!(applied, usize::from(room == 0));

        // An invalid file does not hold up the scene.
        let mut daemon = Daemon::new();
        daemon.lose_the_graph(room);
        daemon.write("inputs = [");
        daemon.turn_after(10);
        daemon.scene("mic");
        daemon.recover();
        assert_eq!(daemon.gains(), (-20.0, 0.0), "room {room}");

        // The OFF of the scene stays in both orders, although the file has the input on.
        for is_file_first in [true, false] {
            let mut daemon = Daemon::new();
            daemon.lose_the_graph(room);
            if !is_file_first {
                daemon.scene("off");
            }
            daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
            daemon.turn_after(10);
            if is_file_first {
                daemon.scene("off");
                assert!(!daemon.is_on("line"), "at once, room {room}");
            }
            daemon.recover();
            let is_applied_before = !is_file_first && room > 0;
            assert_eq!(
                daemon.is_on("line"),
                is_applied_before,
                "file first {is_file_first}, room {room}"
            );
            assert!(daemon.file().inputs.iter().all(|input| input.enabled));
        }
    }
}

/// The file rests for a moment before it is taken in, also without a recovery.
#[test]
fn adr0287_i5_scene_after_a_file_that_rests_stays() {
    let mut daemon = Daemon::new();
    daemon.play();
    daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
    daemon.turn_after(10);
    daemon.scene("mute");
    assert!(daemon.input("line").mute);
    daemon.turn_after(100);
    assert_eq!(daemon.gains(), (-20.0, 0.0));
    assert!(daemon.input("line").mute);
    assert_eq!(daemon.watch.reload_at(), None);
}

/// The scene waits for one file. A file that is saved after that one was taken in is later.
#[test]
fn adr0287_i5_scene_does_not_wait_for_a_later_file() {
    type Settle = fn(&mut Daemon);
    let ways: [(&str, usize, Settle); 3] = [
        ("equivalent save", 0, |daemon| {
            daemon.save(|cfg| input_mut(cfg, "mic").gain_db = 0.0);
            daemon.turn_after(10);
        }),
        ("equivalent save before a request", 0, |daemon| {
            daemon.save(|cfg| input_mut(cfg, "mic").gain_db = 0.0);
            daemon.accept(IpcRequest::Status);
        }),
        ("request", 200, |daemon| {
            daemon.accept(IpcRequest::DevicesGain {
                id: "line".to_string(),
                db: 0.0,
            });
            assert_eq!(daemon.watch.reload_at(), None);
        }),
    ];
    for (way, room, settle) in ways {
        let mut daemon = Daemon::new();
        daemon.lose_the_graph(room);
        daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        daemon.turn_after(10);
        daemon.scene("both");
        settle(&mut daemon);
        daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -5.0);
        daemon.turn_after(10);
        daemon.recover();
        assert_eq!(daemon.gains(), (-5.0, 0.0), "{way}");
        assert_eq!(
            daemon.count_in_log("applied waiting scene `both`"),
            1,
            "{way}"
        );
    }
}

/// The thread that opens the devices ends without an answer, and the audio graph is gone with it.
#[test]
fn adr0287_i5_nothing_waits_after_the_worker_is_lost() {
    let mut daemon = Daemon::new();
    daemon.lose_the_graph(0);
    daemon.save(|cfg| {
        input_mut(cfg, "mic").gain_db = -3.0;
    });
    daemon.turn_after(10);
    daemon.scene("voice");
    daemon.commit(|cfg| input_mut(cfg, "mic").mute = true);
    daemon.turn_after(100);
    assert_eq!(daemon.gains(), (0.0, 0.0));

    drop(daemon.away.take());
    daemon.turn_after(10);
    assert_eq!(daemon.gains(), (-3.0, 0.0));
    assert_eq!(daemon.count_in_log("applied waiting scene `voice`"), 1);
    assert!(daemon.input("mic").mute);
    assert_eq!(daemon.watch.reload_at(), None);

    // Later changes do not wait either, and nothing that was stopped is kept over a later file.
    for turn in 1..2000_u16 {
        let gain_db = -f32::from(turn % 40);
        daemon.commit(|cfg| input_mut(cfg, "line").gain_db = gain_db);
    }
    daemon.scene("mic");
    assert_eq!(daemon.gains().0, -20.0);
    daemon.turn_after(61_000);
    daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -6.0);
    daemon.turn_after(10);
    daemon.turn_after(100);
    assert_eq!(daemon.gains(), (-6.0, 0.0));
    assert!(!daemon.input("mic").mute);
}

/// The snapshot of a scene is saved again after the scene has read it and before the daemon looks
/// at the files.
#[test]
fn adr0287_i5_save_of_the_snapshot_right_after_the_scene_is_seen() {
    for waits in [false, true] {
        for is_saved in [false, true] {
            let mut daemon = Daemon::new();
            if waits {
                daemon.lose_the_graph(0);
            }
            daemon.scene("mic");
            if waits {
                daemon.return_the_graph();
                daemon.play();
                let now = daemon.now;
                daemon.with_host(|waiting, host| waiting.run(host, None, false, now));
            }
            assert_eq!(daemon.gains(), (-20.0, 0.0));
            if is_saved {
                daemon.touch("snapshots/mic.toml");
            }
            daemon.turn_after(10);
            assert_eq!(
                daemon.watch.reload_at().is_some(),
                is_saved,
                "waits {waits}"
            );
        }
    }
}

#[test]
fn adr0287_i12_a_file_waits_for_the_recovery() {
    let mut daemon = Daemon::new();
    daemon.lose_the_graph(100);
    daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
    for _ in 0..100 {
        daemon.turn_after(1000);
    }
    assert_eq!(daemon.gains(), (0.0, 0.0));
    daemon.recover();
    assert_eq!(daemon.gains(), (-3.0, 0.0));
    assert_eq!(daemon.runtime.config_revision(), 1);

    // Without a recovery, it waits only for room.
    let mut daemon = Daemon::new();
    daemon.play();
    daemon.fill_queue(0);
    daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
    daemon.turn_after(10);
    daemon.turn_after(100);
    assert_eq!(daemon.gains(), (0.0, 0.0));
    daemon.play();
    daemon.turn_after(10);
    assert_eq!(daemon.gains(), (-3.0, 0.0));
    assert_eq!(daemon.runtime.config_revision(), 1);
}

#[test]
fn adr0287_i12_stops_outlive_a_waiting_file() {
    let off = |daemon: &Daemon| EngineCommand::SetInputEnabled {
        id: daemon.index("line"),
        enabled: false,
    };
    type Stop = fn(&mut Daemon, EngineCommand);
    let senders: [(&str, Stop); 6] = [
        ("CommitConfig", |daemon, _| {
            daemon.commit(|cfg| input_mut(cfg, "line").enabled = false);
        }),
        ("LiveCommit", |daemon, off| {
            let line = daemon.index("line").0;
            daemon.accept(IpcRequest::LiveCommit(LiveCommitPayload {
                expected_revision: daemon.runtime.config_revision(),
                commands: vec![off],
                input_driver_toggles: vec![(line, false)],
                output_driver_toggles: Vec::new(),
            }));
        }),
        ("SendCommand", |daemon, off| daemon.command(off)),
        ("applied scene", |daemon, _| daemon.scene("off")),
        ("refused scene that is replaced", |daemon, _| {
            daemon.fill_queue_up();
            daemon.scene("off");
            // It has no inputs of its own, unlike a snapshot.
            daemon.scene("voice");
        }),
        ("refused scene that is dropped", |daemon, _| {
            daemon.fill_queue_up();
            daemon.scene("off");
            daemon.waiting = Waiting::default();
        }),
    ];
    for (sender, stop) in senders {
        let mut daemon = Daemon::new();
        daemon.lose_the_graph(200);
        daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        daemon.turn_after(10);
        let command = off(&daemon);
        stop(&mut daemon, command);
        // Longer than an unsaved edit is kept.
        daemon.turn_after(61_000);
        daemon.save(|cfg| cfg.logging.max_files += 1);
        daemon.turn_after(1000);
        daemon.recover();
        assert!(!daemon.is_on("line"), "{sender}");
        assert!(
            daemon.file().inputs.iter().all(|input| input.enabled),
            "{sender}: the daemon does not write the file"
        );
        assert_eq!(daemon.watch.reload_at(), None, "{sender}");

        // A file that is saved after that has its own value.
        daemon.turn_after(61_000);
        daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -6.0);
        daemon.turn_after(10);
        daemon.turn_after(100);
        daemon.play();
        daemon.turn_after(10);
        assert!(daemon.is_on("line"), "{sender}");
    }
}

#[test]
fn adr0287_i12_last_accepted_on_wins_over_a_waiting_file() {
    let command = |daemon: &Daemon, enabled| EngineCommand::SetInputEnabled {
        id: daemon.index("line"),
        enabled,
    };
    for is_command in [true, false] {
        let mut daemon = Daemon::new();
        daemon.lose_the_graph(200);
        daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        daemon.turn_after(10);
        for enabled in [false, true] {
            if is_command {
                let command = command(&daemon, enabled);
                daemon.command(command);
            } else {
                daemon.commit(|cfg| input_mut(cfg, "line").enabled = enabled);
            }
        }
        daemon.turn_after(61_000);
        daemon.recover();
        assert!(daemon.is_on("line"), "command {is_command}");
        assert_eq!(daemon.gains(), (-3.0, 0.0));
    }
}

/// The CLI writes the file and then asks for the value, which takes in the whole file.
#[test]
fn adr0287_i12_stops_outlive_a_file_that_a_request_takes_in() {
    let mut daemon = Daemon::new();
    daemon.lose_the_graph(200);
    daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
    daemon.turn_after(10);
    daemon.scene("off");
    daemon.turn_after(61_000);
    daemon.accept(IpcRequest::DevicesGain {
        id: "mic".to_string(),
        db: -3.0,
    });
    assert!(!daemon.is_on("line"));
    daemon.recover();
    assert!(!daemon.is_on("line"));

    // An unmute by the CLI is the last word.
    let mut daemon = Daemon::new();
    daemon.lose_the_graph(200);
    daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
    daemon.turn_after(10);
    daemon.scene("mute");
    daemon.accept(IpcRequest::DevicesMute {
        id: "line".to_string(),
        kind: Some("input".to_string()),
        muted: false,
    });
    assert!(!daemon.input("line").mute);
    daemon.recover();
    assert!(!daemon.input("line").mute);
}

/// The CLI writes the value into the file that waits before the scene, and then asks for it. That is
/// later than the scene, although the value comes in with the file.
#[test]
fn adr0287_i6_value_of_a_request_stays_when_it_comes_with_the_file() {
    type Case = (
        &'static str,
        Edit,
        Edit,
        IpcRequest,
        fn(&VoxidConfig) -> bool,
    );
    let id = || "line".to_string();
    let cases: [Case; 5] = [
        (
            "mute",
            |_| {},
            |cfg| input_mut(cfg, "line").mute = true,
            IpcRequest::DevicesMute {
                id: id(),
                kind: Some("input".to_string()),
                muted: true,
            },
            |cfg| cfg.inputs.iter().any(|i| i.id == "line" && i.mute),
        ),
        (
            "mute again",
            |cfg| input_mut(cfg, "line").mute = true,
            |cfg| input_mut(cfg, "line").mute = true,
            IpcRequest::DevicesMute {
                id: id(),
                kind: Some("input".to_string()),
                muted: true,
            },
            |cfg| cfg.inputs.iter().any(|i| i.id == "line" && i.mute),
        ),
        (
            "off",
            |_| {},
            |cfg| cfg.groups[0].enabled = false,
            IpcRequest::GroupEnabled {
                id: "band".to_string(),
                enabled: false,
            },
            |cfg| !cfg.groups[0].enabled,
        ),
        (
            "gain",
            |_| {},
            |cfg| input_mut(cfg, "line").gain_db = -6.0,
            IpcRequest::DevicesGain { id: id(), db: -6.0 },
            |cfg| {
                cfg.inputs
                    .iter()
                    .any(|i| i.id == "line" && i.gain_db == -6.0)
            },
        ),
        (
            "gain as before",
            |_| {},
            |cfg| input_mut(cfg, "line").gain_db = 0.0,
            IpcRequest::DevicesGain { id: id(), db: 0.0 },
            |cfg| {
                cfg.inputs
                    .iter()
                    .any(|i| i.id == "line" && i.gain_db == 0.0)
            },
        ),
    ];
    let mut lost = Vec::new();
    for (name, at_first, by_cli, request, is_kept) in cases {
        let mut cfg = config();
        cfg.groups.push(ChannelGroup::new(
            "band",
            "Band",
            crate::config::GroupKind::Dca,
        ));
        // The scene has all of it audible, at -20 dB.
        let mut scene = cfg.clone();
        input_mut(&mut scene, "mic").gain_db = -20.0;
        input_mut(&mut scene, "line").gain_db = -20.0;
        at_first(&mut cfg);
        let mut daemon = Daemon::with_config(cfg);
        let scene = crate::edit::capture_snapshot(&scene, "both", "both").unwrap();
        crate::fs::save_snapshot(&daemon.path, &scene).unwrap();
        daemon.lose_the_graph(200);
        daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        daemon.turn_after(10);
        daemon.scene("both");
        daemon.save(by_cli);
        daemon.accept(request);
        assert_eq!(daemon.watch.reload_at(), None, "{name}");
        assert_eq!(daemon.gains().0, -3.0, "{name}");
        daemon.recover();
        assert_eq!(
            daemon.count_in_log("applied waiting scene `both`"),
            1,
            "{name}"
        );
        if !is_kept(daemon.runtime.config()) {
            lost.push(name);
        }
        // What the file has and the request does not name comes before the scene.
        assert_eq!(daemon.gains().0, -20.0, "{name}");
        if !name.starts_with("gain") {
            assert_eq!(daemon.gains().1, -20.0, "{name}");
        }
    }
    assert!(lost.is_empty(), "the scene undoes {lost:?}");
}

fn send_of<'a>(cfg: &'a VoxidConfig, input_id: &str) -> Option<&'a MixerSend> {
    cfg.sends.iter().find(|send| send.input_id == input_id)
}

fn send_mut(cfg: &mut VoxidConfig) -> &mut MixerSend {
    let mut sends = cfg.sends.iter_mut();
    sends.find(|send| send.input_id == "line").unwrap()
}

fn drop_send(cfg: &mut VoxidConfig) {
    cfg.sends.retain(|send| send.input_id != "line");
}

/// `voxid devices enable` or `disable`, which saves the file and then asks.
fn cli_enabled(daemon: &mut Daemon, id: &str, enabled: bool) {
    daemon.save(|cfg| *cfg = crate::edit::set_enabled(cfg, None, id, enabled).unwrap());
    daemon.accept(IpcRequest::DevicesEnabled {
        id: id.to_string(),
        kind: None,
        enabled,
    });
}

/// `voxid send set` for the send of `line`.
fn cli_send(daemon: &mut Daemon, level_db: f32, tap: Option<SendTap>) {
    daemon.save(|cfg| *cfg = crate::edit::set_send(cfg, "line", "main", level_db, tap).unwrap());
    daemon.accept(IpcRequest::SendSet {
        input_id: "line".to_string(),
        output_id: "main".to_string(),
        level_db,
        tap,
    });
}

/// A file is saved, a scene comes, and then the CLI changes one value. The value stays over the
/// scene, and what the file has besides does not.
#[test]
fn adr0301_i1_i2_value_of_the_cli_stays_over_a_waiting_scene() {
    struct Case {
        name: &'static str,
        at_first: Edit,
        in_scene: Edit,
        by_cli: fn(&mut Daemon),
        is_kept: fn(&VoxidConfig) -> bool,
    }
    fn is_on(cfg: &VoxidConfig) -> bool {
        cfg.inputs.iter().any(|i| i.id == "line" && i.enabled)
    }
    fn has_send(cfg: &VoxidConfig, tap: SendTap) -> bool {
        send_of(cfg, "line").is_some_and(|s| s.enabled && s.level_db == -6.0 && s.tap == tap)
    }
    let send_set: fn(&mut Daemon) = |daemon| cli_send(daemon, -6.0, None);
    let cases = [
        Case {
            name: "input off",
            at_first: |_| {},
            in_scene: |_| {},
            by_cli: |daemon| cli_enabled(daemon, "line", false),
            is_kept: |cfg| !is_on(cfg),
        },
        Case {
            name: "input off again",
            at_first: |cfg| input_mut(cfg, "line").enabled = false,
            in_scene: |_| {},
            by_cli: |daemon| cli_enabled(daemon, "line", false),
            is_kept: |cfg| !is_on(cfg),
        },
        Case {
            name: "input on",
            at_first: |_| {},
            in_scene: |cfg| input_mut(cfg, "line").enabled = false,
            by_cli: |daemon| cli_enabled(daemon, "line", true),
            is_kept: is_on,
        },
        Case {
            name: "output off",
            at_first: |_| {},
            in_scene: |_| {},
            by_cli: |daemon| cli_enabled(daemon, "main", false),
            is_kept: |cfg| !cfg.outputs[0].enabled,
        },
        Case {
            name: "output off again",
            at_first: |cfg| cfg.outputs[0].enabled = false,
            in_scene: |_| {},
            by_cli: |daemon| cli_enabled(daemon, "main", false),
            is_kept: |cfg| !cfg.outputs[0].enabled,
        },
        Case {
            name: "output on",
            at_first: |_| {},
            in_scene: |cfg| cfg.outputs[0].enabled = false,
            by_cli: |daemon| cli_enabled(daemon, "main", true),
            is_kept: |cfg| cfg.outputs[0].enabled,
        },
        Case {
            name: "send",
            at_first: |_| {},
            in_scene: |_| {},
            by_cli: send_set,
            is_kept: |cfg| has_send(cfg, SendTap::PostFader),
        },
        Case {
            name: "send with the value of before",
            at_first: |cfg| send_mut(cfg).level_db = -6.0,
            in_scene: |cfg| send_mut(cfg).enabled = false,
            by_cli: send_set,
            is_kept: |cfg| has_send(cfg, SendTap::PostFader),
        },
        Case {
            name: "send that is off",
            at_first: |cfg| send_mut(cfg).enabled = false,
            in_scene: |cfg| send_mut(cfg).enabled = false,
            by_cli: send_set,
            is_kept: |cfg| has_send(cfg, SendTap::PostFader),
        },
        Case {
            name: "send whose tap the scene changes",
            at_first: |_| {},
            in_scene: |cfg| send_mut(cfg).tap = SendTap::PreFader,
            by_cli: send_set,
            is_kept: |cfg| has_send(cfg, SendTap::PreFader),
        },
        Case {
            name: "send with a tap",
            at_first: |_| {},
            in_scene: |_| {},
            by_cli: |daemon| cli_send(daemon, -6.0, Some(SendTap::PreFader)),
            is_kept: |cfg| has_send(cfg, SendTap::PreFader),
        },
        Case {
            name: "new send",
            at_first: drop_send,
            in_scene: drop_send,
            by_cli: send_set,
            is_kept: |cfg| has_send(cfg, SendTap::PostFader),
        },
        Case {
            name: "new send that the scene has too",
            at_first: drop_send,
            in_scene: |_| {},
            by_cli: send_set,
            is_kept: |cfg| has_send(cfg, SendTap::PostFader),
        },
        Case {
            name: "send that the scene removes",
            at_first: |_| {},
            in_scene: drop_send,
            by_cli: send_set,
            is_kept: |cfg| has_send(cfg, SendTap::PostFader),
        },
        Case {
            name: "send that the CLI removes after it",
            at_first: |_| {},
            in_scene: |_| {},
            by_cli: |daemon| {
                cli_send(daemon, -6.0, None);
                daemon.save(drop_send);
                daemon.accept(IpcRequest::ReloadConfig);
            },
            is_kept: |cfg| send_of(cfg, "line").is_none(),
        },
    ];
    let mut lost = Vec::new();
    for case in &cases {
        for has_graph in [false, true] {
            let name = format!("{}, graph {has_graph}", case.name);
            let mut cfg = config();
            if has_graph {
                cfg.graph = Some(crate::config::AudioGraphConfig::from_legacy_sends(&cfg));
            }
            // The scene has another gain of `mic` and another level of the send of `line`.
            let mut scene = cfg.clone();
            input_mut(&mut scene, "mic").gain_db = -20.0;
            send_mut(&mut scene).level_db = -12.0;
            (case.in_scene)(&mut scene);
            (case.at_first)(&mut cfg);
            let mut daemon = Daemon::with_config(cfg);
            let scene = crate::edit::capture_snapshot(&scene, "both", "both").unwrap();
            crate::fs::save_snapshot(&daemon.path, &scene).unwrap();
            daemon.lose_the_graph(200);
            daemon.save(|cfg| {
                input_mut(cfg, "mic").gain_db = -3.0;
                input_mut(cfg, "mic").enabled = false;
            });
            daemon.turn_after(10);
            daemon.scene("both");
            (case.by_cli)(&mut daemon);
            assert_eq!(daemon.watch.reload_at(), None, "{name}");
            assert_eq!(daemon.gains().0, -3.0, "{name}");
            assert!(!daemon.is_on("mic"), "{name}");
            daemon.recover();
            assert_eq!(
                daemon.count_in_log("applied waiting scene `both`"),
                1,
                "{name}"
            );
            if !(case.is_kept)(daemon.runtime.config()) {
                lost.push(name.clone());
            }
            // The file came before the scene, and the CLI named nothing of this.
            assert_eq!(daemon.gains().0, -20.0, "{name}");
            assert!(daemon.is_on("mic"), "{name}");
            if !case.name.contains("send") {
                let send = send_of(daemon.runtime.config(), "line").unwrap();
                assert_eq!(send.level_db, -12.0, "{name}");
            }
        }
    }
    assert!(lost.is_empty(), "the scene undoes {lost:?}");
}

/// The scene brings the values of its profile, but no sound that was stopped after it.
#[test]
fn adr0301_i1_only_off_stays_over_a_scene_that_switches_the_profile() {
    let mut daemon = Daemon::new();
    let mut profile = config();
    input_mut(&mut profile, "mic").enabled = false;
    send_mut(&mut profile).level_db = -12.0;
    crate::fs::save_config_profile(
        &crate::fs::ConfigLock::acquire(&daemon.path, Duration::ZERO).unwrap(),
        &ConfigProfile::from_config("profile", "Profile", None, false, &profile),
    )
    .unwrap();
    daemon.lose_the_graph(200);
    daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
    daemon.turn_after(10);
    daemon.scene("profile");
    cli_enabled(&mut daemon, "line", false);
    cli_enabled(&mut daemon, "mic", true);
    cli_send(&mut daemon, -6.0, None);
    assert!(daemon.is_on("mic"));
    daemon.recover();
    let active = daemon.runtime.config().active_config_profile.as_deref();
    assert_eq!(active, Some("profile"));
    assert!(!daemon.is_on("line"));
    assert!(!daemon.is_on("mic"));
    let send = send_of(daemon.runtime.config(), "line").unwrap();
    assert_eq!(send.level_db, -12.0);
}

/// The file that came before the scene brings the send. The CLI names no tap, so that of the scene
/// stays, unless the scene does not have the send.
#[test]
fn adr0301_i2_tap_of_a_send_that_came_with_the_file_is_not_kept() {
    for scene_has_send in [true, false] {
        let with_send = config();
        let mut without_send = with_send.clone();
        drop_send(&mut without_send);
        let mut daemon = Daemon::with_config(without_send.clone());
        let scene = if scene_has_send {
            &with_send
        } else {
            &without_send
        };
        let scene = crate::edit::capture_snapshot(scene, "both", "both").unwrap();
        crate::fs::save_snapshot(&daemon.path, &scene).unwrap();
        daemon.lose_the_graph(200);
        daemon.save(|cfg| {
            *cfg = with_send;
            send_mut(cfg).tap = SendTap::PreFader;
        });
        daemon.turn_after(10);
        daemon.scene("both");
        cli_send(&mut daemon, -6.0, None);
        daemon.recover();
        assert_eq!(daemon.count_in_log("applied waiting scene `both`"), 1);
        let send = send_of(daemon.runtime.config(), "line").unwrap();
        assert!(send.enabled && send.level_db == -6.0);
        let tap = if scene_has_send {
            SendTap::PostFader
        } else {
            SendTap::PreFader
        };
        assert_eq!(send.tap, tap, "the scene has the send: {scene_has_send}");
    }
}

/// The send is removed again in the file that came before the scene, so its removal does not count
/// as a change after the scene. The scene, which does not have the send either, must not add it.
#[test]
fn adr0301_i1_send_that_a_file_removed_is_not_added_again() {
    for is_asked in [false, true] {
        let mut daemon = Daemon::new();
        let mut scene = config();
        input_mut(&mut scene, "mic").gain_db = -20.0;
        drop_send(&mut scene);
        if !is_asked {
            scene.inputs.push(device_input("extra"));
        }
        let scene = crate::edit::capture_snapshot(&scene, "both", "both").unwrap();
        crate::fs::save_snapshot(&daemon.path, &scene).unwrap();
        daemon.lose_the_graph(200);
        // Another input holds the file up.
        daemon.save(|cfg| cfg.inputs.push(device_input("extra")));
        daemon.turn_after(10);
        daemon.scene("both");
        cli_send(&mut daemon, -6.0, None);
        assert!(daemon.watch.reload_at().is_some());
        daemon.save(|cfg| {
            drop_send(cfg);
            if is_asked {
                cfg.inputs.retain(|input| input.id != "extra");
            }
        });
        if is_asked {
            daemon.accept(IpcRequest::ReloadConfig);
            assert!(send_of(daemon.runtime.config(), "line").is_none());
        }
        daemon.turn_after(10);
        daemon.recover();
        assert_eq!(daemon.count_in_log("applied waiting scene `both`"), 1);
        assert_eq!(daemon.gains().0, -20.0);
        assert!(
            send_of(daemon.runtime.config(), "line").is_none(),
            "asked {is_asked}"
        );
    }
}

/// The file does not fit into the full queue, but the value alone does, as it stops something.
#[test]
fn adr0301_i1_off_is_accepted_when_the_file_has_to_wait() {
    for id in ["line", "main"] {
        let mut daemon = Daemon::new();
        daemon.lose_the_graph(0);
        daemon.save(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        daemon.turn_after(10);
        daemon.scene("on");
        cli_enabled(&mut daemon, id, false);
        assert!(daemon.watch.reload_at().is_some(), "{id}");
        assert_eq!(daemon.gains(), (0.0, 0.0), "{id}");
        let is_on = |daemon: &Daemon| match id {
            "main" => daemon.runtime.config().outputs[0].enabled,
            _ => daemon.is_on(id),
        };
        assert!(!is_on(&daemon), "{id}");
        daemon.recover();
        assert_eq!(daemon.count_in_log("applied waiting scene `on`"), 1);
        assert_eq!(daemon.gains(), (-20.0, 0.0), "{id}");
        assert!(!is_on(&daemon), "{id}");
    }
}

#[test]
fn adr0301_refused_values_change_nothing_during_a_recovery() {
    let send_set = IpcRequest::SendSet {
        input_id: "line".to_string(),
        output_id: "main".to_string(),
        level_db: -6.0,
        tap: None,
    };
    let enable = |id: &str| IpcRequest::DevicesEnabled {
        id: id.to_string(),
        kind: None,
        enabled: true,
    };
    // A new monitor device opens all devices again. ON alone never does.
    let monitor = IpcRequest::MonitorSet {
        device: Some("Headphones".to_string()),
    };
    for (request, room, expected) in [
        (send_set, 0, "command_queue_full"),
        (enable("line"), 0, "command_queue_full"),
        (monitor, 200, "io_recovering"),
        // An input that only the file has.
        (enable("extra"), 200, "device_not_found"),
    ] {
        let mut cfg = config();
        input_mut(&mut cfg, "line").enabled = false;
        let mut daemon = Daemon::with_config(cfg);
        daemon.lose_the_graph(room);
        daemon.save(|cfg| cfg.inputs.push(device_input("extra")));
        let before = daemon.runtime.config().clone();
        let answer = daemon.request(request);
        assert!(
            matches!(&answer, IpcResponse::Error { code, .. } if code == expected),
            "{expected}: {answer:?}"
        );
        assert_eq!(daemon.runtime.config(), &before, "{expected}");
        assert_eq!(daemon.runtime.config_revision(), 0, "{expected}");
    }

    // The file with the new input waits, but not the ON of another one.
    let mut cfg = config();
    input_mut(&mut cfg, "line").enabled = false;
    let mut daemon = Daemon::with_config(cfg);
    daemon.lose_the_graph(200);
    daemon.save(|cfg| cfg.inputs.push(device_input("extra")));
    cli_enabled(&mut daemon, "line", true);
    assert!(daemon.is_on("line"));
    assert_eq!(daemon.runtime.config().inputs.len(), 2);
    daemon.recover();
    assert!(daemon.is_on("line"));
    assert_eq!(daemon.runtime.config().inputs.len(), 3);
}

/// The devices are virtual, so the driver opens no hardware.
pub(in crate::host) fn virtual_config() -> VoxidConfig {
    let mut cfg = config();
    for input in &mut cfg.inputs {
        input.source_kind = crate::config::InputSourceKind::Virtual;
    }
    for output in &mut cfg.outputs {
        output.target_kind = crate::config::OutputTargetKind::Virtual;
    }
    cfg.normalized()
}

impl Daemon {
    /// Starts the I/O with the graph that is away, and lets it empty the queue.
    fn start_the_driver(&mut self) -> PlatformAudioIoDriver {
        let mut driver = PlatformAudioIoDriver::new(FRAMES);
        let started = driver.start_timer_fallback(self.away.take().unwrap(), &virtual_config());
        assert!(started.is_ok());
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.runtime.command_room().is_whole {
            assert!(Instant::now() < deadline, "nobody empties the queue");
            std::thread::sleep(Duration::from_millis(2));
        }
        driver
    }
}

fn is_line_open(driver: &PlatformAudioIoDriver) -> bool {
    let inputs = &driver.running_config().unwrap().inputs;
    inputs.iter().find(|i| i.id == "line").unwrap().enabled
}

/// The loop hands the driver that is back to what waits, and then runs the rest before the requests.
#[test]
fn adr0287_i1_i5_what_waited_reaches_the_returned_driver() {
    for has_file in [false, true] {
        let mut cfg = virtual_config();
        input_mut(&mut cfg, "line").enabled = false;
        let mut daemon = Daemon::with_config(cfg);
        daemon.lose_the_graph(0);
        if has_file {
            daemon.save(|cfg| {
                input_mut(cfg, "mic").gain_db = -3.0;
                input_mut(cfg, "line").gain_db = -6.0;
            });
            daemon.turn_after(10);
        }
        // Turns `line` on.
        daemon.scene("on");
        daemon.turn_after(100);
        assert!(!daemon.is_on("line"));

        let mut driver = daemon.start_the_driver();
        daemon.with_host(|waiting, host| waiting.end_recovery(&mut driver, host));
        // With a file before it, the scene goes on waiting.
        assert_eq!(daemon.is_on("line"), !has_file);
        assert_eq!(is_line_open(&driver), !has_file);

        let now = daemon.now;
        let mut monitor = IoStallMonitor::new(7, 0, now);
        let took_file = daemon.with_host(|waiting, host| {
            waiting.run_before_requests(host, Some(&mut driver), false, &mut monitor, now)
        });
        assert_eq!(took_file, has_file);
        assert!(daemon.is_on("line") && is_line_open(&driver));
        // A snapshot holds the gains of both inputs.
        assert_eq!(daemon.gains(), (-20.0, 0.0));
        assert_eq!(monitor.last_generation, 7);
        assert_eq!(daemon.watch.reload_at(), None);
        let revision = daemon.runtime.config_revision();
        daemon.with_host(|waiting, host| {
            waiting.run_before_requests(host, Some(&mut driver), false, &mut monitor, now)
        });
        assert_eq!(daemon.runtime.config_revision(), revision);
        let _ = driver.stop();
    }
}

/// The devices did not follow a change, as when another stream was lost during the resync. The next
/// change that waited brings them along, and the pause is no stall.
#[test]
fn adr0287_i1_devices_follow_after_a_change_that_waited() {
    let mut daemon = Daemon::with_config(virtual_config());
    daemon.lose_the_graph(200);
    daemon.commit(|cfg| input_mut(cfg, "line").enabled = false);
    daemon.save(|cfg| cfg.sends[0].level_db = -3.0);
    daemon.turn_after(10);
    let mut driver = daemon.start_the_driver();
    assert!(is_line_open(&driver));

    let now = daemon.now + Duration::from_millis(100);
    let mut monitor = IoStallMonitor::new(7, u64::MAX, daemon.now);
    let mut run = |daemon: &mut Daemon, is_recovering| {
        daemon.with_host(|waiting, host| {
            waiting.run_before_requests(host, Some(&mut driver), is_recovering, &mut monitor, now)
        });
        (is_line_open(&driver), monitor.last_callbacks_processed)
    };
    assert_eq!(run(&mut daemon, true), (true, u64::MAX));
    let (is_open, callbacks) = run(&mut daemon, false);
    assert!(!is_open);
    assert_ne!(callbacks, u64::MAX, "the monitor starts anew");
    let _ = driver.stop();
}

/// The lost input is closed without a restart, and what waited is applied in the same turn.
#[cfg(target_os = "macos")]
#[test]
fn adr0287_i5_what_waited_is_applied_when_the_lost_stream_is_closed() {
    use crate::io::tests::driver_with_open_devices;

    let mut cfg = config();
    for input in &mut cfg.inputs {
        input.source_kind = crate::config::InputSourceKind::PhysicalDevice;
        input.driver_device = Some(format!("uid-{}", input.id));
    }
    cfg.outputs[0].target_kind = crate::config::OutputTargetKind::PhysicalDevice;
    cfg.outputs[0].driver_device = Some("uid-main".to_string());
    let cfg = cfg.normalized();
    let mut daemon = Daemon::with_config(cfg.clone());
    let mut driver = driver_with_open_devices(&cfg);
    driver.lose("line");
    daemon.play();
    daemon.fill_queue(0);
    daemon.scene("mic");
    let now = daemon.now;
    let mut monitor = IoStallMonitor::new(7, 0, now);
    daemon.with_host(|waiting, host| {
        waiting.run_before_requests(host, Some(&mut driver), true, &mut monitor, now)
    });
    daemon.play();
    assert_eq!(daemon.gains(), (0.0, 0.0));

    let lost = driver.take_new_losses();
    assert_eq!(lost.len(), 1);
    driver.close_lost_stream(&lost[0].key);
    let epoch = driver.stream_epoch();
    daemon.with_host(|waiting, host| waiting.end_closing(&mut driver, host, &mut monitor));
    assert_eq!(daemon.gains(), (-20.0, 0.0));
    // Nothing differs in ON or OFF, so no device is touched.
    assert_eq!(driver.stream_epoch(), epoch);
    assert_eq!(monitor.last_progress_at, now);
}

fn device_input(id: &str) -> InputDevice {
    InputDevice {
        source_kind: crate::config::InputSourceKind::PhysicalDevice,
        driver_device: Some(format!("uid-{id}")),
        ..InputDevice::new(id, id)
    }
}

/// A file that brings another input waits as a whole, and does not undo a mute that came meanwhile.
/// The same change from a client is refused, but its mute is not.
#[test]
fn adr0279_i7_file_and_edit_with_another_input_during_a_recovery() {
    let mut daemon = Daemon::new();
    daemon.lose_the_graph(500);
    daemon.save(|cfg| cfg.inputs.push(device_input("extra")));
    let mut edit = daemon.runtime.config().clone();
    edit.inputs.push(device_input("other"));
    let code_of = |answer: IpcResponse| match answer {
        IpcResponse::Error { code, message } => (code, message),
        other => panic!("{other:?}"),
    };
    let config = Box::new(edit.clone());
    let (code, _) = code_of(daemon.request(IpcRequest::CommitConfig { config }));
    assert_eq!(code, "io_recovering");
    assert_eq!(daemon.runtime.config_revision(), 0);
    input_mut(&mut edit, "mic").mute = true;
    let config = Box::new(edit);
    let (code, message) = code_of(daemon.request(IpcRequest::CommitConfig { config }));
    assert_eq!(code, "only_stops_applied");
    assert!(message.contains("being opened again"), "{message}");
    assert_eq!(daemon.runtime.config_revision(), 1);

    for is_stalled in [false, true] {
        daemon.runtime.set_io_stalled(is_stalled);
        for _ in 0..100 {
            daemon.turn_after(100);
        }
        assert_eq!(daemon.runtime.config().inputs.len(), 2);
        assert!(daemon.watch.reload_at().is_some());
        // The time of the reload has passed, but would only make the loop run without a pause.
        assert!(daemon.watch.wakes_at().is_some_and(|at| at < daemon.now));
        assert_eq!(daemon.waiting.file_wakes_at(&daemon.watch, true), None);
    }
    assert!(daemon.waiting.file_wakes_at(&daemon.watch, false).is_some());
    daemon.runtime.set_io_stalled(false);
    daemon.recover();
    let ids: Vec<&str> = (daemon.runtime.config().inputs.iter())
        .map(|input| input.id.as_str())
        .collect();
    assert_eq!(ids, ["extra", "line", "mic"]);
    assert!(daemon.input("mic").mute);
    assert_eq!(daemon.runtime.config_revision(), 2, "taken in once");
    assert_eq!(daemon.watch.reload_at(), None);
}

/// A scene that swaps the inputs waits, whatever room the queue has.
#[test]
fn adr0279_i7_scene_with_another_input_waits_for_the_recovery() {
    let mut daemon = Daemon::new();
    let mut with_input = config();
    with_input.inputs.push(device_input("extra"));
    input_mut(&mut with_input, "line").mute = true;
    crate::fs::save_config_profile(
        &crate::fs::ConfigLock::acquire(&daemon.path, Duration::ZERO).unwrap(),
        &ConfigProfile::from_config("profile", "Profile", None, false, &with_input),
    )
    .unwrap();
    daemon.play();
    daemon.away = daemon.runtime.take_graph();
    daemon.scene("profile");
    assert_eq!(daemon.runtime.config().inputs.len(), 2);
    assert!(daemon.input("line").mute);
    assert_eq!(daemon.count_in_log("waits for audio recovery"), 1);
    daemon.turn_after(1000);
    assert_eq!(daemon.runtime.config().inputs.len(), 2);
    daemon.recover();
    assert_eq!(daemon.runtime.config().inputs.len(), 3);
    assert_eq!(daemon.count_in_log("applied waiting"), 1);
}
