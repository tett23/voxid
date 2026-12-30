use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, RecordingTarget, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, IpcRequest, IpcResponse, IpcServer, RuntimeLock,
    RuntimeMode, engine_endpoint,
};
use voxid::fs as vfs;
use voxid::ui_state::ChannelId;
use voxid_gui::bridge::{GuiEngineBridge, OUTPUT_CHANNEL_ID_OFFSET};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0156-{label}-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_test_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("mic".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 0.0, y: 0.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-gain".to_string(),
                kind: GraphNodeKind::GainPan,
                label: None,
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 100.0, y: 0.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("stream".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 200.0, y: 0.0 },
                params: BTreeMap::new(),
            },
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-gain".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-gain".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: Vec::new(),
    });
    cfg.recording.target = RecordingTarget::Input {
        id: "mic".to_string(),
    };
    cfg.normalized()
}

#[test]
fn adr0156_a4_i4_attached_client_forwards_node_enabled_and_bypass_via_ipc() {
    let dir = temp_dir("a4");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    let cfg = make_test_config();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let _daemon_lock = RuntimeLock::acquire(&rt_dir).unwrap();
    let sock_path = engine_endpoint(&rt_dir);
    let server = IpcServer::bind(&sock_path).unwrap();
    let runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let expected_gain_idx = runtime.graph_node_index("n-gain").unwrap();
    let expected_in_idx = runtime.graph_node_index("n-in").unwrap();
    let expected_out_idx = runtime.graph_node_index("n-out").unwrap();
    let status = runtime.status();

    let recorded = Arc::new(Mutex::new(Vec::<IpcRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);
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

    let mut attached = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    assert_eq!(attached.mode(), RuntimeMode::AttachedClient);
    recorded.lock().unwrap().clear();

    attached.set_graph_node_enabled("n-gain", false).unwrap();
    attached.set_graph_node_bypass("n-gain", true).unwrap();
    attached.set_graph_node_enabled("n-in", false).unwrap();
    attached.set_graph_node_enabled("n-out", false).unwrap();

    let reqs = std::mem::take(&mut *recorded.lock().unwrap());
    assert!(
        reqs.iter().any(|r| matches!(
            r,
            IpcRequest::SendCommand(EngineCommand::SetGraphNodeEnabled {
                node_index,
                enabled: false,
            }) if *node_index == expected_gain_idx
        )),
        "expected SetGraphNodeEnabled via IPC, got {reqs:?}"
    );
    assert!(
        reqs.iter().any(|r| matches!(
            r,
            IpcRequest::SendCommand(EngineCommand::SetGraphNodeBypass {
                node_index,
                bypass: true,
            }) if *node_index == expected_gain_idx
        )),
        "expected SetGraphNodeBypass via IPC, got {reqs:?}"
    );
    assert!(
        reqs.iter().any(|r| matches!(
            r,
            IpcRequest::SendCommand(EngineCommand::SetGraphNodeEnabled {
                node_index,
                enabled: false,
            }) if *node_index == expected_in_idx
        )),
        "expected Input endpoint SetGraphNodeEnabled via IPC, got {reqs:?}"
    );
    assert!(
        reqs.iter().any(|r| matches!(
            r,
            IpcRequest::SendCommand(EngineCommand::SetGraphNodeEnabled {
                node_index,
                enabled: false,
            }) if *node_index == expected_out_idx
        )),
        "expected Output endpoint SetGraphNodeEnabled via IPC, got {reqs:?}"
    );

    stop_flag.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = attached.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// Pushes the bridge's edits to the attached daemon through `config.toml` and `ReloadConfig`,
/// then checks that the daemon config equals the bridge config. The daemon replaces the
/// in-process runtime that this test compared before root ADR 0226.
fn assert_daemon_converged(bridge: &mut GuiEngineBridge) {
    // The change of a device goes out in the background (root ADR 0278).
    bridge.finish_background_commit_for_test().unwrap();
    bridge.flush_pending_save().unwrap();
    assert!(matches!(
        bridge.send_ipc_request_for_test(IpcRequest::ReloadConfig),
        IpcResponse::Ok
    ));
    assert_eq!(
        bridge.runtime_config_for_test().as_ref(),
        Some(bridge.config())
    );
}

#[test]
fn adr0156_a5_i5_bridge_and_runtime_config_stay_synchronized() {
    let dir = temp_dir("a5");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    let cfg = make_test_config();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    assert_eq!(bridge.mode(), RuntimeMode::AttachedClient);
    assert_daemon_converged(&mut bridge);

    // Disable mic input -> the daemon config converges to the disabled state.
    bridge.set_input_enabled(ChannelId(0), false).unwrap();
    assert!(!bridge.config().inputs[0].enabled);
    assert_daemon_converged(&mut bridge);

    // Re-enable mic input -> the daemon config converges to the enabled state.
    bridge.set_input_enabled(ChannelId(0), true).unwrap();
    assert!(bridge.config().inputs[0].enabled);
    assert_daemon_converged(&mut bridge);

    let rec_dir = dir.join("rec");
    fs::create_dir_all(&rec_dir).unwrap();
    let default_dir = vfs::default_recording_dir();
    let default_existed_before = default_dir.exists();
    let default_entries_before: BTreeSet<String> = fs::read_dir(&default_dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();

    // Disable output bus and toggle graph node -> bridge.config() and the daemon config converge.
    bridge
        .save_recording_settings(
            Some(rec_dir.display().to_string()),
            RecordingTarget::OutputBus {
                id: "stream".to_string(),
            },
        )
        .unwrap();
    assert_daemon_converged(&mut bridge);

    bridge
        .set_bus_enabled(ChannelId(OUTPUT_CHANNEL_ID_OFFSET), false)
        .unwrap();
    assert!(!bridge.config().outputs[0].enabled);
    assert_daemon_converged(&mut bridge);

    bridge.set_graph_node_enabled("n-out", true).unwrap();
    assert!(bridge.config().outputs[0].enabled);
    assert_daemon_converged(&mut bridge);

    bridge.set_graph_node_bypass("n-gain", true).unwrap();
    assert_daemon_converged(&mut bridge);

    // Recording on the re-enabled OutputBus target succeeds with the synced runtime config.
    let started = bridge
        .start_recording()
        .expect("start_recording must succeed when recording target output bus is enabled");
    let rec_path = started
        .recording_output_path
        .as_deref()
        .expect("started recording must report output path");
    assert!(
        Path::new(rec_path).starts_with(&rec_dir),
        "recording output path `{rec_path}` must stay inside `{}`",
        rec_dir.display()
    );
    let _ = bridge.stop_recording();
    if default_existed_before {
        let default_entries_after: BTreeSet<String> = fs::read_dir(&default_dir)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        let added: Vec<&String> = default_entries_after
            .difference(&default_entries_before)
            .collect();
        assert!(
            added.is_empty(),
            "test must not create files in default_recording_dir `{}`: {added:?}",
            default_dir.display()
        );
    } else {
        assert!(
            !default_dir.exists(),
            "test must not create default_recording_dir `{}`",
            default_dir.display()
        );
    }
    let _ = bridge.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0207_i1_a1_adr0156_test_config_isolates_recording_output_from_downloads() {
    let dir = temp_dir("adr0207-isolation");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    let rec_dir = dir.join("rec");
    fs::create_dir_all(&rt_dir).unwrap();
    fs::create_dir_all(&rec_dir).unwrap();

    let cfg = make_test_config();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let default_dir = vfs::default_recording_dir();
    let default_entries_before: BTreeSet<String> = fs::read_dir(&default_dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    bridge
        .save_recording_settings(
            Some(rec_dir.display().to_string()),
            RecordingTarget::OutputBus {
                id: "stream".to_string(),
            },
        )
        .unwrap();

    let started = bridge
        .start_recording()
        .expect("start_recording must succeed in isolated rec_dir");
    let rec_path = PathBuf::from(
        started
            .recording_output_path
            .expect("started recording must expose output path"),
    );
    assert!(
        rec_path.starts_with(&rec_dir),
        "recording path `{}` must be under `{}`",
        rec_path.display(),
        rec_dir.display()
    );
    assert!(rec_path.exists());
    let _ = bridge.stop_recording().unwrap();
    let _ = bridge.shutdown();

    let default_entries_after: BTreeSet<String> = fs::read_dir(&default_dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let added: Vec<&String> = default_entries_after
        .difference(&default_entries_before)
        .collect();
    assert!(
        added.is_empty(),
        "isolated recording test must not pollute default_recording_dir `{}`: {added:?}",
        default_dir.display()
    );

    let _ = fs::remove_dir_all(&dir);
}
