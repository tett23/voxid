//! root ADR 0261: the diagnosis finds moved audio files, takes them in one step, and removes what
//! is gone.

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use voxid::config::{SeButtonConfig, SeQueueConfig, VoxidConfig};
use voxid::engine::{
    AudioEngineRuntime, FaultReasonKind, FaultedDeviceEntry, FaultedSourceKind,
    IoDiagnosticsSnapshot, IpcRequest, IpcResponse, IpcServer, RuntimeLock, RuntimeMode,
    engine_endpoint, negotiate_hello_response,
};
use voxid::missing_files::{MissingFile, MissingFileResult, MissingFilesReport};
use voxid::ui_state::AudioEngineStatus;
use voxid_gui::app::{DegradedRecoveryFeedback, VoxidApp};
use voxid_gui::degraded::{DegradedAction, FaultedDeviceCard};
use voxid_gui::state_actions::{AudioFileRelink, StateAction, reduce};

const BGM: FaultedSourceKind = FaultedSourceKind::BgmTrack;
const FOLEY: FaultedSourceKind = FaultedSourceKind::FoleyTrack;
const SE: FaultedSourceKind = FaultedSourceKind::SeButton;

/// Longest wait for something that needs no time of its own; reached only on a failure.
const PATIENCE: Duration = Duration::from_secs(60);

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Short path under `/tmp` so that the socket path fits `sockaddr_un`.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from("/tmp").join(format!("vx261-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    fn path(&self, relative: &str) -> String {
        self.0.join(relative).to_str().unwrap().to_string()
    }

    fn file(&self, relative: &str) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, relative).unwrap();
    }

    fn saved(&self) -> VoxidConfig {
        voxid::fs::load_config(&self.0.join("config.toml"))
            .unwrap()
            .unwrap()
            .normalized()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The layout of the example in the ADR: two tracks moved one folder down, and one relative path
/// that never existed.
fn moved_library(dir: &TempDir) -> VoxidConfig {
    dir.file("streaming/bgm/one.mp3");
    dir.file("streaming/bgm/two.mp3");
    let mut cfg = VoxidConfig::default();
    cfg.assets.asset_dirs.bgm = vec![dir.path("streaming")];
    cfg.assets.asset_dirs.sfx.clear();
    cfg.assets.asset_dirs.recorded.clear();
    for (id, name) in [("1", "one"), ("2", "two")] {
        let path = dir.path(&format!("streaming/{name}.mp3"));
        deck_support::add_bgm_track(&mut cfg, id, name, path);
    }
    deck_support::add_bgm_track(&mut cfg, "loop", "BGM Loop", "assets/bgm_loop.wav");
    cfg.normalized()
}

fn items(cfg: &VoxidConfig) -> Vec<(FaultedSourceKind, String, String)> {
    let tracks = |kind, tracks: &[voxid::config::AudioTrackConfig]| {
        let tracks = tracks.iter();
        tracks
            .map(|track| (kind, track.id.clone(), track.path.clone()))
            .collect::<Vec<_>>()
    };
    let mut items = tracks(BGM, &cfg.bgm_deck.tracks);
    items.extend(tracks(FOLEY, &cfg.foley_loops.tracks));
    let pads = cfg.se_buttons.iter();
    items.extend(pads.map(|pad| (SE, pad.id.clone(), pad.asset_path.clone())));
    items
}

fn bgm_paths(cfg: &VoxidConfig) -> Vec<String> {
    let tracks = cfg.bgm_deck.tracks.iter();
    tracks.map(|track| track.path.clone()).collect()
}

struct Shared {
    stop: AtomicBool,
    config: Mutex<VoxidConfig>,
    revision: AtomicU64,
    commits: AtomicUsize,
    status: AudioEngineStatus,
}

impl Shared {
    fn answer(&self, req: IpcRequest) -> IpcResponse {
        let config = || self.config.lock().unwrap().clone();
        let revision = self.revision.load(Ordering::Relaxed);
        match req {
            IpcRequest::Hello { protocol_version } => {
                negotiate_hello_response(protocol_version, None, revision)
            }
            IpcRequest::Status => IpcResponse::Status(AudioEngineStatus {
                running: true,
                config_revision: revision,
                ..self.status.clone()
            }),
            IpcRequest::GetConfig => IpcResponse::Config(config()),
            IpcRequest::CommitConfig { config } => {
                *self.config.lock().unwrap() = config.normalized();
                self.revision.fetch_add(1, Ordering::Relaxed);
                self.commits.fetch_add(1, Ordering::Relaxed);
                IpcResponse::Config(self.config.lock().unwrap().clone())
            }
            IpcRequest::IoDiagnostics => {
                let missing = items(&config())
                    .into_iter()
                    .filter(|(_, _, path)| !PathBuf::from(path).exists());
                IpcResponse::IoDiagnostics(IoDiagnosticsSnapshot {
                    faulted_devices: missing
                        .map(|(source_kind, id, path)| FaultedDeviceEntry {
                            device_id: id.clone(),
                            display_name: id,
                            source_kind,
                            direction: None,
                            driver_device: Some(path.clone()),
                            reason_kind: FaultReasonKind::FileMissing,
                            raw_error: format!("{path}: no such file"),
                        })
                        .collect(),
                    ..IoDiagnosticsSnapshot::default()
                })
            }
            _ => IpcResponse::Ok,
        }
    }
}

struct FakeDaemon {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeDaemon {
    fn start(dir: &TempDir, config: VoxidConfig) -> Self {
        let lock = RuntimeLock::acquire(&dir.0).unwrap();
        let server = IpcServer::bind(engine_endpoint(&dir.0)).unwrap();
        let status = AudioEngineRuntime::new_in_process(
            VoxidConfig::default().normalized(),
            RuntimeMode::HeadlessDaemon,
        )
        .unwrap()
        .status();
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            config: Mutex::new(config),
            revision: AtomicU64::new(1),
            commits: AtomicUsize::new(0),
            status,
        });
        let thread = std::thread::spawn({
            let shared = Arc::clone(&shared);
            move || {
                let _lock = lock;
                while !shared.stop.load(Ordering::Relaxed) {
                    let _ = server.poll(|req| shared.answer(req));
                    sleep(Duration::from_millis(1));
                }
            }
        });
        Self {
            shared,
            thread: Some(thread),
        }
    }

    fn commits(&self) -> usize {
        self.shared.commits.load(Ordering::Relaxed)
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

/// Attaches the GUI to a daemon with `config` that reports the missing files.
fn open_app<'a>(
    cx: &'a mut TestAppContext,
    dir: &TempDir,
    config: &VoxidConfig,
) -> (Entity<VoxidApp>, FakeDaemon, &'a mut VisualTestContext) {
    let config_path = dir.0.join("config.toml");
    fs::write(&config_path, toml::to_string(config).unwrap()).unwrap();
    let daemon = FakeDaemon::start(dir, config.clone());
    let runtime_dir = dir.0.clone();
    let (app, cx) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path, runtime_dir)
    });
    app.update(cx, |app, _| {
        tick_until(app, "the faults arrive", |app| {
            !app.current_degraded_diagnosis().device_cards.is_empty()
        });
    });
    (app, daemon, cx)
}

fn tick_until(app: &mut VoxidApp, what: &str, done: impl Fn(&VoxidApp) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        app.tick_ui();
        if done(app) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what} never happens; error {:?}, feedback {:?}",
            app.last_error,
            app.degraded_diagnosis_modal.feedback
        );
        sleep(Duration::from_millis(5));
    }
}

/// Ticks until the daemon has the change and `config.toml` too.
fn settle(app: &mut VoxidApp, daemon: &FakeDaemon, dir: &TempDir) {
    tick_until(app, "the change ends", |app| {
        !app.is_checking_found_files()
            && !app.is_loading_audio_files()
            && !app.bridge_for_test().unwrap().has_pending_save()
    });
    app.tick_ui();
    let shown = app.desired_config.normalized();
    assert_eq!(*daemon.shared.config.lock().unwrap(), shown);
    assert_eq!(dir.saved(), shown);
}

fn cards(app: &VoxidApp) -> Vec<FaultedDeviceCard> {
    app.current_degraded_diagnosis().device_cards
}

fn remove(kind: FaultedSourceKind, id: &str) -> DegradedAction {
    DegradedAction::RemoveAudioFile {
        source_id: id.to_string(),
        source_kind: kind,
    }
}

/// Clicks what a card or the list of found files shows. The texts above it may scroll it away.
fn click(cx: &mut VisualTestContext, app: &Entity<VoxidApp>, selector: &'static str) {
    app.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not shown"));
    cx.simulate_click(bounds.center(), Modifiers::default());
}

#[gpui::test]
fn adr0261_a1_missing_track_can_be_removed_from_diagnosis(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let mut config = VoxidConfig::default();
    deck_support::add_bgm_track(&mut config, "b", "Track", "gone/b.wav");
    deck_support::add_foley_track(&mut config, "f", "Rain", "gone/f.wav");
    config.se_queues.push(SeQueueConfig {
        id: "queue".to_string(),
        name: "Queue".to_string(),
        max_queue_len: 4,
    });
    config.se_buttons.push(SeButtonConfig {
        id: "s".to_string(),
        label: "Horn".to_string(),
        queue_id: "queue".to_string(),
        asset_path: "gone/s.wav".to_string(),
        shortcut: None,
    });
    let config = config.normalized();
    let (app, daemon, cx) = open_app(cx, &dir, &config);
    app.update(cx, |app, _| {
        app.open_degraded_diagnosis_modal();
        for (kind, id, label) in [
            (BGM, "b", "Remove from Deck"),
            (FOLEY, "f", "Remove from Deck"),
            (SE, "s", "Remove Pad"),
        ] {
            let before = app.desired_config.clone();
            let cards = cards(app);
            let card = cards.iter().find(|card| card.entry.source_kind == kind);
            let actions = &card.unwrap().actions;
            let spec = actions.iter().find(|a| a.action == remove(kind, id));
            let spec = spec.unwrap();
            assert_eq!((spec.label.as_str(), spec.is_primary), (label, false));

            assert!(app.trigger_degraded_action(spec.action.clone()));
            assert!(!items(&app.desired_config).iter().any(|item| item.0 == kind));
            settle(app, &daemon, &dir);
            assert!(app.undo_config());
            assert_eq!(app.desired_config, before);
            settle(app, &daemon, &dir);
            assert!(app.trigger_degraded_action(remove(kind, id)));
            settle(app, &daemon, &dir);
        }
        assert_eq!(cards(app), []);
        assert!(matches!(
            app.degraded_diagnosis_modal.feedback,
            Some(DegradedRecoveryFeedback::Succeeded { .. })
        ));
        // It is gone, so there is nothing to remove.
        assert!(!app.trigger_degraded_action(remove(BGM, "b")));
    });
}

#[gpui::test]
fn adr0261_a1_i5_i6_moved_files_are_taken_in_one_step(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let config = moved_library(&dir);
    let (app, daemon, cx) = open_app(cx, &dir, &config);
    app.update(cx, |app, _| {
        app.open_degraded_diagnosis_modal();
        tick_until(app, "the search ends", |app| {
            app.found_audio_files().len() == 2
        });
        assert!(!app.is_missing_file_search_incomplete());
        assert_eq!(app.missing_file_note(BGM, "loop"), None);
        // To search changes nothing (`I1`).
        assert_eq!(app.desired_config, config);
        assert_eq!(dir.saved(), config);
        assert_eq!(daemon.commits(), 0);
    });

    click(cx, &app, "degraded-use-found-files");
    app.update(cx, |app, _| {
        tick_until(app, "the files are checked", |app| {
            !app.is_checking_found_files()
        });
        let relinked = [
            dir.path("streaming/bgm/one.mp3"),
            dir.path("streaming/bgm/two.mp3"),
            "assets/bgm_loop.wav".to_string(),
        ];
        assert_eq!(bgm_paths(&app.desired_config), relinked);
        assert_eq!(app.found_audio_files(), []);
        settle(app, &daemon, &dir);
        assert_eq!(daemon.commits(), 1);
        let mut expected = config.clone();
        for (track, path) in expected.bgm_deck.tracks.iter_mut().zip(&relinked) {
            track.path.clone_from(path);
        }
        assert_eq!(app.desired_config, expected);

        assert!(app.undo_config());
        settle(app, &daemon, &dir);
        assert_eq!(app.desired_config, config);
        assert!(!app.undo_config(), "one step");
        assert_eq!(app.found_audio_files().len(), 2);
        assert!(app.trigger_degraded_action(DegradedAction::UseFoundFiles));
        settle(app, &daemon, &dir);

        // The relative path is not searched for, and is removed.
        let left = cards(app);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].entry.device_id, "loop");
        assert!(app.trigger_degraded_action(remove(BGM, "loop")));
        settle(app, &daemon, &dir);
        assert_eq!(cards(app), []);
    });
}

#[gpui::test]
fn adr0261_i5_changed_track_is_left_alone(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let config = moved_library(&dir);
    let (app, daemon, cx) = open_app(cx, &dir, &config);
    app.update(cx, |app, _| {
        app.open_degraded_diagnosis_modal();
        tick_until(app, "the search ends", |app| {
            app.found_audio_files().len() == 2
        });
        let found = app.found_audio_files();
        assert!(app.dispatch_with_undo(StateAction::SetTrackAudioFile {
            deck: voxid::edit::TrackDeck::Bgm,
            id: "1".to_string(),
            path: "/other/one.mp3".to_string(),
        }));
        assert_eq!(app.found_audio_files(), found[1..]);
        assert!(app.trigger_degraded_action(DegradedAction::UseFoundFiles));
        settle(app, &daemon, &dir);
        assert_eq!(
            bgm_paths(&app.desired_config),
            [
                "/other/one.mp3".to_string(),
                dir.path("streaming/bgm/two.mp3"),
                "assets/bgm_loop.wav".to_string()
            ]
        );
    });
}

#[test]
fn adr0261_i5_reducer_changes_only_paths_that_are_still_old() {
    let mut config = VoxidConfig::default();
    deck_support::add_bgm_track(&mut config, "b", "B", "/old/b.wav");
    deck_support::add_foley_track(&mut config, "f", "F", "/old/f.wav");
    let config = config.normalized();
    let file = |source_kind, id: &str, old_path: &str| AudioFileRelink {
        source_kind,
        source_id: id.to_string(),
        old_path: old_path.to_string(),
        path: format!("/new/{id}.wav"),
    };
    let next = reduce(
        &config,
        StateAction::RelinkAudioFiles {
            files: vec![
                file(FOLEY, "f", "/old/f.wav"),
                file(BGM, "b", "/older/b.wav"),
                file(SE, "gone", "/old/gone.wav"),
            ],
        },
    )
    .unwrap();
    let mut expected = config.clone();
    expected.foley_loops.tracks[0].path = "/new/f.wav".to_string();
    assert_eq!(next, expected);

    // Another track has the file already.
    let mut taken = file(FOLEY, "f", "/old/f.wav");
    taken.path = "/old/b.wav".to_string();
    let files = vec![taken];
    let next = reduce(&config, StateAction::RelinkAudioFiles { files }).unwrap();
    assert_eq!(next, config);
}

/// `A2`: the finder does not return until the test lets it.
#[gpui::test]
fn adr0261_i7_a2_search_does_not_hold_the_ui_and_ends_with_the_diagnosis(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let config = moved_library(&dir);
    let (app, daemon, cx) = open_app(cx, &dir, &config);
    let started = Arc::new(AtomicUsize::new(0));
    let is_released = Arc::new(AtomicBool::new(false));
    let was_cancelled = Arc::new(AtomicBool::new(false));
    app.update(cx, |app, _| {
        app.set_missing_file_finder_for_test(Arc::new({
            let (started, is_released) = (Arc::clone(&started), Arc::clone(&is_released));
            let was_cancelled = Arc::clone(&was_cancelled);
            move |search, is_cancelled| {
                started.fetch_add(1, Ordering::Relaxed);
                while !is_released.load(Ordering::Relaxed) {
                    sleep(Duration::from_millis(1));
                }
                was_cancelled.fetch_or(is_cancelled.load(Ordering::Relaxed), Ordering::Relaxed);
                MissingFilesReport {
                    incomplete: true,
                    items: vec![MissingFile {
                        source_kind: BGM,
                        source_id: "1".to_string(),
                        old_path: search.config.bgm_deck.tracks[0].path.clone(),
                        result: MissingFileResult::Ambiguous {
                            total: 4,
                            paths: vec!["/a".to_string(), "/b".to_string(), "/c".to_string()],
                        },
                    }],
                }
            }
        }));
        assert!(!app.is_searching_missing_files(), "nothing is open");
        app.open_degraded_diagnosis_modal();
        let mut times = Vec::new();
        for _ in 0..50 {
            let began = Instant::now();
            app.tick_ui();
            times.push(began.elapsed());
            sleep(Duration::from_millis(1));
        }
        times.sort_unstable();
        // A busy machine may delay some of them.
        assert!(times[25] <= Duration::from_millis(100), "{times:?}");
        assert!(app.is_searching_missing_files());
        assert_eq!(app.missing_file_note(BGM, "1"), None);
    });
    app.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert!(cx.debug_bounds("degraded-missing-files").is_some());
    app.update(cx, |app, _| {
        // Other operations work meanwhile.
        assert!(app.trigger_degraded_action(remove(BGM, "loop")));
        settle(app, &daemon, &dir);

        // The next search waits for the thread of the closed diagnosis.
        app.close_degraded_diagnosis_modal();
        app.tick_ui();
        app.open_degraded_diagnosis_modal();
        for _ in 0..20 {
            app.tick_ui();
        }
        assert_eq!(started.load(Ordering::Relaxed), 1);
        is_released.store(true, Ordering::Relaxed);
        tick_until(app, "the second search ends", |app| {
            app.missing_file_note(BGM, "1").is_some()
        });
        assert_eq!(started.load(Ordering::Relaxed), 2);
        assert!(was_cancelled.load(Ordering::Relaxed));
        assert!(app.is_missing_file_search_incomplete());
        assert_eq!(
            app.missing_file_note(BGM, "1").unwrap(),
            "4 files of this name found, but it is not clear which one belongs here. Choose it yourself:\n/a\n/b\n/c\n..."
        );
        // It is one search for each time the diagnosis is open.
        for _ in 0..20 {
            app.tick_ui();
        }
        assert_eq!(started.load(Ordering::Relaxed), 2);
    });
}

/// What was found is looked at again when the button is pressed.
#[gpui::test]
fn adr0261_i5_found_file_that_no_longer_fits_is_left_alone(cx: &mut TestAppContext) {
    for change in ["candidate gone", "old file back", "used", "used by a link"] {
        let dir = TempDir::new();
        let config = moved_library(&dir);
        let (app, daemon, cx) = open_app(cx, &dir, &config);
        app.update(cx, |app, _| {
            app.open_degraded_diagnosis_modal();
            tick_until(app, "the search ends", |app| {
                app.found_audio_files().len() == 2
            });
            let candidate = dir.path("streaming/bgm/one.mp3");
            let mut other = "assets/bgm_loop.wav".to_string();
            match change {
                "candidate gone" => fs::remove_file(&candidate).unwrap(),
                "old file back" => dir.file("streaming/one.mp3"),
                _ => {
                    other.clone_from(&candidate);
                    if change == "used by a link" {
                        other = dir.path("link.mp3");
                        std::os::unix::fs::symlink(&candidate, &other).unwrap();
                    }
                    assert!(app.dispatch_with_undo(StateAction::SetTrackAudioFile {
                        deck: voxid::edit::TrackDeck::Bgm,
                        id: "loop".to_string(),
                        path: other.clone(),
                    }));
                    settle(app, &daemon, &dir);
                }
            }
            let two = dir.path("streaming/bgm/two.mp3");
            assert!(app.trigger_degraded_action(DegradedAction::UseFoundFiles));
            tick_until(app, "the other file is taken", |app| {
                bgm_paths(&app.desired_config)[1] == two
            });
            settle(app, &daemon, &dir);
            assert_eq!(
                bgm_paths(&app.desired_config),
                [dir.path("streaming/one.mp3"), two, other],
                "{change}"
            );
        });
    }
}
