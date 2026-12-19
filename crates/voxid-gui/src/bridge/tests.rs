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
fn adr0129_a4_embedded_ipc_mute_and_group_enabled_use_live_commands() {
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

    let mut bridge = GuiEngineBridge::startup(cfg_path, rt_dir).unwrap();
    assert_eq!(bridge.structural_rebuilds, 0);

    // Live IPC commands must NOT trigger apply_structural_config
    assert!(matches!(
        bridge.handle_embedded_ipc(IpcRequest::DevicesMute {
            id: "mic-1".to_string(),
            kind: Some("input".to_string()),
            muted: true,
        }),
        IpcResponse::Ok
    ));
    assert!(bridge.config().inputs[0].mute);

    assert!(matches!(
        bridge.handle_embedded_ipc(IpcRequest::BusMute {
            id: "bus-1".to_string(),
            muted: true,
        }),
        IpcResponse::Ok
    ));
    assert!(bridge.config().outputs[0].mute);

    assert!(matches!(
        bridge.handle_embedded_ipc(IpcRequest::GroupEnabled {
            id: "grp-1".to_string(),
            enabled: false,
        }),
        IpcResponse::Ok
    ));
    assert!(!bridge.config().groups[0].enabled);

    assert_eq!(
        bridge.structural_rebuilds, 0,
        "DevicesMute, BusMute, and GroupEnabled must not trigger structural rebuilds"
    );

    // ReloadConfig reconciles disk state via EngineReconciler: mute/enabled diffs stay stream-preserving.
    assert!(matches!(
        bridge.handle_embedded_ipc(IpcRequest::ReloadConfig),
        IpcResponse::Ok
    ));
    assert!(!bridge.config().inputs[0].mute);
    assert!(!bridge.config().outputs[0].mute);
    assert!(bridge.config().groups[0].enabled);
    assert_eq!(bridge.structural_rebuilds, 0);

    // ReloadConfig with a stream-format change triggers a stream rebuild.
    let mut format_cfg = cfg.clone();
    format_cfg.audio.buffer_frames = 128;
    vfs::save_config(bridge.config_path(), &format_cfg).unwrap();
    assert!(matches!(
        bridge.handle_embedded_ipc(IpcRequest::ReloadConfig),
        IpcResponse::Ok
    ));
    assert_eq!(bridge.structural_rebuilds, 1);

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

    let mut bridge = GuiEngineBridge::startup(cfg_path, rt_dir).unwrap();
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

    let mut bridge = GuiEngineBridge::startup(cfg_path, rt_dir).unwrap();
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
fn adr0145_i1_non_test_temp_runtime_dir_uses_default_shm() {
    let tmpdir = std::env::temp_dir().join("voxid-501");
    assert_eq!(
        resolve_shm_open_target(&tmpdir, false, false, None),
        ShmOpenTarget::Default,
        "production build with $TMPDIR runtime_dir must use open_default"
    );
    let slash_tmp = PathBuf::from("/tmp/voxid-test");
    assert_eq!(
        resolve_shm_open_target(&slash_tmp, false, false, None),
        ShmOpenTarget::Default,
        "production build with /tmp runtime_dir must use open_default"
    );
    assert_eq!(
        resolve_shm_open_target(&tmpdir, false, false, Some(std::ffi::OsStr::new(""))),
        ShmOpenTarget::Default,
        "empty VOXID_TEST_SHM_FILE must behave as unset"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn adr0148_i1_runtime_dir_under_tmpdir_does_not_force_isolated_shm() {
    let tmpdir = std::env::temp_dir().join("voxid-501");
    let isolated_candidate = tmpdir.join("voxid-shm-v1");
    let target = resolve_shm_open_target(&tmpdir, false, false, None);
    assert_ne!(
        target,
        ShmOpenTarget::IsolatedFile(isolated_candidate),
        "production build with $TMPDIR/voxid-501 must not force isolated SHM under runtime_dir"
    );
    assert_eq!(
        target,
        ShmOpenTarget::Default,
        "production build with $TMPDIR/voxid-501 must route to canonical SHM"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn adr0145_i2_explicit_env_or_test_mode_uses_isolated_shm() {
    let rt_dir = PathBuf::from("/var/folders/xx/voxid-501");
    assert_eq!(
        resolve_shm_open_target(
            &rt_dir,
            false,
            false,
            Some(std::ffi::OsStr::new("/tmp/custom-shm")),
        ),
        ShmOpenTarget::IsolatedFile(PathBuf::from("/tmp/custom-shm"))
    );
    assert_eq!(
        resolve_shm_open_target(&rt_dir, false, false, Some(std::ffi::OsStr::new("1"))),
        ShmOpenTarget::IsolatedFile(rt_dir.join("voxid-shm-v1"))
    );
    assert_eq!(
        resolve_shm_open_target(&rt_dir, false, false, Some(std::ffi::OsStr::new("true"))),
        ShmOpenTarget::IsolatedFile(rt_dir.join("voxid-shm-v1"))
    );
    assert_eq!(
        resolve_shm_open_target(&rt_dir, true, false, None),
        ShmOpenTarget::IsolatedFile(rt_dir.join("voxid-shm-v1"))
    );
    assert_eq!(
        resolve_shm_open_target(&rt_dir, false, true, None),
        ShmOpenTarget::IsolatedFile(rt_dir.join("voxid-shm-v1"))
    );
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
fn adr0145_i4_bridge_restart_paths_preserve_virtual_shm_arena() {
    let dir = temp_dir("adr0145_i4");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("runtime");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup(cfg_path.clone(), rt_dir).unwrap();
    let bridge_arena = bridge
        .virtual_shm_arena
        .as_ref()
        .expect("bridge must hold virtual_shm_arena after startup")
        .clone();
    let initial_driver_arena = bridge
        .io_driver
        .as_ref()
        .and_then(|d| d.virtual_shm_arena())
        .expect("initial io_driver must have virtual_shm_arena");
    assert!(Arc::ptr_eq(&bridge_arena, initial_driver_arena));

    // 1. Synchronous buffer frames update
    bridge.set_buffer_frames(512).unwrap();
    let sync_driver_arena = bridge
        .io_driver
        .as_ref()
        .and_then(|d| d.virtual_shm_arena())
        .expect("sync buffer update io_driver must retain virtual_shm_arena");
    assert!(Arc::ptr_eq(&bridge_arena, sync_driver_arena));

    // 2. Asynchronous buffer frames switch
    assert!(bridge.begin_buffer_frames_switch(256).unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match bridge.poll_buffer_frames_switch() {
            Some(BufferSwitchPoll::Completed(_))
            | Some(BufferSwitchPoll::FailedRecovered { .. }) => {
                break;
            }
            _ if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => panic!("timed out waiting for async buffer switch"),
        }
    }
    let async_driver_arena = bridge
        .io_driver
        .as_ref()
        .and_then(|d| d.virtual_shm_arena())
        .expect("async buffer switch io_driver must retain virtual_shm_arena");
    assert!(Arc::ptr_eq(&bridge_arena, async_driver_arena));

    // 3. Config reload (structural change so driver is stopped and restarted)
    cfg.inputs.push(InputDevice::new("mic2", "Mic 2"));
    bridge.apply_structural_config_impl(cfg, false).unwrap();
    let reload_driver_arena = bridge
        .io_driver
        .as_ref()
        .and_then(|d| d.virtual_shm_arena())
        .expect("config reload io_driver must retain virtual_shm_arena");
    assert!(Arc::ptr_eq(&bridge_arena, reload_driver_arena));

    // 4. Monitor driver restart
    bridge.restart_io_driver_async();
    bridge.wait_for_monitor_device_switch();
    let monitor_driver_arena = bridge
        .io_driver
        .as_ref()
        .and_then(|d| d.virtual_shm_arena())
        .expect("monitor restart io_driver must retain virtual_shm_arena");
    assert!(Arc::ptr_eq(&bridge_arena, monitor_driver_arena));

    bridge.shutdown().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "macos")]
#[test]
fn adr0155_i3_a3_set_bus_enabled_notifies_io_driver() {
    let dir = temp_dir("adr0155_i3");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("runtime");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    let mut out = OutputDevice::new("stream", "Stream");
    out.enabled = false;
    cfg.outputs.push(out);
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    let bus_id = ChannelId(OUTPUT_CHANNEL_ID_OFFSET);
    assert_eq!(
        bridge
            .io_driver
            .as_ref()
            .and_then(|d| d.last_output_enabled_call()),
        None
    );

    bridge.set_bus_enabled(bus_id, true).unwrap();
    assert_eq!(
        bridge
            .io_driver
            .as_ref()
            .and_then(|d| d.last_output_enabled_call()),
        Some((0, true)),
        "set_bus_enabled(true) must notify io_driver.set_output_enabled(0, true)"
    );

    bridge.set_bus_enabled(bus_id, false).unwrap();
    assert_eq!(
        bridge
            .io_driver
            .as_ref()
            .and_then(|d| d.last_output_enabled_call()),
        Some((0, false)),
        "set_bus_enabled(false) must notify io_driver.set_output_enabled(0, false)"
    );

    bridge.shutdown().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "macos")]
#[test]
fn adr0145_a1_a2_bridge_shm_selection_and_wiring() {
    adr0145_i1_non_test_temp_runtime_dir_uses_default_shm();
    adr0145_i2_explicit_env_or_test_mode_uses_isolated_shm();
    adr0145_i3_shared_arena_matches_backend_and_io_driver();
    adr0145_i4_bridge_restart_paths_preserve_virtual_shm_arena();
}
