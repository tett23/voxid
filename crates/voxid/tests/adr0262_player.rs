//! Tests for root ADR 0262 stage 2: the player as a whole, with a small daemon in this process that
//! renders its real audio graph.

#![cfg(all(any(unix, windows), feature = "ipc", feature = "fs"))]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use voxid::backend::AudioFormat;
use voxid::config::{
    AudioTrackConfig, BgmTransitionMode, FoleyPlaybackMode, InputDevice, InputSourceKind,
    MixerSend, OutputDevice, SeButtonConfig, SeQueueConfig, SendTap, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, BgmPlaybackPhase, EngineError, IpcRequest, IpcResponse, IpcServer,
    PlaybackSnapshot, RuntimeMode, engine_endpoint, negotiate_hello_response,
    negotiate_stream_hello_response, player_endpoint, post_ipc_request, send_ipc_request,
};
use voxid::file_source::{AudioFileDecoder, DecodedAudioClip};
use voxid::fs::ConfigLock;
use voxid::player::config::{DeckSet, PlayerConfig, PlayerProfile, save_player_config};
use voxid::player::edit::{EditDeck, ItemOp, PlayerEdit};
use voxid::player::request::{HttpState, PlayerLink, PlayerRequest, PlayerResponse, PlayerStatus};
use voxid::player::service::{PlayerOptions, run};
use voxid::stream_shm::StreamRegion;

const BLOCK: usize = 512;

fn temp_dir() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vxp{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("rt")).unwrap();
    dir
}

/// Waits for `check`, failing after a time that is long enough for a busy machine.
fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Gives every file the same long sound. Files with `slow` in the name wait for `open`, and those
/// with `bad` cannot be read.
#[derive(Default)]
struct Files {
    is_open: Mutex<bool>,
    opened: Condvar,
}

impl Files {
    fn open(&self) {
        *self.is_open.lock().unwrap() = true;
        self.opened.notify_all();
    }
}

impl AudioFileDecoder for Files {
    fn decode_stereo_48khz(&self, path: &Path) -> Result<DecodedAudioClip, EngineError> {
        let name = path.to_string_lossy();
        if name.contains("bad") {
            return Err(EngineError::Ipc("no such file".to_string()));
        }
        if name.contains("slow") {
            let is_open = self.is_open.lock().unwrap();
            drop(self.opened.wait_while(is_open, |open| !*open).unwrap());
        }
        Ok(DecodedAudioClip {
            sample_rate_hz: 48_000,
            frames: vec![[0.125; 2]; 48_000 * 60].into(),
        })
    }

    fn decode_bytes(
        &self,
        _bytes: &[u8],
        _format_hint: Option<AudioFormat>,
    ) -> Result<DecodedAudioClip, EngineError> {
        unreachable!("the player reads files only")
    }
}

fn track(id: &str) -> AudioTrackConfig {
    AudioTrackConfig {
        id: id.to_string(),
        name: id.to_string(),
        path: format!("/{id}.wav"),
        playback_mode: FoleyPlaybackMode::Loop,
    }
}

fn pad(id: &str) -> SeButtonConfig {
    SeButtonConfig {
        id: id.to_string(),
        label: id.to_string(),
        queue_id: "pads".to_string(),
        asset_path: format!("/{id}.wav"),
        shortcut: None,
    }
}

fn decks(bgm: &[&str], foley: &[&str], pads: &[&str]) -> DeckSet {
    let mut decks = DeckSet::default();
    decks.bgm_deck.tracks = bgm.iter().map(|id| track(id)).collect();
    decks.foley_loops.tracks = foley.iter().map(|id| track(id)).collect();
    decks.se_queues.push(SeQueueConfig {
        id: "pads".to_string(),
        name: "Pads".to_string(),
        max_queue_len: 2,
    });
    decks.se_buttons = pads.iter().map(|id| pad(id)).collect();
    decks
}

fn daemon_config(with_decks: bool) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = BLOCK as u32;
    cfg.outputs.push(OutputDevice::new("out", "Output"));
    if !with_decks {
        return cfg;
    }
    for (id, kind) in [
        ("bgm", InputSourceKind::BgmDeck),
        ("foley", InputSourceKind::FoleyLoops),
        ("pads", InputSourceKind::SeQueue),
    ] {
        let mut input = InputDevice::new(id, id);
        input.source_kind = kind;
        cfg.inputs.push(input);
        cfg.sends.push(MixerSend {
            input_id: id.to_string(),
            output_id: "out".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }
    cfg.se_queues.push(SeQueueConfig {
        id: "pads".to_string(),
        name: "Pads".to_string(),
        max_queue_len: 2,
    });
    cfg
}

/// Answers `Hello` and renders blocks at the speed of a device.
struct Daemon {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    runtime: Arc<Mutex<AudioEngineRuntime>>,
    /// Peak of the last block.
    peak: Arc<AtomicU32>,
}

impl Daemon {
    fn start(root: &Path, config: VoxidConfig) -> Self {
        let runtime =
            AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon).unwrap();
        let runtime = Arc::new(Mutex::new(runtime));
        let stop = Arc::new(AtomicBool::new(false));
        let peak = Arc::new(AtomicU32::new(0));
        let server = IpcServer::bind(engine_endpoint(&root.join("rt"))).unwrap();
        let (own_runtime, own_stop, own_peak) = (runtime.clone(), stop.clone(), peak.clone());
        let thread = std::thread::spawn(move || {
            let region = Arc::new(StreamRegion::create().unwrap());
            let mut runtime = own_runtime.lock().unwrap();
            runtime.attach_stream_region(Arc::clone(&region));
            let mut graph = runtime.take_graph().unwrap();
            drop(runtime);
            let period = Duration::from_secs_f64(BLOCK as f64 / 48_000.0);
            let mut next = Instant::now();
            while !own_stop.load(Ordering::SeqCst) {
                let _ = server.poll(|request| match request {
                    IpcRequest::Hello { protocol_version } => negotiate_stream_hello_response(
                        protocol_version,
                        None,
                        0,
                        Some((region.name(), region.epoch())),
                    ),
                    _ => IpcResponse::Ok,
                });
                let mut runtime = own_runtime.lock().unwrap();
                runtime.sync_stream_inputs().unwrap();
                if let Some(next) = runtime.take_graph() {
                    graph = next;
                }
                drop(runtime);
                let (mut out, mut monitor) = ([[0.0; 2]; BLOCK], [[0.0; 2]; BLOCK]);
                graph.process_block(&[], &mut [&mut out], &mut monitor, BLOCK);
                let loudest = out.iter().fold(0.0_f32, |peak, f| f[0].abs().max(peak));
                own_peak.store(loudest.to_bits(), Ordering::SeqCst);
                next += period;
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        });
        Self {
            stop,
            thread: Some(thread),
            runtime,
            peak,
        }
    }

    fn use_config(&self, config: VoxidConfig) {
        self.runtime.lock().unwrap().reload_config(config).unwrap();
    }

    fn is_audible(&self) -> bool {
        f32::from_bits(self.peak.load(Ordering::SeqCst)) > 0.01
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Player {
    root: PathBuf,
    files: Arc<Files>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<(), EngineError>>>,
}

fn options(root: &Path, files: &Arc<Files>) -> PlayerOptions {
    PlayerOptions {
        config_path: root.join("config.toml"),
        runtime_dir: root.join("rt"),
        wait_for_lock: false,
        decoder: files.clone(),
        clip_locks: None,
    }
}

impl Player {
    fn start(root: &Path, config: &PlayerConfig) -> Self {
        save_player_config(&root.join("config.toml"), config).unwrap();
        let files = Arc::new(Files::default());
        let stop = Arc::new(AtomicBool::new(false));
        let options = options(root, &files);
        let own_stop = stop.clone();
        let player = Self {
            root: root.to_path_buf(),
            files,
            stop,
            thread: Some(std::thread::spawn(move || run(options, &own_stop))),
        };
        eventually("the player answers", || {
            player.try_ask(PlayerRequest::Status).ok()
        });
        player
    }

    fn send(&self, request: &IpcRequest) -> Result<IpcResponse, EngineError> {
        send_ipc_request(player_endpoint(&self.root.join("rt")), request)
    }

    fn try_ask(&self, request: PlayerRequest) -> Result<PlayerResponse, String> {
        match self.send(&IpcRequest::Player(request)) {
            Ok(IpcResponse::Player(answer)) => Ok(answer),
            Ok(IpcResponse::Error { message, .. }) => Err(message),
            other => Err(format!("{other:?}")),
        }
    }

    fn status(&self) -> PlayerStatus {
        match self.try_ask(PlayerRequest::Status).unwrap() {
            PlayerResponse::Status(status) => *status,
            other => panic!("{other:?}"),
        }
    }

    /// Sends a request of the playback. `Err` is the reason of a refusal.
    fn play(&self, request: IpcRequest) -> Result<(), String> {
        match self.send(&request).unwrap() {
            IpcResponse::Ok => Ok(()),
            IpcResponse::Error { message, .. } => Err(message),
            other => panic!("{other:?}"),
        }
    }

    fn playback(&self) -> PlaybackSnapshot {
        match self.send(&IpcRequest::PlaybackStatus).unwrap() {
            IpcResponse::Playback(playback) => playback,
            other => panic!("{other:?}"),
        }
    }

    fn edit(&self, profile: Option<&str>, edit: &PlayerEdit) -> Result<PlayerConfig, String> {
        let request = PlayerRequest::Edit {
            profile: profile.map(str::to_string),
            edit: edit.clone(),
        };
        match self.try_ask(request)? {
            PlayerResponse::Config(config) => Ok(*config),
            other => panic!("{other:?}"),
        }
    }

    /// Waits until the player has its stream and every file.
    fn wait_until_ready(&self) {
        eventually("the player is connected", || {
            let status = self.status();
            let refusal = self.play(IpcRequest::BgmStop {
                mode: None,
                fade_seconds: None,
            });
            (status.link == PlayerLink::Connected && status.loading.is_empty() && refusal.is_ok())
                .then_some(())
        });
    }

    fn end(mut self) -> Result<(), EngineError> {
        self.stop.store(true, Ordering::SeqCst);
        self.files.open();
        self.thread.take().unwrap().join().unwrap()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.files.open();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn bgm(id: Option<&str>) -> IpcRequest {
    IpcRequest::BgmPlay {
        track_id: id.map(str::to_string),
        mode: Some(BgmTransitionMode::Instant),
        fade_seconds: None,
    }
}

fn foley(id: &str, playing: bool) -> IpcRequest {
    IpcRequest::FoleyPlay {
        track_id: id.to_string(),
        playing,
    }
}

fn se(id: &str) -> IpcRequest {
    IpcRequest::SeEnqueue {
        queue_id: "pads".to_string(),
        button_or_asset_id: id.to_string(),
    }
}

fn config_of(decks: DeckSet) -> PlayerConfig {
    PlayerConfig {
        decks,
        ..PlayerConfig::default()
    }
}

/// `I3`: the answer to the first change is lost, a second change follows, and the first one is sent
/// again.
#[test]
fn adr0262_i3_lost_answer_keeps_both_changes() {
    let root = temp_dir();
    let player = Player::start(&root, &config_of(decks(&[], &[], &[])));
    let add_track = |deck, id: &str| PlayerEdit::Track {
        deck,
        id: id.to_string(),
        op: ItemOp::Add(track(id)),
    };
    let add_pad = |id: &str| PlayerEdit::SeButton {
        id: id.to_string(),
        op: ItemOp::Add(pad(id)),
    };
    let pairs = [
        (
            add_track(EditDeck::Bgm, "b1"),
            add_track(EditDeck::Bgm, "b2"),
        ),
        (
            add_track(EditDeck::Foley, "f1"),
            add_track(EditDeck::Foley, "f2"),
        ),
        (add_pad("s1"), add_pad("s2")),
    ];
    for (first, second) in &pairs {
        // The player waits for the file, longer than this client waits for the player.
        let lock = ConfigLock::acquire(&root.join("config.toml"), Duration::ZERO).unwrap();
        let request = IpcRequest::Player(PlayerRequest::Edit {
            profile: None,
            edit: first.clone(),
        });
        let endpoint = player_endpoint(&root.join("rt"));
        let lost = post_ipc_request(endpoint, &request, Duration::from_millis(300));
        assert!(lost.is_err(), "{lost:?}");
        drop(lock);
        let both = player.edit(None, second).unwrap();
        // Again, as a client does that does not know whether it arrived.
        assert_eq!(player.edit(None, first).unwrap(), both);
    }
    let expected = decks(&["b1", "b2"], &["f1", "f2"], &["s1", "s2"]);
    let text = std::fs::read_to_string(root.join("player.toml")).unwrap();
    let on_disk = PlayerConfig::from_toml_str(&text).unwrap();
    assert_eq!(on_disk.decks, expected);
    assert_eq!(
        player.try_ask(PlayerRequest::GetConfig).unwrap(),
        PlayerResponse::Config(Box::new(on_disk))
    );

    // A refused change leaves the file alone.
    let unknown = PlayerEdit::SeButton {
        id: "nobody".to_string(),
        op: ItemOp::MoveTo(0),
    };
    assert!(player.edit(None, &unknown).is_err());
    assert_eq!(
        std::fs::read_to_string(root.join("player.toml")).unwrap(),
        text
    );

    // What was written by hand stays.
    std::fs::write(
        root.join("player.toml"),
        text.replace("name = \"b1\"", "name = \"by hand\""),
    )
    .unwrap();
    let edited = player
        .edit(
            None,
            &PlayerEdit::SeButton {
                id: "s1".to_string(),
                op: ItemOp::Remove,
            },
        )
        .unwrap();
    assert_eq!(edited.decks.bgm_deck.tracks[0].name, "by hand");
    assert_eq!(edited.decks.se_buttons.len(), 1);
}

#[test]
fn adr0262_plays_every_deck_through_the_daemon() {
    let root = temp_dir();
    let daemon = Daemon::start(&root, daemon_config(true));
    let player = Player::start(&root, &config_of(decks(&["a", "b"], &["rain"], &["x"])));
    player.wait_until_ready();
    assert!(!daemon.is_audible(), "nothing starts by itself");

    player.play(bgm(Some("b"))).unwrap();
    eventually("the track is heard", || daemon.is_audible().then_some(()));
    let playback = eventually("the state settles", || {
        Some(player.playback()).filter(|playback| playback.settled)
    });
    assert_eq!(playback.bgm_phase, BgmPlaybackPhase::Playing);
    assert_eq!(playback.bgm_track_id.as_deref(), Some("b"));
    player
        .play(IpcRequest::BgmStop {
            mode: Some(BgmTransitionMode::Instant),
            fade_seconds: None,
        })
        .unwrap();
    eventually("the track stops", || (!daemon.is_audible()).then_some(()));

    player.play(foley("rain", true)).unwrap();
    eventually("the loop is heard", || daemon.is_audible().then_some(()));
    assert_eq!(player.playback().foley_playing, ["rain"]);
    player.play(foley("rain", false)).unwrap();
    eventually("the loop stops", || (!daemon.is_audible()).then_some(()));

    // One plays, two wait, and the fourth is refused by the queue.
    for _ in 0..4 {
        player.play(se("x")).unwrap();
    }
    eventually("the pad is heard", || daemon.is_audible().then_some(()));
    eventually("the queue is full", || {
        let request = IpcRequest::SeQueueStatus { queue_id: None };
        let IpcResponse::SeQueueStatus(queues) = player.send(&request).unwrap() else {
            panic!("no queue status");
        };
        let queue = &queues[0];
        ((queue.active, queue.queued, queue.rejected) == (1, 2, 1)).then_some(())
    });

    for (request, reason) in [
        (bgm(Some("nobody")), "unknown BGM track `nobody`"),
        (foley("nobody", true), "unknown foley loop `nobody`"),
        (se("nobody"), "unknown SE button or asset `nobody`"),
    ] {
        assert_eq!(player.play(request).unwrap_err(), reason);
    }
    assert!(player.play(IpcRequest::GetConfig).is_err());
}

/// The rows of section 5 of the ADR.
#[test]
fn adr0262_one_side_is_missing() {
    let root = temp_dir();
    let player = Player::start(&root, &config_of(decks(&["a"], &["rain"], &["x"])));
    let reason = player.play(bgm(Some("a"))).unwrap_err();
    assert_eq!(reason, "the voxid daemon is not running");

    // The player was first. It attaches by itself, but it does not play by itself.
    let daemon = Daemon::start(&root, daemon_config(true));
    player.wait_until_ready();
    assert!(!daemon.is_audible());
    player.play(foley("rain", true)).unwrap();
    eventually("the loop is heard", || daemon.is_audible().then_some(()));

    // The deck is gone, and then the daemon.
    daemon.use_config(daemon_config(false));
    eventually("a deck without an input is refused", || {
        let reason = player.play(foley("rain", true)).err()?;
        (reason == "no enabled Foley Loops input configured").then_some(())
    });
    daemon.use_config(daemon_config(true));
    player.wait_until_ready();
    player.play(foley("rain", true)).unwrap();
    eventually("the loop is heard again", || {
        daemon.is_audible().then_some(())
    });
    drop(daemon);
    eventually("the player notices", || {
        (player.status().link == PlayerLink::NotRunning).then_some(())
    });

    let daemon = Daemon::start(&root, daemon_config(true));
    player.wait_until_ready();
    assert!(player.playback().foley_playing.is_empty());
    assert!(!daemon.is_audible());

    // The player ends while it plays. What it has written is played to its end.
    player.play(foley("rain", true)).unwrap();
    eventually("the loop is heard", || daemon.is_audible().then_some(()));
    player.end().unwrap();
    eventually("silence follows", || (!daemon.is_audible()).then_some(()));
    let player = Player::start(&root, &config_of(decks(&["a"], &["rain"], &["x"])));
    player.wait_until_ready();
    assert!(!daemon.is_audible());
    player.play(foley("rain", true)).unwrap();
    eventually("the loop is heard", || daemon.is_audible().then_some(()));
}

#[test]
fn adr0262_daemon_without_streams_is_named() {
    let root = temp_dir();
    let stop = AtomicBool::new(false);
    let server = IpcServer::bind(engine_endpoint(&root.join("rt"))).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                // An older daemon knows only its own version.
                let _ = server.poll(|request| match request {
                    IpcRequest::Hello { protocol_version } => {
                        negotiate_hello_response(protocol_version, None, 0)
                    }
                    _ => IpcResponse::Ok,
                });
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let player = Player::start(&root, &config_of(decks(&["a"], &[], &[])));
        let link = eventually("the answer arrives", || {
            Some(player.status().link).filter(|link| *link != PlayerLink::NotRunning)
        });
        assert!(matches!(link, PlayerLink::Refused(_)), "{link:?}");
        let reason = player.play(bgm(Some("a"))).unwrap_err();
        assert!(reason.contains("restart it"), "{reason}");
        drop(player);
        stop.store(true, Ordering::SeqCst);
    });
}

/// `A8` and root ADR 0252 `I4`: the player follows the profile of the daemon, and a track with the
/// same id and path goes on.
#[test]
fn adr0262_a8_follows_the_profile_of_the_daemon() {
    let root = temp_dir();
    let daemon = Daemon::start(&root, daemon_config(true));
    let mut config = config_of(decks(&["a"], &["rain"], &["x"]));
    config.profiles.push(PlayerProfile {
        id: "live".to_string(),
        decks: decks(&["b"], &["rain", "wind"], &["y"]),
    });
    let player = Player::start(&root, &config);
    player.wait_until_ready();
    player.play(bgm(Some("a"))).unwrap();
    player.play(foley("rain", true)).unwrap();
    eventually("both are heard", || {
        let playback = player.playback();
        (playback.settled && playback.foley_playing == ["rain"] && daemon.is_audible())
            .then_some(())
    });

    let mut live = daemon_config(true);
    live.active_config_profile = Some("live".to_string());
    daemon.use_config(live);
    eventually("the profile is followed", || {
        (player.status().active_profile.as_deref() == Some("live")).then_some(())
    });
    eventually("the old track stops and the loop goes on", || {
        let playback = player.playback();
        assert_eq!(playback.foley_playing, ["rain"]);
        (playback.settled && playback.bgm_phase == BgmPlaybackPhase::Stopped).then_some(())
    });
    assert!(player.play(se("x")).is_err());
    eventually("the pad of the profile plays", || player.play(se("y")).ok());

    // An edit names the profile that it changes.
    let edit = PlayerEdit::Track {
        deck: EditDeck::Foley,
        id: "rain".to_string(),
        op: ItemOp::Remove,
    };
    let edited = player.edit(Some("live"), &edit).unwrap();
    assert_eq!(edited.decks, config.decks);
    assert_eq!(edited.profiles[0].decks.foley_loops.tracks.len(), 1);
    eventually("the removed loop stops", || {
        player.playback().foley_playing.is_empty().then_some(())
    });
}

/// Files that take long, or that cannot be read, keep neither the answers nor the streams waiting.
#[test]
fn adr0262_slow_files_hold_nothing_up() {
    let root = temp_dir();
    let daemon = Daemon::start(&root, daemon_config(true));
    let player = Player::start(&root, &config_of(decks(&["bad"], &["rain"], &[])));
    player.wait_until_ready();
    player.play(foley("rain", true)).unwrap();
    eventually("the loop is heard", || daemon.is_audible().then_some(()));
    let reason = player.play(bgm(Some("bad"))).unwrap_err();
    assert!(reason.contains("cannot be read"), "{reason}");
    assert_eq!(player.status().faults[0].device_id, "bad");

    let add = PlayerEdit::Track {
        deck: EditDeck::Bgm,
        id: "slow".to_string(),
        op: ItemOp::Add(track("slow")),
    };
    player.edit(None, &add).unwrap();
    // Longer than what is written ahead.
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        assert!(daemon.is_audible());
        let reason = player.play(bgm(Some("slow"))).unwrap_err();
        assert!(reason.contains("still being read"), "{reason}");
        assert_eq!(player.status().loading, ["/slow.wav"]);
        std::thread::sleep(Duration::from_millis(50));
    }
    player.files.open();
    eventually("the file is ready", || player.play(bgm(Some("slow"))).ok());
    assert_eq!(player.status().missed_frames, 0);
}

/// Every deck plays while more threads than processors compete with the player.
#[test]
fn adr0262_load_adds_no_gaps() {
    let root = temp_dir();
    let stop = AtomicBool::new(false);
    let cores = std::thread::available_parallelism().map_or(4, |cores| cores.get());
    std::thread::scope(|scope| {
        let daemon = Daemon::start(&root, daemon_config(true));
        let player = Player::start(&root, &config_of(decks(&["a", "b"], &["rain"], &["x"])));
        player.wait_until_ready();
        for _ in 0..(2 * cores).min(16) {
            scope.spawn(|| {
                let mut n = 0_u64;
                while !stop.load(Ordering::Relaxed) {
                    n = std::hint::black_box(n.wrapping_mul(31).wrapping_add(7));
                }
            });
        }
        player.play(foley("rain", true)).unwrap();
        player.play(se("x")).unwrap();
        for id in ["a", "b", "a", "b", "a", "b"] {
            player.play(bgm(Some(id))).unwrap();
            std::thread::sleep(Duration::from_millis(500));
        }
        let status = player.status();
        stop.store(true, Ordering::SeqCst);
        assert!(daemon.is_audible());
        assert_eq!(status.missed_frames, 0, "{status:?}");
        assert_eq!(status.last_error, None);
    });
}

/// Nothing of the user changes before the later stages: without `player.toml` there is no player,
/// and it moves nothing by itself.
#[test]
fn adr0262_player_needs_its_file_and_leaves_the_configuration_alone() {
    let root = temp_dir();
    let config_path = root.join("config.toml");
    let text = daemon_config(true).to_toml_string().unwrap();
    std::fs::write(&config_path, &text).unwrap();
    let files = Arc::new(Files::default());
    let stop = AtomicBool::new(false);
    let refusal = run(options(&root, &files), &stop).unwrap_err().to_string();
    assert!(refusal.contains("player.toml does not exist"), "{refusal}");
    let names: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "rt")
        .collect();
    assert_eq!(names, ["config.toml"]);

    let player = Player::start(&root, &config_of(decks(&["a"], &[], &[])));
    // Only one player runs for each user, and the daemon has another lock.
    let refusal = run(options(&root, &files), &stop).unwrap_err().to_string();
    assert!(
        refusal.contains("another player is already running"),
        "{refusal}"
    );
    drop(voxid::engine::RuntimeLock::acquire(&root.join("rt")).unwrap());
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), text);
    assert!(matches!(
        player.send(&IpcRequest::Shutdown),
        Ok(IpcResponse::Ok)
    ));
    player.end().unwrap();
    assert!(!voxid::engine::player_lock_file_path(&root.join("rt")).exists());
}

/// Sends a request over HTTP and returns the status line and the body.
fn http(address: &str, token: &str, method: &str, path: &str, body: &str) -> (String, String) {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    let length = body.len();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head.lines().next().unwrap().to_string(), body.to_string())
}

#[test]
fn adr0262_http_plays_and_nothing_else() {
    let root = temp_dir();
    let daemon = Daemon::start(&root, daemon_config(true));
    let mut config = config_of(decks(&["a"], &["rain"], &["x"]));
    config.http.enabled = true;
    // A free port, given back before the player takes it.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    config.http.port = free.local_addr().unwrap().port();
    drop(free);
    config.http.auth_token = Some("a secret of this test".to_string());
    let player = Player::start(&root, &config);
    player.wait_until_ready();
    let HttpState::Listening(address) = player.status().http else {
        panic!("{:?}", player.status().http);
    };
    let post = |token: &str, request: &IpcRequest| {
        let body = serde_json::to_string(request).unwrap();
        http(&address, token, "POST", "/api/v1/command", &body)
    };
    let (refused, _) = post("wrong", &foley("rain", true));
    assert!(refused.contains("401"), "{refused}");
    assert!(!daemon.is_audible());

    let token = "a secret of this test";
    let (done, body) = post(token, &foley("rain", true));
    assert!(done.contains("200"), "{done} {body}");
    eventually("the loop is heard", || daemon.is_audible().then_some(()));
    eventually("the state is told", || {
        let (_, body) = http(&address, token, "GET", "/api/v1/status", "");
        body.contains("rain").then_some(())
    });
    for request in [
        IpcRequest::Shutdown,
        IpcRequest::Player(PlayerRequest::GetConfig),
    ] {
        let (refused, body) = post(token, &request);
        assert!(refused.contains("400"), "{refused}");
        assert!(body.contains("playback requests only"), "{body}");
    }
    assert!(daemon.is_audible());
}

#[test]
fn adr0262_taken_port_does_not_stop_the_player() {
    let root = temp_dir();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut config = config_of(decks(&["a"], &[], &[]));
    assert!(!config.http.enabled, "the port is closed by default");
    config.http.enabled = true;
    config.http.port = taken.local_addr().unwrap().port();
    let player = Player::start(&root, &config);
    assert!(matches!(player.status().http, HttpState::Failed(_)));
}
