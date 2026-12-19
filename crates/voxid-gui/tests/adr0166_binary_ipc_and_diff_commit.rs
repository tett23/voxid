#![cfg(all(unix, not(target_family = "wasm")))]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use voxid::config::{
    AudioGraphConfig, DuckingTarget, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    InputDevice, MixerSend, NodePosition, OutputDevice, SendTap, SidechainDuckingConfig,
    VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, EngineError, IpcRequest, IpcResponse, IpcServer,
    LiveCommitPayload, PersistentIpcClient, RuntimeLock, RuntimeMode, apply_live_commit_on_runtime,
    commit_config_on_runtime, negotiate_hello_response, socket_file_path,
};
use voxid::fs as vfs;
use voxid::mixer::InputId;
use voxid_gui::bridge::GuiEngineBridge;

fn temp_dir(name: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from("/tmp").join(format!("vx166-{name}-{}-{seq}", std::process::id()));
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

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.sends.push(MixerSend {
        input_id: "mic".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.ducking.push(SidechainDuckingConfig {
        id: "duck1".to_string(),
        trigger_source_id: "mic".to_string(),
        target_id: DuckingTarget::OutputBus("main".to_string()),
        threshold_db: -24.0,
        range_db: -12.0,
        ratio: 4.0,
        attack_ms: 10.0,
        hold_ms: 50.0,
        release_ms: 200.0,
        enabled: true,
    });
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-in", GraphNodeKind::Input, Some("mic")),
            node("n-out", GraphNodeKind::Output, Some("main")),
        ],
        edges: vec![edge("n-in", "n-out")],
        node_groups: Vec::new(),
    });
    cfg = cfg.normalized();
    cfg.validate().unwrap();
    cfg
}

fn spawn_binary_daemon(
    rt_dir: &Path,
    cfg: VoxidConfig,
) -> (
    Arc<IpcServer>,
    Arc<Mutex<AudioEngineRuntime>>,
    Arc<AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let lock = RuntimeLock::acquire(rt_dir).expect("acquire lock");
    let sock_path = socket_file_path(rt_dir);
    let server = Arc::new(IpcServer::bind(&sock_path).expect("bind server"));
    let runtime = Arc::new(Mutex::new(
        AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap(),
    ));
    let srv = Arc::clone(&server);
    let rt_srv = Arc::clone(&runtime);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);

    let handle = std::thread::spawn(move || {
        let _keep_lock = lock;
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = srv.poll(|req| {
                let mut rt = rt_srv.lock().unwrap();
                match req {
                    IpcRequest::Hello { protocol_version } => {
                        negotiate_hello_response(protocol_version, None, rt.config_revision())
                    }
                    IpcRequest::Status => IpcResponse::Status(rt.status()),
                    IpcRequest::GetConfig => IpcResponse::Config(rt.config().clone()),
                    IpcRequest::LiveCommit(payload) => {
                        match apply_live_commit_on_runtime(&mut rt, &payload, None) {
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
            std::thread::sleep(Duration::from_millis(1));
        }
    });

    (server, runtime, stop, handle)
}

#[test]
fn adr0166_i1_i3_a3_live_commit_avoids_full_config_and_handles_revision_mismatch() {
    let dir = temp_dir("diff-commit");
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let cfg = sample_config();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let (server, daemon_rt, stop, handle) = spawn_binary_daemon(&rt_dir, cfg.clone());
    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    assert_eq!(bridge.mode(), RuntimeMode::AttachedClient);

    // 1. Live parameter changes must send LiveCommitReq only (zero CommitConfigFullReq).
    let mut live = cfg.clone();
    live.inputs[0].gain_db = -3.5;
    live.inputs[0].pan = 0.25;
    bridge.commit(live.clone()).unwrap();
    assert_eq!(server.live_commit_count(), 1);
    assert_eq!(server.full_commit_count(), 0);
    assert_eq!(bridge.committed_config(), &live.normalized());
    assert_eq!(daemon_rt.lock().unwrap().config(), &live.normalized());
    assert_eq!(
        bridge.config_revision(),
        daemon_rt.lock().unwrap().config_revision()
    );

    // 2. External revision bump causes RevisionMismatchResp -> client resyncs and retries once.
    {
        let mut rt = daemon_rt.lock().unwrap();
        let mut external = rt.config().clone();
        external.outputs[0].gain_db = -2.0;
        commit_config_on_runtime(&mut rt, external, None).unwrap();
    }
    let mut after_ext = live.clone();
    after_ext.inputs[0].gain_db = -5.0;
    bridge.commit(after_ext.clone()).unwrap();
    assert_eq!(bridge.committed_config().inputs[0].gain_db, -5.0);
    assert_eq!(daemon_rt.lock().unwrap().config().inputs[0].gain_db, -5.0);
    assert_eq!(
        bridge.config_revision(),
        daemon_rt.lock().unwrap().config_revision()
    );
    assert_eq!(server.full_commit_count(), 0);

    // 3. SetDuckingRule (non-enabled field change) falls back to CommitConfigFullReq.
    let mut duck_changed = bridge.committed_config().clone();
    duck_changed.ducking[0].threshold_db = -18.0;
    bridge.commit(duck_changed.clone()).unwrap();
    assert_eq!(server.full_commit_count(), 1);
    assert_eq!(
        daemon_rt.lock().unwrap().config().ducking[0].threshold_db,
        -18.0
    );

    // 4. Structural change (insert graph node) falls back to CommitConfigFullReq.
    let mut structural = bridge.committed_config().clone();
    if let Some(ref mut g) = structural.graph {
        g.nodes.push(node("n-lim", GraphNodeKind::Limiter, None));
        g.edges = vec![edge("n-in", "n-lim"), edge("n-lim", "n-out")];
    }
    bridge.commit(structural.clone()).unwrap();
    assert_eq!(server.full_commit_count(), 2);
    assert_eq!(
        daemon_rt
            .lock()
            .unwrap()
            .config()
            .graph
            .as_ref()
            .unwrap()
            .nodes
            .len(),
        3
    );

    // 5. Non-finite f32 gain is rejected by daemon handler without mutating state.
    let rev_before_nan = daemon_rt.lock().unwrap().config_revision();
    let bad_payload = LiveCommitPayload {
        expected_revision: rev_before_nan,
        commands: vec![EngineCommand::SetInputGainDb {
            id: InputId(0),
            gain_db: f32::NAN,
        }],
        input_driver_toggles: Vec::new(),
        output_driver_toggles: Vec::new(),
    };
    let mut client = PersistentIpcClient::new(server.path().to_path_buf());
    let resp = client.send(&IpcRequest::LiveCommit(bad_payload)).unwrap();
    assert!(matches!(resp, IpcResponse::Error { .. }));
    assert_eq!(daemon_rt.lock().unwrap().config_revision(), rev_before_nan);

    let _ = bridge.shutdown();
    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0166_i5_a4_persistent_connection_reuses_socket_and_reconnects_once() {
    let dir = temp_dir("persistent");
    let rt_dir = dir.join("rt");
    let cfg = sample_config();
    let (server, daemon_rt, stop, handle) = spawn_binary_daemon(&rt_dir, cfg);
    let sock_path = socket_file_path(&rt_dir);

    let mut client = PersistentIpcClient::new(sock_path.clone());
    let hello = client.connect_and_hello().unwrap();
    let mut rev = match hello {
        IpcResponse::Hello {
            config_revision, ..
        } => config_revision,
        other => panic!("unexpected Hello response: {other:?}"),
    };
    let accepts_initial = server.accept_count();
    assert_eq!(accepts_initial, 1);

    // 100 consecutive gain updates over a single accepted connection.
    for i in 0..100u32 {
        let gain_db = -((i % 20) as f32) * 0.5;
        let resp = client
            .send(&IpcRequest::LiveCommit(LiveCommitPayload {
                expected_revision: rev,
                commands: vec![EngineCommand::SetInputGainDb {
                    id: InputId(0),
                    gain_db,
                }],
                input_driver_toggles: Vec::new(),
                output_driver_toggles: Vec::new(),
            }))
            .unwrap();
        match resp {
            IpcResponse::Ack(ack) => {
                assert_eq!(ack.config_revision, rev + 1);
                rev = ack.config_revision;
            }
            other => panic!("expected Ack, got {other:?}"),
        }
    }
    assert_eq!(server.accept_count(), 1);
    assert_eq!(server.live_commit_count(), 100);
    assert_eq!(server.full_commit_count(), 0);
    assert_eq!(client.reconnect_count(), 0);

    // Simulate server EOF disconnect -> client reconnects once and completes next command.
    server.disconnect_all_clients();
    let resp = client
        .send(&IpcRequest::LiveCommit(LiveCommitPayload {
            expected_revision: rev,
            commands: vec![EngineCommand::SetInputGainDb {
                id: InputId(0),
                gain_db: -4.0,
            }],
            input_driver_toggles: Vec::new(),
            output_driver_toggles: Vec::new(),
        }))
        .unwrap();
    match resp {
        IpcResponse::Ack(ack) => assert_eq!(ack.config_revision, rev + 1),
        other => panic!("expected Ack after reconnect, got {other:?}"),
    }
    assert_eq!(client.reconnect_count(), 1);
    assert_eq!(server.accept_count(), 2);

    // Revision mismatch prevents double-application if replayed with stale expected_revision.
    let stale_resp = client
        .send(&IpcRequest::LiveCommit(LiveCommitPayload {
            expected_revision: rev,
            commands: vec![EngineCommand::SetInputGainDb {
                id: InputId(0),
                gain_db: -10.0,
            }],
            input_driver_toggles: Vec::new(),
            output_driver_toggles: Vec::new(),
        }))
        .unwrap();
    assert_eq!(
        stale_resp,
        IpcResponse::RevisionMismatch(voxid::engine::RevisionMismatchPayload {
            current_revision: rev + 1,
        })
    );
    assert_eq!(daemon_rt.lock().unwrap().config().inputs[0].gain_db, -4.0);

    // Stop daemon and remove socket -> returns EngineError::NotRunning after at most 1 reconnect.
    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    drop(server);
    let err = client
        .send(&IpcRequest::LiveCommit(LiveCommitPayload {
            expected_revision: rev + 1,
            commands: vec![EngineCommand::SetInputGainDb {
                id: InputId(0),
                gain_db: -1.0,
            }],
            input_driver_toggles: Vec::new(),
            output_driver_toggles: Vec::new(),
        }))
        .unwrap_err();
    assert_eq!(err, EngineError::NotRunning);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0166_i1_i3_empty_live_commit_is_noop() {
    let dir = temp_dir("empty");
    let rt_dir = dir.join("rt");
    let cfg = sample_config();
    let (server, daemon_rt, stop, handle) = spawn_binary_daemon(&rt_dir, cfg.clone());
    let mut client = PersistentIpcClient::new(server.path().to_path_buf());

    let rev0 = daemon_rt.lock().unwrap().config_revision();
    let resp = client
        .send(&IpcRequest::LiveCommit(LiveCommitPayload {
            expected_revision: rev0,
            commands: Vec::new(),
            input_driver_toggles: Vec::new(),
            output_driver_toggles: Vec::new(),
        }))
        .unwrap();
    assert_eq!(
        resp,
        IpcResponse::Ack(voxid::engine::AckPayload {
            config_revision: rev0,
        })
    );
    assert_eq!(daemon_rt.lock().unwrap().config_revision(), rev0);
    assert_eq!(daemon_rt.lock().unwrap().config(), &cfg);

    // Stale expected_revision (rev - 1 / rev + 1 / u64::MAX) returns RevisionMismatch without mutation.
    for bad_rev in [rev0.wrapping_sub(1), rev0 + 1, u64::MAX] {
        let mm = client
            .send(&IpcRequest::LiveCommit(LiveCommitPayload {
                expected_revision: bad_rev,
                commands: vec![EngineCommand::SetInputGainDb {
                    id: InputId(0),
                    gain_db: -9.0,
                }],
                input_driver_toggles: Vec::new(),
                output_driver_toggles: Vec::new(),
            }))
            .unwrap();
        assert_eq!(
            mm,
            IpcResponse::RevisionMismatch(voxid::engine::RevisionMismatchPayload {
                current_revision: rev0,
            })
        );
    }
    assert_eq!(daemon_rt.lock().unwrap().config().inputs[0].gain_db, 0.0);

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir);
}
