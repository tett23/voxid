//! root ADR 0251: adding an asset to a deck checks its file on a thread, and then changes the
//! configuration of that moment.

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;
mod fake_daemon;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::sleep;
use std::time::{Duration, Instant};

use deck_support::{finish_deck_adds, track_ids};
use fake_daemon::{FakePlayer, player_config};
use gpui::{AppContext, Entity, TestAppContext};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, InputDevice, InputSourceKind, OutputDevice, UiLayoutConfig, VoxidConfig,
};
use voxid::edit::TrackDeck;
use voxid::engine::{
    AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, RuntimeLock, RuntimeMode,
    engine_endpoint, negotiate_hello_response,
};
use voxid::recording::write_wav_header_bytes;
use voxid::ui_state::ChannelId;
use voxid_gui::app::{DeckAddTarget, VoxidApp};
use voxid_gui::tray::TrayAction;

/// Longest wait for something that needs no time of its own; reached only on a failure.
const PATIENCE: Duration = Duration::from_secs(60);

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Short path under `/tmp` so that the socket path fits `sockaddr_un`.
struct TempDir(PathBuf);

impl TempDir {
    fn new(cfg: &VoxidConfig) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from("/tmp").join(format!("vx251-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        deck_support::save_files(&dir.join("config.toml"), cfg);
        Self(dir)
    }

    fn config_path(&self) -> PathBuf {
        self.0.join("config.toml")
    }

    /// Asset with a file of `frames` frames.
    fn asset(&self, name: &str, frames: u32) -> AudioAssetEntry {
        let mut bytes = write_wav_header_bytes(frames * 8).to_vec();
        bytes.extend((0..frames * 2).flat_map(|_| 0.2_f32.to_le_bytes()));
        let path = self.0.join(format!("{name}.wav"));
        fs::write(&path, bytes).unwrap();
        entry(name, &path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn entry(name: &str, path: &Path) -> AudioAssetEntry {
    AudioAssetEntry {
        id: name.to_string(),
        name: name.to_string(),
        path: path.display().to_string(),
        category: AudioAssetCategory::Bgm,
        is_manual: true,
    }
}

/// A microphone, and a BGM deck with the tracks `a` and `b`, whose files are absent.
fn config() -> VoxidConfig {
    let mut cfg = VoxidConfig {
        inputs: vec![InputDevice::new("mic", "Mic")],
        ..VoxidConfig::default()
    };
    cfg.outputs.push(OutputDevice::new("out-1", "Main Out"));
    for id in ["a", "b"] {
        deck_support::add_bgm_track(&mut cfg, id, format!("Name {id}"), format!("{id}.wav"));
    }
    cfg.normalized()
}

fn new_app(cx: &mut TestAppContext, dir: &TempDir) -> Entity<VoxidApp> {
    let (config_path, runtime_dir) = (dir.config_path(), dir.0.join("rt"));
    cx.new(|cx| {
        let app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path, runtime_dir);
        assert!(app.bridge().is_some(), "{:?}", app.last_error);
        app
    })
}

/// Makes every check wait for one result sent to the returned sender.
fn hold_checks(app: &mut VoxidApp) -> mpsc::Sender<Result<(), String>> {
    let (tx, rx) = mpsc::channel();
    let rx = Mutex::new(rx);
    app.deck_mut_for_test()
        .set_audio_file_check_for_test(move |_| rx.lock().unwrap().recv().unwrap());
    tx
}

/// Makes the checks pass, and counts those that have ended.
fn count_checks(app: &mut VoxidApp) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&count);
    app.deck_mut_for_test()
        .set_audio_file_check_for_test(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
    count
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        sleep(Duration::from_millis(2));
    }
}

/// `cfg` without the layout of the screen, which an addition may change.
fn without_layout(cfg: &VoxidConfig) -> VoxidConfig {
    VoxidConfig {
        ui_layout: UiLayoutConfig::default(),
        ..cfg.clone()
    }
}

fn mic(app: &VoxidApp) -> ChannelId {
    let position = app
        .desired_config
        .inputs
        .iter()
        .position(|input| input.id == "mic");
    ChannelId(u32::try_from(position.unwrap()).unwrap())
}

fn mic_gain(cfg: &VoxidConfig) -> f32 {
    cfg.inputs.iter().find(|i| i.id == "mic").unwrap().gain_db
}

fn bgm(app: &VoxidApp) -> Vec<String> {
    app.desired_config
        .bgm_deck
        .tracks
        .iter()
        .map(|track| track.name.clone())
        .collect()
}

/// What an addition that fails must keep.
fn untouched(app: &VoxidApp) -> (VoxidConfig, Option<String>, usize) {
    (
        app.desired_config.clone(),
        app.deck().selected_bgm_track().map(str::to_string),
        app.undo_stack.len(),
    )
}

#[gpui::test]
fn adr0251_i3_i4_edits_during_the_check_are_kept(cx: &mut TestAppContext) {
    for target in [
        DeckAddTarget::Bgm,
        DeckAddTarget::Foley,
        DeckAddTarget::SePad {
            preferred_queue_id: None,
        },
    ] {
        let dir = TempDir::new(&config());
        let app = new_app(cx, &dir);
        app.update(cx, |app, _| {
            let finish = hold_checks(app);
            app.start_add_asset(&dir.asset("new", 256), target.clone());
            assert!(app.is_deck_add_in_progress());

            let mic = mic(app);
            app.apply_channel_gain_db_with_undo(mic, -6.0);
            assert!(app.remove_bgm_track("a"));
            assert_eq!(app.last_error, None);
            let before = app.desired_config.clone();
            let undo_steps = app.undo_stack.len();
            finish.send(Ok(())).unwrap();
            finish_deck_adds(app);
            assert_eq!(app.last_error, None);

            let after = app.desired_config.clone();
            assert_eq!(*app.bridge().unwrap().config(), after);
            assert_eq!(mic_gain(&after), -6.0);
            assert!(!track_ids(&after, TrackDeck::Bgm).contains(&"a".to_string()));
            let added = match target {
                DeckAddTarget::Bgm => after.bgm_deck.tracks.last().map(|t| t.name.clone()),
                DeckAddTarget::Foley => after.foley_loops.tracks.last().map(|t| t.name.clone()),
                DeckAddTarget::SePad { .. } => after.se_buttons.last().map(|b| b.label.clone()),
            };
            assert_eq!(added.as_deref(), Some("new"));

            // Taking away what was added gives the configuration before the addition.
            let mut rest = without_layout(&after);
            match target {
                DeckAddTarget::Bgm => {
                    let id = rest.bgm_deck.tracks.pop().unwrap().id;
                    assert_eq!(app.deck().selected_bgm_track(), Some(id.as_str()));
                }
                DeckAddTarget::Foley => {
                    rest.foley_loops.tracks.pop();
                    rest.inputs
                        .retain(|i| i.source_kind != InputSourceKind::FoleyLoops);
                }
                DeckAddTarget::SePad { .. } => {
                    rest.se_buttons.pop();
                    rest.se_queues.pop();
                    rest.inputs
                        .retain(|i| i.source_kind != InputSourceKind::SeQueue);
                }
            }
            assert_eq!(rest.inputs, before.inputs);
            assert_eq!(rest.bgm_deck, before.bgm_deck);
            assert_eq!(rest.foley_loops, before.foley_loops);
            assert_eq!(rest.se_queues, before.se_queues);
            assert_eq!(rest.se_buttons, before.se_buttons);
            assert_eq!(rest.outputs, before.outputs);
            assert!(!app.deck_playback().is_bgm_playing());
            assert_eq!(app.deck_playback().foley_playing_count(), 0);

            // One undo step takes away the asset alone.
            assert_eq!(app.undo_stack.len(), undo_steps + 1);
            assert!(app.undo_config());
            assert_eq!(without_layout(&app.desired_config), without_layout(&before));
        });
    }
}

#[gpui::test]
fn adr0251_undo_during_the_check_undoes_the_operation_before_it(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        let mic = mic(app);
        app.apply_channel_gain_db_with_undo(mic, -6.0);
        let finish = hold_checks(app);
        app.start_add_asset(&dir.asset("new", 256), DeckAddTarget::Bgm);
        assert!(app.undo_config());
        assert_eq!(mic_gain(&app.desired_config), 0.0);
        finish.send(Ok(())).unwrap();
        finish_deck_adds(app);
        assert_eq!(bgm(app), ["Name a", "Name b", "new"]);
        assert_eq!(mic_gain(&app.desired_config), 0.0);
    });
}

#[gpui::test]
fn adr0251_i3_profile_switched_during_the_check_gets_the_track(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        app.save_config_profile_as("first", "First", false, false, false)
            .unwrap();
        assert!(app.remove_bgm_track("b"));
        app.finish_loading_audio_for_test();
        app.save_config_profile_as("second", "Second", false, false, false)
            .unwrap();
        app.switch_config_profile("first", None).unwrap();
        assert_eq!(bgm(app), ["Name a", "Name b"]);

        let finish = hold_checks(app);
        app.start_add_asset(&dir.asset("new", 256), DeckAddTarget::Bgm);
        app.switch_config_profile("second", None).unwrap();
        assert_eq!(bgm(app), ["Name a"]);
        finish.send(Ok(())).unwrap();
        finish_deck_adds(app);
        assert_eq!(app.last_error, None);
        assert_eq!(bgm(app), ["Name a", "new"]);

        app.switch_config_profile("first", None).unwrap();
        assert_eq!(bgm(app), ["Name a", "Name b"]);
    });
}

#[gpui::test]
fn adr0251_i5_failed_check_changes_nothing(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let app = new_app(cx, &dir);
    let broken = entry("broken", &dir.0.join("broken.wav"));
    fs::write(&broken.path, b"NOT_A_WAV").unwrap();
    let absent = entry("absent", &dir.0.join("absent.wav"));
    app.update(cx, |app, _| {
        app.deck_mut_for_test().select_bgm_track("b");
        let before = untouched(app);
        let saved = fs::read_to_string(dir.config_path()).unwrap();
        for bad in [&dir.asset("empty", 0), &broken, &absent] {
            for target in [
                DeckAddTarget::Bgm,
                DeckAddTarget::Foley,
                app.selected_se_pad_target(),
            ] {
                app.last_error = None;
                app.start_add_asset(bad, target.clone());
                assert_eq!(app.last_error, None, "the check has not ended");
                finish_deck_adds(app);
                assert!(app.last_error.is_some(), "{} to {target:?}", bad.name);
                assert_eq!(untouched(app), before, "{} to {target:?}", bad.name);
            }
        }
        assert_eq!(fs::read_to_string(dir.config_path()).unwrap(), saved);
        assert_eq!(app.state.loading_tracker.active_count(), 0);
    });
}

#[gpui::test]
fn adr0251_i6_same_request_is_ignored_and_others_keep_order(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let app = new_app(cx, &dir);
    let tone = dir.asset("tone", 256);
    let other = dir.asset("other", 256);
    let empty = dir.asset("empty", 0);
    app.update(cx, |app, _| {
        app.start_add_asset(&tone, DeckAddTarget::Bgm);
        app.start_add_asset(&empty, DeckAddTarget::Bgm);
        app.start_add_asset(&other, DeckAddTarget::Bgm);
        app.start_add_asset(&tone, DeckAddTarget::Bgm);
        app.start_add_asset(&other, DeckAddTarget::Bgm);
        app.start_add_asset(&tone, DeckAddTarget::Foley);
        finish_deck_adds(app);
        assert_eq!(bgm(app), ["Name a", "Name b", "tone", "other"]);
        assert_eq!(app.desired_config.foley_loops.tracks.len(), 1);
        assert_eq!(app.undo_stack.len(), 3, "one step for each added asset");

        // The addition has ended, so the same file is another track.
        app.start_add_asset(&tone, DeckAddTarget::Bgm);
        finish_deck_adds(app);
        assert_eq!(bgm(app), ["Name a", "Name b", "tone", "other", "tone"]);
    });
}

#[gpui::test]
fn adr0251_i4_i7_drag_delays_the_addition(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        let checks = count_checks(app);
        app.start_add_asset(&dir.asset("new", 256), DeckAddTarget::Bgm);
        app.drag_start_config_snapshot = Some(app.desired_config.clone());
        let mic = mic(app);
        app.apply_channel_gain_db(mic, -6.0);
        wait_until("the check", || checks.load(Ordering::SeqCst) == 1);
        // The result is on its way to the queue: the ticks give it time to arrive.
        for _ in 0..20 {
            let _ = app.tick_ui_outcome();
            sleep(Duration::from_millis(5));
        }
        assert_eq!(bgm(app), ["Name a", "Name b"]);

        assert!(app.finish_config_drag());
        assert_eq!(bgm(app), ["Name a", "Name b"]);
        wait_until("the addition", || {
            let _ = app.tick_ui_outcome();
            !app.is_deck_add_in_progress()
        });
        assert_eq!(bgm(app), ["Name a", "Name b", "new"]);

        assert!(app.undo_config());
        assert_eq!(bgm(app), ["Name a", "Name b"]);
        assert_eq!(mic_gain(&app.desired_config), -6.0);
        assert!(app.undo_config());
        assert_eq!(mic_gain(&app.desired_config), 0.0);
    });
}

#[gpui::test]
fn adr0251_i8_hidden_window_finishes_the_addition(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        let finish = hold_checks(app);
        app.start_add_asset(&dir.asset("new", 256), DeckAddTarget::Bgm);
        if app.resident().is_visible() {
            app.dispatch_tray_action(TrayAction::ToggleWindowVisibility);
        }
        assert!(!app.resident().is_visible());
        finish.send(Ok(())).unwrap();
        wait_until("the addition", || {
            let _ = app.tick_ui_outcome();
            !app.is_deck_add_in_progress()
        });
        assert!(!app.resident().is_visible());
        assert_eq!(app.last_error, None);
        assert_eq!(bgm(app), ["Name a", "Name b", "new"]);
    });
}

#[gpui::test]
fn adr0251_closed_app_adds_nothing(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let app = new_app(cx, &dir);
    let finish = app.update(cx, |app, _| {
        let finish = hold_checks(app);
        app.start_add_asset(&dir.asset("new", 256), DeckAddTarget::Bgm);
        finish
    });
    drop(app);
    cx.run_until_parked();
    finish.send(Ok(())).unwrap();
    sleep(Duration::from_millis(100));
    let saved = deck_support::saved_files(&dir.config_path());
    assert_eq!(track_ids(&saved, TrackDeck::Bgm), ["a", "b"]);
}

/// Daemon that accepts every request until it is silent, and a player that does so always.
struct FakeDaemon {
    _player: FakePlayer,
    stop: Arc<AtomicBool>,
    silent: Arc<AtomicBool>,
    commit_error: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeDaemon {
    fn start(runtime_dir: &Path, cfg: VoxidConfig) -> Self {
        fs::create_dir_all(runtime_dir).unwrap();
        let player = FakePlayer::start(runtime_dir, player_config(&cfg));
        // The directory of the player lies in that of the configuration.
        let config_path = runtime_dir.with_file_name("config.toml");
        *player.shared.config_path.lock().unwrap() = config_path.display().to_string();
        let cfg = cfg.without_items();
        let lock = RuntimeLock::acquire(runtime_dir).unwrap();
        let server = IpcServer::bind(engine_endpoint(runtime_dir)).unwrap();
        let mut status =
            AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
                .unwrap()
                .status();
        status.running = true;
        let (stop, silent, commit_error) = (
            Arc::<AtomicBool>::default(),
            Arc::<AtomicBool>::default(),
            Arc::<AtomicBool>::default(),
        );
        let thread = std::thread::spawn({
            let (stop, silent) = (Arc::clone(&stop), Arc::clone(&silent));
            let commit_error = Arc::clone(&commit_error);
            move || {
                let _lock = lock;
                while !stop.load(Ordering::SeqCst) {
                    if !silent.load(Ordering::SeqCst) {
                        let _ = server.poll(|req| match req {
                            IpcRequest::Hello { protocol_version } => {
                                negotiate_hello_response(protocol_version, None, 0)
                            }
                            IpcRequest::Status => IpcResponse::Status(status.clone()),
                            IpcRequest::GetConfig => IpcResponse::Config(cfg.clone()),
                            IpcRequest::CommitConfig { .. }
                                if commit_error.load(Ordering::SeqCst) =>
                            {
                                IpcResponse::Error {
                                    code: "test".to_string(),
                                    message: "refused by the test".to_string(),
                                }
                            }
                            _ => IpcResponse::Ok,
                        });
                    }
                    sleep(Duration::from_millis(1));
                }
            }
        });
        Self {
            _player: player,
            stop,
            silent,
            commit_error,
            thread: Some(thread),
        }
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.thread.take().unwrap().join();
    }
}

fn tick_at(app: &mut VoxidApp, now_ms: u64) {
    app.set_now_ms_override_for_test(Some(now_ms));
    let _ = app.tick_ui_outcome();
}

/// Makes the attached daemon silent and shows it as not responding.
fn make_not_responding(app: &mut VoxidApp, daemon: &FakeDaemon) {
    wait_until("the answers", || {
        tick_at(app, 10_000);
        !app.is_waiting_for_daemon_for_test()
    });
    daemon.silent.store(true, Ordering::SeqCst);
    // The answers of a `poll` that already runs are written before the silence.
    sleep(Duration::from_millis(50));
    tick_at(app, 20_000);
    tick_at(app, 23_000);
    assert_eq!(app.audio_status_state_label(), "NOT RESPONDING");
}

#[gpui::test]
fn adr0251_i1_i5_not_responding_daemon_refuses_the_drop(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir.0.join("rt"), config());
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        let checks = count_checks(app);
        make_not_responding(app, &daemon);
        let before = untouched(app);
        app.last_error = None;
        app.start_add_asset(&dir.asset("new", 256), DeckAddTarget::Bgm);
        assert!(!app.is_deck_add_in_progress());
        assert!(
            app.last_error
                .as_deref()
                .is_some_and(|error| error.contains("not responding")),
            "{:?}",
            app.last_error
        );
        assert_eq!(untouched(app), before);
        assert_eq!(checks.load(Ordering::SeqCst), 0);
    });
}

#[gpui::test]
fn adr0251_i5_not_responding_daemon_refuses_the_checked_asset(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir.0.join("rt"), config());
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        let finish = hold_checks(app);
        // The first loop needs an input, which the daemon has.
        app.start_add_asset(&dir.asset("new", 256), DeckAddTarget::Foley);
        make_not_responding(app, &daemon);
        let before = untouched(app);
        let saved = fs::read_to_string(dir.config_path()).unwrap();
        app.last_error = None;
        finish.send(Ok(())).unwrap();
        wait_until("the refusal", || {
            tick_at(app, 23_000);
            !app.is_deck_add_in_progress()
        });
        assert!(app.last_error.is_some());
        assert_eq!(untouched(app), before);
        assert_eq!(fs::read_to_string(dir.config_path()).unwrap(), saved);
    });
}

#[gpui::test]
fn adr0251_refused_commit_goes_on_with_the_next_addition(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir.0.join("rt"), config());
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        let finish = hold_checks(app);
        let before = untouched(app);
        app.start_add_asset(&dir.asset("first", 256), DeckAddTarget::Foley);
        app.start_add_asset(&dir.asset("second", 256), DeckAddTarget::Bgm);
        app.last_error = None;
        daemon.commit_error.store(true, Ordering::SeqCst);
        finish.send(Ok(())).unwrap();
        // The daemon answers after the addition has ended (root ADR 0263).
        wait_until("the refusal", || {
            tick_at(app, 10_000);
            app.last_error.is_some()
        });
        assert!(
            app.last_error
                .as_deref()
                .is_some_and(|error| error.contains("refused by the test")),
            "{:?}",
            app.last_error
        );
        assert_eq!(untouched(app), before);

        daemon.commit_error.store(false, Ordering::SeqCst);
        finish.send(Ok(())).unwrap();
        // The daemon is read again after a refusal, which its next status starts.
        let mut now_ms = 10_000;
        wait_until("the next addition", || {
            now_ms += 50;
            tick_at(app, now_ms);
            !app.is_deck_add_in_progress() && !app.is_applying_changes()
        });
        assert_eq!(app.last_error, None);
        assert_eq!(bgm(app), ["Name a", "Name b", "second"]);
    });
}
