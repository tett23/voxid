//! GUI integration tests for ADR 0205: waveform filter excludes removed graph nodes
//! and Assets preview uses the non-persistent preview slot.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::VisualTestContext;
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, AudioFileSourceConfig, AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig,
    GraphNodeKind, GraphPortRef, InputDevice, InputSourceKind, NodePosition, OutputDevice,
    RecordingTarget, VoxidConfig,
};
use voxid::engine::audio_edit::encode_wav_f32_stereo;
use voxid::engine::{
    AudioEngineRuntime, AudioGraph, EngineCommand, EngineCommandQueue, IpcRequest, IpcResponse,
    IpcServer, RuntimeLock, RuntimeMode, socket_file_path,
};
use voxid::file_source::{DEFAULT_FILE_RETURN_CAPACITY, DecodedAudioClip, FileClipReturnQueue};
use voxid::fs::save_config;
use voxid::mixer::StereoFrame;
use voxid::recording::{RecordingRing, RecordingTap};
use voxid::ui_state::{
    AudioEngineStatus, DeviceLatencyMetrics, GraphSelectionTarget, IoClockMode, SelectionTarget,
    SnapshotId, VoxidShellState, WaveformRing, WaveformScope,
};
use voxid_gui::app::{VoxidApp, WaveformEditorSession};
use voxid_gui::bridge::{GuiEngineBridge, sync_config_into_shell_state};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(_label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v205-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    enabled: bool,
    x: f32,
    y: f32,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled,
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

fn write_test_wav(path: &PathBuf, amp: f32, frames_len: usize) {
    let frames: Vec<StereoFrame> = (0..frames_len)
        .map(|i| {
            let v = ((i as f32) * 0.05).sin() * amp;
            [v, -v]
        })
        .collect();
    let bytes = encode_wav_f32_stereo(&frames, 48_000).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn adr0205_i1_sync_config_into_shell_state_sets_has_graph_node() {
    // 1. config.graph == None -> all inputs and outputs have has_graph_node == true.
    let mut legacy_cfg = VoxidConfig::default();
    legacy_cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    legacy_cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    legacy_cfg.graph = None;

    let mut state = VoxidShellState::new(
        SnapshotId("default".to_string()),
        vec![],
        AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 128,
            estimated_latency_ms: 2.67,
            latency_metrics: DeviceLatencyMetrics::default(),
            clock_mode: IoClockMode::TimerFallback,
            howling_mode: voxid::config::HowlingProtectionMode::Off,
            howling_tripped: false,
            current_attenuation_db: 0.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            config_revision: 0,
        },
    );
    let mut monitors = HashMap::new();
    sync_config_into_shell_state(&legacy_cfg, &mut state, &mut monitors);

    assert_eq!(state.channels.len(), 2);
    assert!(state.channels.iter().all(|c| c.has_graph_node));
    state.waveform_scope = WaveformScope::All;
    assert_eq!(state.visible_waveform_channels().len(), 2);

    // 2. config.graph == Some -> missing graph nodes get false; disabled (ADR 0090) and
    //    missing-file LoopAudio (ADR 0197) stay true while their nodes remain.
    let mut graph_cfg = VoxidConfig::default();
    let mut in_present = InputDevice::new("in-1", "Mic Present");
    in_present.enabled = true;

    let mut in_removed = InputDevice::new("in-2", "Mic Removed");
    in_removed.enabled = true;

    let mut in_disabled = InputDevice::new("in-3", "Mic Disabled");
    in_disabled.enabled = false;

    let mut in_missing_file = InputDevice::new("in-4", "Missing Loop");
    in_missing_file.source_kind = InputSourceKind::LoopAudio;
    in_missing_file.audio_file = Some(AudioFileSourceConfig {
        path: "/nonexistent/adr0205-missing.wav".to_string(),
        auto_play: true,
        role: voxid::config::LoopAudioRole::Bgm,
    });

    let out_present = OutputDevice::new("out-1", "Out Present");
    let out_removed = OutputDevice::new("out-2", "Out Removed");

    graph_cfg.inputs = vec![in_present, in_removed, in_disabled, in_missing_file];
    graph_cfg.outputs = vec![out_present, out_removed];
    graph_cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in-1", GraphNodeKind::Input, Some("in-1"), true, 0.0, 0.0),
            node_cfg(
                "n-in-3",
                GraphNodeKind::Input,
                Some("in-3"),
                false,
                0.0,
                120.0,
            ),
            node_cfg(
                "n-in-4",
                GraphNodeKind::Input,
                Some("in-4"),
                true,
                0.0,
                240.0,
            ),
            node_cfg(
                "n-out-1",
                GraphNodeKind::Output,
                Some("out-1"),
                true,
                300.0,
                0.0,
            ),
        ],
        edges: vec![edge_cfg("n-in-1", "n-out-1")],
        node_groups: Vec::new(),
    });

    sync_config_into_shell_state(&graph_cfg, &mut state, &mut monitors);

    let has_node_by_name = |name: &str| {
        state
            .channels
            .iter()
            .find(|c| c.name == name)
            .unwrap()
            .has_graph_node
    };
    assert!(has_node_by_name("Mic Present"));
    assert!(!has_node_by_name("Mic Removed"));
    assert!(has_node_by_name("Mic Disabled"));
    assert!(has_node_by_name("Missing Loop"));
    assert!(has_node_by_name("Out Present"));
    assert!(!has_node_by_name("Out Removed"));
}

#[gpui::test]
async fn adr0205_i1_i2_a1_node_delete_excludes_from_waveform_and_undo_restores(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("node-delete");
    let cfg_path = dir.join("config.toml");

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main Out"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg(
                "n-in-1",
                GraphNodeKind::Input,
                Some("in-1"),
                true,
                40.0,
                80.0,
            ),
            node_cfg(
                "n-out-1",
                GraphNodeKind::Output,
                Some("out-1"),
                true,
                360.0,
                80.0,
            ),
        ],
        edges: vec![edge_cfg("n-in-1", "n-out-1")],
        node_groups: Vec::new(),
    });
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Initially both channels are visible in waveform All scope.
    window
        .update(&mut vcx, |this, _window, _cx| {
            this.state.waveform_scope = WaveformScope::All;
            assert_eq!(this.state.channels.len(), 2);
            assert_eq!(this.state.visible_waveform_channels().len(), 2);
            let in_cid = this
                .state
                .channels
                .iter()
                .find(|c| c.name == "Mic 1")
                .unwrap()
                .id;

            // Disable input (ADR 0090): remains has_graph_node == true and stays in All waveform.
            this.apply_channel_enabled(in_cid, false);
            assert!(
                this.state
                    .channels
                    .iter()
                    .find(|c| c.id == in_cid)
                    .unwrap()
                    .has_graph_node
            );
            assert_eq!(this.state.visible_waveform_channels().len(), 2);
            this.apply_channel_enabled(in_cid, true);

            // Delete input node: config.inputs and sidebar remain, waveform excludes it in all scopes.
            this.state.graph_selection =
                Some(GraphSelectionTarget::GraphNode("n-in-1".to_string()));
            this.delete_selected_graph_target();

            assert_eq!(this.desired_config.inputs.len(), 1);
            assert_eq!(this.state.channels.len(), 2);
            let in_ch = this.state.channels.iter().find(|c| c.id == in_cid).unwrap();
            assert!(!in_ch.has_graph_node);

            this.state.waveform_scope = WaveformScope::All;
            let names: Vec<String> = this
                .state
                .visible_waveform_channels()
                .into_iter()
                .map(|c| c.name.clone())
                .collect();
            assert_eq!(names, vec!["Main Out".to_string()]);

            this.state.waveform_scope = WaveformScope::EnabledOnly;
            let names: Vec<String> = this
                .state
                .visible_waveform_channels()
                .into_iter()
                .map(|c| c.name.clone())
                .collect();
            assert_eq!(names, vec!["Main Out".to_string()]);

            this.state.waveform_scope = WaveformScope::SelectedOnly;
            this.state.selected_target = Some(SelectionTarget::Channel(in_cid));
            assert!(this.state.visible_waveform_channels().is_empty());

            // Undo restores node and waveform visibility immediately.
            assert!(this.undo_config());
            this.state.waveform_scope = WaveformScope::All;
            assert!(
                this.state
                    .channels
                    .iter()
                    .find(|c| c.id == in_cid)
                    .unwrap()
                    .has_graph_node
            );
            assert_eq!(this.state.visible_waveform_channels().len(), 2);

            // Delete output node as well -> excluded from waveform while retained in config & sidebar.
            this.state.graph_selection =
                Some(GraphSelectionTarget::GraphNode("n-out-1".to_string()));
            this.delete_selected_graph_target();
            assert_eq!(this.desired_config.outputs.len(), 1);
            assert_eq!(this.state.channels.len(), 2);
            let names: Vec<String> = this
                .state
                .visible_waveform_channels()
                .into_iter()
                .map(|c| c.name.clone())
                .collect();
            assert_eq!(names, vec!["Mic 1".to_string()]);

            assert!(this.undo_config());
            assert_eq!(this.state.visible_waveform_channels().len(), 2);
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0205_i3_i4_a2_asset_preview_uses_nonpersistent_slot_without_adding_input(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("asset-preview");
    let cfg_path = dir.join("config.toml");
    let wav_a = dir.join("sfx-a.wav");
    let wav_b = dir.join("sfx-b.wav");
    write_test_wav(&wav_a, 0.3, 4_800);
    write_test_wav(&wav_b, 0.5, 4_800);

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main Out"));
    save_config(&cfg_path, &cfg).unwrap();

    let entry_a = AudioAssetEntry {
        id: "asset-a".to_string(),
        name: "sfx-a.wav".to_string(),
        path: wav_a.to_string_lossy().to_string(),
        category: AudioAssetCategory::Sfx,
        is_manual: false,
    };
    let entry_b = AudioAssetEntry {
        id: "asset-b".to_string(),
        name: "sfx-b.wav".to_string(),
        path: wav_b.to_string_lossy().to_string(),
        category: AudioAssetCategory::Sfx,
        is_manual: false,
    };
    let entry_missing = AudioAssetEntry {
        id: "asset-missing".to_string(),
        name: "missing.wav".to_string(),
        path: dir.join("missing.wav").to_string_lossy().to_string(),
        category: AudioAssetCategory::Sfx,
        is_manual: false,
    };

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let toml_before = fs::read_to_string(&cfg_path).unwrap();

    window
        .update(&mut vcx, |this, _window, _cx| {
            let inputs_before = this.desired_config.inputs.clone();
            let graph_before = this.desired_config.graph.clone();
            let channels_before = this.state.channels.len();

            // Start preview A -> switch to B -> stop B.
            this.toggle_asset_preview(&entry_a);
            assert_eq!(this.last_error, None);
            assert_eq!(this.previewing_asset_input.as_deref(), Some("asset-a"));

            this.toggle_asset_preview(&entry_b);
            assert_eq!(this.last_error, None);
            assert_eq!(this.previewing_asset_input.as_deref(), Some("asset-b"));

            this.toggle_asset_preview(&entry_b);
            assert_eq!(this.last_error, None);
            assert_eq!(this.previewing_asset_input, None);

            // Mutual exclusion with FoleyEditor preview start/stop and force close.
            let clip = DecodedAudioClip {
                sample_rate_hz: 48_000,
                frames: Arc::from(vec![[0.2_f32, -0.2_f32]; 1_024]),
            };
            this.foley_editor = Some(WaveformEditorSession::from_clip(
                wav_a.clone(),
                "sfx-a.wav".to_string(),
                clip,
            ));
            this.toggle_asset_preview(&entry_a);
            assert_eq!(this.previewing_asset_input.as_deref(), Some("asset-a"));
            assert!(!this.foley_editor.as_ref().unwrap().preview_playing);

            // FoleyEditor start clears asset preview.
            this.toggle_foley_editor_preview();
            assert!(this.foley_editor.as_ref().unwrap().preview_playing);
            assert_eq!(this.previewing_asset_input, None);

            // Asset preview clears FoleyEditor preview_playing flag.
            this.toggle_asset_preview(&entry_b);
            assert_eq!(this.previewing_asset_input.as_deref(), Some("asset-b"));
            assert!(!this.foley_editor.as_ref().unwrap().preview_playing);

            // close_foley_editor_force clears asset preview.
            this.close_foley_editor_force();
            assert!(this.foley_editor.is_none());
            assert_eq!(this.previewing_asset_input, None);

            // FoleyEditor stop branch also clears asset preview if set.
            let clip2 = DecodedAudioClip {
                sample_rate_hz: 48_000,
                frames: Arc::from(vec![[0.2_f32, -0.2_f32]; 1_024]),
            };
            let mut session =
                WaveformEditorSession::from_clip(wav_a.clone(), "sfx-a.wav".to_string(), clip2);
            session.preview_playing = true;
            this.foley_editor = Some(session);
            this.previewing_asset_input = Some("asset-a".to_string());
            this.toggle_foley_editor_preview();
            assert!(!this.foley_editor.as_ref().unwrap().preview_playing);
            assert_eq!(this.previewing_asset_input, None);
            this.close_foley_editor_force();

            // Missing WAV fails cleanly without adding input.
            this.toggle_asset_preview(&entry_missing);
            assert_eq!(this.previewing_asset_input, None);
            assert!(this.last_error.is_some());

            // Verify config & sidebar invariants across all operations.
            assert_eq!(this.desired_config.inputs, inputs_before);
            assert_eq!(this.desired_config.graph, graph_before);
            assert_eq!(this.state.channels.len(), channels_before);
            assert_eq!(fs::read_to_string(&cfg_path).unwrap(), toml_before);
        })
        .unwrap();

    // Verify AudioGraph preview slot consumes LoadPreviewClip / StopPreview without contaminating outputs or recording tap.
    let mut graph_cfg = cfg.clone();
    graph_cfg.recording.target = RecordingTarget::MonitorOutput;
    let (mut cmd_tx, cmd_rx) = EngineCommandQueue::new(16);
    let (wf_tx, _wf_rx) = WaveformRing::new(256);
    let (file_ret_tx, file_ret_rx) = FileClipReturnQueue::new(DEFAULT_FILE_RETURN_CAPACITY);
    let (rec_tx, mut rec_rx, _rec_tel) = RecordingRing::new(4_096);
    let mut graph = AudioGraph::from_config(&graph_cfg, cmd_rx, wf_tx).unwrap();
    graph.set_file_return_producer(file_ret_tx);
    graph.set_recording_producer(rec_tx);
    let cursor = graph.preview_cursor_frames();
    let playing = graph.preview_playing();
    cmd_tx
        .push(EngineCommand::StartRecording {
            tap: RecordingTap::MonitorOutput,
        })
        .unwrap();
    cmd_tx
        .push(EngineCommand::LoadPreviewClip {
            clip: DecodedAudioClip {
                sample_rate_hz: 48_000,
                frames: Arc::from(vec![[0.4_f32, -0.4_f32]; 128]),
            },
            auto_play: true,
        })
        .unwrap();
    let silent = vec![[0.0_f32, 0.0_f32]; 64];
    let mut out_bus = vec![[0.0_f32, 0.0_f32]; 64];
    let mut monitor = vec![[0.0_f32, 0.0_f32]; 64];
    graph.process_block(
        &[silent.as_slice()],
        &mut [out_bus.as_mut_slice()],
        &mut monitor,
        64,
    );
    assert!((monitor[0][0] - 0.4).abs() < 1e-6);
    assert!(out_bus.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
    let mut recorded = vec![[0.0_f32, 0.0_f32]; 64];
    assert_eq!(rec_rx.pop_chunk(&mut recorded), 64);
    assert!(recorded.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
    assert_eq!(cursor.load(Ordering::Acquire), 64);
    assert!(playing.load(Ordering::Acquire));

    cmd_tx.push(EngineCommand::StopPreview).unwrap();
    let mut monitor_after = vec![[0.0_f32, 0.0_f32]; 64];
    graph.process_block(
        &[silent.as_slice()],
        &mut [out_bus.as_mut_slice()],
        &mut monitor_after,
        64,
    );
    assert!(monitor_after.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
    assert!(!playing.load(Ordering::Acquire));
    let _ = file_ret_rx.drain_drop();

    // Verify AttachedClient mode returns unsupported error and leaves previewing_asset_input None and config unchanged.
    let rt_dir_att = dir.join("r");
    fs::create_dir_all(&rt_dir_att).unwrap();
    let _daemon_lock = RuntimeLock::acquire(&rt_dir_att).unwrap();
    let sock_path = socket_file_path(&rt_dir_att);
    let server = IpcServer::bind(&sock_path).unwrap();
    let runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let status = runtime.status();
    let recorded_reqs = Arc::new(Mutex::new(Vec::<IpcRequest>::new()));
    let recorded_srv = Arc::clone(&recorded_reqs);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop_flag);
    let cfg_srv = cfg.clone();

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
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });

    let attached = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir_att).unwrap();
    assert_eq!(attached.mode(), RuntimeMode::AttachedClient);

    window
        .update(&mut vcx, |this, _window, _cx| {
            this.set_bridge_for_test(attached);
            this.last_error = None;
            this.previewing_asset_input = None;
            let inputs_before = this.desired_config.inputs.clone();
            let channels_before = this.state.channels.len();

            this.toggle_asset_preview(&entry_a);
            assert_eq!(this.previewing_asset_input, None);
            assert!(this.last_error.is_some());
            assert_eq!(this.desired_config.inputs, inputs_before);
            assert_eq!(this.state.channels.len(), channels_before);
            assert_eq!(fs::read_to_string(&cfg_path).unwrap(), toml_before);

            this.detach_bridge_for_test();
        })
        .unwrap();

    stop_flag.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}
