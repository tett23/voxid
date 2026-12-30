//! Tests for ADR 0072: 5-second trailing debounce for all edits and guaranteed flush on exit.

mod deck_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::AppContext;
use voxid::config::{
    AudioAssetCategory, AudioGraphConfig, BgmTransitionMode, ChannelGroup, EqBandConfig,
    GraphNodeConfig, GraphNodeKind, GroupKind, HowlingProtectionMode, InputDevice, InputSoloMode,
    MixerSend, NodePosition, OutputDevice, RecordingTarget, SendTap, UiLayoutConfig,
    VoiceTuningMode, VoxidConfig, WindowBoundsConfig,
};
use voxid::engine::{
    AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, RuntimeLock, RuntimeMode,
    engine_endpoint,
};
use voxid::fs as vfs;
use voxid::ui_state::{AudioEngineStatus, BusId, ChannelId, GroupId, PrePostMode, VoxidShellState};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::{GuiEngineBridge, OUTPUT_CHANNEL_ID_OFFSET, SAVE_DEBOUNCE};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from("/tmp").join(format!("vx72-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.groups.push(ChannelGroup {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        kind: GroupKind::Dca,
        member_ids: vec!["mic-1".to_string()],
        enabled: true,
        gain_db: 0.0,
        mute: false,
        solo: false,
        monitor: false,
        collapsed: false,
    });
    cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "main".to_string(),
        level_db: -6.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![GraphNodeConfig {
            id: "gain-1".to_string(),
            kind: GraphNodeKind::GainPan,
            label: Some("Gain 1".to_string()),
            device_id: None,
            enabled: true,
            bypass: false,
            position: NodePosition { x: 100.0, y: 120.0 },
            params: [("gain_db".to_string(), toml::Value::Float(0.0))]
                .into_iter()
                .collect(),
        }],
        edges: Vec::new(),
        node_groups: Vec::new(),
    });
    cfg
}

fn create_dummy_wav(path: &Path) {
    // Minimal valid 44-byte PCM WAV header with 0 samples.
    let mut data = Vec::with_capacity(44);
    data.extend_from_slice(b"RIFF");
    data.extend_from_slice(&36u32.to_le_bytes());
    data.extend_from_slice(b"WAVE");
    data.extend_from_slice(b"fmt ");
    data.extend_from_slice(&16u32.to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes()); // PCM
    data.extend_from_slice(&2u16.to_le_bytes()); // stereo
    data.extend_from_slice(&48_000u32.to_le_bytes());
    data.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
    data.extend_from_slice(&4u16.to_le_bytes());
    data.extend_from_slice(&16u16.to_le_bytes());
    data.extend_from_slice(b"data");
    data.extend_from_slice(&0u32.to_le_bytes());
    fs::write(path, data).unwrap();
}

fn assert_debounced_save<F>(
    bridge: &mut GuiEngineBridge,
    cfg_path: &Path,
    edit_fn: F,
    verify_saved: impl Fn(&VoxidConfig),
) where
    F: FnOnce(&mut GuiEngineBridge),
{
    let before_count = bridge.config_save_count();
    edit_fn(bridge);
    assert!(bridge.pending_save(), "edit should mark bridge dirty");
    assert_eq!(
        bridge.config_save_count(),
        before_count,
        "edit must not save immediately"
    );

    // Must not save before 5s elapses (even at 4900 ms).
    bridge.flush_debounced_save().unwrap();
    assert!(bridge.pending_save());
    assert_eq!(bridge.config_save_count(), before_count);

    bridge.backdate_dirty_for_test(Duration::from_millis(4900));
    bridge.flush_debounced_save().unwrap();
    assert!(bridge.pending_save());
    assert_eq!(bridge.config_save_count(), before_count);

    // After 5s, flush_debounced_save writes once and clears pending_save.
    bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
    bridge.flush_debounced_save().unwrap();
    assert!(!bridge.pending_save());
    assert_eq!(bridge.config_save_count(), before_count + 1);

    let saved = vfs::load_config(cfg_path).unwrap().unwrap();
    verify_saved(&saved);
}

/// An edit that opens or closes a device is saved once, after the daemon has answered
/// (root ADR 0278).
fn assert_saved_after_answer(
    bridge: &mut GuiEngineBridge,
    cfg_path: &Path,
    edit_fn: impl FnOnce(&mut GuiEngineBridge),
    verify_saved: impl Fn(&VoxidConfig),
) {
    let before_count = bridge.config_save_count();
    edit_fn(bridge);
    assert!(bridge.pending_save(), "edit should mark bridge dirty");
    assert_eq!(bridge.config_save_count(), before_count);
    bridge.finish_background_commit_for_test().unwrap();
    assert!(!bridge.pending_save());
    assert_eq!(bridge.config_save_count(), before_count + 1);
    verify_saved(&vfs::load_config(cfg_path).unwrap().unwrap());
}

#[test]
fn adr0072_i1_a1_all_edits_mark_dirty_and_debounce_five_seconds() {
    assert_eq!(SAVE_DEBOUNCE, Duration::from_secs(5));

    let dir = temp_dir("i1-a1");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let bgm_wav = dir.join("bgm.wav");
    create_dummy_wav(&bgm_wav);

    let mut cfg = sample_config();
    deck_support::add_bgm_track(&mut cfg, "z-bgm-1", "BGM 1", bgm_wav.display().to_string());
    deck_support::add_bgm_track(&mut cfg, "z-bgm-2", "BGM 2", bgm_wav.display().to_string());
    // Inputs are ordered by id; keep the mic first.
    cfg.inputs.last_mut().unwrap().id = "z-bgm-deck".to_string();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir.clone()).unwrap();
    // Create a second profile so switch_profile has a valid target.
    let prof = bridge
        .create_profile(
            "live-profile",
            Some("Live Profile"),
            VoiceTuningMode::Manual,
        )
        .unwrap();
    assert!(!bridge.pending_save());

    // Invalid IDs and no-op updates must not mark dirty.
    assert!(bridge.set_group_enabled(GroupId(99), false).is_err());
    assert!(!bridge.pending_save());
    assert!(bridge.set_group_solo(GroupId(99), true).is_err());
    assert!(!bridge.pending_save());
    let current_layout = bridge.config().ui_layout.clone();
    bridge.set_ui_layout(current_layout);
    assert!(!bridge.pending_save());

    // Group edits (enabled, solo, gain_db).
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_group_enabled(GroupId(0), false).unwrap(),
        |s| assert!(!s.groups[0].enabled),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_group_solo(GroupId(0), true).unwrap(),
        |s| assert!(s.groups[0].solo),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_group_gain_db(GroupId(0), -4.5).unwrap(),
        |s| assert!((s.groups[0].gain_db - (-4.5)).abs() < 1e-4),
    );

    // Input edits.
    assert_saved_after_answer(
        &mut bridge,
        &cfg_path,
        |b| b.set_input_enabled(ChannelId(0), false).unwrap(),
        |s| assert!(!s.inputs[0].enabled),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_input_gain_db(ChannelId(0), -3.25).unwrap(),
        |s| assert!((s.inputs[0].gain_db - (-3.25)).abs() < 1e-4),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_input_pan(ChannelId(0), 0.5).unwrap(),
        |s| assert!((s.inputs[0].pan - 0.5).abs() < 1e-3),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_input_delay_ms(ChannelId(0), 12.0).unwrap(),
        |s| assert!((s.inputs[0].delay_ms - 12.0).abs() < 1e-3),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_input_phase_invert(ChannelId(0), true).unwrap(),
        |s| assert!(s.inputs[0].phase_invert),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_input_solo(ChannelId(0), true).unwrap(),
        |s| assert_eq!(s.inputs[0].solo, InputSoloMode::Afl),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_input_bypass(ChannelId(0), true).unwrap(),
        |s| assert!(s.inputs[0].bypass),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| {
            let mut eq = b.config().inputs[0].eq.clone();
            eq.bypass = true;
            b.set_input_eq(ChannelId(0), eq).unwrap();
        },
        |s| assert!(s.inputs[0].eq.bypass),
    );

    // Output bus and master EQ edits.
    let bus_cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET);
    assert_saved_after_answer(
        &mut bridge,
        &cfg_path,
        |b| b.set_bus_enabled(bus_cid, false).unwrap(),
        |s| assert!(!s.outputs[0].enabled),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_bus_gain_db(bus_cid, -2.5).unwrap(),
        |s| assert!((s.outputs[0].gain_db - (-2.5)).abs() < 1e-4),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_bus_monitor(bus_cid, true).unwrap(),
        |s| assert!(s.outputs[0].monitor),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| {
            let mut eq = b.config().outputs[0].eq.clone();
            eq.bypass = true;
            b.set_bus_eq(bus_cid, eq).unwrap();
        },
        |s| assert!(s.outputs[0].eq.bypass),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| {
            let mut eq = b.config().master_eq.clone();
            eq.bypass = true;
            b.set_master_eq(eq).unwrap();
        },
        |s| assert!(s.master_eq.bypass),
    );

    // Send, howling protection, monitor device.
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| {
            b.set_send(ChannelId(0), BusId(0), -9.0, PrePostMode::PreFader, false)
                .unwrap()
        },
        |s| {
            assert!((s.sends[0].level_db - (-9.0)).abs() < 1e-4);
            assert_eq!(s.sends[0].tap, SendTap::PreFader);
            assert!(!s.sends[0].enabled);
        },
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| {
            b.set_howling_protection_mode(HowlingProtectionMode::AutoDisable)
                .unwrap()
        },
        |s| assert_eq!(s.howling_guard.mode, HowlingProtectionMode::AutoDisable),
    );
    assert_saved_after_answer(
        &mut bridge,
        &cfg_path,
        |b| {
            b.set_monitor_device(Some("Built-in Output".to_string()))
                .unwrap()
        },
        |s| assert_eq!(s.monitor_device.as_deref(), Some("Built-in Output")),
    );

    // BGM deck edits and IPC BGM update.
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.bgm_play(Some("z-bgm-1"), None, None).unwrap(),
        |s| assert_eq!(s.bgm_deck.active_track_id.as_deref(), Some("z-bgm-1")),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.bgm_switch("z-bgm-2", None, None).unwrap(),
        |s| assert_eq!(s.bgm_deck.active_track_id.as_deref(), Some("z-bgm-2")),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.bgm_set_fade(2.5).unwrap(),
        |s| assert!((s.bgm_deck.fade_seconds - 2.5).abs() < 1e-4),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| {
            b.bgm_set_transition_mode(BgmTransitionMode::Instant)
                .unwrap()
        },
        |s| assert_eq!(s.bgm_deck.transition_mode, BgmTransitionMode::Instant),
    );
    // An IPC `BgmSetFade` from another client is handled by the daemon, not by this GUI,
    // so it no longer marks the GUI dirty (root ADR 0226); `bgm_set_fade` above covers the
    // GUI edit.

    // Profile switch, graph node edits, UI layout, window bounds.
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| {
            b.switch_profile(&prof.id).unwrap();
        },
        |s| assert_eq!(s.active_profile.as_deref(), Some(prof.id.as_str())),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| {
            b.move_graph_node("gain-1", NodePosition { x: 240.0, y: 320.0 })
                .unwrap()
        },
        |s| {
            let g = s.graph.as_ref().unwrap();
            assert!((g.nodes[0].position.x - 240.0).abs() < 1e-3);
            assert!((g.nodes[0].position.y - 320.0).abs() < 1e-3);
        },
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| {
            let layout = UiLayoutConfig {
                eq_panel_height_px: 260.0,
                ..Default::default()
            };
            b.set_ui_layout(layout);
        },
        |s| assert!((s.ui_layout.eq_panel_height_px - 260.0).abs() < 1e-3),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| {
            b.set_window_bounds(WindowBoundsConfig {
                x: 40.0,
                y: 50.0,
                width: 1440.0,
                height: 900.0,
                display_uuid: None,
            })
            .unwrap()
        },
        |s| {
            let wb = s.window_bounds.as_ref().unwrap();
            assert!((wb.width - 1440.0).abs() < 1e-3);
        },
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_graph_node_enabled("gain-1", false).unwrap(),
        |s| assert!(!s.graph.as_ref().unwrap().nodes[0].enabled),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| b.set_graph_node_bypass("gain-1", true).unwrap(),
        |s| assert!(s.graph.as_ref().unwrap().nodes[0].bypass),
    );
    assert_debounced_save(
        &mut bridge,
        &cfg_path,
        |b| {
            b.set_graph_node_param("gain-1", "gain_db", toml::Value::Float(3.5))
                .unwrap()
        },
        |s| {
            let val = s.graph.as_ref().unwrap().nodes[0].params["gain_db"]
                .as_float()
                .unwrap();
            assert!((val - 3.5).abs() < 1e-4);
        },
    );

    bridge.shutdown().unwrap();

    // Restart and verify sync_into_shell_state restores group enabled & solo.
    let mut reopened = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    let mut shell = VoxidShellState::new(
        voxid::ui_state::SnapshotId("default".to_string()),
        vec![voxid::ui_state::SnapshotId("default".to_string())],
        AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 256,
            estimated_latency_ms: 5.33,
            latency_metrics: Default::default(),
            clock_mode: Default::default(),
            howling_mode: Default::default(),
            howling_tripped: false,
            current_attenuation_db: 0.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            recording_start_path: None,
            recording_error: None,
            config_revision: 0,
        },
    );
    let mut monitor_map = Default::default();
    reopened.sync_into_shell_state(&mut shell, &mut monitor_map);
    assert!(!shell.groups[0].enabled);
    assert!(shell.groups[0].solo);
    reopened.shutdown().unwrap();
}

#[gpui::test]
fn adr0072_i1_i2_a2_continuous_drag_trailing_debounce_and_no_mid_drag_io(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i2-a2");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir));

    app.update(cx, |this, _cx| {
        this.state.selected_target = Some(voxid::ui_state::SelectionTarget::Channel(ChannelId(0)));
        assert_eq!(this.config_save_count(), 0);

        for step in 0..20 {
            let gain = -10.0 + step as f32 * 0.5;
            this.apply_channel_gain_db(ChannelId(0), gain);
            this.update_active_eq_band(0, |band: &mut EqBandConfig| {
                band.gain_db = step as f32 * 0.25;
            });
            this.bridge_mut()
                .unwrap()
                .move_graph_node(
                    "gain-1",
                    NodePosition {
                        x: 100.0 + step as f32 * 4.0,
                        y: 140.0,
                    },
                )
                .unwrap();
            this.sync_desired_from_bridge();
            this.set_graph_node_param_live(
                "gain-1",
                "gain_db",
                toml::Value::Float(step as f64 * 0.3),
            );
            this.pump_engine_io();
            assert_eq!(
                this.config_save_count(),
                0,
                "mid-drag engine IO pump must not write to disk"
            );
        }

        // 4 seconds after last drag update: still debounced.
        this.backdate_dirty_for_test(Duration::from_secs(4));
        this.pump_engine_io();
        assert_eq!(this.config_save_count(), 0);

        // 5 seconds after last drag update: coalesced into 1 save.
        this.backdate_dirty_for_test(SAVE_DEBOUNCE);
        this.pump_engine_io();
        assert_eq!(this.config_save_count(), 1);
        assert!(!this.has_pending_save());

        let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
        assert!((saved.inputs[0].gain_db - (-0.5)).abs() < 1e-4);
        assert!((saved.master_eq.bands[0].gain_db - (19.0 * 0.25)).abs() < 1e-4);
        let g = saved.graph.as_ref().unwrap();
        assert!((g.nodes[0].position.x - (100.0 + 19.0 * 4.0)).abs() < 1e-3);
        let gain_val = g.nodes[0].params["gain_db"].as_float().unwrap();
        assert!((gain_val - (19.0 * 0.3)).abs() < 1e-4);
    });
}

#[test]
fn adr0072_i3_a3_shutdown_and_drop_flush_pending_edits() {
    // 1. Shutdown attached to the in-process test daemon
    {
        let dir = temp_dir("shutdown-embedded");
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("run");
        vfs::save_config(&cfg_path, &sample_config()).unwrap();

        let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
        bridge.set_input_gain_db(ChannelId(0), 2.5).unwrap();
        assert!(bridge.pending_save());
        bridge.shutdown().unwrap();

        let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
        assert!((saved.inputs[0].gain_db - 2.5).abs() < 1e-4);
    }

    // 2. GuiEngineBridge Drop without explicit shutdown
    {
        let dir = temp_dir("drop-bridge");
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("run");
        vfs::save_config(&cfg_path, &sample_config()).unwrap();

        {
            let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
            bridge.set_group_enabled(GroupId(0), false).unwrap();
            assert!(bridge.pending_save());
        }

        let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
        assert!(!saved.groups[0].enabled);
    }

    // 3. AttachedClient shutdown
    {
        let dir = temp_dir("shutdown-attached");
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("run");
        let cfg = sample_config();
        vfs::save_config(&cfg_path, &cfg).unwrap();

        let _daemon_lock = RuntimeLock::acquire(&rt_dir).unwrap();
        let sock_path = engine_endpoint(&rt_dir);
        let server = IpcServer::bind(&sock_path).unwrap();
        let runtime =
            AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
        let status = runtime.status();

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_srv = std::sync::Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_srv.load(std::sync::atomic::Ordering::Acquire) {
                let n = server
                    .poll(|req| match req {
                        IpcRequest::Hello { protocol_version } => IpcResponse::Hello {
                            protocol_version: protocol_version
                                .min(voxid::engine::IPC_PROTOCOL_VERSION),
                            engine_version: voxid::VERSION.to_string(),
                            shm_protocol_version: voxid::driver::SHM_PROTOCOL_VERSION,
                            telemetry_shm_name: None,
                            config_revision: 0,
                        },
                        IpcRequest::Status => IpcResponse::Status(status.clone()),
                        IpcRequest::GetConfig => IpcResponse::Config(cfg.clone()),
                        IpcRequest::IoDiagnostics => IpcResponse::IoDiagnostics(
                            voxid::engine::IoDiagnosticsSnapshot::default(),
                        ),
                        _ => IpcResponse::Ok,
                    })
                    .unwrap();
                if n == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
        });

        let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
        assert_eq!(bridge.mode(), RuntimeMode::AttachedClient);
        bridge.set_input_gain_db(ChannelId(0), -7.5).unwrap();
        assert!(bridge.pending_save());
        bridge.shutdown().unwrap();
        stop.store(true, std::sync::atomic::Ordering::Release);
        handle.join().unwrap();

        let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
        assert!((saved.inputs[0].gain_db - (-7.5)).abs() < 1e-4);
    }
}

#[gpui::test]
fn adr0072_i3_a3_voxid_app_drop_and_window_close_flush(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("app-drop");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let win = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    cx.run_until_parked();

    win.update(cx, |this, _window, _cx| {
        this.apply_channel_gain_db(ChannelId(0), -5.25);
        assert!(this.has_pending_save());
        // Flush via VoxidApp::flush_pending_save (invoked by on_window_should_close)
        this.flush_pending_save().unwrap();
        assert!(!this.has_pending_save());
    })
    .unwrap();

    let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert!((saved.inputs[0].gain_db - (-5.25)).abs() < 1e-4);

    // Also verify Drop / window removal flushes unsaved edits.
    let dir2 = temp_dir("app-drop2");
    let cfg_path2 = dir2.join("config.toml");
    vfs::save_config(&cfg_path2, &sample_config()).unwrap();

    let win2 = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path2.clone(), dir2.clone())
    });
    cx.run_until_parked();
    win2.update(cx, |this, window, _cx| {
        this.apply_channel_gain_db(ChannelId(0), -8.75);
        assert!(this.has_pending_save());
        window.remove_window();
    })
    .unwrap();
    cx.run_until_parked();

    let saved2 = vfs::load_config(&cfg_path2).unwrap().unwrap();
    assert!((saved2.inputs[0].gain_db - (-8.75)).abs() < 1e-4);
}

#[test]
fn adr0072_i3_a3_explicit_saves_persist_immediately_and_clear_pending() {
    let dir = temp_dir("explicit-save");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let wav_path = dir.join("asset.wav");
    create_dummy_wav(&wav_path);
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();

    // 1. save_recording_settings clears pending_save and persists prior dirty edits too.
    bridge.set_input_gain_db(ChannelId(0), 1.5).unwrap();
    assert!(bridge.pending_save());
    bridge
        .save_recording_settings(None, RecordingTarget::MonitorOutput)
        .unwrap();
    assert!(!bridge.pending_save());
    let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert!((saved.inputs[0].gain_db - 1.5).abs() < 1e-4);

    // 2. register_manual_asset persists immediately and clears pending_save.
    bridge.set_input_gain_db(ChannelId(0), 2.5).unwrap();
    assert!(bridge.pending_save());
    bridge
        .register_manual_asset(
            "Test Asset",
            wav_path.to_str().unwrap(),
            AudioAssetCategory::Sfx,
        )
        .unwrap();
    assert!(!bridge.pending_save());
    let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert!((saved.inputs[0].gain_db - 2.5).abs() < 1e-4);
    assert_eq!(saved.assets.manual_assets.len(), 1);

    // 3. apply_structural_config (e.g. set_buffer_frames) persists once the daemon has it, and clears pending_save.
    bridge.set_input_gain_db(ChannelId(0), 3.5).unwrap();
    assert!(bridge.pending_save());
    bridge.set_buffer_frames(128).unwrap();
    bridge.finish_background_commit_for_test().unwrap();
    assert!(!bridge.pending_save());
    let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert!((saved.inputs[0].gain_db - 3.5).abs() < 1e-4);
    assert_eq!(saved.audio.buffer_frames, 128);

    // 4. save_config_now persists immediately and clears pending_save.
    bridge.set_input_gain_db(ChannelId(0), 4.5).unwrap();
    assert!(bridge.pending_save());
    bridge.save_config_now().unwrap();
    assert!(!bridge.pending_save());
    let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert!((saved.inputs[0].gain_db - 4.5).abs() < 1e-4);

    bridge.shutdown().unwrap();
}
