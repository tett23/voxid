//! Integration tests for ADR 0067: Async Voice Calibration & Non-Blocking UI (I1..I4, A1..A3).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use gpui::{AppContext, Modifiers, MouseButton, VisualTestContext, px, size};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, SpeakerBaseline, VoiceTuningMode, VoxidConfig,
};
use voxid::edit;
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, GraphNodeParamKey, IpcRequest, IpcResponse, IpcServer,
    RuntimeLock, RuntimeMode, socket_file_path,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::{VoiceCalibrationOutcome, VoxidApp};
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0067-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    x: f32,
    y: f32,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

fn edge_cfg(from: &str, to: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to.to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    }
}

fn vc_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 80.0),
            node_cfg("vc-1", GraphNodeKind::VoiceConversion, None, 200.0, 80.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 400.0, 80.0),
        ],
        edges: vec![edge_cfg("n-in", "vc-1"), edge_cfg("vc-1", "n-out")],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected `{selector}` to be rendered"));
    let center = bounds.center();
    vcx.simulate_mouse_move(center, None, Modifiers::default());
    vcx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
}

#[gpui::test]
async fn adr0067_i1_i3_a1_async_calibration_polls_and_applies_live(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a1-poll");
    let cfg_path = dir.join("config.toml");

    let prof =
        edit::create_voice_profile("prof-1", Some("Test Voice"), VoiceTuningMode::Manual).unwrap();
    vfs::save_profile(&cfg_path, &prof).unwrap();

    let mut cfg = vc_config();
    cfg.active_profile = Some("prof-1".to_string());
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let app = cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("rt1"))
    });

    // 1. Valid SpeakerBaseline: <500ms tick_loading=false, >=500ms tick_loading=true, send -> applies & saves.
    let (tx_ok, rx_ok) = mpsc::channel();
    app.update(cx, |this, _cx| {
        this.inject_voice_calibration_rx_for_test("vc-1".to_string(), rx_ok);
        assert!(this.is_voice_calibration_in_progress());
        assert_eq!(this.voice_calibration_node_id.as_deref(), Some("vc-1"));
        assert!(this.state.loading_tracker.active_count() >= 1);

        assert!(!this.tick_loading());
        assert!(this.is_voice_calibration_in_progress());

        std::thread::sleep(Duration::from_millis(520));
        assert!(this.tick_loading());
        assert!(this.is_voice_calibration_in_progress());

        tx_ok
            .send(VoiceCalibrationOutcome {
                node_id: "vc-1".to_string(),
                result: Ok(SpeakerBaseline {
                    f0_median_hz: 165.0,
                    f0_iqr_hz: 12.0,
                    formant_ratios: [1.0, 1.0, 1.0],
                    sample_duration_ms: 3000,
                }),
            })
            .unwrap();

        assert!(this.tick_loading());
        assert!(!this.is_voice_calibration_in_progress());
        assert_eq!(this.voice_calibration_node_id, None);
        assert_eq!(this.state.loading_tracker.active_count(), 0);
        assert_eq!(this.last_error, None);
        assert_eq!(
            this.graph_node_param_for_test("vc-1", "baseline_f0_hz"),
            Some(165.0)
        );

        let vc = this
            .active_voice_conversion_node()
            .expect("vc-1 should exist");
        assert_eq!(
            vc.params.get("voice_tuning_mode").and_then(|v| v.as_str()),
            Some("sampled")
        );
    });

    let saved_prof = vfs::load_profile(&cfg_path, "prof-1").unwrap();
    assert_eq!(saved_prof.mode, VoiceTuningMode::Sampled);
    assert_eq!(
        saved_prof.baseline.as_ref().map(|b| b.f0_median_hz),
        Some(165.0)
    );

    // 2. Err(...) outcome sets last_error and clears progress.
    let (tx_err, rx_err) = mpsc::channel();
    app.update(cx, |this, _cx| {
        this.inject_voice_calibration_rx_for_test("vc-1".to_string(), rx_err);
        tx_err
            .send(VoiceCalibrationOutcome {
                node_id: "vc-1".to_string(),
                result: Err("failed to extract voiced F0 baseline".to_string()),
            })
            .unwrap();
        assert!(this.tick_ui());
        assert!(!this.is_voice_calibration_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), 0);
        assert_eq!(
            this.last_error.as_deref(),
            Some("failed to extract voiced F0 baseline")
        );
    });

    // 3. Non-existent / deleted node_id outcome sets last_error and clears progress.
    let (tx_missing, rx_missing) = mpsc::channel();
    app.update(cx, |this, _cx| {
        this.inject_voice_calibration_rx_for_test("vc-deleted".to_string(), rx_missing);
        tx_missing
            .send(VoiceCalibrationOutcome {
                node_id: "vc-deleted".to_string(),
                result: Ok(SpeakerBaseline {
                    f0_median_hz: 180.0,
                    f0_iqr_hz: 10.0,
                    formant_ratios: [1.0, 1.0, 1.0],
                    sample_duration_ms: 3000,
                }),
            })
            .unwrap();
        assert!(this.tick_loading());
        assert!(!this.is_voice_calibration_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), 0);
        assert!(this.last_error.is_some());
    });

    // 4. Disconnected sender sets last_error and clears progress.
    let (tx_drop, rx_drop) = mpsc::channel();
    app.update(cx, |this, _cx| {
        this.inject_voice_calibration_rx_for_test("vc-1".to_string(), rx_drop);
        drop(tx_drop);
        assert!(this.tick_loading());
        assert!(!this.is_voice_calibration_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), 0);
        assert!(this.last_error.is_some());
    });

    // 5. AttachedClient mode: verify SetGraphNodeParam (BaselineF0Hz + VoiceTuningMode) and zero ReloadConfig.
    let cfg_att_path = dir.join("config-attached.toml");
    vfs::save_config(&cfg_att_path, &vc_config()).unwrap();
    let rt_dir_att = dir.join("rt-attached");
    fs::create_dir_all(&rt_dir_att).unwrap();
    let _daemon_lock = RuntimeLock::acquire(&rt_dir_att).unwrap();
    let sock_path = socket_file_path(&rt_dir_att);
    let server = IpcServer::bind(&sock_path).unwrap();
    let runtime =
        AudioEngineRuntime::new_in_process(vc_config(), RuntimeMode::HeadlessDaemon).unwrap();
    let expected_vc_idx = runtime.graph_node_index("vc-1").unwrap();
    let status = runtime.status();
    let recorded = Arc::new(Mutex::new(Vec::<IpcRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop_flag);
    let cfg_srv = vc_config();

    let handle = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| {
                recorded_srv.lock().unwrap().push(req.clone());
                match req {
                    IpcRequest::Status => IpcResponse::Status(status.clone()),
                    IpcRequest::GetConfig => IpcResponse::Config(cfg_srv.clone()),
                    _ => IpcResponse::Ok,
                }
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let mut attached = GuiEngineBridge::startup_for_test(cfg_att_path, rt_dir_att).unwrap();
    assert_eq!(attached.mode(), RuntimeMode::AttachedClient);
    recorded.lock().unwrap().clear();

    attached
        .apply_voice_conversion_calibration(
            "vc-1",
            SpeakerBaseline {
                f0_median_hz: 172.5,
                f0_iqr_hz: 11.0,
                formant_ratios: [1.0, 1.0, 1.0],
                sample_duration_ms: 3000,
            },
        )
        .unwrap();

    let reqs = {
        let mut guard = recorded.lock().unwrap();
        std::mem::take(&mut *guard)
    };
    stop_flag.store(true, Ordering::Relaxed);
    let _ = handle.join();

    assert!(
        !reqs.iter().any(|r| matches!(r, IpcRequest::ReloadConfig)),
        "ReloadConfig must not be sent during calibration apply"
    );
    let sent_params: Vec<(usize, GraphNodeParamKey, f32)> = reqs
        .iter()
        .filter_map(|r| match r {
            IpcRequest::SendCommand(EngineCommand::SetGraphNodeParam {
                node_index,
                key,
                value,
            }) => Some((*node_index, *key, *value)),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent_params,
        vec![
            (expected_vc_idx, GraphNodeParamKey::BaselineF0Hz, 172.5),
            (
                expected_vc_idx,
                GraphNodeParamKey::VoiceTuningMode,
                VoiceTuningMode::Sampled.to_param_f32(),
            ),
        ]
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0067_i1_i3_a1_real_thread_calibration_completes_nonblocking(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("a1-real");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &vc_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, window, cx| {
            this.state.center_pane_mode = CenterPaneMode::Waveform2D;
            this.state.right_pane_collapsed = false;
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    let start = Instant::now();
    click_selector(&mut vcx, "right-pane-vc-calibrate-sample");
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "click handler should return promptly, took {elapsed:?}"
    );

    // Poll until background thread finishes.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let done = window
            .update(&mut vcx, |this, _window, _cx| {
                this.tick_loading();
                !this.is_voice_calibration_in_progress()
            })
            .unwrap();
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for background calibration thread"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    window
        .read_with(&vcx, |this, _| {
            let f0 = this
                .graph_node_param_for_test("vc-1", "baseline_f0_hz")
                .unwrap_or(0.0);
            assert!(
                f0 > 100.0,
                "expected calibrated baseline_f0_hz > 100, got {f0}"
            );
            let vc = this.active_voice_conversion_node().unwrap();
            assert_eq!(
                vc.params.get("voice_tuning_mode").and_then(|v| v.as_str()),
                Some("sampled")
            );
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0067_i2_a2_reentry_guard_and_disabled_button_ui(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a2-guard");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &vc_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(1200.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, window, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = false;
            this.state.graph_selection = Some(GraphSelectionTarget::GraphNode("vc-1".to_string()));
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    let (tx, rx) = mpsc::channel();
    window
        .update(&mut vcx, |this, window, cx| {
            this.inject_voice_calibration_rx_for_test("vc-1".to_string(), rx);
            let before_count = this.state.loading_tracker.active_count();
            assert_eq!(before_count, 1);

            // Re-entry must be ignored.
            this.start_voice_calibration("vc-1".to_string());
            assert_eq!(this.state.loading_tracker.active_count(), before_count);

            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    // Right pane suppresses duplicate VC controls when VC node is selected in NodeEditor mode (ADR 0201).
    assert!(vcx.debug_bounds("right-pane-vc-editing-hint").is_some());
    assert!(vcx.debug_bounds("right-pane-vc-calibrate-sample").is_none());
    assert!(vcx.debug_bounds("inline-vc-calibrate-sample").is_some());

    click_selector(&mut vcx, "inline-vc-calibrate-sample");

    window
        .read_with(&vcx, |this, _| {
            assert!(this.is_voice_calibration_in_progress());
            assert_eq!(this.state.loading_tracker.active_count(), 1);
        })
        .unwrap();

    // Complete calibration -> buttons return to active state and can be started again.
    tx.send(VoiceCalibrationOutcome {
        node_id: "vc-1".to_string(),
        result: Ok(SpeakerBaseline {
            f0_median_hz: 165.0,
            f0_iqr_hz: 10.0,
            formant_ratios: [1.0, 1.0, 1.0],
            sample_duration_ms: 3000,
        }),
    })
    .unwrap();

    window
        .update(&mut vcx, |this, window, cx| {
            assert!(this.tick_loading());
            assert!(!this.is_voice_calibration_in_progress());
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    // Re-run via sync fallback to verify button is clickable again.
    window
        .update(&mut vcx, |this, _window, _cx| {
            this.set_sync_voice_calibration_for_test(true);
        })
        .unwrap();
    click_selector(&mut vcx, "inline-vc-calibrate-sample");
    window
        .read_with(&vcx, |this, _| {
            assert!(!this.is_voice_calibration_in_progress());
            assert!(
                this.graph_node_param_for_test("vc-1", "baseline_f0_hz")
                    .unwrap_or(0.0)
                    > 100.0
            );
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0067_i4_a3_sync_fallback_and_missing_bridge(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a3-sync");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &vc_config()).unwrap();

    let app = cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });

    app.update(cx, |this, _cx| {
        this.set_sync_voice_calibration_for_test(true);
        this.start_voice_calibration("vc-1".to_string());
        assert!(!this.is_voice_calibration_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), 0);
        assert!(
            this.graph_node_param_for_test("vc-1", "baseline_f0_hz")
                .unwrap_or(0.0)
                > 100.0
        );

        // Missing bridge: early return without starting loading_tracker.
        this.set_sync_voice_calibration_for_test(false);
        this.detach_bridge_for_test();
        this.start_voice_calibration("vc-1".to_string());
        assert!(!this.is_voice_calibration_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), 0);
    });

    let _ = fs::remove_dir_all(&dir);
}
