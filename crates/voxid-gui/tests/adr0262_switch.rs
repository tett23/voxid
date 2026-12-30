//! Root ADR 0262 stage 2: the real daemon and the real player, started in every order, on the
//! files of an older version. The files are made up but have the shape of a real installation.
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{JoinHandle, sleep};
use std::time::{Duration, Instant};

use voxid::config::{
    AudioTrackConfig, BgmTransitionMode, ConfigProfile, FoleyPlaybackMode, InputDevice,
    InputSourceKind, MixerSend, OutputDevice, SeButtonConfig, SeQueueConfig, SendTap, VoxidConfig,
};
use voxid::engine::audio_edit::encode_wav_f32_stereo;
use voxid::engine::{
    EngineError, FaultedSourceKind, IpcRequest, IpcResponse, engine_endpoint, player_endpoint,
    send_ipc_request,
};
use voxid::file_source::SymphoniaAudioDecoder;
use voxid::fs::{
    ConfigLock, load_config, load_config_profile, player_http_address, save_config,
    save_config_profile,
};
use voxid::player::config::{DeckSet, PlayerConfig, load_player_config};
use voxid::player::request::{PlayerLink, PlayerRequest, PlayerResponse, PlayerStatus};
use voxid::player::service::{PlayerOptions, run};
use voxid_gui::bridge::TestDaemon;

const PATIENCE: Duration = Duration::from_secs(60);
const PROFILE: &str = "stream";

/// `config.toml` and `config-profiles/` as an older version left them: three BGM tracks of which
/// one has lost its file, a foley loop, two SE queues, and an active configuration profile.
struct Installation {
    dir: PathBuf,
}

impl Installation {
    fn of_older_version() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("vsw{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("rt")).unwrap();
        let made = Self { dir };
        // The tests hear each pad to its end, so the pads are short.
        for (name, seconds) in [
            ("opening", 3),
            ("talk", 3),
            ("rain", 3),
            ("clap", 1),
            ("horn", 1),
        ] {
            let samples = vec![[0.25_f32, 0.25]; 48_000 * seconds];
            fs::write(
                made.audio(name),
                encode_wav_f32_stereo(&samples, 48_000).unwrap(),
            )
            .unwrap();
        }
        let config = made.old_config();
        save_config(&made.config_path(), &config).unwrap();
        let lock = ConfigLock::acquire(&made.config_path(), PATIENCE).unwrap();
        let profile = ConfigProfile::from_config(PROFILE, "Stream", None, false, &config);
        save_config_profile(&lock, &profile).unwrap();
        // A second one with other items, which are not in use.
        let mut other = config;
        other.bgm_deck.tracks.truncate(1);
        other.se_buttons.clear();
        let profile = ConfigProfile::from_config("quiet", "Quiet", None, false, &other);
        save_config_profile(&lock, &profile).unwrap();
        made
    }

    fn audio(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.wav"))
    }

    fn config_path(&self) -> PathBuf {
        self.dir.join("config.toml")
    }

    fn runtime_dir(&self) -> PathBuf {
        self.dir.join("rt")
    }

    fn old_config(&self) -> VoxidConfig {
        let mut config = VoxidConfig::default();
        config.outputs.push(OutputDevice::new("main", "Main"));
        let mut input = |id: &str, kind: InputSourceKind| {
            let mut input = InputDevice::new(id, id);
            input.source_kind = kind;
            if kind == InputSourceKind::SeQueue {
                input.driver_device = Some(id.to_string());
            }
            config.inputs.push(input);
            config.sends.push(MixerSend {
                input_id: id.to_string(),
                output_id: "main".to_string(),
                level_db: 0.0,
                enabled: true,
                tap: SendTap::PostFader,
            });
        };
        input("bgm-deck", InputSourceKind::BgmDeck);
        input("foley-loops", InputSourceKind::FoleyLoops);
        input("queue-1", InputSourceKind::SeQueue);
        input("queue-2", InputSourceKind::SeQueue);
        let track = |id: &str| AudioTrackConfig {
            id: id.to_string(),
            name: format!("Track {id}"),
            path: self.audio(id).display().to_string(),
            playback_mode: FoleyPlaybackMode::Loop,
        };
        config.bgm_deck.tracks = vec![track("opening"), track("lost"), track("talk")];
        config.bgm_deck.active_track_id = Some("opening".to_string());
        config.bgm_deck.transition_mode = BgmTransitionMode::Instant;
        config.foley_loops.tracks = vec![track("rain")];
        for (queue, pad) in [("queue-1", "clap"), ("queue-2", "horn")] {
            config.se_queues.push(SeQueueConfig {
                id: queue.to_string(),
                name: queue.to_string(),
                max_queue_len: 4,
            });
            config.se_buttons.push(SeButtonConfig {
                id: pad.to_string(),
                label: pad.to_string(),
                queue_id: queue.to_string(),
                asset_path: self.audio(pad).display().to_string(),
                shortcut: None,
            });
        }
        config.active_config_profile = Some(PROFILE.to_string());
        config.normalized()
    }

    fn daemon(&self) -> TestDaemon {
        TestDaemon::start(&self.config_path(), &self.runtime_dir()).unwrap()
    }

    fn ask_daemon(&self, request: &IpcRequest) -> Result<IpcResponse, EngineError> {
        send_ipc_request(engine_endpoint(&self.runtime_dir()), request)
    }

    fn daemon_config(&self) -> VoxidConfig {
        match self.ask_daemon(&IpcRequest::GetConfig) {
            Ok(IpcResponse::Config(config)) => config,
            other => panic!("{other:?}"),
        }
    }

    fn player_config(&self) -> PlayerConfig {
        load_player_config(&self.config_path()).unwrap().unwrap()
    }

    /// The daemon plays none of the files, so nothing can sound twice.
    fn assert_daemon_has_no_decks(&self) {
        let config = self.daemon_config();
        assert_eq!(DeckSet::from_config(&config), DeckSet::default());
        for request in [
            play("opening"),
            IpcRequest::FoleyPlay {
                track_id: "rain".to_string(),
                playing: true,
            },
            pad("queue-1", "clap"),
        ] {
            let answer = self.ask_daemon(&request).unwrap();
            let IpcResponse::Error { message, .. } = answer else {
                panic!("the daemon plays {request:?}: {answer:?}");
            };
            // Clients of the older version learn where to go.
            let address = player_http_address(&self.config_path());
            assert!(message.contains(&address), "{message}");
        }
    }

    /// The highest level that the daemon has mixed from now on, in some blocks.
    fn is_audible(&self) -> bool {
        let telemetry = |epoch, since_seq| {
            let request = IpcRequest::PollTelemetry {
                epoch,
                since_seq,
                max_buckets: 4096,
            };
            match self.ask_daemon(&request) {
                Ok(IpcResponse::TelemetryBatch {
                    epoch,
                    latest_seq,
                    buckets,
                }) => (epoch, latest_seq, buckets),
                other => panic!("{other:?}"),
            }
        };
        let (epoch, since, _) = telemetry(0, 0);
        let deadline = Instant::now() + PATIENCE;
        loop {
            sleep(Duration::from_millis(100));
            let (_, _, buckets) = telemetry(epoch, since);
            if buckets.len() > 4 {
                return buckets.iter().any(|bucket| bucket.peak_l_linear > 0.01);
            }
            assert!(Instant::now() < deadline, "the daemon mixes nothing");
        }
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn play(id: &str) -> IpcRequest {
    IpcRequest::BgmPlay {
        track_id: Some(id.to_string()),
        mode: Some(BgmTransitionMode::Instant),
        fade_seconds: None,
    }
}

fn pad(queue: &str, id: &str) -> IpcRequest {
    IpcRequest::SeEnqueue {
        queue_id: queue.to_string(),
        button_or_asset_id: id.to_string(),
    }
}

fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !check() {
        assert!(Instant::now() < deadline, "never: {what}");
        sleep(Duration::from_millis(20));
    }
}

struct Player {
    runtime_dir: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<(), EngineError>>>,
}

impl Player {
    fn start(installation: &Installation) -> Self {
        let options = PlayerOptions {
            config_path: installation.config_path(),
            runtime_dir: installation.runtime_dir(),
            wait_for_lock: true,
            decoder: Arc::new(SymphoniaAudioDecoder),
            clip_locks: None,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let mut player = Self {
            runtime_dir: installation.runtime_dir(),
            stop,
            thread: Some(std::thread::spawn(move || run(options, &flag))),
        };
        eventually("the player answers", || {
            if player.thread.as_ref().is_some_and(JoinHandle::is_finished) {
                let ended = player.thread.take().map(JoinHandle::join);
                panic!("the player ended: {ended:?}");
            }
            player.status().is_some()
        });
        player
    }

    fn ask(&self, request: &IpcRequest) -> Result<IpcResponse, EngineError> {
        send_ipc_request(player_endpoint(&self.runtime_dir), request)
    }

    fn status(&self) -> Option<PlayerStatus> {
        match self.ask(&IpcRequest::Player(PlayerRequest::Status)) {
            Ok(IpcResponse::Player(PlayerResponse::Status(status))) => Some(*status),
            _ => None,
        }
    }

    /// Every file is read and every stream is there.
    fn wait_until_ready(&self) {
        eventually("the player is ready", || {
            self.status().is_some_and(|status| {
                status.link == PlayerLink::Connected
                    && status.loading.is_empty()
                    && status.active_profile.as_deref() == Some(PROFILE)
            })
        });
    }

    fn play(&self, request: &IpcRequest) {
        assert_eq!(self.ask(request).unwrap(), IpcResponse::Ok, "{request:?}");
    }

    fn stop_bgm(&self) {
        self.play(&IpcRequest::BgmStop {
            mode: Some(BgmTransitionMode::Instant),
            fade_seconds: None,
        });
    }

    fn end(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap().unwrap();
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Each deck is heard through the player and only through it.
fn assert_plays_once(installation: &Installation, player: &Player) {
    player.wait_until_ready();
    installation.assert_daemon_has_no_decks();
    assert!(!installation.is_audible(), "nothing starts by itself");
    player.play(&play("talk"));
    eventually("the track is heard", || installation.is_audible());
    installation.assert_daemon_has_no_decks();
    player.stop_bgm();
    // Something that played in the daemon as well would go on.
    eventually("the track stops", || !installation.is_audible());
    for (queue, id) in [("queue-1", "clap"), ("queue-2", "horn")] {
        player.play(&pad(queue, id));
        eventually("the pad is heard", || installation.is_audible());
        eventually("the pad ends", || !installation.is_audible());
    }
}

#[test]
fn adr0262_player_starts_first() {
    let installation = Installation::of_older_version();
    let player = Player::start(&installation);
    let _daemon = installation.daemon();
    assert_plays_once(&installation, &player);
}

#[test]
fn adr0262_daemon_starts_first() {
    let installation = Installation::of_older_version();
    let _daemon = installation.daemon();
    // The files still have the items, which the daemon must not play even before the player is
    // there.
    installation.assert_daemon_has_no_decks();
    let player = Player::start(&installation);
    assert_plays_once(&installation, &player);
}

#[test]
fn adr0262_player_ends_and_comes_back() {
    let installation = Installation::of_older_version();
    let _daemon = installation.daemon();
    let player = Player::start(&installation);
    player.wait_until_ready();
    player.play(&play("opening"));
    eventually("the track is heard", || installation.is_audible());
    player.end();
    eventually("the rest runs out", || !installation.is_audible());
    installation.assert_daemon_has_no_decks();
    let player = Player::start(&installation);
    assert_plays_once(&installation, &player);
}

#[test]
fn adr0262_daemon_ends_and_comes_back() {
    let installation = Installation::of_older_version();
    let daemon = installation.daemon();
    let player = Player::start(&installation);
    player.wait_until_ready();
    player.play(&play("opening"));
    eventually("the track is heard", || installation.is_audible());
    drop(daemon);
    eventually("the player notices", || {
        player
            .status()
            .is_some_and(|status| status.link != PlayerLink::Connected)
    });
    let _daemon = installation.daemon();
    assert_plays_once(&installation, &player);
}

/// An older version that still runs writes the items back. They are neither played by the daemon
/// nor taken over the ones of the player.
#[test]
fn adr0262_an_older_version_writes_the_items_back() {
    let installation = Installation::of_older_version();
    let _daemon = installation.daemon();
    let player = Player::start(&installation);
    player.wait_until_ready();
    let moved = installation.player_config();
    let mut old = installation.old_config();
    old.bgm_deck.tracks.remove(0);
    old.bgm_deck.active_track_id = None;
    save_config(&installation.config_path(), &old).unwrap();
    let answer = installation.ask_daemon(&IpcRequest::ReloadConfig).unwrap();
    assert_eq!(answer, IpcResponse::Ok);
    installation.assert_daemon_has_no_decks();
    let commit = IpcRequest::CommitConfig {
        config: Box::new(old),
    };
    let answer = installation.ask_daemon(&commit).unwrap();
    assert!(matches!(answer, IpcResponse::Config(_)), "{answer:?}");
    installation.assert_daemon_has_no_decks();
    player.end();
    let player = Player::start(&installation);
    assert_eq!(installation.player_config(), moved);
    assert_plays_once(&installation, &player);
}

fn without_decks(path: &Path) {
    let config = load_config(path).unwrap().unwrap();
    assert_eq!(DeckSet::from_config(&config), DeckSet::default());
    for id in [PROFILE, "quiet"] {
        let profile = load_config_profile(path, id).unwrap();
        assert_eq!(DeckSet::from_config_profile(&profile), DeckSet::default());
    }
}

#[test]
fn adr0262_every_item_of_the_older_version_moves() {
    let installation = Installation::of_older_version();
    let old = installation.old_config();
    let texts = [
        "config.toml",
        "config-profiles/stream.toml",
        "config-profiles/quiet.toml",
    ];
    let texts = texts.map(|name| fs::read(installation.dir.join(name)).unwrap());
    let player = Player::start(&installation);
    let _daemon = installation.daemon();
    player.wait_until_ready();

    let config = installation.player_config();
    assert_eq!(
        config.decks_of(Some(PROFILE)),
        Some(&DeckSet::from_config(&old))
    );
    let quiet = config.decks_of(Some("quiet")).unwrap();
    assert_eq!(quiet.bgm_deck.tracks.len(), 1);
    assert!(quiet.se_buttons.is_empty());
    without_decks(&installation.config_path());
    // The inputs, which stay, are as they were.
    let kept = load_config(&installation.config_path()).unwrap().unwrap();
    assert_eq!(kept.inputs, old.inputs);

    // The track without a file is named, and the others play.
    let faults = player.status().unwrap().faults;
    let faults: Vec<_> = faults
        .iter()
        .map(|fault| (fault.source_kind, fault.device_id.as_str()))
        .collect();
    assert_eq!(faults, [(FaultedSourceKind::BgmTrack, "lost")]);
    let refused = player.ask(&play("lost")).unwrap();
    assert!(matches!(refused, IpcResponse::Error { .. }), "{refused:?}");
    player.play(&play("talk"));
    eventually("the track is heard", || installation.is_audible());

    // `A9`: the copies are the files from before, byte for byte.
    let copies = [
        "config.toml.pre-adr0262.bak",
        "config-profiles.pre-adr0262.bak/stream.toml",
        "config-profiles.pre-adr0262.bak/quiet.toml",
    ];
    let copies = copies.map(|name| fs::read(installation.dir.join(name)).unwrap());
    assert_eq!(copies, texts);
}

/// The names in backquotes in the numbered `step` of going back, as `readme` has them.
fn names_in_step(readme: &str, step: &str) -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(readme);
    let text = fs::read_to_string(path).unwrap();
    let steps = text
        .lines()
        .skip_while(|line| !line.contains("voxid player uninstall"));
    let mut lines = steps.filter(|line| line.starts_with(step));
    let line = lines.next().unwrap();
    line.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// `A9`, with the names in the steps of both READMEs.
#[test]
fn adr0262_a9_going_back_to_the_older_version() {
    for readme in ["README.md", "README.ja.md"] {
        let installation = Installation::of_older_version();
        let old = installation.old_config();
        let player = Player::start(&installation);
        player.end();
        let dir = &installation.dir;
        let names = names_in_step(readme, "3. ");
        let [copy, file, copies, profiles] = &names[..] else {
            panic!("{readme}: {names:?}");
        };
        fs::copy(dir.join(copy), dir.join(file)).unwrap();
        for entry in fs::read_dir(dir.join(copies)).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), dir.join(profiles).join(entry.file_name())).unwrap();
        }
        let names = names_in_step(readme, "4. ");
        fs::rename(dir.join(&names[0]), dir.join("player.toml.aside")).unwrap();

        let path = installation.config_path();
        assert_eq!(load_config(&path).unwrap().unwrap().normalized(), old);
        let profile = load_config_profile(&path, PROFILE).unwrap();
        assert_eq!(
            DeckSet::from_config_profile(&profile),
            DeckSet::from_config(&old)
        );
        // And forward again: everything moves once more.
        let player = Player::start(&installation);
        player.end();
        assert_eq!(
            installation.player_config().decks_of(Some(PROFILE)),
            Some(&DeckSet::from_config(&old))
        );
        // Without `player.toml`, the newest copy is of files that have no items any more, and the
        // copy with a number has them.
        fs::remove_file(dir.join("player.toml")).unwrap();
        let player = Player::start(&installation);
        player.end();
        let items = |name: &str| {
            let text = fs::read_to_string(dir.join(name)).unwrap();
            DeckSet::from_config(&VoxidConfig::from_toml_str(&text).unwrap())
        };
        assert_eq!(items("config.toml.pre-adr0262.bak"), DeckSet::default());
        let numbered = "config.toml.pre-adr0262.bak.1";
        assert_eq!(items(numbered), DeckSet::from_config(&old));
    }
}
