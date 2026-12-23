mod common;

use std::collections::BTreeMap;

use voxid::backend::SAMPLE_RATE_HZ;
use voxid::capture::{AsrcConfig, CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    InputSoloMode, InputSourceKind, MixerSend, NodeGroupConfig, NodePosition, OutputDevice,
    OutputTargetKind, SendTap, VoiceConversionLatencyMode, VoiceProfileConfig, VoxidConfig,
};
use voxid::edit::populate_voice_profile_node_params;
use voxid::engine::{
    AudioEngineRuntime, CompiledAudioGraph, GraphNodeParamKey, RuntimeMode,
    VoiceConversionProcessor,
};
#[cfg(not(target_arch = "wasm32"))]
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
use voxid::io::{IoClockMode, select_clock_plan_with_resolver};

fn make_input(id: &str, kind: InputSourceKind, uid: Option<&str>, enabled: bool) -> InputDevice {
    InputDevice {
        id: id.to_string(),
        name: id.to_string(),
        enabled,
        source_kind: kind,
        app_selector: None,
        driver_device: uid.map(str::to_string),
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
    }
}

fn make_output(
    id: &str,
    kind: OutputTargetKind,
    uid: Option<&str>,
    enabled: bool,
    monitor: bool,
) -> OutputDevice {
    OutputDevice {
        id: id.to_string(),
        name: id.to_string(),
        enabled,
        target_kind: kind,
        driver_device: uid.map(str::to_string),
        gain_db: 0.0,
        mute: false,
        monitor,
        eq: Default::default(),
    }
}

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig {
        monitor_device: Some("out-dev-uid".to_string()),
        ..Default::default()
    };
    cfg.outputs.push(make_output(
        "main",
        OutputTargetKind::PhysicalDevice,
        Some("out-dev-uid"),
        true,
        true,
    ));
    cfg
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0140_i1_a1_disabled_input_skips_capture_and_asrc() {
    let mut cfg = base_config();
    cfg.inputs.push(make_input(
        "in-disabled",
        InputSourceKind::PhysicalDevice,
        Some("out-dev-uid"),
        false,
    ));

    // Disabled physical input must not trigger FullDuplexCallback or direct_input_slots.
    let plan = select_clock_plan_with_resolver(&cfg, |_| Some("out-dev-uid".to_string()));
    assert_eq!(plan.mode, IoClockMode::OutputCallbackDirect);
    assert!(!plan.direct_input_slots[0]);

    // Disabled slot must be excluded from CaptureBridgePool::asrc_buffer_frames.
    let asrc = AsrcConfig::for_io_block_frames(128, 512, 4096);
    let slot_disabled =
        CaptureSlotConfig::with_asrc("in-disabled", SAMPLE_RATE_HZ, 4096, asrc).with_enabled(false);
    let pool = CaptureBridgePool::new(&[slot_disabled], 512);
    assert_eq!(pool.asrc_buffer_frames(&plan.direct_input_slots), 0);

    // TimerFallback with a disabled non-existent physical device must not fault or open a stream.
    let mut headless_cfg = VoxidConfig {
        monitor_device: None,
        ..Default::default()
    };
    headless_cfg.inputs.push(make_input(
        "in-disabled",
        InputSourceKind::PhysicalDevice,
        Some("non-existent-bt-uid"),
        false,
    ));
    headless_cfg.outputs.push(make_output(
        "virt-out",
        OutputTargetKind::Virtual,
        None,
        true,
        true,
    ));
    let mut rt =
        AudioEngineRuntime::new_in_process(headless_cfg.clone(), RuntimeMode::HeadlessDaemon)
            .expect("runtime");
    let graph = rt.take_graph().expect("graph");
    let mut driver = PlatformAudioIoDriver::new(128);
    common::isolate_driver(&mut driver);
    driver
        .start_with_config(graph, &headless_cfg)
        .expect("start driver");
    assert_eq!(driver.faulted_slots(), 0);
    assert!(!driver.is_input_stream_open(0));
    let _ = driver.stop();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0140_i2_a1_set_input_enabled_toggles_capture_stream() {
    let mut cfg = VoxidConfig {
        monitor_device: None,
        ..Default::default()
    };
    cfg.inputs
        .push(make_input("in-virt", InputSourceKind::Virtual, None, false));
    cfg.inputs.push(make_input(
        "in-missing-phys",
        InputSourceKind::PhysicalDevice,
        Some("non-existent-voxid-uid-0140"),
        false,
    ));
    cfg.outputs.push(make_output(
        "virt-out",
        OutputTargetKind::Virtual,
        None,
        true,
        true,
    ));

    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let graph = rt.take_graph().unwrap();
    let mut driver = PlatformAudioIoDriver::new(128);
    common::isolate_driver(&mut driver);
    driver.start_with_config(graph, &cfg).unwrap();

    // Non-physical input must not open OS stream on SetInputEnabled(true).
    driver.set_input_enabled(0, true).unwrap();
    assert!(!driver.is_input_stream_open(0));
    driver.set_input_enabled(0, false).unwrap();
    assert!(!driver.is_input_stream_open(0));

    // Physical input with missing device remains closed while disabled, and opens/closes on toggle.
    assert_eq!(driver.faulted_slots(), 0);
    #[cfg(target_os = "macos")]
    {
        match driver.set_input_enabled(1, true) {
            Ok(()) => assert!(driver.is_input_stream_open(1)),
            Err(_) => assert_eq!(driver.faulted_slots(), 1),
        }
        driver.set_input_enabled(1, false).unwrap();
        assert!(!driver.is_input_stream_open(1));
    }

    let _ = driver.stop();
}

#[cfg(target_os = "macos")]
#[test]
fn adr0140_i3_a1_fullduplex_non_48k_plan_avoids_mismatched_rates() {
    use voxid::io_macos::{
        FullDuplexAuhalSetupStep, build_full_duplex_auhal_setup_steps,
        should_fallback_full_duplex_for_sample_rate,
    };

    assert!(!should_fallback_full_duplex_for_sample_rate(0));
    assert!(!should_fallback_full_duplex_for_sample_rate(SAMPLE_RATE_HZ));
    assert!(should_fallback_full_duplex_for_sample_rate(44_100));
    assert!(should_fallback_full_duplex_for_sample_rate(96_000));

    // Bus 0 and Bus 1 in build_full_duplex_auhal_setup_steps must never use mismatched sample rates.
    let steps = build_full_duplex_auhal_setup_steps(7, 44_100);
    let mut bus0_rate = None;
    let mut bus1_rate = None;
    for step in steps {
        if let FullDuplexAuhalSetupStep::SetStreamFormat {
            element,
            sample_rate_hz,
            ..
        } = step
        {
            if element == 0 {
                bus0_rate = Some(sample_rate_hz);
            } else if element == 1 {
                bus1_rate = Some(sample_rate_hz);
            }
        }
    }
    assert_eq!(bus0_rate, Some(44_100));
    assert_eq!(bus1_rate, Some(44_100));
}

#[test]
fn adr0140_i4_a1_low_latency_param_and_edit_sync() {
    assert_eq!(
        GraphNodeParamKey::parse("latency_mode"),
        Some(GraphNodeParamKey::LatencyMode)
    );

    let mut profile = VoiceProfileConfig::new("low-lat", "Low Lat");
    profile.params.latency_mode = VoiceConversionLatencyMode::LowLatency;
    let mut params = BTreeMap::new();
    populate_voice_profile_node_params(&mut params, &profile);
    assert_eq!(
        params.get("latency_mode").and_then(toml::Value::as_str),
        Some("low_latency")
    );

    let mut vc = VoiceConversionProcessor::new(SAMPLE_RATE_HZ);
    assert_eq!(vc.latency_samples(), 512);
    vc.set_param(
        GraphNodeParamKey::LatencyMode,
        VoiceConversionLatencyMode::LowLatency.to_param_f32(),
    );
    assert_eq!(vc.latency_mode(), VoiceConversionLatencyMode::LowLatency);
    assert_eq!(vc.latency_samples(), 256);

    // Verify CompiledAudioGraph::latency_frames reports 256 when LowLatency is applied.
    let mut cfg = base_config();
    cfg.inputs.push(make_input(
        "in-1",
        InputSourceKind::PhysicalDevice,
        None,
        true,
    ));
    let mut graph_cfg = AudioGraphConfig::default();
    graph_cfg.nodes.push(GraphNodeConfig {
        id: "n-in".to_string(),
        kind: GraphNodeKind::Input,
        label: None,
        position: NodePosition { x: 0.0, y: 0.0 },
        enabled: true,
        bypass: false,
        device_id: Some("in-1".to_string()),
        params: BTreeMap::new(),
    });
    graph_cfg.nodes.push(GraphNodeConfig {
        id: "n-vc".to_string(),
        kind: GraphNodeKind::VoiceConversion,
        label: None,
        position: NodePosition { x: 100.0, y: 0.0 },
        enabled: true,
        bypass: false,
        device_id: None,
        params,
    });
    graph_cfg.nodes.push(GraphNodeConfig {
        id: "n-out".to_string(),
        kind: GraphNodeKind::Output,
        label: None,
        position: NodePosition { x: 200.0, y: 0.0 },
        enabled: true,
        bypass: false,
        device_id: Some("main".to_string()),
        params: BTreeMap::new(),
    });
    graph_cfg.edges.push(GraphEdgeConfig {
        from: GraphPortRef {
            node_id: "n-in".to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: "n-vc".to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    });
    graph_cfg.edges.push(GraphEdgeConfig {
        from: GraphPortRef {
            node_id: "n-vc".to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: "n-out".to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    });
    cfg.graph = Some(graph_cfg);
    let compiled = CompiledAudioGraph::compile(&cfg.normalized(), 128).expect("compile");
    assert_eq!(compiled.latency_frames(), 256);
}

#[test]
fn adr0140_i5_a1_group_off_bypasses_without_silence() {
    let mut cfg = base_config();
    cfg.inputs.push(make_input(
        "in-1",
        InputSourceKind::PhysicalDevice,
        None,
        true,
    ));
    let mut gp_params = BTreeMap::new();
    gp_params.insert("gain_db".to_string(), toml::Value::Float(-24.0));
    let mut graph_cfg = AudioGraphConfig::default();
    graph_cfg.nodes.push(GraphNodeConfig {
        id: "n-in".to_string(),
        kind: GraphNodeKind::Input,
        label: None,
        position: NodePosition { x: 0.0, y: 0.0 },
        enabled: true,
        bypass: false,
        device_id: Some("in-1".to_string()),
        params: BTreeMap::new(),
    });
    graph_cfg.nodes.push(GraphNodeConfig {
        id: "n-gp".to_string(),
        kind: GraphNodeKind::GainPan,
        label: None,
        position: NodePosition { x: 100.0, y: 0.0 },
        enabled: true,
        bypass: false,
        device_id: None,
        params: gp_params,
    });
    graph_cfg.nodes.push(GraphNodeConfig {
        id: "n-out".to_string(),
        kind: GraphNodeKind::Output,
        label: None,
        position: NodePosition { x: 200.0, y: 0.0 },
        enabled: true,
        bypass: false,
        device_id: Some("main".to_string()),
        params: BTreeMap::new(),
    });
    graph_cfg.node_groups.push(NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-gp".to_string()],
        enabled: false,
        bypass: false,
        position: NodePosition { x: 100.0, y: 0.0 },
    });
    graph_cfg.edges.push(GraphEdgeConfig {
        from: GraphPortRef {
            node_id: "n-in".to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: "grp-1".to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    });
    graph_cfg.edges.push(GraphEdgeConfig {
        from: GraphPortRef {
            node_id: "grp-1".to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: "n-out".to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    });
    cfg.graph = Some(graph_cfg);
    let mut compiled = CompiledAudioGraph::compile(&cfg.normalized(), 64).expect("compile");

    let input = [[0.5_f32, -0.5_f32]; 64];
    let mut output = [[0.0_f32, 0.0_f32]; 64];
    let mut out_slices: [&mut [[f32; 2]]; 1] = [&mut output[..]];
    compiled.process_block(&[&input[..]], &mut out_slices, 64);

    assert!(
        (output[0][0] - 0.5).abs() < 1e-5 && (output[0][1] + 0.5).abs() < 1e-5,
        "disabled group must bypass input directly, got {:?}",
        output[0]
    );
}

#[test]
fn adr0140_i6_a1_deterministic_one_block_without_startup_attenuation() {
    let mut cfg = base_config();
    cfg.inputs.push(make_input(
        "in-1",
        InputSourceKind::PhysicalDevice,
        None,
        true,
    ));
    cfg.sends.push(MixerSend {
        input_id: "in-1".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });

    let mut graph = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon)
        .unwrap()
        .into_graph();
    let input = [[0.5_f32, 0.5_f32]; 64];
    let mut out = [[0.0_f32, 0.0_f32]; 64];
    let mut mon = [[0.0_f32, 0.0_f32]; 64];
    let _ = graph.process_block(&[&input[..]], &mut [&mut out[..]], &mut mon[..], 64);

    let expected = 0.5;
    assert!(
        (out[0][0] - expected).abs() < 1e-4,
        "sample 0 must not be attenuated by AudioGraph startup fade, expected {expected}, got {}",
        out[0][0]
    );

    // Non-ASRC CaptureBridgePool must also read immediately without priming wait or fade.
    let asrc_off = AsrcConfig {
        enabled: false,
        ..AsrcConfig::for_block_frames(64, 1024)
    };
    let slot_cfg = CaptureSlotConfig::with_asrc("in-1", SAMPLE_RATE_HZ, 1024, asrc_off);
    let mut pool = CaptureBridgePool::new(&[slot_cfg], 64);
    let producer = pool.producer(0).unwrap();
    let raw_frames = vec![[0.4_f32, 0.4_f32]; 64];
    assert_eq!(producer.push_stereo_frames(&raw_frames), 64);
    let _ = pool.process_graph_block(&mut graph, &mut [&mut out[..]], &mut mon[..], 64);
    let expected_pool = 0.4;
    assert!(
        (out[0][0] - expected_pool).abs() < 1e-4,
        "non-ASRC CaptureBridgePool must not wait or fade sample 0, expected {expected_pool}, got {}",
        out[0][0]
    );
}
