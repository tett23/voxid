//! The audio status diagnosis with many errors, and errors that no longer apply
//! (root ADR 0197, 0199, 0241).

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;
mod fake_daemon;

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use fake_daemon::{FakePlayer, player_config};
use gpui::{
    Bounds, Entity, Modifiers, Pixels, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext,
    TouchPhase, VisualTestContext, point, px, size,
};
use voxid::config::{
    CaptureBlockPolicy, InputDevice, OutputDevice, SeButtonConfig, SeQueueConfig, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, FaultedSourceKind, IoDiagnosticsSnapshot, IpcRequest, IpcResponse,
    IpcServer, RevisionMismatchPayload, RuntimeLock, RuntimeMode, commit_config_on_runtime,
    engine_endpoint, negotiate_hello_response,
};
use voxid::player::diff::with_items;
use voxid::ui_state::ChannelId;
use voxid_gui::app::{AudioFilePicker, VoxidApp};
use voxid_gui::degraded::DegradedAction;
use voxid_gui::state_actions::StateAction;

/// Longest wait for something that needs no time of its own; reached only on a failure.
const PATIENCE: Duration = Duration::from_secs(60);
/// Longer than a request waits for its answer, including the second attempt.
const LONGER_THAN_A_REQUEST: Duration = Duration::from_millis(11_000);
/// Longer than another request waits before the daemon counts as not responding.
const SLOW_DECODE: Duration = Duration::from_millis(4_000);
/// The two decks come first.
const MIC: ChannelId = ChannelId(2);
const OLD: [&str; 2] = ["/no/such/1.wav", "/no/such/2.wav"];

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Short path under `/tmp` so that the socket path fits `sockaddr_un`.
struct TempDir(PathBuf);

impl TempDir {
    fn new(cfg: &VoxidConfig) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from("/tmp").join(format!("vxdiag-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        deck_support::save_files(&dir.join("config.toml"), cfg);
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config() -> VoxidConfig {
    let mut cfg = VoxidConfig {
        inputs: vec![InputDevice::new("mic", "Mic")],
        ..VoxidConfig::default()
    };
    cfg.outputs.push(OutputDevice::new("out-1", "Main Out"));
    cfg.se_queues.push(SeQueueConfig {
        id: "queue".to_string(),
        name: "Queue".to_string(),
        max_queue_len: 4,
    });
    for (id, path) in ["1", "2"].into_iter().zip(OLD) {
        deck_support::add_bgm_track(&mut cfg, id, id, path);
        deck_support::add_foley_track(&mut cfg, id, id, path);
        cfg.se_buttons.push(SeButtonConfig {
            id: id.to_string(),
            label: id.to_string(),
            queue_id: "queue".to_string(),
            asset_path: path.to_string(),
            shortcut: None,
        });
    }
    cfg.normalized()
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// Applies the next `CommitConfig`, but answers after this time.
    answer_after: Mutex<Option<Duration>>,
    /// Refuses the next `CommitConfig`.
    refuse: AtomicBool,
    /// Answers to the next `LiveCommit`s, which are not applied.
    live_answers: Mutex<VecDeque<IpcResponse>>,
    warnings: Mutex<Vec<String>>,
    config: Mutex<VoxidConfig>,
}

/// Daemon with a real runtime and no audio devices, and a player.
struct FakeDaemon {
    player: FakePlayer,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeDaemon {
    fn start(dir: &TempDir, cfg: VoxidConfig) -> Self {
        let player = FakePlayer::start(&dir.0, player_config(&cfg));
        let cfg = cfg.without_items();
        let shared = Arc::new(Shared::default());
        *shared.config.lock().unwrap() = cfg.clone();
        let lock = RuntimeLock::acquire(&dir.0).unwrap();
        let server = IpcServer::bind(engine_endpoint(&dir.0)).unwrap();
        let mut runtime =
            AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
        let thread = std::thread::spawn({
            let shared = Arc::clone(&shared);
            move || {
                let _lock = lock;
                while !shared.stop.load(Ordering::Relaxed) {
                    let _ = server.poll(|req| shared.answer(req, &mut runtime));
                    sleep(Duration::from_millis(1));
                }
            }
        });
        Self {
            player,
            shared,
            thread: Some(thread),
        }
    }

    fn answer_after(&self, delay: Duration) {
        *self.shared.answer_after.lock().unwrap() = Some(delay);
    }

    fn paths(&self, kind: FaultedSourceKind) -> Vec<String> {
        let items = self.player.shared.config();
        paths(&with_items(&VoxidConfig::default(), &items), kind)
    }
}

impl Shared {
    fn answer(&self, req: IpcRequest, runtime: &mut AudioEngineRuntime) -> IpcResponse {
        match req {
            IpcRequest::Hello { protocol_version } => {
                negotiate_hello_response(protocol_version, None, runtime.config_revision())
            }
            IpcRequest::Status => {
                let mut status = runtime.status();
                status.running = true;
                IpcResponse::Status(status)
            }
            IpcRequest::GetConfig => IpcResponse::Config(runtime.config().clone()),
            IpcRequest::CommitConfig { .. } if self.refuse.swap(false, Ordering::Relaxed) => {
                refusal()
            }
            IpcRequest::LiveCommit(_) => {
                let answer = self.live_answers.lock().unwrap().pop_front();
                answer.unwrap_or(IpcResponse::Ok)
            }
            IpcRequest::CommitConfig { config } => {
                commit_config_on_runtime(runtime, *config, None).unwrap();
                *self.config.lock().unwrap() = runtime.config().clone();
                let delay = self.answer_after.lock().unwrap().take();
                sleep(delay.unwrap_or_default());
                IpcResponse::Config(runtime.config().clone())
            }
            IpcRequest::IoDiagnostics => IpcResponse::IoDiagnostics(IoDiagnosticsSnapshot {
                recent_warnings: self.warnings.lock().unwrap().clone(),
                faulted_devices: runtime.file_source_faults().to_vec(),
                ..IoDiagnosticsSnapshot::default()
            }),
            _ => IpcResponse::Ok,
        }
    }
}

fn refusal() -> IpcResponse {
    IpcResponse::Error {
        code: "commit_failed".to_string(),
        message: "refused by the test".to_string(),
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

/// Files of the tracks or buttons of `kind`.
fn paths(cfg: &VoxidConfig, kind: FaultedSourceKind) -> Vec<String> {
    let tracks = match kind {
        FaultedSourceKind::BgmTrack => &cfg.bgm_deck.tracks,
        FaultedSourceKind::FoleyTrack => &cfg.foley_loops.tracks,
        _ => {
            let buttons = cfg.se_buttons.iter();
            return buttons.map(|button| button.asset_path.clone()).collect();
        }
    };
    tracks.iter().map(|track| track.path.clone()).collect()
}

fn open_app<'a>(
    cx: &'a mut TestAppContext,
    dir: &TempDir,
) -> (Entity<VoxidApp>, &'a mut VisualTestContext) {
    let (config_path, runtime_dir) = (dir.0.join("config.toml"), dir.0.clone());
    cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path, runtime_dir)
    })
}

/// Ticks with a clock that goes on until `done`.
fn tick_until(app: &mut VoxidApp, now_ms: &mut u64, done: impl Fn(&VoxidApp) -> bool) -> bool {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        app.set_now_ms_override_for_test(Some(*now_ms));
        app.tick_ui_outcome();
        if done(app) {
            return true;
        }
        *now_ms += 20;
        sleep(Duration::from_millis(20));
    }
    false
}

struct Picker(String);

impl AudioFilePicker for Picker {
    fn is_supported(&self) -> bool {
        true
    }

    fn pick_audio_file(&self, _prompt: &str) -> Option<String> {
        Some(self.0.clone())
    }
}

/// Returns when the file is shown, which does not wait for the daemon (root ADR 0263).
fn choose_file(
    app: &mut VoxidApp,
    now_ms: &mut u64,
    source_kind: FaultedSourceKind,
    id: &str,
    path: &str,
) {
    app.set_audio_file_picker_for_test(Box::new(Picker(path.to_string())));
    assert!(
        app.trigger_degraded_action(DegradedAction::ChooseAudioFile {
            source_id: id.to_string(),
            source_kind,
        })
    );
    assert!(tick_until(app, now_ms, |app| !app.is_choosing_audio_file()));
}

#[gpui::test]
fn chosen_bgm_file_survives_a_late_answer_and_the_next_choice(cx: &mut TestAppContext) {
    choose_two_files(cx, FaultedSourceKind::BgmTrack);
}

#[gpui::test]
fn chosen_foley_file_survives_a_late_answer_and_the_next_choice(cx: &mut TestAppContext) {
    choose_two_files(cx, FaultedSourceKind::FoleyTrack);
}

#[gpui::test]
fn chosen_se_file_survives_a_late_answer_and_the_next_choice(cx: &mut TestAppContext) {
    choose_two_files(cx, FaultedSourceKind::SeButton);
}

/// The player carries out the change long before it answers.
fn choose_two_files(cx: &mut TestAppContext, kind: FaultedSourceKind) {
    for unsaved_edit in [false, true] {
        let dir = TempDir::new(&config());
        let daemon = FakeDaemon::start(&dir, config());
        let (app, cx) = open_app(cx, &dir);
        app.update(cx, |app, _| {
            let mut now_ms = 10_000;
            assert!(tick_until(app, &mut now_ms, |app| {
                app.audio_status_state_label() != "STOPPED"
            }));
            if unsaved_edit {
                let bridge = app.bridge_mut_for_test().unwrap();
                bridge.set_input_gain_db(MIC, -6.0).unwrap();
                let mut layout = bridge.config().ui_layout.clone();
                layout.show_bottom_deck = false;
                bridge.set_ui_layout(layout);
                app.sync_desired_from_bridge();
            }

            daemon.player.answer_after(SLOW_DECODE);
            choose_file(app, &mut now_ms, kind, "2", "/new/2.wav");
            assert_eq!(app.last_error, None);

            let shown = [OLD[0], "/new/2.wav"];
            assert!(
                tick_until(app, &mut now_ms, |app| {
                    !app.is_applying_changes()
                        && app.last_error.is_none()
                        && paths(app.bridge_for_test().unwrap().config(), kind) == shown
                }),
                "error {:?}, feedback {:?}",
                app.last_error,
                app.degraded_diagnosis_modal.feedback
            );
            assert_eq!(daemon.paths(kind), shown);

            choose_file(app, &mut now_ms, kind, "1", "/new/1.wav");
            assert!(tick_until(app, &mut now_ms, |app| {
                !app.is_applying_changes()
            }));
            let chosen = ["/new/1.wav", "/new/2.wav"];
            assert_eq!(daemon.paths(kind), chosen);
            app.bridge_mut_for_test()
                .unwrap()
                .flush_pending_save()
                .unwrap();
            let file = deck_support::saved_files(&dir.0.join("config.toml"));
            assert_eq!(paths(&file, kind), chosen);
            if unsaved_edit {
                let mic = file.inputs.iter().find(|input| input.id == "mic").unwrap();
                assert_eq!(mic.gain_db, -6.0);
                assert!(!file.ui_layout.show_bottom_deck);
            }
        });
    }
}

/// The next choice does not wait for the late answer to the earlier one.
#[gpui::test]
fn choice_right_after_a_late_answer_keeps_the_earlier_one(cx: &mut TestAppContext) {
    let kind = FaultedSourceKind::BgmTrack;
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir, config());
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        let mut now_ms = 10_000;
        assert!(tick_until(app, &mut now_ms, |app| {
            app.audio_status_state_label() != "STOPPED"
        }));
        daemon.player.answer_after(LONGER_THAN_A_REQUEST);
        choose_file(app, &mut now_ms, kind, "2", "/new/2.wav");
        assert!(app.is_applying_changes());
        choose_file(app, &mut now_ms, kind, "1", "/new/1.wav");
        assert!(tick_until(app, &mut now_ms, |app| {
            !app.is_applying_changes() && !app.bridge_for_test().unwrap().has_pending_save()
        }));

        let chosen = ["/new/1.wav", "/new/2.wav"];
        assert_eq!(daemon.paths(kind), chosen);
        assert_eq!(paths(app.bridge_for_test().unwrap().config(), kind), chosen);
        let file = deck_support::saved_files(&dir.0.join("config.toml"));
        assert_eq!(paths(&file, kind), chosen);
    });
}

/// A setting that reopens the audio devices can take longer than other requests may, and shows no
/// timeout (root ADR 0278).
#[gpui::test]
fn late_device_settings_are_kept_without_a_timeout(cx: &mut TestAppContext) {
    let changes: [fn(&mut VoxidApp); 2] = [
        |app| {
            assert!(app.dispatch_action(StateAction::SetCaptureBlockPolicy {
                policy: CaptureBlockPolicy::Decoupled128,
            }));
        },
        |app| app.apply_buffer_frames(1024),
    ];
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir, config());
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        let mut now_ms = 10_000;
        assert!(tick_until(app, &mut now_ms, |app| {
            app.audio_status_state_label() != "STOPPED"
        }));
        for change in changes {
            daemon.answer_after(LONGER_THAN_A_REQUEST);
            change(app);
            assert!(tick_until(app, &mut now_ms, |app| {
                assert_eq!(app.last_error, None);
                !app.is_applying_changes()
            }));
        }
        let shown = app.bridge_for_test().unwrap().config().audio.clone();
        let file = voxid::fs::load_config(&dir.0.join("config.toml"))
            .unwrap()
            .unwrap()
            .audio;
        for audio in [shown, file] {
            assert_eq!(audio.capture_block_policy, CaptureBlockPolicy::Decoupled128);
            assert_eq!(audio.buffer_frames, 1024);
        }
    });
}

fn hide_bottom_deck(app: &mut VoxidApp) {
    let bridge = app.bridge_mut_for_test().unwrap();
    let mut layout = bridge.config().ui_layout.clone();
    layout.show_bottom_deck = false;
    bridge.set_ui_layout(layout);
}

/// The layout edit that no request has carried yet survives, on the screen and in the file.
fn assert_deck_stays_hidden(app: &mut VoxidApp, now_ms: &mut u64, dir: &TempDir) {
    let is_shown = |app: &VoxidApp| {
        let bridge = app.bridge_for_test().unwrap();
        bridge.config().ui_layout.show_bottom_deck
    };
    assert!(!is_shown(app), "right after the failure");
    let deadline = Instant::now() + PATIENCE;
    while app.has_pending_save() {
        assert!(Instant::now() < deadline, "the layout is never saved");
        assert!(tick_until(app, now_ms, |_| true));
        app.pump_engine_io();
        sleep(Duration::from_millis(20));
        *now_ms += 20;
    }
    assert!(!is_shown(app), "after the save");
    let file = voxid::fs::load_config(&dir.0.join("config.toml"));
    assert!(!file.unwrap().unwrap().ui_layout.show_bottom_deck);
}

/// Changes something that opens no device, so the GUI waits for the answer.
fn rename_mic(app: &mut VoxidApp, name: &str) -> Result<(), voxid::engine::EngineError> {
    let bridge = app.bridge_mut_for_test().unwrap();
    let mut next = bridge.config().clone();
    let mic = next.inputs.iter_mut().find(|input| input.id == "mic");
    mic.unwrap().name = name.to_string();
    bridge.commit(next)
}

/// The operation after a timeout reads the configuration of the daemon, and then fails too.
#[gpui::test]
fn unsaved_layout_survives_a_failure_after_a_timeout(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir, config());
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        let mut now_ms = 10_000;
        assert!(tick_until(app, &mut now_ms, |app| {
            app.audio_status_state_label() != "STOPPED"
        }));
        daemon.answer_after(LONGER_THAN_A_REQUEST);
        assert!(rename_mic(app, "Late").is_err());
        hide_bottom_deck(app);
        daemon.shared.refuse.store(true, Ordering::Relaxed);
        let err = rename_mic(app, "Refused").unwrap_err().to_string();
        assert!(err.contains("refused by the test"), "{err}");
        assert_deck_stays_hidden(app, &mut now_ms, &dir);
        // The change that the daemon carried out late is there too.
        let cfg = app.bridge_for_test().unwrap().config();
        let mic = cfg.inputs.iter().find(|input| input.id == "mic");
        assert_eq!(mic.unwrap().name, "Late");
    });
}

/// Another client was faster, so the operation reads the configuration of the daemon and is sent
/// again, which fails.
#[gpui::test]
fn unsaved_layout_survives_a_failure_after_a_conflict(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir, config());
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        let mut now_ms = 10_000;
        assert!(tick_until(app, &mut now_ms, |app| {
            app.audio_status_state_label() != "STOPPED"
        }));
        hide_bottom_deck(app);
        daemon.shared.live_answers.lock().unwrap().extend([
            IpcResponse::RevisionMismatch(RevisionMismatchPayload {
                current_revision: 2,
            }),
            refusal(),
        ]);
        let bridge = app.bridge_mut_for_test().unwrap();
        let mut next = bridge.config().clone();
        let mic = next.inputs.iter_mut().find(|input| input.id == "mic");
        mic.unwrap().gain_db = -6.0;
        let err = bridge.commit(next).unwrap_err().to_string();
        assert!(err.contains("refused by the test"), "{err}");
        let gain_db = |app: &VoxidApp| {
            let cfg = app.bridge_for_test().unwrap().config();
            cfg.inputs.iter().find(|i| i.id == "mic").unwrap().gain_db
        };
        assert_eq!(gain_db(app), 0.0);
        assert_deck_stays_hidden(app, &mut now_ms, &dir);
        assert_eq!(gain_db(app), 0.0);
    });
}

fn bounds(cx: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("`{id}` is not shown"))
}

fn is_inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.top() >= outer.top() - px(0.5) && inner.bottom() <= outer.bottom() + px(0.5)
}

fn scroll(cx: &mut VisualTestContext, over: Bounds<Pixels>, y: f32) {
    cx.simulate_event(ScrollEvent {
        position: over.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(y))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    cx.run_until_parked();
}

#[gpui::test]
fn long_errors_scroll_between_the_header_and_the_buttons(cx: &mut TestAppContext) {
    const CARD: &str = "degraded-diagnosis-modal";
    const BUTTONS: [&str; 5] = [
        "degraded-action-0",
        "degraded-advanced-action-0",
        "degraded-advanced-action-1",
        "degraded-advanced-action-2",
        "degraded-advanced-action-3",
    ];
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir, config());
    *daemon.shared.warnings.lock().unwrap() = (0..32)
        .map(|n| format!("extra output stream open failed for output `out-{n}`: no device"))
        .collect();
    let (app, cx) = open_app(cx, &dir);
    for (width, height) in [(960.0, 1360.0), (960.0, 640.0), (320.0, 640.0)] {
        for scale in [1.0, 2.0] {
            let at = format!("{width}x{height} at {scale}");
            cx.simulate_resize(size(px(width), px(height)));
            app.update(cx, |app, cx| {
                app.set_ui_text_scale(scale);
                app.open_degraded_diagnosis_modal();
                app.degraded_diagnosis_modal.details_expanded = true;
                cx.notify();
            });
            cx.run_until_parked();
            app.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();

            let card = bounds(cx, CARD);
            let limit = f32::min(640.0, height - 16.0);
            assert!(card.size.height <= px(limit + 0.5), "{at}: {card:?}");
            assert!(
                is_inside(bounds(cx, "degraded-diagnosis-close"), card),
                "{at}"
            );

            // Only the smallest window with the largest text has no room for all of the buttons.
            let shown: Vec<bool> = BUTTONS.map(|id| is_inside(bounds(cx, id), card)).into();
            let has_room = (width, scale) != (320.0, 2.0);
            if has_room {
                assert_eq!(shown, [true; 5], "{at}");
            }
            let texts = bounds(cx, "degraded-diagnosis-scroll");
            let before = bounds(cx, "audio-status-details").top();
            let button = bounds(cx, BUTTONS[0]);
            scroll(cx, texts, -200.0);
            assert!(bounds(cx, "audio-status-details").top() < before, "{at}");
            if has_room {
                assert_eq!(bounds(cx, BUTTONS[0]), button, "{at}");
            }

            scroll(cx, card, -10_000.0);
            let last = bounds(cx, BUTTONS[4]);
            assert!(is_inside(last, card), "{at}: {last:?} in {card:?}");
            app.update(cx, |app, cx| {
                app.close_degraded_diagnosis_modal();
                cx.notify();
            });
            cx.run_until_parked();
        }
    }
}
