#![cfg(not(target_arch = "wasm32"))]

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

use gpui::{AppContext, TestAppContext};
use voxid::engine::RuntimeMode;
use voxid::io::OsOutputMuteBackend;
use voxid::ui_state::AudioEngineStatus;
use voxid_gui::app::VoxidApp;
use voxid_gui::state_actions::{StateAction, reduce};
use voxid_gui::tray::{
    DaemonLifecycleState, TRAY_LABEL_HIDE_WINDOW, TRAY_LABEL_SHOW_WINDOW, TrayAction, TrayBackend,
    TrayDispatchOutcome, TrayIconState, TrayMenuSnapshot, TrayStatusInputs,
    build_tray_menu_snapshot, format_tray_header, rasterize_tray_icon_rgba,
    write_tray_snapshot_bundle,
};

fn base_status() -> AudioEngineStatus {
    AudioEngineStatus {
        running: true,
        sample_rate_hz: 48_000,
        block_size_frames: 64,
        estimated_latency_ms: 3.2,
        latency_metrics: voxid::ui_state::DeviceLatencyMetrics::default(),
        clock_mode: voxid::ui_state::IoClockMode::default(),
        howling_mode: voxid::config::HowlingProtectionMode::default(),
        howling_tripped: false,
        current_attenuation_db: 0.0,
        recording_active: false,
        recording_elapsed_ms: 0,
        recording_dropped_frames: 0,
        recording_output_path: None,
        config_revision: 0,
    }
}

#[derive(Default)]
struct MockTrayBackend {
    queue: VecDeque<TrayAction>,
    snapshots: Vec<TrayMenuSnapshot>,
}

impl MockTrayBackend {
    fn push_action(&mut self, action: TrayAction) {
        self.queue.push_back(action);
    }

    fn last_snapshot(&self) -> Option<&TrayMenuSnapshot> {
        self.snapshots.last()
    }
}

impl TrayBackend for MockTrayBackend {
    fn apply_snapshot(&mut self, snapshot: &TrayMenuSnapshot) {
        self.snapshots.push(snapshot.clone());
    }

    fn try_recv_action(&mut self) -> Option<TrayAction> {
        self.queue.pop_front()
    }
}

#[derive(Clone)]
struct MockOsMuteBackend {
    state: Arc<Mutex<MockOsMuteState>>,
}

struct MockOsMuteState {
    muted: bool,
    set_calls: Vec<bool>,
}

impl MockOsMuteBackend {
    fn new(initial_muted: bool) -> (Self, Arc<Mutex<MockOsMuteState>>) {
        let state = Arc::new(Mutex::new(MockOsMuteState {
            muted: initial_muted,
            set_calls: Vec::new(),
        }));
        (
            Self {
                state: Arc::clone(&state),
            },
            state,
        )
    }
}

impl OsOutputMuteBackend for MockOsMuteBackend {
    fn default_output_uid(&self) -> Option<String> {
        Some("mock-speaker".to_string())
    }

    fn is_mute_settable(&self, uid: &str) -> bool {
        uid == "mock-speaker"
    }

    fn get_mute(&self, _uid: &str) -> Result<bool, String> {
        Ok(self.state.lock().unwrap().muted)
    }

    fn set_mute(&self, _uid: &str, muted: bool) -> Result<(), String> {
        let mut guard = self.state.lock().unwrap();
        guard.muted = muted;
        guard.set_calls.push(muted);
        Ok(())
    }
}

#[test]
fn adr0164_i1_a1_tray_state_precedence() {
    let running = base_status();
    let mut stopped = base_status();
    stopped.running = false;
    let mut recording = base_status();
    recording.recording_active = true;

    const RUNNING: DaemonLifecycleState = DaemonLifecycleState::Running { pid: Some(1234) };
    const DISCONNECTED: DaemonLifecycleState = DaemonLifecycleState::Disconnected;

    fn make<'a>(
        daemon_connected: bool,
        status: Option<&'a AudioEngineStatus>,
        degraded: bool,
        master_bypass: bool,
    ) -> TrayStatusInputs<'a> {
        TrayStatusInputs {
            daemon_connected,
            daemon_lifecycle: if daemon_connected {
                &RUNNING
            } else {
                &DISCONNECTED
            },
            degraded,
            master_bypass,
            os_muted: false,
            window_visible: true,
            tray_resident: false,
            runtime_mode: RuntimeMode::AttachedClient,
            status,
            cpu_usage_pct: Some(2.5),
        }
    }

    // Disconnected overrides everything else.
    assert_eq!(
        TrayIconState::from_inputs(make(false, Some(&recording), true, true)),
        TrayIconState::Disconnected
    );
    assert_eq!(
        TrayIconState::from_inputs(make(true, None, true, true)),
        TrayIconState::Disconnected
    );
    assert_eq!(
        TrayIconState::from_inputs(make(true, Some(&stopped), true, true)),
        TrayIconState::Disconnected
    );

    // Exhaustive check over (degraded, recording, master_bypass) when connected & running.
    for degraded in [false, true] {
        for rec in [false, true] {
            for bypass in [false, true] {
                let mut st = base_status();
                st.recording_active = rec;
                let expected = if degraded {
                    TrayIconState::Degraded
                } else if rec {
                    TrayIconState::Recording
                } else if bypass {
                    TrayIconState::MasterBypassed
                } else {
                    TrayIconState::Active
                };
                let actual = TrayIconState::from_inputs(make(true, Some(&st), degraded, bypass));
                assert_eq!(
                    actual, expected,
                    "degraded={degraded} rec={rec} bypass={bypass}"
                );
            }
        }
    }

    // Header head word agrees with Disconnected and Active.
    let disconnected_snap = build_tray_menu_snapshot(make(false, Some(&recording), true, true));
    assert_eq!(disconnected_snap.icon_state, TrayIconState::Disconnected);
    assert!(disconnected_snap.header_label.starts_with("DISCONNECTED"));

    let active_snap = build_tray_menu_snapshot(make(true, Some(&running), false, false));
    assert_eq!(active_snap.icon_state, TrayIconState::Active);
    assert!(active_snap.header_label.starts_with("ACTIVE"));
}

#[test]
fn adr0164_i2_a1_all_tray_svgs_valid_and_template_distinguishable() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut paths = HashSet::new();
    let mut template_alphas: Vec<(TrayIconState, Vec<u8>)> = Vec::new();

    for state in TrayIconState::ALL {
        let rel = state.asset_rel_path();
        assert!(paths.insert(rel), "duplicate asset path {rel}");
        let disk_path = repo_root.join(rel);
        assert!(
            disk_path.is_file(),
            "missing SVG asset {}",
            disk_path.display()
        );

        let svg_text = std::str::from_utf8(state.svg_bytes()).expect("tray SVG must be UTF-8");
        assert!(svg_text.contains("<svg"), "{state:?} missing <svg");
        assert!(svg_text.contains("viewBox="), "{state:?} missing viewBox=");

        let tpl = rasterize_tray_icon_rgba(state, 32, true).expect("template rasterize");
        assert_eq!(tpl.len(), 32 * 32 * 4);
        let mut alphas = Vec::with_capacity(32 * 32);
        for px in tpl.as_chunks::<4>().0 {
            assert_eq!(
                &px[..3],
                &[0, 0, 0],
                "{state:?} template mode must zero RGB channels"
            );
            alphas.push(px[3]);
        }
        assert!(
            alphas.iter().any(|&a| a > 0),
            "{state:?} template rasterization must contain visible pixels"
        );
        template_alphas.push((state, alphas));

        let color = rasterize_tray_icon_rgba(state, 32, false).expect("color rasterize");
        assert_eq!(color.len(), 32 * 32 * 4);
        let rgb = state.tint_color_rgb();
        let expected_rgb = [
            ((rgb >> 16) & 0xff) as u8,
            ((rgb >> 8) & 0xff) as u8,
            (rgb & 0xff) as u8,
        ];
        for px in color.as_chunks::<4>().0 {
            if px[3] > 0 {
                assert_eq!(&px[..3], &expected_rgb, "{state:?} tint mismatch");
            }
        }
    }
    assert_eq!(paths.len(), 5);

    // Every pair among the 5 states (10 pairs) must differ in template alpha silhouette.
    let mut pair_count = 0usize;
    for i in 0..template_alphas.len() {
        for j in (i + 1)..template_alphas.len() {
            let (si, ai) = &template_alphas[i];
            let (sj, aj) = &template_alphas[j];
            let diff_pixels = ai.iter().zip(aj.iter()).filter(|(a, b)| a != b).count();
            assert!(
                diff_pixels >= 1,
                "{si:?} and {sj:?} template alpha silhouettes are identical"
            );
            pair_count += 1;
        }
    }
    assert_eq!(pair_count, 10);

    // Write deterministic snapshot bundle (contact sheet PNG, per-state PNGs, menu text table).
    let out_dir = repo_root.join("target/tray-snapshots");
    let written = write_tray_snapshot_bundle(&out_dir).expect("write tray snapshot bundle");
    assert!(out_dir.join("tray-contact-sheet.png").is_file());
    assert!(out_dir.join("tray-menu-snapshots.txt").is_file());
    assert!(
        written.len() >= 27,
        "expected >= 27 artifacts, got {}",
        written.len()
    );
}

#[test]
fn adr0164_i3_a1_format_tray_header_boundaries() {
    let none_nan = format_tray_header(TrayIconState::Disconnected, None, Some(f32::NAN));
    assert_eq!(none_nan, "DISCONNECTED | -- kHz | --f | -- ms");
    assert!(!none_nan.contains("NaN"));
    assert!(!none_nan.contains("CPU"));

    let mut zero_sr = base_status();
    zero_sr.sample_rate_hz = 0;
    let zero_inf = format_tray_header(TrayIconState::Active, Some(&zero_sr), Some(f32::INFINITY));
    assert_eq!(zero_inf, "ACTIVE | -- kHz | 64f | 3.2 ms");
    assert!(!zero_inf.contains("inf"));
    assert!(!zero_inf.contains("CPU"));

    let mut sr_44100 = base_status();
    sr_44100.sample_rate_hz = 44_100;
    let header_44100 = format_tray_header(TrayIconState::Active, Some(&sr_44100), Some(2.54));
    assert_eq!(header_44100, "ACTIVE | 44.1 kHz | 64f | 3.2 ms | CPU 2.5%");

    let header_48000 = format_tray_header(
        TrayIconState::MasterBypassed,
        Some(&base_status()),
        Some(2.54),
    );
    assert_eq!(header_48000, "BYPASSED | 48 kHz | 64f | 3.2 ms | CPU 2.5%");

    let header_rec = format_tray_header(TrayIconState::Recording, Some(&base_status()), None);
    assert_eq!(header_rec, "RECORDING | 48 kHz | 64f | 3.2 ms");

    let header_deg = format_tray_header(
        TrayIconState::Degraded,
        Some(&base_status()),
        Some(f32::NEG_INFINITY),
    );
    assert_eq!(header_deg, "DEGRADED | 48 kHz | 64f | 3.2 ms");
}

#[gpui::test]
fn adr0164_i4_a2_bidirectional_bypass_and_os_mute_sync(cx: &mut TestAppContext) {
    // Verify StateAction::SetMasterBypass exists and passes pure reducer without panicking.
    let cfg = voxid::config::VoxidConfig::default();
    let reduced = reduce(&cfg, StateAction::SetMasterBypass { bypass: true }).unwrap();
    assert_eq!(reduced, cfg.normalized());

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir =
        std::path::PathBuf::from("/tmp").join(format!("vx164-i4-{}-{nanos}", std::process::id()));
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&rt_dir).unwrap();
    voxid::fs::save_config(&cfg_path, &cfg).unwrap();

    let app = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, rt_dir));
    let (mock_mute, mute_state) = MockOsMuteBackend::new(false);
    let mut tray = MockTrayBackend::default();

    app.update(cx, |this, _| {
        this.set_os_output_mute_backend_for_test(Box::new(mock_mute));
        this.state.audio_status = base_status();
        this.sync_tray_backend(&mut tray);
        let init = tray.last_snapshot().unwrap();
        assert!(!init.master_bypass_checked);
        assert!(!init.os_mute_checked);
        assert_eq!(init.window_toggle_label, TRAY_LABEL_HIDE_WINDOW);

        // 1. Toggle Master Bypass from tray -> GUI state & snapshot match.
        tray.push_action(TrayAction::ToggleMasterBypass);
        this.poll_tray_backend(&mut tray);
        assert!(this.state.master_bypass);
        assert!(tray.last_snapshot().unwrap().master_bypass_checked);

        // 2. Toggle Master Bypass from GUI top-bar path -> tray snapshot syncs back.
        this.apply_master_bypass();
        this.sync_tray_backend(&mut tray);
        assert!(!this.state.master_bypass);
        assert!(!tray.last_snapshot().unwrap().master_bypass_checked);

        // 3. Toggle OS Mute from tray -> GUI state & backend match.
        tray.push_action(TrayAction::ToggleOsMute);
        this.poll_tray_backend(&mut tray);
        assert!(this.os_output_mute_presentation().1);
        assert!(tray.last_snapshot().unwrap().os_mute_checked);
        assert!(mute_state.lock().unwrap().muted);

        // 4. Toggle OS Mute from GUI -> tray snapshot syncs back.
        this.toggle_os_output_mute();
        this.sync_tray_backend(&mut tray);
        assert!(!this.os_output_mute_presentation().1);
        assert!(!tray.last_snapshot().unwrap().os_mute_checked);
        assert!(!mute_state.lock().unwrap().muted);

        // 5. Toggle window visibility from tray updates label.
        tray.push_action(TrayAction::ToggleWindowVisibility);
        let outcomes = this.poll_tray_backend(&mut tray);
        assert_eq!(outcomes, vec![TrayDispatchOutcome::SetWindowVisible(false)]);
        assert_eq!(
            tray.last_snapshot().unwrap().window_toggle_label,
            TRAY_LABEL_SHOW_WINDOW
        );
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[gpui::test]
fn adr0164_i5_a2_quit_modes_and_restore_os_mute(cx: &mut TestAppContext) {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
    use voxid::engine::{
        AudioEngineRuntime, EngineCommand, IpcRequest, IpcResponse, IpcServer, RuntimeLock,
        commit_config_on_runtime, negotiate_hello_response, socket_file_path,
    };
    use voxid::fs as vfs;

    // Pure snapshot check for AttachedClient vs EmbeddedInGui.
    let st = base_status();
    let attached_snap = build_tray_menu_snapshot(TrayStatusInputs {
        daemon_connected: true,
        daemon_lifecycle: &DaemonLifecycleState::Running { pid: Some(1234) },
        degraded: false,
        master_bypass: false,
        os_muted: false,
        window_visible: true,
        tray_resident: false,
        runtime_mode: RuntimeMode::AttachedClient,
        status: Some(&st),
        cpu_usage_pct: Some(1.0),
    });
    assert!(attached_snap.quit_gui_enabled);

    let embedded_snap = build_tray_menu_snapshot(TrayStatusInputs {
        daemon_connected: true,
        daemon_lifecycle: &DaemonLifecycleState::Embedded,
        degraded: false,
        master_bypass: false,
        os_muted: false,
        window_visible: true,
        tray_resident: false,
        runtime_mode: RuntimeMode::EmbeddedInGui,
        status: Some(&st),
        cpu_usage_pct: Some(1.0),
    });
    assert!(!embedded_snap.quit_gui_enabled);

    let disconnected_attached_snap = build_tray_menu_snapshot(TrayStatusInputs {
        daemon_connected: false,
        daemon_lifecycle: &DaemonLifecycleState::Disconnected,
        degraded: false,
        master_bypass: false,
        os_muted: false,
        window_visible: true,
        tray_resident: false,
        runtime_mode: RuntimeMode::AttachedClient,
        status: Some(&st),
        cpu_usage_pct: Some(1.0),
    });
    assert!(!disconnected_attached_snap.quit_gui_enabled);

    // Integration check with a mock resident daemon:
    // - SetMasterBypass forwards EngineCommand::SetMasterBypass(true)
    // - QuitGuiKeepDaemon does NOT send IpcRequest::Shutdown
    // - StopEngineAndQuit restores OS mute AND sends IpcRequest::Shutdown
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from("/tmp").join(format!("vx164-{}-{nanos}", std::process::id()));
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&rt_dir).unwrap();

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("out", "Stream"));
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let lock = RuntimeLock::acquire(&rt_dir).expect("acquire lock");
    let sock_path = socket_file_path(&rt_dir);
    let server = IpcServer::bind(&sock_path).expect("bind server");
    let runtime = Arc::new(Mutex::new(
        AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap(),
    ));
    let rt_srv = Arc::clone(&runtime);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let shutdown_count = Arc::new(AtomicUsize::new(0));
    let shutdown_srv = Arc::clone(&shutdown_count);
    let bypass_events = Arc::new(Mutex::new(Vec::<bool>::new()));
    let bypass_srv = Arc::clone(&bypass_events);

    let handle = std::thread::spawn(move || {
        let _keep_lock = lock;
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| {
                let mut rt = rt_srv.lock().unwrap();
                match req {
                    IpcRequest::Hello { protocol_version } => {
                        negotiate_hello_response(protocol_version, None, rt.config_revision())
                    }
                    IpcRequest::Status => IpcResponse::Status(rt.status()),
                    IpcRequest::GetConfig => IpcResponse::Config(rt.config().clone()),
                    IpcRequest::CommitConfig { config } => {
                        match commit_config_on_runtime(&mut rt, *config, None) {
                            Ok(_) => IpcResponse::Config(rt.config().clone()),
                            Err(err) => IpcResponse::Error {
                                code: "commit_failed".to_string(),
                                message: err.to_string(),
                            },
                        }
                    }
                    IpcRequest::SendCommand(cmd) => {
                        if let EngineCommand::SetMasterBypass(b) = cmd {
                            bypass_srv.lock().unwrap().push(b);
                        }
                        let _ = rt.send_command(cmd);
                        IpcResponse::Ok
                    }
                    IpcRequest::Shutdown => {
                        shutdown_srv.fetch_add(1, Ordering::SeqCst);
                        IpcResponse::Ok
                    }
                    _ => IpcResponse::Ok,
                }
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    // Case A: QuitGuiKeepDaemon detaches without sending Shutdown.
    let cfg_a = cfg_path.clone();
    let rt_a = rt_dir.clone();
    let app_a = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_a, rt_a));
    app_a.update(cx, |this, _| {
        assert_eq!(
            this.bridge_for_test().unwrap().mode(),
            RuntimeMode::AttachedClient
        );
        assert!(this.tray_menu_snapshot().quit_gui_enabled);

        assert_eq!(
            this.dispatch_tray_action(TrayAction::ToggleMasterBypass),
            TrayDispatchOutcome::None
        );
        assert!(this.state.master_bypass);

        assert_eq!(
            this.dispatch_tray_action(TrayAction::QuitGuiKeepDaemon),
            TrayDispatchOutcome::QuitGuiKeepDaemon
        );
    });
    assert_eq!(bypass_events.lock().unwrap().as_slice(), &[true]);
    assert_eq!(shutdown_count.load(Ordering::SeqCst), 0);

    // Case B: StopEngineAndQuit restores OS mute and sends Shutdown.
    let cfg_b = cfg_path.clone();
    let rt_b = rt_dir.clone();
    let app_b = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_b, rt_b));
    let (mock_mute, mute_state) = MockOsMuteBackend::new(false);
    app_b.update(cx, |this, _| {
        this.set_os_output_mute_backend_for_test(Box::new(mock_mute));
        assert_eq!(
            this.dispatch_tray_action(TrayAction::ToggleOsMute),
            TrayDispatchOutcome::None
        );
        assert!(mute_state.lock().unwrap().muted);

        assert_eq!(
            this.dispatch_tray_action(TrayAction::StopEngineAndQuit),
            TrayDispatchOutcome::StopEngineAndQuit
        );
    });
    assert!(
        !mute_state.lock().unwrap().muted,
        "StopEngineAndQuit must restore OS mute to its previous state"
    );
    assert_eq!(shutdown_count.load(Ordering::SeqCst), 1);

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir);
}
