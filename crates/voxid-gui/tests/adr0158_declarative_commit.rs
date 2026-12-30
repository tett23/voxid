use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::AppContext as _;
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodeGroupConfig, NodePosition, OutputDevice, RecordingTarget, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, RuntimeLock, RuntimeMode,
    commit_config_on_runtime, engine_endpoint, negotiate_hello_response,
};
use voxid::fs as vfs;
use voxid::ui_state::ChannelId;
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::{GuiEngineBridge, OUTPUT_CHANNEL_ID_OFFSET};
use voxid_gui::state_actions::StateAction;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0158-{label}-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn pos(x: f32, y: f32) -> NodePosition {
    NodePosition { x, y }
}

fn node(id: &str, kind: GraphNodeKind, device_id: Option<&str>) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: pos(0.0, 0.0),
        params: BTreeMap::new(),
    }
}

fn edge(from: &str, to: &str) -> GraphEdgeConfig {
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

fn make_test_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-in", GraphNodeKind::Input, Some("mic")),
            node("n-gain", GraphNodeKind::GainPan, None),
            node("n-out", GraphNodeKind::Output, Some("stream")),
        ],
        edges: vec![edge("n-in", "g-1"), edge("g-1", "n-out")],
        node_groups: vec![NodeGroupConfig {
            id: "g-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["n-gain".to_string()],
            enabled: true,
            bypass: false,
            position: pos(100.0, 0.0),
        }],
    });
    cfg.recording.target = RecordingTarget::Input {
        id: "mic".to_string(),
    };
    cfg.normalized()
}

#[test]
fn adr0158_a2_bridge_commit_live_preserves_stream_and_notifies_drivers() {
    let dir = temp_dir("a2");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    let mut cfg = make_test_config();
    cfg.outputs[0].enabled = false;
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    let initial_swaps = bridge.structural_graph_swap_count();

    let mut d1 = bridge.committed_config().clone();
    d1.inputs[0].gain_db = -3.0;
    d1.inputs[0].pan = 0.5;
    d1.outputs[0].enabled = true;
    d1.graph.as_mut().unwrap().node_groups[0].bypass = true;

    bridge.commit(d1.clone()).unwrap();
    bridge.finish_background_commit_for_test().unwrap();
    assert_eq!(bridge.structural_graph_swap_count(), initial_swaps);
    assert_eq!(bridge.committed_config(), &d1.normalized());
    // The output driver toggle runs in the daemon (root ADR 0226); the daemon config shows it.
    assert!(bridge.runtime_config_for_test().unwrap().outputs[0].enabled);

    let mut d2 = bridge.committed_config().clone();
    d2.outputs[0].enabled = false;
    // The node of a device is on and off together with it (ADR 0109).
    let nodes = &mut d2.graph.as_mut().unwrap().nodes;
    nodes.iter_mut().find(|n| n.id == "n-out").unwrap().enabled = false;
    d2.graph.as_mut().unwrap().node_groups[0].enabled = false;

    bridge.commit(d2.clone()).unwrap();
    bridge.finish_background_commit_for_test().unwrap();
    assert_eq!(bridge.structural_graph_swap_count(), initial_swaps);
    assert_eq!(bridge.committed_config(), &d2.normalized());
    assert!(!bridge.runtime_config_for_test().unwrap().outputs[0].enabled);

    let _ = bridge.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0158_i4_a3_in_process_and_attached_client_converge_to_same_config() {
    let dir_attached = temp_dir("i4_attached");
    let cfg_path_attached = dir_attached.join("config.toml");
    let rt_dir_attached = dir_attached.join("rt");
    fs::create_dir_all(&rt_dir_attached).unwrap();

    let dir_embedded = temp_dir("i4_embedded");
    let cfg_path_embedded = dir_embedded.join("config.toml");
    let rt_dir_embedded = dir_embedded.join("rt");
    fs::create_dir_all(&rt_dir_embedded).unwrap();

    let cfg = make_test_config();
    vfs::save_config(&cfg_path_attached, &cfg).unwrap();
    vfs::save_config(&cfg_path_embedded, &cfg).unwrap();

    let _daemon_lock = RuntimeLock::acquire(&rt_dir_attached).unwrap();
    let sock_path = engine_endpoint(&rt_dir_attached);
    let server = IpcServer::bind(&sock_path).unwrap();
    let daemon_rt = Arc::new(Mutex::new(
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap(),
    ));
    let daemon_rt_srv = Arc::clone(&daemon_rt);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop_flag);

    let handle = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| {
                let mut rt = daemon_rt_srv.lock().unwrap();
                match req {
                    IpcRequest::Hello { protocol_version } => {
                        negotiate_hello_response(protocol_version, None, rt.config_revision())
                    }
                    IpcRequest::Status => IpcResponse::Status(rt.status()),
                    IpcRequest::GetConfig => IpcResponse::Config(rt.config().clone()),
                    IpcRequest::LiveCommit(payload) => {
                        match voxid::engine::apply_live_commit_on_runtime(&mut rt, &payload, None) {
                            Ok(Ok(ack)) => IpcResponse::Ack(ack),
                            Ok(Err(mm)) => IpcResponse::RevisionMismatch(mm),
                            Err(err) => IpcResponse::Error {
                                code: "live_commit_failed".to_string(),
                                message: err.to_string(),
                            },
                        }
                    }
                    IpcRequest::CommitConfig { config } => {
                        match commit_config_on_runtime(&mut rt, *config, None) {
                            Ok(_) => IpcResponse::Config(rt.config().clone()),
                            Err(err) => IpcResponse::Error {
                                code: "commit_failed".to_string(),
                                message: err.to_string(),
                            },
                        }
                    }
                    _ => IpcResponse::Ok,
                }
            });
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });

    let mut attached =
        GuiEngineBridge::startup_for_test(cfg_path_attached, rt_dir_attached).unwrap();
    assert_eq!(attached.mode(), RuntimeMode::AttachedClient);

    let mut embedded =
        GuiEngineBridge::startup_for_test(cfg_path_embedded, rt_dir_embedded).unwrap();
    assert_eq!(embedded.mode(), RuntimeMode::AttachedClient);

    // 1. Live parameter + group toggle + output enable diff
    let mut step1 = cfg.clone();
    step1.inputs[0].gain_db = -4.5;
    step1.outputs[0].enabled = false;
    step1.graph.as_mut().unwrap().nodes[2].enabled = false;
    step1.graph.as_mut().unwrap().node_groups[0].bypass = true;

    attached.commit(step1.clone()).unwrap();
    attached.finish_background_commit_for_test().unwrap();
    embedded.commit(step1.clone()).unwrap();
    embedded.finish_background_commit_for_test().unwrap();
    assert_eq!(attached.committed_config(), &step1.normalized());
    assert_eq!(embedded.committed_config(), &step1.normalized());
    assert_eq!(
        daemon_rt.lock().unwrap().config(),
        attached.committed_config()
    );

    // 2. Structural topology diff (insert a limiter node)
    let mut step2 = step1.clone();
    if let Some(ref mut g) = step2.graph {
        g.nodes.push(node("n-lim", GraphNodeKind::Limiter, None));
        g.edges[1] = edge("g-1", "n-lim");
        g.edges.push(edge("n-lim", "n-out"));
    }

    attached.commit(step2.clone()).unwrap();
    embedded.commit(step2.clone()).unwrap();
    assert_eq!(attached.committed_config(), &step2.normalized());
    assert_eq!(embedded.committed_config(), &step2.normalized());
    assert_eq!(
        daemon_rt.lock().unwrap().config(),
        attached.committed_config()
    );

    stop_flag.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = attached.shutdown();
    let _ = embedded.shutdown();
    let _ = fs::remove_dir_all(&dir_attached);
    let _ = fs::remove_dir_all(&dir_embedded);
}

fn assert_app_bridge_runtime_converged(app: &mut VoxidApp) {
    // The change of a device goes out in the background (root ADR 0278).
    app.finish_loading_audio_for_test();
    let bridge = app.bridge_for_test().expect("bridge must be initialized");
    assert_eq!(&app.desired_config, bridge.committed_config());
    if let Some(rt_cfg) = bridge.runtime_config() {
        assert_eq!(&app.desired_config, rt_cfg);
    }
    let ch_in = app
        .state
        .channel(ChannelId(0))
        .expect("input channel 0 must be projected");
    assert_eq!(ch_in.enabled, app.desired_config.inputs[0].enabled);
    assert!((ch_in.gain_db - app.desired_config.inputs[0].gain_db).abs() < 1e-4);

    let ch_out = app
        .state
        .channel(ChannelId(OUTPUT_CHANNEL_ID_OFFSET))
        .expect("output channel 0 must be projected");
    assert_eq!(ch_out.enabled, app.desired_config.outputs[0].enabled);
}

#[gpui::test]
fn adr0158_i5_a4_state_action_undo_redo_reconciles_engine(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i5_a4");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    let cfg = make_test_config();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));

    app.update(cx, |this, _cx| {
        assert_app_bridge_runtime_converged(this);
        let initial_cfg = this.desired_config.clone();
        let initial_swaps = this
            .bridge_for_test()
            .unwrap()
            .structural_graph_swap_count();

        // 1. Live gain change
        assert!(this.dispatch_with_undo(StateAction::SetInputGainDb {
            id: "mic".to_string(),
            gain_db: -6.0,
        }));
        assert_app_bridge_runtime_converged(this);
        let step1_cfg = this.desired_config.clone();

        // 1b. Live pan change (clamped to [-1.0, 1.0])
        assert!(this.dispatch_with_undo(StateAction::SetInputPan {
            id: "mic".to_string(),
            pan: 1.5,
        }));
        assert!((this.desired_config.inputs[0].pan - 1.0).abs() < 1e-5);
        assert!((this.state.channel(ChannelId(0)).unwrap().pan - 1.0).abs() < 1e-5);
        assert_app_bridge_runtime_converged(this);
        let step1b_cfg = this.desired_config.clone();

        // 1c. Drag coalescing via finish_config_drag
        this.drag_start_config_snapshot = Some(this.desired_config.clone());
        assert!(this.commit_config_live(StateAction::SetInputPan {
            id: "mic".to_string(),
            pan: -0.25,
        }));
        assert!(this.commit_config_live(StateAction::SetInputPan {
            id: "mic".to_string(),
            pan: -0.5,
        }));
        assert!(this.finish_config_drag());
        assert!((this.desired_config.inputs[0].pan - (-0.5)).abs() < 1e-5);
        assert_app_bridge_runtime_converged(this);
        let step1c_cfg = this.desired_config.clone();

        // 2. Disable input device -> ADR 0109 syncs matching Input graph node
        assert!(this.dispatch_with_undo(StateAction::SetInputEnabled {
            id: "mic".to_string(),
            enabled: false,
        }));
        assert!(!this.desired_config.inputs[0].enabled);
        assert!(
            !this
                .desired_config
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-in")
                .unwrap()
                .enabled,
            "ADR 0109: disabling input device must disable matching graph Input node"
        );
        assert_app_bridge_runtime_converged(this);
        let step2_cfg = this.desired_config.clone();

        // 3. Re-enable Input graph node -> ADR 0109 syncs matching input device
        assert!(this.dispatch_with_undo(StateAction::SetGraphNodeEnabled {
            node_id: "n-in".to_string(),
            enabled: true,
        }));
        assert!(this.desired_config.inputs[0].enabled);
        assert!(
            this.desired_config
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-in")
                .unwrap()
                .enabled
        );
        assert_app_bridge_runtime_converged(this);
        let step3_cfg = this.desired_config.clone();

        // 4. Bypass node group
        assert!(this.dispatch_with_undo(StateAction::SetNodeGroupBypass {
            group_id: "g-1".to_string(),
            bypass: true,
        }));
        assert!(this.desired_config.graph.as_ref().unwrap().node_groups[0].bypass);
        assert_app_bridge_runtime_converged(this);
        let step4_cfg = this.desired_config.clone();

        // 5. Disable output bus -> ADR 0109 + IoDriver::set_output_enabled
        assert!(this.dispatch_with_undo(StateAction::SetBusEnabled {
            id: "stream".to_string(),
            enabled: false,
        }));
        assert!(!this.desired_config.outputs[0].enabled);
        assert!(
            !this
                .desired_config
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-out")
                .unwrap()
                .enabled
        );
        this.finish_loading_audio_for_test();
        assert!(
            !this
                .bridge_for_test()
                .unwrap()
                .runtime_config_for_test()
                .unwrap()
                .outputs[0]
                .enabled
        );
        assert_app_bridge_runtime_converged(this);
        let step5_cfg = this.desired_config.clone();

        // None of these live actions should trigger a structural graph swap.
        assert_eq!(
            this.bridge_for_test()
                .unwrap()
                .structural_graph_swap_count(),
            initial_swaps
        );

        // Error case: invalid target leaves desired_config untouched and sets last_error.
        assert!(!this.dispatch_with_undo(StateAction::SetInputGainDb {
            id: "nonexistent".to_string(),
            gain_db: -3.0,
        }));
        assert!(this.last_error.is_some());
        assert_eq!(this.desired_config, step5_cfg);
        assert_app_bridge_runtime_converged(this);

        // Undo all 5 steps back to initial_cfg
        assert!(this.undo_config());
        assert_eq!(this.desired_config, step4_cfg);
        assert_app_bridge_runtime_converged(this);

        assert!(this.undo_config());
        assert_eq!(this.desired_config, step3_cfg);
        assert_app_bridge_runtime_converged(this);

        assert!(this.undo_config());
        assert_eq!(this.desired_config, step2_cfg);
        assert_app_bridge_runtime_converged(this);

        assert!(this.undo_config());
        assert_eq!(this.desired_config, step1c_cfg);
        assert_app_bridge_runtime_converged(this);

        assert!(this.undo_config());
        assert_eq!(this.desired_config, step1b_cfg);
        assert_app_bridge_runtime_converged(this);

        assert!(this.undo_config());
        assert_eq!(this.desired_config, step1_cfg);
        assert_app_bridge_runtime_converged(this);

        assert!(this.undo_config());
        assert_eq!(this.desired_config, initial_cfg);
        assert_app_bridge_runtime_converged(this);
        assert!(!this.undo_config());

        // Redo all steps back to step5_cfg
        for expected in [
            &step1_cfg,
            &step1b_cfg,
            &step1c_cfg,
            &step2_cfg,
            &step3_cfg,
            &step4_cfg,
            &step5_cfg,
        ] {
            assert!(this.redo_config());
            assert_eq!(&this.desired_config, expected);
            assert_app_bridge_runtime_converged(this);
        }
        assert!(!this.redo_config());

        assert_eq!(
            this.bridge_for_test()
                .unwrap()
                .structural_graph_swap_count(),
            initial_swaps
        );

        if let Some(b) = this.bridge_mut_for_test() {
            let _ = b.shutdown();
        }
    });

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0158_bridge_commit_failure_rollback_and_mixed_graph_mixer_undo(
    cx: &mut gpui::TestAppContext,
) {
    // 1. Bridge commit failure rollback via AttachedClient rejecting CommitConfig
    let dir = temp_dir("rollback");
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
    let status = runtime.status();
    let cfg_srv = cfg.clone();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop_flag);
    let handle = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| match req {
                IpcRequest::Status => IpcResponse::Status(status.clone()),
                IpcRequest::GetConfig => IpcResponse::Config(cfg_srv.clone()),
                IpcRequest::CommitConfig { .. } => IpcResponse::Error {
                    code: "rejected".to_string(),
                    message: "simulated commit failure".to_string(),
                },
                _ => IpcResponse::Ok,
            });
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        let before = this.desired_config.clone();
        let mut next_graph = before.graph.clone().unwrap();
        next_graph
            .nodes
            .push(node("n-lim", GraphNodeKind::Limiter, None));
        next_graph.edges[1] = edge("g-1", "n-lim");
        next_graph.edges.push(edge("n-lim", "n-out"));

        // Structural commit fails on daemon -> desired_config and undo_stack must roll back
        assert!(!this.dispatch_with_undo(StateAction::SetGraph { graph: next_graph }));
        assert!(this.last_error.is_some());
        assert_eq!(this.desired_config, before);
        assert!(this.undo_stack.is_empty());

        if let Some(b) = this.bridge_mut_for_test() {
            let _ = b.shutdown();
        }
    });
    stop_flag.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir);

    // 2. Mixed graph + mixer undo/redo on unified undo_stack/redo_stack
    let dir2 = temp_dir("mixed_undo");
    let cfg_path2 = dir2.join("config.toml");
    let rt_dir2 = dir2.join("rt");
    fs::create_dir_all(&rt_dir2).unwrap();
    vfs::save_config(&cfg_path2, &cfg).unwrap();

    let app2 =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path2, rt_dir2));
    app2.update(cx, |this, _cx| {
        let c0 = this.desired_config.clone();

        // Mixer pan
        assert!(this.dispatch_with_undo(StateAction::SetInputPan {
            id: "mic".to_string(),
            pan: -0.4,
        }));
        let c1 = this.desired_config.clone();

        // Graph structural edit (add limiter)
        let mut g2 = c1.graph.clone().unwrap();
        g2.nodes.push(node("n-lim", GraphNodeKind::Limiter, None));
        g2.edges[1] = edge("g-1", "n-lim");
        g2.edges.push(edge("n-lim", "n-out"));
        assert!(this.dispatch_with_undo(StateAction::SetGraph { graph: g2 }));
        let c2 = this.desired_config.clone();

        // Mixer gain
        assert!(this.dispatch_with_undo(StateAction::SetInputGainDb {
            id: "mic".to_string(),
            gain_db: -6.0,
        }));
        let c3 = this.desired_config.clone();

        assert_eq!(this.undo_stack.len(), 3);
        assert!(this.undo_config());
        assert_eq!(this.desired_config, c2);
        assert!(this.undo_config());
        assert_eq!(this.desired_config, c1);
        assert!(this.undo_config());
        assert_eq!(this.desired_config, c0);
        assert!(!this.undo_config());

        assert!(this.redo_config());
        assert_eq!(this.desired_config, c1);
        assert!(this.redo_config());
        assert_eq!(this.desired_config, c2);
        assert!(this.redo_config());
        assert_eq!(this.desired_config, c3);
        assert!(!this.redo_config());

        if let Some(b) = this.bridge_mut_for_test() {
            let _ = b.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir2);
}
