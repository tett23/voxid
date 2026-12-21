use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, SpeakerBaseline, VoiceProfileConfig, VoiceTuningMode, VoxidConfig,
};
use voxid::edit;
use voxid::engine::{
    AudioEngineRuntime, CompiledAudioGraph, EngineCommand, GraphNodeParamKey, IpcRequest,
    IpcResponse, IpcServer, RuntimeLock, RuntimeMode, engine_endpoint,
};
use voxid::fs as vfs;
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx59-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn vc_config(with_vc_node: bool) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));

    let mut nodes = vec![GraphNodeConfig {
        id: "n-in".to_string(),
        kind: GraphNodeKind::Input,
        label: None,
        device_id: Some("in-1".to_string()),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 40.0, y: 80.0 },
        params: BTreeMap::new(),
    }];
    if with_vc_node {
        nodes.push(GraphNodeConfig {
            id: "n-vc".to_string(),
            kind: GraphNodeKind::VoiceConversion,
            label: None,
            device_id: None,
            enabled: true,
            bypass: false,
            position: NodePosition { x: 220.0, y: 80.0 },
            params: BTreeMap::new(),
        });
    }
    nodes.push(GraphNodeConfig {
        id: "n-out".to_string(),
        kind: GraphNodeKind::Output,
        label: None,
        device_id: Some("out-1".to_string()),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 400.0, y: 80.0 },
        params: BTreeMap::new(),
    });

    let edges = if with_vc_node {
        vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-vc".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-vc".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ]
    } else {
        vec![GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-in".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-out".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        }]
    };

    cfg.graph = Some(AudioGraphConfig {
        nodes,
        edges,
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn make_profile(
    id: &str,
    mode: VoiceTuningMode,
    [pitch, formant, width, mix]: [f32; 4],
    target_f0_hz: Option<f32>,
    baseline_f0_hz: Option<f32>,
) -> VoiceProfileConfig {
    let mut p = edit::create_voice_profile(id, Some(id), mode).unwrap();
    p.params.pitch_semitones = pitch;
    p.params.formant_shift_st = formant;
    p.params.stereo_width_pct = width;
    p.params.mix_pct = mix;
    p.target_f0_hz = target_f0_hz;
    p.baseline = baseline_f0_hz.map(|hz| SpeakerBaseline {
        f0_median_hz: hz,
        f0_iqr_hz: 10.0,
        formant_ratios: [1.0; 3],
        sample_duration_ms: 1000,
    });
    p
}

#[test]
fn adr0059_compiled_graph_updates_target_and_baseline_f0() {
    let cfg = vc_config(true);
    let mut graph = CompiledAudioGraph::compile(&cfg, 256).unwrap();
    let vc_idx = cfg
        .graph
        .as_ref()
        .unwrap()
        .validate_and_sort(&cfg.inputs, &cfg.outputs)
        .unwrap()
        .iter()
        .position(|id| id == "n-vc")
        .unwrap();

    graph.set_node_param(
        vc_idx,
        GraphNodeParamKey::VoiceTuningMode,
        VoiceTuningMode::Sampled.to_param_f32(),
    );
    graph.set_node_param(vc_idx, GraphNodeParamKey::BaselineF0Hz, 120.0);
    graph.set_node_param(vc_idx, GraphNodeParamKey::TargetF0Hz, 240.0);
    let eff_octave_up = graph
        .voice_conversion_processor(vc_idx)
        .unwrap()
        .effective_params();
    assert!((eff_octave_up.pitch_semitones - 12.0).abs() < 1e-3);

    graph.set_node_param(vc_idx, GraphNodeParamKey::TargetF0Hz, 120.0);
    let eff_unison = graph
        .voice_conversion_processor(vc_idx)
        .unwrap()
        .effective_params();
    assert!(eff_unison.pitch_semitones.abs() < 1e-3);
}

#[test]
fn adr0059_i1_a1_switch_profile_noop_when_active_and_synced() {
    let dir = temp_dir("i1");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    let prof_a = make_profile(
        "prof-a",
        VoiceTuningMode::Sampled,
        [1.5, -0.5, 110.0, 85.0],
        Some(220.0),
        Some(140.0),
    );
    vfs::save_profile(&cfg_path, &prof_a).unwrap();
    let cfg = edit::apply_voice_profile_to_config(&vc_config(true), &prof_a)
        .unwrap()
        .normalized();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    // Verify with the in-process test daemon
    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    assert_eq!(bridge.active_profile_id(), Some("prof-a"));
    assert!(!bridge.pending_save());
    let disk_before = fs::read_to_string(&cfg_path).unwrap();

    let returned = bridge.switch_profile("prof-a").unwrap();
    assert_eq!(returned.id, "prof-a");
    assert!(!bridge.pending_save());
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), disk_before);
    bridge.shutdown().unwrap();

    // Verify in AttachedClient mode that zero IPC requests are sent on no-op
    let rt_dir_att = dir.join("r2");
    fs::create_dir_all(&rt_dir_att).unwrap();
    let _daemon_lock = RuntimeLock::acquire(&rt_dir_att).unwrap();
    let sock_path = engine_endpoint(&rt_dir_att);
    let server = IpcServer::bind(&sock_path).unwrap();
    let runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let status = runtime.status();
    let recorded = Arc::new(Mutex::new(Vec::<IpcRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);
    let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop_flag);
    let cfg_srv = cfg;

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

    let mut attached = GuiEngineBridge::startup_for_test(cfg_path, rt_dir_att).unwrap();
    assert_eq!(attached.mode(), RuntimeMode::AttachedClient);
    recorded.lock().unwrap().clear();

    let returned_att = attached.switch_profile("prof-a").unwrap();
    assert_eq!(returned_att.id, "prof-a");
    assert!(!attached.pending_save());
    assert!(
        recorded.lock().unwrap().is_empty(),
        "expected no IPC commands on synced no-op switch"
    );

    stop_flag.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    attached.shutdown().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0059_i2_a2_switch_profile_updates_voice_conversion_without_stop() {
    let dir = temp_dir("i2");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    let prof_a = make_profile(
        "prof-a",
        VoiceTuningMode::Manual,
        [0.0, 0.0, 100.0, 100.0],
        None,
        None,
    );
    let prof_b = make_profile(
        "prof-b",
        VoiceTuningMode::Sampled,
        [3.0, -2.0, 125.0, 90.0],
        Some(240.0),
        Some(150.0),
    );
    vfs::save_profile(&cfg_path, &prof_a).unwrap();
    vfs::save_profile(&cfg_path, &prof_b).unwrap();

    let initial_cfg = edit::apply_voice_profile_to_config(&vc_config(true), &prof_a)
        .unwrap()
        .normalized();
    vfs::save_config(&cfg_path, &initial_cfg).unwrap();

    // 1. In-process test daemon: switching A -> B sets pending_save without synchronous disk write
    let mut embedded = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    let disk_before = fs::read_to_string(&cfg_path).unwrap();
    embedded.switch_profile("prof-b").unwrap();
    assert_eq!(embedded.active_profile_id(), Some("prof-b"));
    assert!(embedded.pending_save());
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), disk_before);
    embedded.flush_pending_save().unwrap();
    assert!(!embedded.pending_save());
    assert_eq!(
        vfs::load_config(&cfg_path)
            .unwrap()
            .unwrap()
            .active_profile
            .as_deref(),
        Some("prof-b")
    );
    embedded.shutdown().unwrap();

    // 2. AttachedClient: verify exact SetGraphNodeParam commands and zero ReloadConfig
    vfs::save_config(&cfg_path, &initial_cfg).unwrap();
    let rt_dir_att = dir.join("r2");
    fs::create_dir_all(&rt_dir_att).unwrap();
    let _daemon_lock = RuntimeLock::acquire(&rt_dir_att).unwrap();
    let sock_path = engine_endpoint(&rt_dir_att);
    let server = IpcServer::bind(&sock_path).unwrap();
    let runtime =
        AudioEngineRuntime::new_in_process(initial_cfg.clone(), RuntimeMode::HeadlessDaemon)
            .unwrap();
    let expected_vc_idx = runtime.graph_node_index("n-vc").unwrap();
    let status = runtime.status();
    let recorded = Arc::new(Mutex::new(Vec::<IpcRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);
    let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop_flag);
    let cfg_srv = initial_cfg.clone();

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

    let mut attached = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir_att).unwrap();
    assert_eq!(attached.mode(), RuntimeMode::AttachedClient);
    recorded.lock().unwrap().clear();

    // Switch A -> B
    attached.switch_profile("prof-b").unwrap();
    assert_eq!(attached.active_profile_id(), Some("prof-b"));
    assert!(attached.pending_save());

    let reqs_ab = {
        let mut guard = recorded.lock().unwrap();
        std::mem::take(&mut *guard)
    };
    assert!(
        !reqs_ab
            .iter()
            .any(|r| matches!(r, IpcRequest::ReloadConfig)),
        "ReloadConfig must not be sent during profile switch"
    );
    let sent_params: Vec<(usize, GraphNodeParamKey, f32)> = reqs_ab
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
            (
                expected_vc_idx,
                GraphNodeParamKey::VoiceTuningMode,
                VoiceTuningMode::Sampled.to_param_f32(),
            ),
            (expected_vc_idx, GraphNodeParamKey::LatencyMode, 0.0),
            (expected_vc_idx, GraphNodeParamKey::PitchSemitones, 3.0),
            (expected_vc_idx, GraphNodeParamKey::FormantShiftSt, -2.0),
            (expected_vc_idx, GraphNodeParamKey::StereoWidthPct, 125.0),
            (expected_vc_idx, GraphNodeParamKey::MixPct, 90.0),
            (expected_vc_idx, GraphNodeParamKey::BreathinessPct, 0.0),
            (expected_vc_idx, GraphNodeParamKey::SpectralTiltDb, 0.0),
            (expected_vc_idx, GraphNodeParamKey::TargetF0Hz, 240.0),
            (expected_vc_idx, GraphNodeParamKey::BaselineF0Hz, 150.0),
        ]
    );

    // Mutate node param locally so active profile "prof-b" is out of sync, then re-select "prof-b"
    attached.flush_pending_save().unwrap();
    assert!(!attached.pending_save());
    attached
        .set_graph_node_param("n-vc", "target_f0_hz", toml::Value::Float(190.0))
        .unwrap();
    attached.flush_pending_save().unwrap();
    recorded.lock().unwrap().clear();

    attached.switch_profile("prof-b").unwrap();
    assert!(attached.pending_save());
    let reqs_resync = {
        let mut guard = recorded.lock().unwrap();
        std::mem::take(&mut *guard)
    };
    assert!(
        reqs_resync.iter().any(|r| matches!(
            r,
            IpcRequest::SendCommand(EngineCommand::SetGraphNodeParam {
                key: GraphNodeParamKey::TargetF0Hz,
                value,
                ..
            }) if (*value - 240.0).abs() < 1e-5
        )),
        "expected TargetF0Hz to be re-synced when node drifted from active profile"
    );

    stop_flag.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    attached.shutdown().unwrap();

    // 3. Graph with 0 VoiceConversion nodes: no commands sent, active_profile updated, pending_save == true
    let cfg_no_vc = vc_config(false);
    vfs::save_config(&cfg_path, &cfg_no_vc).unwrap();
    let rt_dir_no_vc = dir.join("rt-no-vc");
    fs::create_dir_all(&rt_dir_no_vc).unwrap();
    let mut no_vc_bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir_no_vc).unwrap();
    no_vc_bridge.switch_profile("prof-b").unwrap();
    assert_eq!(no_vc_bridge.active_profile_id(), Some("prof-b"));
    assert!(no_vc_bridge.pending_save());
    no_vc_bridge.shutdown().unwrap();

    let _ = fs::remove_dir_all(&dir);
}
