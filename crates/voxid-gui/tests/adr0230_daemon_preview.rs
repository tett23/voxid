//! GUI integration tests for root ADR 0230: the `Assets` tab and the foley waveform editor
//! preview audio through the daemon over IPC.
//!
//! Tests with a real daemon run it on a thread of this process without a monitor device, so
//! the timer drives the graph and no sound reaches a device. Tests that need fixed answers
//! use [`FakeDaemon`].

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, TestAppContext};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{AudioAssetCategory, InputDevice, OutputDevice, VoxidConfig};
use voxid::engine::audio_edit::{FoleyEqPreset, FrameRange, encode_wav_f32_stereo};
use voxid::engine::{
    AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, PersistentIpcClient, PreviewPhase,
    PreviewSnapshot, RuntimeMode, engine_endpoint, negotiate_hello_response,
};
use voxid::file_source::{AudioFileDecoder, DecodedAudioClip, SymphoniaAudioDecoder};
use voxid::fs::save_config;
use voxid::mixer::StereoFrame;
use voxid_gui::app::lifecycle::ENGINE_IO_PUMP_INTERVAL_MS;
use voxid_gui::app::{VoxidApp, WaveformEditorSession};
use voxid_gui::bridge::{PREVIEW_POLL_INTERVAL, preview_playhead_frames};

const RATE: usize = 48_000;
const MONITOR_HINT: &str =
    "モニターの出力先が使えないため、試聴の音は聞こえません。モニターのデバイスを確かめてください";
const RESTART_HINT: &str =
    "デーモンが古いため試聴できません。トレイの Restart Daemon でデーモンを再起動してください";

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Directory that holds `config.toml` and is also the runtime directory. The name is short
/// because the socket path has a length limit.
fn temp_dir() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v230-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_config(dir: &Path) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main Out"));
    save_config(&dir.join("config.toml"), &cfg).unwrap();
    cfg.normalized()
}

fn new_app(cx: &mut TestAppContext, dir: &Path) -> Entity<VoxidApp> {
    let (cfg_path, runtime_dir) = (dir.join("config.toml"), dir.to_path_buf());
    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, runtime_dir));
    cx.run_until_parked();
    app.update(cx, |this, _| {
        assert!(this.bridge().is_some(), "attached: {:?}", this.last_error);
        this.last_error = None;
    });
    app
}

fn asset(dir: &Path, id: &str, frames: usize) -> AudioAssetEntry {
    let path = dir.join(format!("{id}.wav"));
    if frames > 0 {
        let samples = vec![[0.25_f32, -0.25]; frames];
        fs::write(&path, encode_wav_f32_stereo(&samples, RATE as u32).unwrap()).unwrap();
    }
    AudioAssetEntry {
        id: id.to_string(),
        name: format!("{id}.wav"),
        path: path.to_string_lossy().into_owned(),
        category: AudioAssetCategory::Sfx,
        is_manual: false,
    }
}

fn open_editor(app: &mut VoxidApp, frames: usize) {
    let samples: Vec<StereoFrame> = (0..frames)
        .map(|n| {
            let v = (n as f32 * 0.05).sin() * 0.5;
            [v, -v]
        })
        .collect();
    let clip = DecodedAudioClip {
        sample_rate_hz: RATE as u32,
        frames: Arc::from(samples),
    };
    app.ui
        .open_overlay(voxid_gui::app::OverlayState::FoleyEditor(Box::new(
            WaveformEditorSession::from_clip(
                PathBuf::from("/nonexistent/edit.wav"),
                "edit.wav".to_string(),
                clip,
            ),
        )))
        .unwrap();
}

fn editor_playing(app: &VoxidApp) -> bool {
    app.ui.foley_editor().unwrap().preview_playing
}

fn cursor(app: &VoxidApp) -> u64 {
    app.bridge().unwrap().foley_preview_cursor_frames()
}

/// Repeats the engine IO pump until `done`, as the pump timer does.
fn pump_until(app: &mut VoxidApp, what: &str, done: impl Fn(&VoxidApp) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        app.pump_engine_io();
        if done(app) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out: {what}; last_error={:?}",
            app.last_error
        );
        sleep(Duration::from_millis(5));
    }
}

fn temp_wavs(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir.join("preview")).map_or_else(
        |_| Vec::new(),
        |entries| entries.map(|e| e.unwrap().path()).collect(),
    )
}

fn wait_for_no_temp_wavs(dir: &Path) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !temp_wavs(dir).is_empty() {
        assert!(Instant::now() < deadline, "left: {:?}", temp_wavs(dir));
        sleep(Duration::from_millis(5));
    }
}

fn daemon_state(app: &VoxidApp) -> (u64, VoxidConfig) {
    let bridge = app.bridge().unwrap();
    let IpcResponse::Status(status) = bridge.send_ipc_request_for_test(IpcRequest::Status) else {
        panic!("status");
    };
    (
        status.config_revision,
        bridge.runtime_config_for_test().unwrap(),
    )
}

/// Config and revision of the daemon and the GUI, and the text of `config.toml` (`I1`).
fn config_state(app: &VoxidApp, dir: &Path) -> impl PartialEq + std::fmt::Debug + use<> {
    let bridge = app.bridge().unwrap();
    (
        daemon_state(app),
        bridge.config().clone(),
        bridge.config_revision(),
        app.desired_config.clone(),
        app.state.channels.len(),
        fs::read_to_string(dir.join("config.toml")).unwrap(),
    )
}

type PreviewReply = Box<dyn FnMut(&IpcRequest) -> IpcResponse + Send>;

/// Daemon that answers `Preview*` requests with `reply` and records them.
struct FakeDaemon {
    requests: Arc<Mutex<Vec<IpcRequest>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeDaemon {
    fn start(dir: &Path, cfg: VoxidConfig, mut reply: PreviewReply) -> Self {
        let server = IpcServer::bind(engine_endpoint(dir)).unwrap();
        let status = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
            .unwrap()
            .status();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let (requests, stop) = (Arc::clone(&requests), Arc::clone(&stop));
            move || {
                while !stop.load(Ordering::Relaxed) {
                    let _ = server.poll(|req| match req {
                        IpcRequest::Hello { protocol_version } => {
                            negotiate_hello_response(protocol_version, None, 0)
                        }
                        IpcRequest::Status => IpcResponse::Status(status.clone()),
                        IpcRequest::GetConfig => IpcResponse::Config(cfg.clone()),
                        IpcRequest::PreviewPlay { .. }
                        | IpcRequest::PreviewStop { .. }
                        | IpcRequest::PreviewStatus { .. } => {
                            requests.lock().unwrap().push(req.clone());
                            reply(&req)
                        }
                        _ => IpcResponse::Error {
                            code: "invalid_request".to_string(),
                            message: "not supported by the fake daemon".to_string(),
                        },
                    });
                    sleep(Duration::from_millis(1));
                }
            }
        });
        Self {
            requests,
            stop,
            thread: Some(thread),
        }
    }

    fn requests(&self) -> Vec<IpcRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn status_count(&self) -> usize {
        self.requests()
            .iter()
            .filter(|r| matches!(r, IpcRequest::PreviewStatus { .. }))
            .count()
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

fn snapshot(phase: PreviewPhase) -> PreviewSnapshot {
    PreviewSnapshot {
        preview_id: 7,
        phase,
        cursor_frames: 0,
        total_frames: 1_000,
        monitor_audible: true,
        error: None,
    }
}

fn always(phase: PreviewPhase) -> PreviewReply {
    Box::new(move |_| IpcResponse::Preview(snapshot(phase)))
}

#[gpui::test]
fn adr0230_i1_asset_preview_play_switch_stop_keeps_config(cx: &mut TestAppContext) {
    let dir = temp_dir();
    write_config(&dir);
    let app = new_app(cx, &dir);
    let (a, b) = (asset(&dir, "a", RATE * 30), asset(&dir, "b", RATE * 30));
    let missing = asset(&dir, "missing", 0);
    app.update(cx, |this, _| {
        let before = config_state(this, &dir);

        this.toggle_asset_preview(&a);
        assert_eq!(this.assets().previewing(), Some("a"));
        pump_until(this, "a plays", |this| cursor(this) > 0);
        assert_eq!(config_state(this, &dir), before);

        this.toggle_asset_preview(&b);
        assert_eq!(this.assets().previewing(), Some("b"));
        assert_eq!(cursor(this), 0, "b starts from its beginning");
        pump_until(this, "b plays", |this| cursor(this) > 0);
        assert_eq!(config_state(this, &dir), before);

        this.last_error = None;
        this.toggle_asset_preview(&b);
        assert_eq!(this.assets().previewing(), None);
        assert_eq!(this.last_error, None);
        assert!(!this.bridge().unwrap().is_foley_preview_playing());

        this.toggle_asset_preview(&missing);
        pump_until(this, "missing file fails", |this| {
            this.assets().previewing().is_none()
        });
        let error = this.last_error.clone().unwrap();
        assert!(error.contains("missing.wav"), "{error}");
        assert_eq!(config_state(this, &dir), before);

        // The unsaved edit of the waveform editor uses the same path and also keeps the config.
        open_editor(this, RATE * 30);
        this.toggle_foley_editor_preview();
        pump_until(this, "editor plays", |this| cursor(this) > 0);
        assert!(editor_playing(this));
        this.toggle_foley_editor_preview();
        assert!(!editor_playing(this));
        assert_eq!(config_state(this, &dir), before);
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0230_i3_i4_two_bridges_share_one_preview(cx: &mut TestAppContext) {
    let dir = temp_dir();
    write_config(&dir);
    let app = new_app(cx, &dir);
    let (a, b) = (asset(&dir, "a", RATE * 30), asset(&dir, "b", RATE * 30));
    let mut other = PersistentIpcClient::new(engine_endpoint(&dir));
    let mut ask = |req: IpcRequest| match other.send(&req).unwrap() {
        IpcResponse::Preview(snapshot) => snapshot,
        resp => panic!("{resp:?}"),
    };
    app.update(cx, |this, _| {
        this.toggle_asset_preview(&a);
        pump_until(this, "a plays", |this| cursor(this) > 0);

        // The other client takes over; the GUI returns to `Play` without an error.
        let second = ask(IpcRequest::PreviewPlay {
            path: b.path.clone(),
        });
        assert_eq!(second.phase, PreviewPhase::Loading);
        this.last_error = None;
        pump_until(this, "the GUI learns about the takeover", |this| {
            this.assets().previewing().is_none()
        });
        assert_eq!(this.last_error, None);

        // A stop from the replaced client does not reach the new preview.
        this.toggle_asset_preview(&a);
        let third = ask(IpcRequest::PreviewPlay {
            path: b.path.clone(),
        });
        this.toggle_asset_preview(&a);
        assert_eq!(this.assets().previewing(), None);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let now = ask(IpcRequest::PreviewStatus {
                preview_id: third.preview_id,
            });
            if now.phase == PreviewPhase::Playing && now.cursor_frames > 0 {
                break;
            }
            assert!(
                matches!(now.phase, PreviewPhase::Loading | PreviewPhase::Playing),
                "{now:?}"
            );
            assert!(Instant::now() < deadline);
            sleep(Duration::from_millis(5));
        }
        assert_eq!(
            ask(IpcRequest::PreviewStatus {
                preview_id: second.preview_id
            })
            .phase,
            PreviewPhase::Stopped
        );
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0230_i7_asset_preview_returns_to_play_after_end(cx: &mut TestAppContext) {
    let dir = temp_dir();
    write_config(&dir);
    let app = new_app(cx, &dir);
    let short = asset(&dir, "short", RATE / 5);
    app.update(cx, |this, _| {
        let started = Instant::now();
        this.toggle_asset_preview(&short);
        this.last_error = None;
        pump_until(this, "the preview ends", |this| {
            this.assets().previewing().is_none()
        });
        assert!(started.elapsed() >= Duration::from_millis(150), "played");
        assert_eq!(this.last_error, None);
        assert!(this.tick_ui(), "the `Play` label is redrawn");

        // The same asset plays again after its end.
        this.toggle_asset_preview(&short);
        assert_eq!(this.assets().previewing(), Some("short"));
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0230_i10_no_preview_requests_while_idle(cx: &mut TestAppContext) {
    let dir = temp_dir();
    let cfg = write_config(&dir);
    let fake = FakeDaemon::start(&dir, cfg, always(PreviewPhase::Playing));
    let app = new_app(cx, &dir);
    let a = asset(&dir, "a", 0);
    // Runs the real pump timer on virtual time while real time passes.
    let run = |cx: &mut TestAppContext, real: Duration| {
        let until = Instant::now() + real;
        while Instant::now() < until {
            cx.executor()
                .advance_clock(Duration::from_millis(ENGINE_IO_PUMP_INTERVAL_MS));
            cx.run_until_parked();
            sleep(Duration::from_millis(5));
        }
    };

    run(cx, PREVIEW_POLL_INTERVAL * 3);
    app.update(cx, |this, _| {
        this.bridge_mut().unwrap().stop_foley_preview().unwrap();
    });
    assert_eq!(fake.requests(), []);

    for visible in [true, false] {
        let before = fake.status_count();
        app.update(cx, |this, _| {
            if visible {
                this.resident_mut_for_test().show();
            } else {
                this.resident_mut_for_test().hide();
            }
            this.toggle_asset_preview(&a);
        });
        let started = Instant::now();
        run(cx, PREVIEW_POLL_INTERVAL * 6);
        let polls = fake.status_count() - before;
        let most = started.elapsed().as_millis() / PREVIEW_POLL_INTERVAL.as_millis();
        assert!(polls >= 2, "visible={visible}: {polls}");
        assert!(polls as u128 <= most, "visible={visible}: {polls} > {most}");
        app.update(cx, |this, _| this.toggle_asset_preview(&a));
        assert_eq!(
            fake.requests().last(),
            Some(&IpcRequest::PreviewStop { preview_id: 7 })
        );
    }

    let after_stop = fake.requests().len();
    run(cx, PREVIEW_POLL_INTERVAL * 3);
    assert_eq!(fake.requests().len(), after_stop);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0230_i2_monitor_unavailable_hint_shown_once(cx: &mut TestAppContext) {
    let dir = temp_dir();
    write_config(&dir);
    let app = new_app(cx, &dir);
    let a = asset(&dir, "a", RATE * 30);
    app.update(cx, |this, _| {
        for _ in 0..2 {
            this.toggle_asset_preview(&a);
            assert_eq!(this.last_error.as_deref(), Some(MONITOR_HINT));
            this.last_error = None;
            pump_until(this, "playback advances", |this| cursor(this) > 0);
            let started = Instant::now();
            pump_until(this, "a few more answers", |_| {
                started.elapsed() > PREVIEW_POLL_INTERVAL * 3
            });
            assert_eq!(this.last_error, None, "shown once per preview");
            assert_eq!(this.assets().previewing(), Some("a"));
            this.toggle_asset_preview(&a);
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0230_i11_foley_preview_plays_unsaved_edit_and_removes_temp_file(cx: &mut TestAppContext) {
    // Natural end with the real daemon.
    let dir = temp_dir();
    write_config(&dir);
    let app = new_app(cx, &dir);
    app.update(cx, |this, _| {
        open_editor(this, RATE / 5);
        this.toggle_foley_editor_preview();
        assert!(editor_playing(this));
        this.sync_foley_preview_state();
        assert!(editor_playing(this), "writing counts as playing");
        pump_until(this, "the file is sent and read", |this| cursor(this) > 0);
        assert!(temp_wavs(&dir).is_empty(), "removed once it plays");
        pump_until(this, "the preview ends", |this| !editor_playing(this));

        // Stopping while the file is being written: nothing plays and nothing is left.
        open_editor(this, RATE * 60);
        this.toggle_foley_editor_preview();
        this.toggle_foley_editor_preview();
        assert!(!editor_playing(this));
        assert!(!this.bridge().unwrap().is_foley_preview_playing());
    });
    wait_for_no_temp_wavs(&dir);
    drop(app);
    let _ = fs::remove_dir_all(&dir);

    // The daemon receives the selected range with the EQ applied; it stays in `Loading`.
    let dir = temp_dir();
    let cfg = write_config(&dir);
    let received = Arc::new(Mutex::new(None));
    let fake = FakeDaemon::start(
        &dir,
        cfg.clone(),
        Box::new({
            let received = Arc::clone(&received);
            move |req| {
                if let IpcRequest::PreviewPlay { path } = req {
                    let path = PathBuf::from(path);
                    let clip = SymphoniaAudioDecoder.decode_stereo_48khz(&path).unwrap();
                    *received.lock().unwrap() = Some((path, clip));
                }
                IpcResponse::Preview(snapshot(PreviewPhase::Loading))
            }
        }),
    );
    let app = new_app(cx, &dir);
    app.update(cx, |this, _| {
        open_editor(this, RATE);
        let session = this.ui.foley_editor_mut().unwrap();
        session.apply_eq_preset(FoleyEqPreset::FoleyRumbleCut);
        session.selection = Some(FrameRange {
            start: 1_000,
            end: 9_000,
        });
        let (expected, offset) = session.build_preview_clip().unwrap();
        assert_eq!((expected.frames.len(), offset), (8_000, 1_000));

        this.toggle_foley_editor_preview();
        pump_until(this, "the file is sent", |_| {
            received.lock().unwrap().is_some()
        });
        let (path, clip) = received.lock().unwrap().take().unwrap();
        assert_eq!(clip.frames, expected.frames);
        assert_eq!(temp_wavs(&dir), vec![path.clone()], "kept while `Loading`");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
        }
        this.sync_foley_preview_state();
        assert!(editor_playing(this), "`Loading` counts as playing");

        // Stop during `Loading`.
        this.toggle_foley_editor_preview();
        assert!(temp_wavs(&dir).is_empty());
        assert_eq!(
            fake.requests().last(),
            Some(&IpcRequest::PreviewStop { preview_id: 7 })
        );

        // Switching to an asset during `Loading` also removes the file.
        this.toggle_foley_editor_preview();
        pump_until(this, "the file is sent again", |_| {
            received.lock().unwrap().is_some()
        });
        assert_eq!(temp_wavs(&dir).len(), 1);
        let a = asset(&dir, "a", 16);
        this.toggle_asset_preview(&a);
        assert!(temp_wavs(&dir).is_empty());
        assert!(!editor_playing(this));
        this.toggle_asset_preview(&a);

        // Quitting while the file is being written, before the process can exit.
        this.toggle_foley_editor_preview();
        this.bridge_mut().unwrap().shutdown().unwrap();
        assert!(temp_wavs(&dir).is_empty());
    });
    drop((app, fake));
    let _ = fs::remove_dir_all(&dir);

    // `PreviewPlay` is refused.
    let dir = temp_dir();
    let fake = FakeDaemon::start(
        &dir,
        write_config(&dir),
        Box::new(|_| IpcResponse::Error {
            code: "preview_invalid_path".to_string(),
            message: "refused".to_string(),
        }),
    );
    let app = new_app(cx, &dir);
    app.update(cx, |this, _| {
        open_editor(this, 1_000);
        this.toggle_foley_editor_preview();
        pump_until(this, "the refusal arrives", |this| !editor_playing(this));
        assert_eq!(this.last_error.as_deref(), Some("refused"));
        assert!(temp_wavs(&dir).is_empty());
    });
    assert_eq!(fake.requests().len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0230_i11_unwritable_temp_dir_reports_error(cx: &mut TestAppContext) {
    let dir = temp_dir();
    let fake = FakeDaemon::start(&dir, write_config(&dir), always(PreviewPhase::Playing));
    let app = new_app(cx, &dir);
    fs::write(dir.join("preview"), b"a file, not a directory").unwrap();
    app.update(cx, |this, _| {
        open_editor(this, 1_000);
        this.toggle_foley_editor_preview();
        pump_until(this, "the write fails", |this| !editor_playing(this));
        let error = this.last_error.clone().unwrap();
        assert!(error.contains("一時ファイル"), "{error}");
    });
    assert_eq!(fake.requests(), []);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0230_i12_playhead_is_clamped_to_total_frames(cx: &mut TestAppContext) {
    let at = |phase, cursor_frames, total_frames, ms, rate| {
        let snapshot = PreviewSnapshot {
            cursor_frames,
            total_frames,
            ..snapshot(phase)
        };
        preview_playhead_frames(&snapshot, Duration::from_millis(ms), rate)
    };
    use PreviewPhase::{Ended, Failed, Loading, Playing, Stopped};
    assert_eq!(at(Playing, 100, 48_000, 0, 48_000), 100);
    assert_eq!(at(Playing, 100, 48_000, 100, 48_000), 4_900);
    assert_eq!(at(Playing, 0, 48_000, 100, 44_100), 4_410);
    assert_eq!(at(Playing, 47_999, 48_000, 1_000, 48_000), 48_000);
    assert_eq!(at(Playing, u64::MAX, 48_000, u64::MAX, u32::MAX), 48_000);
    assert_eq!(at(Playing, 0, 0, 1_000, 48_000), 0);
    for phase in [Loading, Ended, Stopped, Failed] {
        assert_eq!(at(phase, 100, 48_000, 100, 48_000), 0, "{phase:?}");
    }

    // The bridge applies the same bound while the daemon keeps answering the same cursor.
    let dir = temp_dir();
    let _fake = FakeDaemon::start(&dir, write_config(&dir), always(Playing));
    let app = new_app(cx, &dir);
    let a = asset(&dir, "a", 0);
    app.update(cx, |this, _| {
        this.toggle_asset_preview(&a);
        sleep(Duration::from_millis(50));
        assert_eq!(cursor(this), 1_000);
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0230_a1_old_daemon_shows_restart_hint(cx: &mut TestAppContext) {
    let dir = temp_dir();
    let _fake = FakeDaemon::start(
        &dir,
        write_config(&dir),
        Box::new(|_| IpcResponse::Error {
            code: "invalid_request".to_string(),
            message: "decode LegacyJsonReq: unknown variant `PreviewPlay`".to_string(),
        }),
    );
    let app = new_app(cx, &dir);
    let a = asset(&dir, "a", 0);
    app.update(cx, |this, _| {
        let before = config_state(this, &dir);
        this.toggle_asset_preview(&a);
        assert_eq!(this.assets().previewing(), None);
        assert_eq!(this.last_error.as_deref(), Some(RESTART_HINT));

        this.last_error = None;
        open_editor(this, 1_000);
        this.toggle_foley_editor_preview();
        pump_until(this, "the refusal arrives", |this| !editor_playing(this));
        assert_eq!(this.last_error.as_deref(), Some(RESTART_HINT));
        assert_eq!(config_state(this, &dir), before);
        assert!(this.bridge().unwrap().is_connected());
    });
    let _ = fs::remove_dir_all(&dir);
}
