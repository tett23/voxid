//! Tests for root ADR 0238: the decks show the playback state of the player.
//!
//! Tests with a real player run it and the daemon on threads of this process without an audio device, so the
//! timer drives the graph. Tests that need fixed answers use [`FakeDaemon`].
#![cfg(not(target_arch = "wasm32"))]

mod deck_support;
mod fake_daemon;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use deck_support::{add_bgm_track, add_foley_track};
use fake_daemon::{FakePlayer, player_config};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext, px, size};
use voxid::config::{BgmTransitionMode, OutputDevice, VoxidConfig};
use voxid::engine::audio_edit::encode_wav_f32_stereo;
use voxid::engine::{
    AudioEngineRuntime, BgmPlaybackPhase, IpcRequest, IpcResponse, IpcServer, PersistentIpcClient,
    PlaybackSnapshot, RuntimeLock, RuntimeMode, engine_endpoint, negotiate_hello_response,
    player_endpoint,
};
use voxid::player::client::PlayerClient;
use voxid::player::request::PlayerLink;
use voxid_gui::app::{PLAYBACK_POLL_INTERVAL_MS, VoxidApp};
use voxid_gui::bridge::{TestDaemon, TestPlayer};
use voxid_gui::features::deck_playback::{DeckPlaybackView, PlaybackUpdate};
use voxid_gui::tray::DaemonLifecycleState;

const NOTICE: &str = "Playback state is unavailable. The audio player does not answer.";

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Directory that holds `config.toml` and is also the runtime directory. The name is short
/// because the socket path has a length limit.
fn temp_dir() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v238-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Saves BGM tracks `a`, `b` and foley loops `f1`, `f2`, all named `Name <id>`. Only the tracks in
/// `readable` have an audio file.
fn write_config(dir: &Path, readable: &[&str]) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("out-1", "Main Out"));
    let path = |id: &str| dir.join(format!("{id}.wav")).to_string_lossy().into_owned();
    for id in ["a", "b"] {
        add_bgm_track(&mut cfg, id, format!("Name {id}"), path(id));
    }
    for id in ["f1", "f2"] {
        add_foley_track(&mut cfg, id, format!("Name {id}"), path(id));
    }
    for id in readable {
        let samples = vec![[0.1_f32, -0.1]; 48_000];
        fs::write(path(id), encode_wav_f32_stereo(&samples, 48_000).unwrap()).unwrap();
    }
    deck_support::save_files(&dir.join("config.toml"), &cfg);
    cfg.normalized()
}

fn new_app(cx: &mut TestAppContext, dir: &Path) -> Entity<VoxidApp> {
    let (cfg_path, runtime_dir) = (dir.join("config.toml"), dir.to_path_buf());
    cx.new(|cx| {
        let app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, runtime_dir);
        assert!(app.bridge().is_some(), "attached: {:?}", app.last_error);
        app
    })
}

/// Texts of the BGM deck (header, button) and the Foley Loops header.
fn labels(app: &VoxidApp) -> (&'static str, &'static str, String) {
    (
        app.bgm_deck_status_label(),
        app.bgm_deck_play_label(),
        app.foley_loops_status_label(),
    )
}

#[track_caller]
fn assert_labels(app: &VoxidApp, bgm: &str, button: &str, foley: &str) {
    let actual = labels(app);
    assert_eq!(
        (actual.0, actual.1, actual.2.as_str()),
        (bgm, button, foley)
    );
}

/// Runs ticks at `now_ms` until the daemon has answered (root ADR 0243) and returns `app_dirty`.
fn tick_at(app: &mut VoxidApp, now_ms: u64) -> bool {
    app.set_now_ms_override_for_test(Some(now_ms));
    app.tick_ui_until_answered_for_test()
}

fn snapshot(
    settled: bool,
    bgm: Option<(BgmPlaybackPhase, &str)>,
    foley: &[&str],
) -> PlaybackSnapshot {
    PlaybackSnapshot {
        settled,
        bgm_phase: bgm.map_or(BgmPlaybackPhase::Stopped, |(phase, _)| phase),
        bgm_track_id: bgm.map(|(_, id)| id.to_string()),
        foley_playing: foley.iter().map(|id| (*id).to_string()).collect(),
    }
}

/// Daemon that accepts everything, with a player that gives a settable answer to `PlaybackStatus`.
struct FakeDaemon {
    player: FakePlayer,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeDaemon {
    /// The player does not know `PlaybackStatus` when there is no `answer`.
    fn start(dir: &Path, cfg: VoxidConfig, answer: Option<PlaybackSnapshot>) -> Self {
        let player = FakePlayer::start(dir, player_config(&cfg));
        *player.shared.playing.lock().unwrap() = answer;
        let cfg = cfg.without_items();
        let lock = RuntimeLock::acquire(dir).unwrap();
        let server = IpcServer::bind(engine_endpoint(dir)).unwrap();
        let status = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
            .unwrap()
            .status();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let stop = Arc::clone(&stop);
            move || {
                let _lock = lock;
                while !stop.load(Ordering::Relaxed) {
                    let _ = server.poll(|req| match req {
                        IpcRequest::Hello { protocol_version } => {
                            negotiate_hello_response(protocol_version, None, 0)
                        }
                        IpcRequest::Status => IpcResponse::Status(status.clone()),
                        IpcRequest::GetConfig => IpcResponse::Config(cfg.clone()),
                        IpcRequest::CommitConfig { config } => IpcResponse::Config(*config),
                        _ => IpcResponse::Ok,
                    });
                    sleep(Duration::from_millis(1));
                }
            }
        });
        Self {
            player,
            stop,
            thread: Some(thread),
        }
    }

    fn answer(&self, snapshot: PlaybackSnapshot) {
        *self.player.shared.playing.lock().unwrap() = Some(snapshot);
    }

    fn answer_as_old_player(&self) {
        *self.player.shared.playing.lock().unwrap() = None;
    }

    /// Number of `PlaybackStatus` requests since the last call.
    fn take_status_count(&self) -> usize {
        let questions = &self.player.shared.playback_questions;
        questions.swap(0, Ordering::Relaxed)
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

/// A daemon and a player that has read its files and reaches the daemon.
fn start_real(dir: &Path) -> (TestPlayer, TestDaemon) {
    let config_path = dir.join("config.toml");
    let daemon = TestDaemon::start(&config_path, dir).unwrap();
    let player = TestPlayer::start(&config_path, dir).unwrap();
    let client = PlayerClient::new(&config_path, dir);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let status = client.status(Duration::from_secs(5)).unwrap();
        if status.link == PlayerLink::Connected && status.loading.is_empty() {
            return (player, daemon);
        }
        assert!(Instant::now() < deadline, "{status:?}");
        sleep(Duration::from_millis(10));
    }
}

/// IPC client other than the GUI, standing in for the CLI.
struct Client(PersistentIpcClient);

impl Client {
    fn new(dir: &Path) -> Self {
        Self(PersistentIpcClient::new(player_endpoint(dir)))
    }

    fn send(&mut self, req: &IpcRequest) {
        assert_eq!(self.0.send(req).unwrap(), IpcResponse::Ok, "{req:?}");
    }

    /// Waits until the player has applied every command and reports `expected`.
    fn wait_for(&mut self, expected: &PlaybackSnapshot) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let IpcResponse::Playback(actual) = self.0.send(&IpcRequest::PlaybackStatus).unwrap()
            else {
                panic!("not a Playback answer");
            };
            if actual == *expected {
                return;
            }
            assert!(Instant::now() < deadline, "{actual:?} != {expected:?}");
            sleep(Duration::from_millis(5));
        }
    }
}

fn bgm_play(track_id: &str) -> IpcRequest {
    IpcRequest::BgmPlay {
        track_id: Some(track_id.to_string()),
        mode: Some(BgmTransitionMode::Instant),
        fade_seconds: None,
    }
}

const PLAYING_A: Option<(BgmPlaybackPhase, &str)> = Some((BgmPlaybackPhase::Playing, "a"));
const PLAYING_B: Option<(BgmPlaybackPhase, &str)> = Some((BgmPlaybackPhase::Playing, "b"));

#[test]
fn adr0238_i6_non_playback_answer_is_unknown() {
    let mut view = DeckPlaybackView::default();
    let assert_unknown = |view: &DeckPlaybackView| {
        assert_eq!(view.bgm(), None);
        assert_eq!(view.foley("f1"), None);
        assert!(!view.is_from_daemon());
    };
    assert_unknown(&view);
    assert!(!view.apply_unsupported());
    assert_unknown(&view);
    assert!(!view.clear());
    assert_unknown(&view);

    // A daemon that stops answering takes its state with it.
    for forget in [DeckPlaybackView::apply_unsupported, DeckPlaybackView::clear] {
        assert!(
            view.apply_snapshot(snapshot(true, PLAYING_A, &["f1"]))
                .changed
        );
        assert_eq!(view.foley("f2"), Some(false));
        assert!(forget(&mut view));
        assert_unknown(&view);
    }

    // Without a daemon state, only what the GUI asked for is known.
    view.request_bgm_play(Some("a".to_string()));
    view.request_foley("f1", true);
    view.request_foley("f2", false);
    assert!(!view.apply_unsupported());
    assert!(view.is_bgm_playing());
    assert_eq!(view.foley("f1"), Some(true));
    assert_eq!(view.foley("f2"), Some(false));
    assert_eq!(view.foley("f3"), None);
    assert!(view.clear());
    assert_unknown(&view);
}

#[test]
fn adr0238_i7_unsettled_answer_keeps_requested_state() {
    type Request = fn(&mut DeckPlaybackView);
    let before = snapshot(true, PLAYING_A, &["f1"]);
    let cases: [(&str, Request, PlaybackSnapshot); 8] = [
        (
            "switch",
            |v| v.request_bgm_play(Some("b".to_string())),
            snapshot(true, PLAYING_B, &["f1"]),
        ),
        (
            "stop",
            |v| v.request_bgm_stop(false),
            snapshot(true, None, &["f1"]),
        ),
        (
            "fade out",
            |v| v.request_bgm_stop(true),
            snapshot(true, Some((BgmPlaybackPhase::FadingOut, "a")), &["f1"]),
        ),
        (
            "play after stop",
            |v| {
                v.request_bgm_stop(false);
                v.request_bgm_play(Some("a".to_string()));
            },
            snapshot(true, PLAYING_A, &["f1"]),
        ),
        (
            "foley start",
            |v| v.request_foley("f2", true),
            snapshot(true, PLAYING_A, &["f1", "f2"]),
        ),
        (
            "foley stop",
            |v| v.request_foley("f1", false),
            snapshot(true, PLAYING_A, &[]),
        ),
        (
            "BGM track removed",
            |v| v.retain_bgm(|id| id != Some("a")),
            snapshot(true, None, &["f1"]),
        ),
        (
            "foley track removed",
            |v| v.retain_foley(|id| id != "f1"),
            snapshot(true, PLAYING_A, &[]),
        ),
    ];
    for (name, request, applied) in cases {
        let mut view = DeckPlaybackView::default();
        view.apply_snapshot(before.clone());
        request(&mut view);
        let requested = view.clone();
        let stale = PlaybackSnapshot {
            settled: false,
            ..before.clone()
        };
        for _ in 0..2 {
            assert_eq!(
                view.apply_snapshot(stale.clone()),
                PlaybackUpdate::default(),
                "{name}"
            );
            assert_eq!(view, requested, "{name}");
        }
        assert_eq!(
            view.apply_snapshot(applied),
            PlaybackUpdate::default(),
            "{name}: the applied state is the requested one"
        );
        // The wait is over, so an unsettled answer counts again.
        let later = view.apply_snapshot(snapshot(false, None, &["f3"]));
        assert!(later.changed, "{name}");
    }

    // Nothing plays: the same edits ask for nothing.
    let mut view = DeckPlaybackView::default();
    view.apply_snapshot(snapshot(true, None, &[]));
    let idle = view.clone();
    view.retain_bgm(|_| false);
    view.retain_foley(|_| false);
    assert_eq!(view, idle);

    // Tracks that did not start are named, unless the GUI stopped them again.
    view.request_bgm_play(Some("a".to_string()));
    view.request_foley("f1", true);
    view.request_foley("f2", true);
    view.request_foley("f2", false);
    let update = view.apply_snapshot(snapshot(true, None, &[]));
    assert_eq!(update.not_started, ["a", "f1"]);
    assert!(update.changed);
    view.request_bgm_play(Some("a".to_string()));
    view.request_bgm_stop(false);
    let update = view.apply_snapshot(snapshot(true, None, &[]));
    assert_eq!(update, PlaybackUpdate::default());
}

#[gpui::test]
fn adr0238_i7_gui_requests_do_not_flicker(cx: &mut TestAppContext) {
    let dir = temp_dir();
    let cfg = write_config(&dir, &[]);
    let daemon = FakeDaemon::start(&dir, cfg, Some(snapshot(true, None, &[])));
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        assert_labels(app, "STOPPED", "Play", "STOPPED");
        tick_at(app, 10_000);

        app.bgm_switch_track("a");
        app.toggle_foley_loop("f1");
        assert_labels(app, "PLAYING", "Stop", "1 PLAYING");
        daemon.answer(snapshot(false, None, &[]));
        // The active track is saved too, which has its own display.
        app.finish_loading_audio_for_test();
        assert!(!tick_at(app, 10_250));
        assert_labels(app, "PLAYING", "Stop", "1 PLAYING");
        daemon.answer(snapshot(true, PLAYING_A, &["f1"]));
        assert!(!tick_at(app, 10_500));
        assert_labels(app, "PLAYING", "Stop", "1 PLAYING");
        assert_eq!(app.last_error, None);

        app.bgm_set_transition_mode(BgmTransitionMode::Fade);
        app.bgm_stop();
        assert_labels(app, "FADING OUT", "Play", "1 PLAYING");
        app.bgm_set_transition_mode(BgmTransitionMode::Instant);
        app.bgm_switch_track("b");
        assert_labels(app, "PLAYING", "Stop", "1 PLAYING");
        app.bgm_stop();
        assert_labels(app, "STOPPED", "Play", "1 PLAYING");

        // Removing the playing tracks also waits for the daemon.
        app.bgm_switch_track("a");
        assert!(app.remove_bgm_track("a"));
        assert!(app.remove_foley_track("f1"));
        assert_labels(app, "STOPPED", "Play", "STOPPED");
        daemon.answer(snapshot(false, PLAYING_A, &["f1"]));
        tick_at(app, 11_000);
        assert_labels(app, "STOPPED", "Play", "STOPPED");
        daemon.answer(snapshot(true, None, &[]));
        tick_at(app, 11_250);
        assert_labels(app, "STOPPED", "Play", "STOPPED");
        assert_eq!(app.last_error, None);
    });
    drop(daemon);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0238_i8_a5_poll_is_dirty_only_on_change(cx: &mut TestAppContext) {
    // The view itself: `settled` and the wait do not count, every shown part does.
    let mut view = DeckPlaybackView::default();
    assert!(view.apply_snapshot(snapshot(true, None, &[])).changed);
    for settled in [true, false, true] {
        assert!(!view.apply_snapshot(snapshot(settled, None, &[])).changed);
    }
    for next in [
        snapshot(true, PLAYING_A, &[]),
        snapshot(true, PLAYING_B, &[]),
        snapshot(true, Some((BgmPlaybackPhase::FadingOut, "b")), &[]),
        snapshot(true, None, &["f1"]),
        snapshot(true, None, &["f2"]),
        snapshot(true, None, &[]),
    ] {
        assert!(view.apply_snapshot(next.clone()).changed);
        assert!(!view.apply_snapshot(next).changed);
    }

    let dir = temp_dir();
    let cfg = write_config(&dir, &[]);
    let daemon = FakeDaemon::start(&dir, cfg, Some(snapshot(true, None, &[])));
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        // Takes the once-a-second samples, so that only this poll can mark the next ticks dirty.
        tick_at(app, 10_000);
        assert!(!tick_at(app, 10_250), "same answer");
        daemon.answer(snapshot(false, None, &[]));
        assert!(!tick_at(app, 10_500), "only `settled` differs");
        daemon.answer(snapshot(true, PLAYING_A, &[]));
        assert!(tick_at(app, 10_750), "BGM started");
        assert_labels(app, "PLAYING", "Stop", "STOPPED");
    });
    drop(daemon);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0238_i9_poll_interval_and_no_ipc_in_render(cx: &mut TestAppContext) {
    assert_eq!(PLAYBACK_POLL_INTERVAL_MS, 250);
    let dir = temp_dir();
    let cfg = write_config(&dir, &[]);
    let daemon = FakeDaemon::start(&dir, cfg, Some(snapshot(true, PLAYING_A, &["f1"])));
    let (cfg_path, runtime_dir) = (dir.join("config.toml"), dir.clone());
    let window = cx.open_window(size(px(1360.0), px(860.0)), |_, cx| {
        let mut app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, runtime_dir);
        assert_labels(&app, "PLAYING", "Stop", "1 PLAYING");
        app.layout_mut_for_test()
            .edit_for_test(|c| c.se_panel_collapsed = false);
        app.set_now_ms_override_for_test(Some(10_000));
        app
    });
    assert_eq!(daemon.take_status_count(), 1, "read once before drawing");
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    daemon.take_status_count();
    window
        .update(&mut vcx, |app, _, cx| {
            tick_at(app, 20_000);
            assert_eq!(daemon.take_status_count(), 1);
            for (now_ms, expected) in [(20_000, 0), (20_249, 0), (20_250, 1), (20_499, 0)] {
                tick_at(app, now_ms);
                assert_eq!(daemon.take_status_count(), expected, "at {now_ms} ms");
            }
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("bgm-deck-play").is_some(), "deck is drawn");
    assert_eq!(daemon.take_status_count(), 0, "drawing sends nothing");

    window
        .update(&mut vcx, |app, _, _| {
            // A request of the GUI reads on the next tick, and then at the interval again.
            app.toggle_foley_loop("f1");
            daemon.answer(snapshot(false, PLAYING_A, &["f1"]));
            for (now_ms, expected) in [(20_500, 1), (20_533, 0), (20_749, 0), (20_750, 1)] {
                tick_at(app, now_ms);
                assert_eq!(daemon.take_status_count(), expected, "at {now_ms} ms");
            }

            // Not while the daemon restarts, nor while the window is hidden.
            let lifecycle = app.bridge().unwrap().daemon_lifecycle_state().clone();
            app.bridge_mut()
                .unwrap()
                .set_daemon_lifecycle_state_for_test(DaemonLifecycleState::Restarting);
            tick_at(app, 30_000);
            assert_eq!(daemon.take_status_count(), 0);
            app.bridge_mut()
                .unwrap()
                .set_daemon_lifecycle_state_for_test(lifecycle);
            app.resident_mut_for_test().hide();
            tick_at(app, 40_000);
            assert_eq!(daemon.take_status_count(), 0);
            app.resident_mut_for_test().show();
            tick_at(app, 40_001);
            assert_eq!(daemon.take_status_count(), 1);
        })
        .unwrap();
    drop(daemon);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0238_a1_attach_shows_running_playback(cx: &mut TestAppContext) {
    let dir = temp_dir();
    write_config(&dir, &["a", "b", "f1", "f2"]);
    let running = start_real(&dir);
    let mut client = Client::new(&dir);
    client.send(&bgm_play("b"));
    for id in ["f1", "f2"] {
        client.send(&IpcRequest::FoleyPlay {
            track_id: id.to_string(),
            playing: true,
        });
    }
    client.wait_for(&snapshot(true, PLAYING_B, &["f1", "f2"]));

    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        // No tick has run yet: this is what the first frame draws.
        assert_labels(app, "PLAYING", "Stop", "2 PLAYING");
        assert_eq!(app.foley_loop_status_label("f1"), "PLAYING LOOP");
        assert_eq!(app.deck().selected_bgm_track(), Some("b"));
        assert_eq!(app.playback_unavailable_notice(), None);
        app.bgm_set_transition_mode(BgmTransitionMode::Instant);
        app.bgm_stop();
        assert_eq!(app.last_error, None);
    });
    client.wait_for(&snapshot(true, None, &["f1", "f2"]));
    drop(running);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0238_a2_external_client_changes_are_shown(cx: &mut TestAppContext) {
    let dir = temp_dir();
    write_config(&dir, &["a", "b", "f1", "f2"]);
    let running = start_real(&dir);
    let app = new_app(cx, &dir);
    let mut client = Client::new(&dir);
    app.update(cx, |app, _| {
        assert_labels(app, "STOPPED", "Play", "STOPPED");
        assert_eq!(app.deck().selected_bgm_track(), Some("a"));
        tick_at(app, 10_000);
        let saved = app.desired_config.clone();

        client.send(&bgm_play("b"));
        client.wait_for(&snapshot(true, PLAYING_B, &[]));
        assert!(!tick_at(app, 10_249));
        assert_labels(app, "STOPPED", "Play", "STOPPED");
        assert!(tick_at(app, 10_250));
        assert_labels(app, "PLAYING", "Stop", "STOPPED");
        assert_eq!(app.deck().selected_bgm_track(), Some("b"));
        assert_eq!(app.desired_config, saved, "following is display only");

        client.send(&IpcRequest::BgmSwitch {
            track_id: "a".to_string(),
            mode: Some(BgmTransitionMode::Instant),
            fade_seconds: None,
        });
        client.send(&IpcRequest::FoleyPlay {
            track_id: "f2".to_string(),
            playing: true,
        });
        client.wait_for(&snapshot(true, PLAYING_A, &["f2"]));
        assert!(tick_at(app, 10_500));
        assert_labels(app, "PLAYING", "Stop", "1 PLAYING");
        assert_eq!(app.deck().selected_bgm_track(), Some("a"));

        client.send(&IpcRequest::BgmStop {
            mode: Some(BgmTransitionMode::Fade),
            fade_seconds: Some(10.0),
        });
        client.wait_for(&snapshot(
            true,
            Some((BgmPlaybackPhase::FadingOut, "a")),
            &["f2"],
        ));
        assert!(tick_at(app, 10_750));
        assert_labels(app, "FADING OUT", "Play", "1 PLAYING");

        client.send(&IpcRequest::BgmStop {
            mode: Some(BgmTransitionMode::Instant),
            fade_seconds: None,
        });
        client.wait_for(&snapshot(true, None, &["f2"]));
        assert!(tick_at(app, 11_000));
        assert_labels(app, "STOPPED", "Play", "1 PLAYING");
    });
    drop(running);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0238_a3_unreadable_track_is_not_playing(cx: &mut TestAppContext) {
    let dir = temp_dir();
    write_config(&dir, &["a", "f1"]);
    let running = start_real(&dir);
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        app.last_error = None;
        app.bgm_set_transition_mode(BgmTransitionMode::Instant);
        let mut now_ms = 10_000;
        let mut tick_until_error = |app: &mut VoxidApp, id: &str| {
            let expected = format!("could not start `{id}`: ");
            let deadline = Instant::now() + Duration::from_secs(20);
            let is_shown = |error: &Option<String>| {
                let error = error.as_ref();
                error.is_some_and(|error| error.starts_with(&expected))
            };
            while !is_shown(&app.last_error) {
                assert!(Instant::now() < deadline, "{:?}", app.last_error);
                sleep(Duration::from_millis(5));
                now_ms += PLAYBACK_POLL_INTERVAL_MS;
                tick_at(app, now_ms);
            }
            // The state after the refusal comes with the next answers.
            for _ in 0..20 {
                sleep(Duration::from_millis(20));
                now_ms += PLAYBACK_POLL_INTERVAL_MS;
                tick_at(app, now_ms);
            }
        };

        app.bgm_switch_track("b");
        assert_labels(app, "PLAYING", "Stop", "STOPPED");
        tick_until_error(app, "b");
        assert_labels(app, "STOPPED", "Play", "STOPPED");

        app.toggle_foley_loop("f2");
        assert_labels(app, "STOPPED", "Play", "1 PLAYING");
        tick_until_error(app, "f2");
        assert_labels(app, "STOPPED", "Play", "STOPPED");

        // The deck keeps the track that was already playing, and names it.
        app.bgm_switch_track("a");
        app.bgm_switch_track("b");
        tick_until_error(app, "b");
        assert_labels(app, "PLAYING", "Stop", "STOPPED");
        assert_eq!(app.deck().selected_bgm_track(), Some("a"));
    });
    drop(running);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0238_a4_old_player_shows_unknown(cx: &mut TestAppContext) {
    let dir = temp_dir();
    let cfg = write_config(&dir, &[]);
    let daemon = FakeDaemon::start(&dir, cfg, None);
    let (cfg_path, runtime_dir) = (dir.join("config.toml"), dir.clone());
    let window = cx.open_window(size(px(1360.0), px(860.0)), |_, cx| {
        let mut app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, runtime_dir);
        app.layout_mut_for_test()
            .edit_for_test(|c| c.se_panel_collapsed = false);
        app
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    for id in [
        "bgm-deck-playback-unavailable",
        "foley-loops-playback-unavailable",
    ] {
        assert!(vcx.debug_bounds(id).is_some(), "{id} is drawn");
    }
    window
        .update(&mut vcx, |app, _, _| {
            assert_labels(app, "UNKNOWN", "Play", "UNKNOWN");
            assert_eq!(app.playback_unavailable_notice(), Some(NOTICE));
            tick_at(app, 10_000);
            assert!(app.bridge().unwrap().is_connected());
            assert_labels(app, "UNKNOWN", "Play", "UNKNOWN");
            assert_eq!(app.foley_loop_status_label("f1"), "UNKNOWN");

            // Requests still work and are shown, each for its own deck or row.
            app.toggle_foley_loop("f1");
            tick_at(app, 10_250);
            assert_labels(app, "UNKNOWN", "Play", "1 PLAYING");
            assert_eq!(app.foley_loop_status_label("f1"), "PLAYING LOOP");
            assert_eq!(app.foley_loop_status_label("f2"), "UNKNOWN");
            app.toggle_foley_loop("f1");
            tick_at(app, 10_500);
            assert_labels(app, "UNKNOWN", "Play", "UNKNOWN");
            assert_eq!(app.foley_loop_status_label("f1"), "STOPPED LOOP");
            app.bgm_switch_track("b");
            tick_at(app, 10_750);
            assert_labels(app, "PLAYING", "Stop", "UNKNOWN");
            assert_eq!(app.playback_unavailable_notice(), Some(NOTICE));

            // A newer player takes over, and an older one comes back.
            daemon.answer(snapshot(true, None, &["f2"]));
            tick_at(app, 11_000);
            assert_labels(app, "STOPPED", "Play", "1 PLAYING");
            assert_eq!(app.playback_unavailable_notice(), None);
            daemon.answer_as_old_player();
            tick_at(app, 11_250);
            assert_labels(app, "UNKNOWN", "Play", "UNKNOWN");
        })
        .unwrap();

    // The player went away.
    daemon.answer(snapshot(true, PLAYING_A, &[]));
    window
        .update(&mut vcx, |app, _, _| {
            tick_at(app, 11_500);
            assert_labels(app, "PLAYING", "Stop", "STOPPED");
            drop(daemon);
            for now_ms in (11_750..).step_by(250) {
                tick_at(app, now_ms);
                if app.bgm_deck_status_label() == "PLAYER STOPPED" {
                    break;
                }
                assert!(now_ms < 60_000, "{:?}", labels(app));
                sleep(Duration::from_millis(50));
            }
        })
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0238_disabled_deck_shows_stopped(cx: &mut TestAppContext) {
    let dir = temp_dir();
    let mut cfg = write_config(&dir, &[]);
    for input in &mut cfg.inputs {
        input.enabled = false;
    }
    deck_support::save_files(&dir.join("config.toml"), &cfg);
    let daemon = FakeDaemon::start(&dir, cfg, None);
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        assert_labels(app, "STOPPED", "Play", "STOPPED");
        assert_eq!(app.foley_loop_status_label("f1"), "STOPPED LOOP");
    });
    drop(daemon);
    let _ = fs::remove_dir_all(&dir);
}
