#![cfg(not(target_arch = "wasm32"))]

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{AppContext, TestAppContext};
use voxid::diagnostics::DaemonLogPaths;
use voxid::engine::RuntimeMode;
use voxid::ui_state::AudioEngineStatus;
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::{DaemonLogOpener, GuiEngineBridge};
use voxid_gui::tray::{
    DaemonLifecycleState, TRAY_MENU_ID_OPEN_LOGS, TrayAction, TrayDispatchOutcome,
    TrayStatusInputs, build_tray_menu_snapshot, format_tray_snapshot_summary_table,
    map_menu_id_to_action,
};

fn base_status(recording_active: bool) -> AudioEngineStatus {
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
        recording_active,
        recording_elapsed_ms: 0,
        recording_dropped_frames: 0,
        recording_output_path: None,
        config_revision: 0,
    }
}

#[derive(Clone)]
struct RecordingLogOpener {
    seen: Arc<Mutex<Vec<DaemonLogPaths>>>,
    next_result: Arc<Mutex<Result<(), String>>>,
}

impl RecordingLogOpener {
    fn new(result: Result<(), String>) -> Self {
        Self {
            seen: Arc::new(Mutex::new(Vec::new())),
            next_result: Arc::new(Mutex::new(result)),
        }
    }
}

impl DaemonLogOpener for RecordingLogOpener {
    fn open_logs(&mut self, paths: &DaemonLogPaths) -> Result<(), String> {
        self.seen.lock().unwrap().push(paths.clone());
        self.next_result.lock().unwrap().clone()
    }
}

#[test]
fn adr0182_i9_a8_tray_open_logs_menu_and_enablement() {
    assert_eq!(
        map_menu_id_to_action(TRAY_MENU_ID_OPEN_LOGS),
        Some(TrayAction::OpenLogs)
    );

    let st = base_status(false);
    let modes = [
        RuntimeMode::AttachedClient,
        RuntimeMode::AttachedClient,
        RuntimeMode::WasmInProcess,
    ];
    let states = [
        DaemonLifecycleState::Running { pid: Some(123) },
        DaemonLifecycleState::Stopped,
        DaemonLifecycleState::Restarting,
        DaemonLifecycleState::Embedded,
        DaemonLifecycleState::Disconnected,
        DaemonLifecycleState::Error {
            message: "err".to_string(),
        },
    ];

    for mode in modes {
        for state in &states {
            let snap = build_tray_menu_snapshot(TrayStatusInputs {
                daemon_connected: state.is_connected(),
                daemon_lifecycle: state,
                degraded: false,
                master_bypass: false,
                os_muted: false,
                window_visible: true,
                tray_resident: false,
                runtime_mode: mode,
                status: Some(&st),
                cpu_usage_pct: Some(2.0),
            });
            assert_eq!(
                snap.open_logs_enabled,
                mode != RuntimeMode::WasmInProcess,
                "mode={mode:?} state={state:?}"
            );
        }
    }

    let summary = format_tray_snapshot_summary_table();
    assert_eq!(summary.lines().count(), 5);
    for line in summary.lines() {
        assert!(
            line.contains("open_logs_enabled=true"),
            "missing open_logs_enabled in summary line: {line}"
        );
    }
}

#[gpui::test]
fn adr0182_i9_i10_a8_dispatch_open_logs_uses_opener_and_reports_error(cx: &mut TestAppContext) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let base_dir =
        std::env::temp_dir().join(format!("voxid-adr0182-gui-{}-{nanos}", std::process::id()));
    let rt_dir = base_dir.join("rt");
    let cfg_path = base_dir.join("config.toml");
    let custom_dir = base_dir.join("custom-logs");
    std::fs::create_dir_all(&rt_dir).unwrap();

    // 1) Bridge == Some path uses config.logging.dir and leaves last_error unchanged on Ok.
    let mut cfg = voxid::config::VoxidConfig::default();
    cfg.logging.dir = Some(custom_dir.display().to_string());
    let mut bridge = GuiEngineBridge::new_wasm(cfg).expect("wasm bridge");
    let opener = RecordingLogOpener::new(Ok(()));
    let seen = Arc::clone(&opener.seen);
    let next_result = Arc::clone(&opener.next_result);
    bridge.set_daemon_log_opener_for_test(Box::new(opener));

    let cfg1 = cfg_path.clone();
    let rt1 = rt_dir.clone();
    let view = cx.new(|cx| {
        let mut app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg1, rt1);
        app.set_bridge_for_test(bridge);
        app.state.audio_status = base_status(true); // Recording active must not block OpenLogs.
        app.last_error = Some("existing".to_string());
        app
    });

    view.update(cx, |app, _cx| {
        let outcome = app.dispatch_tray_action(TrayAction::OpenLogs);
        assert_eq!(outcome, TrayDispatchOutcome::None);
        assert_eq!(app.last_error.as_deref(), Some("existing"));
    });
    let calls = seen.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    if std::env::var_os("VOXID_LOG_DIR")
        .and_then(|v| v.into_string().ok())
        .is_none_or(|s| s.trim().is_empty())
    {
        assert_eq!(calls[0].dir, custom_dir);
    }

    // Opener error sets last_error and still returns None.
    *next_result.lock().unwrap() = Err("open failed".to_string());
    view.update(cx, |app, _cx| {
        let outcome = app.dispatch_tray_action(TrayAction::OpenLogs);
        assert_eq!(outcome, TrayDispatchOutcome::None);
        assert_eq!(app.last_error.as_deref(), Some("open failed"));
    });

    // 2) WasmInProcess default noop opener returns Err and records last_error.
    let wasm_bridge = GuiEngineBridge::new_wasm(voxid::config::VoxidConfig::default()).unwrap();
    let cfg2 = cfg_path.clone();
    let rt2 = rt_dir.clone();
    let view_wasm = cx.new(|cx| {
        let mut app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg2, rt2);
        app.set_bridge_for_test(wasm_bridge);
        app.last_error = None;
        app
    });
    view_wasm.update(cx, |app, _cx| {
        let outcome = app.dispatch_tray_action(TrayAction::OpenLogs);
        assert_eq!(outcome, TrayDispatchOutcome::None);
        assert!(app.last_error.is_some());
    });

    // 3) Bridge == None fallback uses VoxidApp::set_daemon_log_opener_for_test.
    let fallback_opener = RecordingLogOpener::new(Err("fallback error".to_string()));
    let fallback_seen = Arc::clone(&fallback_opener.seen);
    let view_none = cx.new(|cx| {
        let mut app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir);
        app.detach_bridge_for_test();
        app.set_daemon_log_opener_for_test(Box::new(fallback_opener));
        app.last_error = None;
        app
    });
    view_none.update(cx, |app, _cx| {
        let outcome = app.dispatch_tray_action(TrayAction::OpenLogs);
        assert_eq!(outcome, TrayDispatchOutcome::None);
        assert_eq!(app.last_error.as_deref(), Some("fallback error"));
    });
    assert_eq!(fallback_seen.lock().unwrap().len(), 1);

    let _ = std::fs::remove_dir_all(&base_dir);
}
