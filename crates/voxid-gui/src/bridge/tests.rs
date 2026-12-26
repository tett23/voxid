use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use voxid::config::{
    ChannelGroup, GroupKind, InputDevice, InputSoloMode, InputSourceKind, OutputDevice,
    OutputTargetKind,
};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "macos")]
fn temp_dir(label: &str) -> PathBuf {
    let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voxid-{label}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0129_a4_daemon_ipc_mute_and_group_enabled_use_live_commands() {
    let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voxid-adr0129-bridge-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        id: "mic-1".to_string(),
        name: "Mic 1".to_string(),
        enabled: true,
        source_kind: InputSourceKind::Virtual,
        app_selector: None,
        driver_device: None,
        audio_file: None,
        gain_db: 0.0,
        pan: 0.0,
        mute: false,
        solo: InputSoloMode::Off,
        phase_invert: false,
        delay_ms: 0.0,
        bypass: false,
        channel_mode: Default::default(),
        eq: Default::default(),
        mute_system_output: false,
    });
    cfg.outputs.push(OutputDevice {
        id: "bus-1".to_string(),
        name: "Bus 1".to_string(),
        enabled: true,
        target_kind: OutputTargetKind::Virtual,
        driver_device: None,
        gain_db: 0.0,
        mute: false,
        monitor: false,
        eq: Default::default(),
    });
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
    vfs::save_config(&cfg_path, &cfg).unwrap();

    // Live IPC commands are handled by the attached daemon (`voxid::host`), never by
    // the GUI process (root ADR 0226 section 8).
    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    assert_eq!(bridge.mode(), RuntimeMode::AttachedClient);

    for req in [
        IpcRequest::DevicesMute {
            id: "mic-1".to_string(),
            kind: Some("input".to_string()),
            muted: true,
        },
        IpcRequest::BusMute {
            id: "bus-1".to_string(),
            muted: true,
        },
        IpcRequest::GroupEnabled {
            id: "grp-1".to_string(),
            enabled: false,
        },
    ] {
        assert!(matches!(
            bridge.send_ipc_request_for_test(req),
            IpcResponse::Ok
        ));
    }
    // The daemon applies these as live engine commands. The file does not have the values, so
    // they are unsaved edits, and the config says what the engine plays (root ADR 0241).
    bridge.sync_remote_config_if_stale().unwrap();
    assert!(bridge.config().inputs[0].mute);
    assert!(bridge.config().outputs[0].mute);
    assert!(!bridge.config().groups[0].enabled);
    assert!(matches!(
        bridge.send_ipc_request_for_test(IpcRequest::Status),
        IpcResponse::Status(_)
    ));

    // ReloadConfig keeps them.
    assert!(matches!(
        bridge.send_ipc_request_for_test(IpcRequest::ReloadConfig),
        IpcResponse::Ok
    ));
    bridge.sync_remote_config_if_stale().unwrap();
    assert!(bridge.config().inputs[0].mute);
    assert!(bridge.config().outputs[0].mute);
    assert!(!bridge.config().groups[0].enabled);

    bridge.shutdown().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0133_a5_update_ducking_rule_live_without_structural_rebuild() {
    let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voxid-adr0133-a5-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    std::fs::create_dir_all(&rt_dir).unwrap();

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("bgm", "BGM"));
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    cfg.ducking.push(SidechainDuckingConfig::new(
        "duck-live",
        "mic",
        DuckingTarget::Input("bgm".to_string()),
    ));
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    assert_eq!(bridge.structural_rebuilds, 0);

    bridge
        .update_ducking_rule(
            "duck-live",
            DuckingRuleUpdate {
                threshold_db: Some(-42.0),
                range_db: Some(-24.0),
                ratio: Some(10.0),
                ..Default::default()
            },
        )
        .expect("live update_ducking_rule");

    assert_eq!(
        bridge.structural_rebuilds, 0,
        "update_ducking_rule must not trigger apply_structural_config"
    );
    let updated = &bridge.ducking_rules()[0];
    assert!((updated.threshold_db - (-42.0)).abs() < 1e-6);
    assert!((updated.range_db - (-24.0)).abs() < 1e-6);
    assert!((updated.ratio - 10.0).abs() < 1e-6);

    bridge.shutdown().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0134_a6_switch_snapshot_noop_and_set_graph_stream_preserving_swap() {
    let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voxid-adr0134-a6-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    std::fs::create_dir_all(&rt_dir).unwrap();

    let mut cfg = VoxidConfig {
        active_snapshot: Some("snap-1".to_string()),
        ..VoxidConfig::default()
    };
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    assert_eq!(bridge.structural_rebuilds, 0);

    // Same snapshot -> no-op.
    bridge
        .switch_snapshot("snap-1")
        .expect("same snapshot noop");
    assert_eq!(
        bridge.structural_rebuilds, 0,
        "switching to active snapshot must be a no-op"
    );

    // Graph-only edit via set_graph -> stream-preserving swap (no structural rebuild).
    let mut graph = AudioGraphConfig::default();
    graph.nodes.push(GraphNodeConfig {
        id: "n-in".to_string(),
        kind: GraphNodeKind::Input,
        label: Some("Mic".to_string()),
        position: NodePosition { x: 0.0, y: 0.0 },
        enabled: true,
        bypass: false,
        device_id: Some("mic".to_string()),
        params: Default::default(),
    });
    graph.nodes.push(GraphNodeConfig {
        id: "n-gain".to_string(),
        kind: GraphNodeKind::GainPan,
        label: Some("Gain".to_string()),
        position: NodePosition { x: 150.0, y: 0.0 },
        enabled: true,
        bypass: false,
        device_id: None,
        params: Default::default(),
    });
    graph.nodes.push(GraphNodeConfig {
        id: "n-out".to_string(),
        kind: GraphNodeKind::Output,
        label: Some("Stream".to_string()),
        position: NodePosition { x: 300.0, y: 0.0 },
        enabled: true,
        bypass: false,
        device_id: Some("stream".to_string()),
        params: Default::default(),
    });
    graph.edges.push(GraphEdgeConfig {
        from: GraphPortRef {
            node_id: "n-in".to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: "n-gain".to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    });
    graph.edges.push(GraphEdgeConfig {
        from: GraphPortRef {
            node_id: "n-gain".to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: "n-out".to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    });

    bridge
        .set_graph(graph)
        .expect("set_graph stream-preserving swap");
    assert_eq!(
        bridge.structural_rebuilds, 0,
        "graph-only set_graph must not trigger structural rebuild"
    );

    bridge.shutdown().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "macos")]
#[test]
fn adr0145_i3_shared_arena_matches_backend_and_io_driver() {
    let dir = temp_dir("adr0145_i3");
    let shm_path = dir.join("voxid-shm-v1");
    let backend = voxid::backend::MacOsShmAudioBackend::open_file(&shm_path).unwrap();
    let arena = backend.shared_arena();
    let mut driver = voxid::io::PlatformAudioIoDriver::new(256);
    driver.set_virtual_shm_arena(Arc::clone(&arena));
    let driver_arena = driver
        .virtual_shm_arena()
        .expect("io_driver must retain virtual_shm_arena");
    assert!(
        Arc::ptr_eq(&arena, driver_arena),
        "backend shared_arena and io_driver virtual_shm_arena must point to the same ShmArena"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "macos")]
#[test]
fn adr0145_a1_a2_bridge_shm_selection_and_wiring() {
    adr0145_i3_shared_arena_matches_backend_and_io_driver();
}

#[test]
fn adr0226_unseen_warnings_returns_only_new_ring_entries() {
    use super::audio_io::unseen_warnings;
    let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
    assert_eq!(unseen_warnings(&[], &s(&["a", "b"])), s(&["a", "b"]));
    assert_eq!(unseen_warnings(&s(&["a", "b"]), &s(&["a", "b"])), s(&[]));
    assert_eq!(
        unseen_warnings(&s(&["a", "b"]), &s(&["a", "b", "c"])),
        s(&["c"])
    );
    // The ring evicted "a" and appended "c" and "d".
    assert_eq!(
        unseen_warnings(&s(&["a", "b", "c"]), &s(&["b", "c", "d"])),
        s(&["d"])
    );
    assert_eq!(unseen_warnings(&s(&["x"]), &s(&["y"])), s(&["y"]));
}

#[test]
fn adr0226_file_source_warnings_are_classified() {
    assert!(voxid::diagnostics::is_file_source_warning(
        "failed to load audio file for `se-1`: missing"
    ));
    assert!(!voxid::diagnostics::is_file_source_warning(
        "audio driver startup: output device not found; using timer fallback"
    ));
}

#[test]
fn adr0244_i5_restart_always_allows_a_missing_config() {
    let args = super::ipc::daemon_restart_args(std::path::Path::new("/no/such/config.toml"), None);
    assert_eq!(
        args,
        [
            "--config",
            "/no/such/config.toml",
            "daemon",
            "restart",
            "--allow-missing-config"
        ]
    );
}

#[test]
fn adr0255_i5_force_is_an_argument_only_when_it_is_wanted() {
    let config = std::path::Path::new("/no/such/config.toml");
    let identity = voxid::daemon::ProcessIdentity { pid: 7, started: 9 };
    let expected = voxid::daemon::ExpectedDaemon(Some(identity));
    let args = super::ipc::daemon_restart_args(config, Some(expected));
    let (rest, added) = args.split_at(args.len() - 3);
    assert_eq!(added, ["--force", "--expect-daemon", "7:9"]);
    assert_eq!(rest, super::ipc::daemon_restart_args(config, None));
}

#[test]
fn adr0244_i5_adr0174_i4_first_edit_is_saved_before_the_restart() {
    /// Reports what `config.toml` holds when the restart begins.
    struct ReadConfig(std::sync::Mutex<std::sync::mpsc::Sender<Option<VoxidConfig>>>);
    impl DaemonRestartController for ReadConfig {
        fn restart_and_wait(
            &self,
            config_path: &Path,
            _: &Path,
            _: Option<voxid::daemon::ExpectedDaemon>,
        ) -> Result<(), DaemonRestartError> {
            let saved = voxid::fs::load_config(config_path).unwrap();
            self.0.lock().unwrap().send(saved).unwrap();
            Err("not restarted".to_string().into())
        }
    }

    let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx244-save-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.toml");
    let mut bridge =
        GuiEngineBridge::startup_for_test(config_path.clone(), dir.join("rt")).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    bridge.set_daemon_restart_controller_for_test(ReadConfig(std::sync::Mutex::new(tx)));
    let mut edited = bridge.config().clone();
    edited.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    bridge.commit(edited).unwrap();
    assert!(!config_path.exists(), "the edit waits to be saved");

    assert!(bridge.begin_daemon_restart().unwrap());
    let saved = rx.recv().unwrap().expect("config.toml exists");
    assert!(saved.inputs.iter().any(|input| input.id == "mic-1"));
    drop(bridge);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0203_capture_policy_hint_stays_in_diagnostics() {
    let hints = voxid::io::capture_latency_warnings(
        &voxid::io::CaptureStreamLatencyReport {
            input_id: "in-3".to_string(),
            source_kind: InputSourceKind::SystemAudio,
            requested_buffer_frames: 128,
            latency_metrics: voxid::io::DeviceLatencyMetrics {
                actual_buffer_frames: 128,
                ..Default::default()
            },
        },
        512,
        voxid::config::CaptureBlockPolicy::Decoupled128,
    );
    assert_eq!(hints.len(), 1, "{hints:?}");
    let hint = hints[0].clone();
    let failure = "capture stream open failed for input `in-4`".to_string();

    let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx203-hint-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut bridge =
        GuiEngineBridge::startup_for_test(dir.join("config.toml"), dir.join("rt")).unwrap();
    drop(bridge.take_warnings());

    // From the driver of this process.
    bridge.backend_warnings = vec![hint.clone(), failure.clone()];
    assert_eq!(bridge.take_warnings(), std::slice::from_ref(&failure));
    assert!(bridge.recent_io_warnings.contains(&hint));

    // From the attached daemon.
    bridge.apply_io_diagnostics(Ok(IpcResponse::IoDiagnostics(
        voxid::engine::IoDiagnosticsSnapshot {
            recent_warnings: vec![hint.clone(), failure.clone()],
            ..Default::default()
        },
    )));
    assert_eq!(bridge.take_warnings(), [failure]);
    assert!(bridge.recent_io_warnings.contains(&hint));

    drop(bridge);
    let _ = std::fs::remove_dir_all(&dir);
}
