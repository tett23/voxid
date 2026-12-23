mod common;

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

use voxid::backend::{DeviceLifecycleState, SAMPLE_RATE_HZ};
use voxid::capture::{AsrcConfig, CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    AudioGraphConfig, ChannelGroup, Collection, ConfigProfile, DuckingTarget, GraphEdgeConfig,
    GraphNodeConfig, GraphNodeKind, GraphPortRef, GroupKind, InputDevice, InputSourceKind,
    MAX_MIXER_INPUTS, MAX_MIXER_OUTPUTS, MixerSend, MixerSnapshot as ConfigMixerSnapshot,
    NodePosition, OutputDevice, OutputTargetKind, SCHEMA_VERSION, SendTap, SidechainDuckingConfig,
    ValidationError, VoxidConfig,
};
use voxid::engine::{
    AudioGraph, DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommandQueue, EngineError, EngineReconciler,
};
#[cfg(not(target_arch = "wasm32"))]
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
use voxid::io::{IoClockMode, compute_updated_clock_plan, should_reconfigure_clock_plan};
use voxid::mixer::{
    BusId, InputChannelConfig, InputId, MixerError, MixerSnapshot as RuntimeMixerSnapshot,
    OutputBusConfig,
};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::ui_state::WaveformRing;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn make_graph(cfg: &VoxidConfig) -> AudioGraph {
    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = WaveformRing::new(64);
    AudioGraph::from_config(cfg, cmd_rx, wf_tx).expect("graph")
}

fn make_config_with_counts(inputs: usize, outputs: usize) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    for i in 0..inputs {
        let mut inp = InputDevice::new(format!("in-{i}"), format!("In {i}"));
        inp.source_kind = InputSourceKind::Virtual;
        cfg.inputs.push(inp);
    }
    for i in 0..outputs {
        let mut out = OutputDevice::new(format!("out-{i}"), format!("Out {i}"));
        out.target_kind = OutputTargetKind::Virtual;
        cfg.outputs.push(out);
    }
    cfg
}

fn make_runtime_snapshot_with_counts(inputs: usize, buses: usize) -> RuntimeMixerSnapshot {
    let mut snap = RuntimeMixerSnapshot::new("cap-test");
    for i in 0..inputs {
        snap.inputs.push(InputChannelConfig::new(
            InputId(i as u32),
            format!("In {i}"),
        ));
    }
    for i in 0..buses {
        snap.buses
            .push(OutputBusConfig::new(BusId(i as u32), format!("Bus {i}")));
    }
    snap
}

#[test]
fn adr0187_i1_a1_rejects_more_than_32_inputs_or_outputs() {
    assert_eq!(MAX_MIXER_INPUTS, 32);
    assert_eq!(MAX_MIXER_OUTPUTS, 32);

    let cfg_32 = make_config_with_counts(MAX_MIXER_INPUTS, MAX_MIXER_OUTPUTS);
    cfg_32.validate().expect("32 inputs and 32 outputs valid");

    let cfg_33_in = make_config_with_counts(MAX_MIXER_INPUTS + 1, 1);
    let cfg_33_out = make_config_with_counts(1, MAX_MIXER_OUTPUTS + 1);

    assert_eq!(
        cfg_33_in.validate(),
        Err(ValidationError::TooManyDevices {
            collection: Collection::Inputs,
            count: MAX_MIXER_INPUTS + 1,
            max: MAX_MIXER_INPUTS,
        })
    );
    assert_eq!(
        cfg_33_out.validate(),
        Err(ValidationError::TooManyDevices {
            collection: Collection::Outputs,
            count: MAX_MIXER_OUTPUTS + 1,
            max: MAX_MIXER_OUTPUTS,
        })
    );

    // config::MixerSnapshot::validate
    let snap_32 = ConfigMixerSnapshot {
        schema_version: SCHEMA_VERSION,
        id: "snap-32".to_string(),
        name: "32".to_string(),
        inputs: cfg_32.inputs.clone(),
        outputs: cfg_32.outputs.clone(),
        groups: Vec::new(),
        sends: Vec::new(),
    };
    snap_32.validate().expect("config snapshot 32 valid");
    let snap_33_in = ConfigMixerSnapshot {
        inputs: cfg_33_in.inputs.clone(),
        outputs: cfg_33_in.outputs.clone(),
        ..snap_32.clone()
    };
    let snap_33_out = ConfigMixerSnapshot {
        inputs: cfg_33_out.inputs.clone(),
        outputs: cfg_33_out.outputs.clone(),
        ..snap_32
    };
    assert!(matches!(
        snap_33_in.validate(),
        Err(ValidationError::TooManyDevices {
            collection: Collection::Inputs,
            count: 33,
            max: 32,
        })
    ));
    assert!(matches!(
        snap_33_out.validate(),
        Err(ValidationError::TooManyDevices {
            collection: Collection::Outputs,
            count: 33,
            max: 32,
        })
    ));

    // mixer::MixerSnapshot::validate & AudioGraph::from_snapshot
    let rsnap_32 = make_runtime_snapshot_with_counts(MAX_MIXER_INPUTS, MAX_MIXER_OUTPUTS);
    rsnap_32.validate().expect("runtime snapshot 32 valid");
    let rsnap_33_in = make_runtime_snapshot_with_counts(MAX_MIXER_INPUTS + 1, 1);
    let rsnap_33_out = make_runtime_snapshot_with_counts(1, MAX_MIXER_OUTPUTS + 1);
    assert_eq!(
        rsnap_33_in.validate(),
        Err(MixerError::TooManyDevices {
            collection: Collection::Inputs,
            count: 33,
            max: 32,
        })
    );
    assert_eq!(
        rsnap_33_out.validate(),
        Err(MixerError::TooManyDevices {
            collection: Collection::Outputs,
            count: 33,
            max: 32,
        })
    );
    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = WaveformRing::new(64);
    assert!(matches!(
        AudioGraph::from_snapshot(&rsnap_33_in, SAMPLE_RATE_HZ, 128, cmd_rx, wf_tx),
        Err(EngineError::Mixer(MixerError::TooManyDevices {
            collection: Collection::Inputs,
            count: 33,
            max: 32,
        }))
    ));
    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = WaveformRing::new(64);
    assert!(matches!(
        AudioGraph::from_snapshot(&rsnap_33_out, SAMPLE_RATE_HZ, 128, cmd_rx, wf_tx),
        Err(EngineError::Mixer(MixerError::TooManyDevices {
            collection: Collection::Outputs,
            count: 33,
            max: 32,
        }))
    ));

    // ConfigProfile::validate
    let prof_32 = ConfigProfile::from_config("p32", "P32", None, true, &cfg_32);
    prof_32.validate().expect("profile 32 valid");
    let prof_33_in = ConfigProfile::from_config("p33i", "P33I", None, true, &cfg_33_in);
    let prof_33_out = ConfigProfile::from_config("p33o", "P33O", None, true, &cfg_33_out);
    assert!(matches!(
        prof_33_in.validate(),
        Err(ValidationError::TooManyDevices {
            collection: Collection::Inputs,
            count: 33,
            max: 32,
        })
    ));
    assert!(matches!(
        prof_33_out.validate(),
        Err(ValidationError::TooManyDevices {
            collection: Collection::Outputs,
            count: 33,
            max: 32,
        })
    ));

    // AudioGraph::from_config
    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = WaveformRing::new(64);
    assert!(matches!(
        AudioGraph::from_config(&cfg_33_in, cmd_rx, wf_tx),
        Err(EngineError::InvalidConfig(_))
    ));
    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = WaveformRing::new(64);
    assert!(matches!(
        AudioGraph::from_config(&cfg_33_out, cmd_rx, wf_tx),
        Err(EngineError::InvalidConfig(_))
    ));

    // EngineReconciler::diff
    assert!(matches!(
        EngineReconciler::diff(&cfg_32, &cfg_33_in),
        Err(EngineError::InvalidConfig(_))
    ));
    assert!(matches!(
        EngineReconciler::diff(&cfg_32, &cfg_33_out),
        Err(EngineError::InvalidConfig(_))
    ));

    // PlatformAudioIoDriver start methods
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut driver = PlatformAudioIoDriver::new(128);
        common::isolate_driver(&mut driver);
        let graph = make_graph(&cfg_32);
        let (graph, err) = driver
            .start_with_config_recoverable(graph, &cfg_33_in)
            .expect_err("33 inputs rejected by start_with_config_recoverable");
        assert!(matches!(err, EngineError::InvalidConfig(_)));
        let (graph, err) = driver
            .start_with_config_recoverable(graph, &cfg_33_out)
            .expect_err("33 outputs rejected by start_with_config_recoverable");
        assert!(matches!(err, EngineError::InvalidConfig(_)));
        let (graph, err) = driver
            .start_timer_fallback(graph, &cfg_33_in)
            .expect_err("33 inputs rejected by start_timer_fallback");
        assert!(matches!(err, EngineError::InvalidConfig(_)));
        let (_graph, err) = driver
            .start_timer_fallback(graph, &cfg_33_out)
            .expect_err("33 outputs rejected by start_timer_fallback");
        assert!(matches!(err, EngineError::InvalidConfig(_)));
    }
}

fn build_ducking_config(
    trigger_gain_db: f32,
    trigger_pan: f32,
    group_gain_db: f32,
    with_graph: bool,
) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = SAMPLE_RATE_HZ;
    cfg.audio.buffer_frames = 128;

    let mut mic = InputDevice::new("mic", "Mic");
    mic.source_kind = InputSourceKind::Virtual;
    mic.gain_db = trigger_gain_db;
    mic.pan = trigger_pan;
    cfg.inputs.push(mic);

    let mut bgm = InputDevice::new("bgm", "BGM");
    bgm.source_kind = InputSourceKind::Virtual;
    bgm.gain_db = 0.0;
    cfg.inputs.push(bgm);

    let mut out = OutputDevice::new("out", "Out");
    out.target_kind = OutputTargetKind::Virtual;
    cfg.outputs.push(out);

    cfg.groups.push(ChannelGroup {
        id: "grp-mic".to_string(),
        name: "Mic Group".to_string(),
        kind: GroupKind::Dca,
        enabled: true,
        gain_db: group_gain_db,
        mute: false,
        solo: false,
        monitor: false,
        member_ids: vec!["mic".to_string()],
        collapsed: false,
    });

    cfg.sends.push(MixerSend {
        input_id: "bgm".to_string(),
        output_id: "out".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });

    cfg.ducking.push(SidechainDuckingConfig {
        id: "duck-bgm".to_string(),
        enabled: true,
        trigger_source_id: "mic".to_string(),
        target_id: DuckingTarget::Input("bgm".to_string()),
        threshold_db: -20.0,
        range_db: -18.0,
        ratio: 8.0,
        attack_ms: 1.0,
        hold_ms: 20.0,
        release_ms: 50.0,
    });

    if with_graph {
        cfg.graph = Some(AudioGraphConfig {
            nodes: vec![
                GraphNodeConfig {
                    id: "n-mic".to_string(),
                    kind: GraphNodeKind::Input,
                    label: None,
                    device_id: Some("mic".to_string()),
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 0.0, y: 0.0 },
                    params: BTreeMap::new(),
                },
                GraphNodeConfig {
                    id: "n-bgm".to_string(),
                    kind: GraphNodeKind::Input,
                    label: None,
                    device_id: Some("bgm".to_string()),
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 0.0, y: 100.0 },
                    params: BTreeMap::new(),
                },
                GraphNodeConfig {
                    id: "n-out".to_string(),
                    kind: GraphNodeKind::Output,
                    label: None,
                    device_id: Some("out".to_string()),
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 200.0, y: 100.0 },
                    params: BTreeMap::new(),
                },
            ],
            edges: vec![GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-bgm".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            }],
            node_groups: Vec::new(),
        });
    }

    cfg
}

fn run_ducking_curve(cfg: &VoxidConfig) -> Vec<[f32; 2]> {
    let mut graph = make_graph(cfg);
    let trig = vec![[0.5_f32, 0.5_f32]; 128];
    let bgm = vec![[0.8_f32, 0.8_f32]; 128];
    let mut out = vec![[0.0_f32, 0.0_f32]; 128];
    let mut monitor = vec![[0.0_f32, 0.0_f32]; 128];
    let mut captured = Vec::new();
    for _ in 0..6 {
        let mut outs = [out.as_mut_slice()];
        let processed = graph.process_block(&[&trig, &bgm], &mut outs, &mut monitor, 128);
        assert_eq!(processed, 128);
        captured.extend_from_slice(&out);
    }
    captured
}

#[test]
fn adr0187_i2_a2_ducking_detection_matches_between_legacy_and_compiled_graph() {
    let legacy_attenuated = run_ducking_curve(&build_ducking_config(-24.0, 1.0, -12.0, false));
    let compiled_attenuated = run_ducking_curve(&build_ducking_config(-24.0, 1.0, -12.0, true));
    let legacy_unity = run_ducking_curve(&build_ducking_config(0.0, 0.0, 0.0, false));
    let compiled_unity = run_ducking_curve(&build_ducking_config(0.0, 0.0, 0.0, true));

    // Confirm ducking actually attenuated BGM (far below 0.8).
    let final_sample = compiled_attenuated.last().copied().expect("non-empty")[0];
    assert!(
        final_sample < 0.3,
        "expected strong sidechain ducking even when trigger fader is -24 dB, got {final_sample}"
    );

    for (idx, ((la, ca), (lu, cu))) in legacy_attenuated
        .iter()
        .zip(&compiled_attenuated)
        .zip(legacy_unity.iter().zip(&compiled_unity))
        .enumerate()
    {
        for ch in 0..2 {
            assert!(
                (la[ch] - ca[ch]).abs() < 1e-5,
                "legacy vs compiled mismatch at frame {idx} ch {ch}: {} vs {}",
                la[ch],
                ca[ch]
            );
            assert!(
                (ca[ch] - cu[ch]).abs() < 1e-5,
                "compiled attenuated vs unity trigger mismatch at frame {idx} ch {ch}: {} vs {}",
                ca[ch],
                cu[ch]
            );
            assert!(
                (la[ch] - lu[ch]).abs() < 1e-5,
                "legacy attenuated vs unity trigger mismatch at frame {idx} ch {ch}: {} vs {}",
                la[ch],
                lu[ch]
            );
        }
    }
}

#[test]
fn adr0187_i5_a5_capture_reconnect_resets_fault_asrc_and_slot_with_zero_alloc() {
    let block_frames = 128;
    let ring_capacity = 4096;
    let mut asrc = AsrcConfig::for_block_frames(block_frames, ring_capacity);
    asrc.target_fill_frames = 256;
    asrc.high_watermark_frames = 600;

    let cfg = make_config_with_counts(1, 1);
    let mut graph = make_graph(&cfg);
    let mut pool = CaptureBridgePool::new(
        &[
            CaptureSlotConfig::with_asrc("in-0", SAMPLE_RATE_HZ, ring_capacity, asrc)
                .with_startup_fade(true)
                .with_prime_wait(true),
        ],
        block_frames,
    );
    let producer = pool.producer(0).expect("producer 0");
    let reset_handle = pool.slot_reset_handle(0).expect("reset handle 0");

    // Accumulate ASRC integral/rate_adjust and stale unread ring frames.
    let stale = vec![[0.9_f32, -0.9_f32]; 1024];
    let _ = producer.push_stereo_frames(&stale);
    assert!(producer.current_rate_adjust().abs() > 0.0);

    // Trigger faulted state and confirm consumer observes Faulted.
    producer.mark_faulted();
    let mut out = vec![[0.0_f32, 0.0_f32]; block_frames];
    let mut monitor = vec![[0.0_f32, 0.0_f32]; block_frames];
    {
        let mut outs = [out.as_mut_slice()];
        let _ = pool.process_graph_block(&mut graph, &mut outs, &mut monitor, block_frames);
    }
    assert_eq!(pool.slot_state(0), Some(DeviceLifecycleState::Faulted));
    assert!(pool.slot_available_frames(0).unwrap_or(0) > 0);

    // Notify reconnect reset and run RT consumer + producer reset under CountingAllocator.
    reset_thread_counters();
    set_thread_counting(true);

    reset_handle.fetch_add(1, Ordering::Release);
    pool.sync_reset_generations();
    producer.reset_for_reconnect(true);

    let allocs = thread_alloc_count();
    let deallocs = thread_dealloc_count();
    set_thread_counting(false);

    assert_eq!(allocs, 0, "reconnect reset must not allocate on heap");
    assert_eq!(deallocs, 0, "reconnect reset must not deallocate on heap");
    assert_eq!(
        pool.slot_available_frames(0),
        Some(0),
        "sync_reset_generations must discard stale unread frames"
    );
    assert_eq!(
        producer.current_rate_adjust(),
        0.0,
        "reset_for_reconnect must reset ASRC rate_adjust and integrator"
    );

    // Re-push fresh audio; peer_alive must be restored and startup fade-in must run.
    let fresh = vec![[0.4_f32, 0.4_f32]; 512];
    let written = producer.push_stereo_frames(&fresh);
    assert!(
        written > 0,
        "peer_alive must be restored by reset_for_reconnect"
    );

    let mut saw_ramping = false;
    for _ in 0..4 {
        let mut outs = [out.as_mut_slice()];
        let _ = pool.process_graph_block(&mut graph, &mut outs, &mut monitor, block_frames);
        let read = pool.last_read_slice(0);
        if read.iter().any(|f| f[0] > 1e-4 && f[0] < 0.39) {
            saw_ramping = true;
        }
    }
    assert_eq!(pool.slot_state(0), Some(DeviceLifecycleState::Enabled));
    assert!(
        saw_ramping,
        "expected fade-in ramp after reconnect reset and re-priming"
    );
}

#[test]
fn adr0187_i6_a6_clock_plan_reconfigure_detects_direct_input_transitions() {
    let mut cfg = VoxidConfig {
        monitor_device: Some("DEV-MAIN".to_string()),
        ..Default::default()
    };
    let mut same_in = InputDevice::new("in-same", "Same Device In");
    same_in.source_kind = InputSourceKind::PhysicalDevice;
    same_in.driver_device = Some("DEV-MAIN".to_string());
    same_in.enabled = false;
    cfg.inputs.push(same_in);

    let mut other_in = InputDevice::new("in-other", "Other Device In");
    other_in.source_kind = InputSourceKind::PhysicalDevice;
    other_in.driver_device = Some("DEV-OTHER".to_string());
    other_in.enabled = false;
    cfg.inputs.push(other_in);

    let mut virt_in = InputDevice::new("in-virt", "Virtual In");
    virt_in.source_kind = InputSourceKind::Virtual;
    virt_in.enabled = false;
    cfg.inputs.push(virt_in);

    let mut virt_out = OutputDevice::new("out-virt", "Virtual Out");
    virt_out.target_kind = OutputTargetKind::Virtual;
    cfg.outputs.push(virt_out);

    let base_plan = compute_updated_clock_plan(&cfg, |_| None, |_| false);
    assert_eq!(base_plan.mode, IoClockMode::OutputCallbackDirect);
    assert!(!base_plan.direct_input_slots[0]);

    // Enable same-device physical input -> FullDuplexCallback (reconfigure required).
    let mut cfg_same_on = cfg.clone();
    cfg_same_on.inputs[0].enabled = true;
    let same_on_plan = compute_updated_clock_plan(&cfg_same_on, |_| None, |_| false);
    assert_eq!(same_on_plan.mode, IoClockMode::FullDuplexCallback);
    assert!(same_on_plan.direct_input_slots[0]);
    assert!(should_reconfigure_clock_plan(&base_plan, &same_on_plan));
    assert!(should_reconfigure_clock_plan(&same_on_plan, &base_plan));

    // Sample-rate fallback keeps OutputCallbackDirect (no reconfigure).
    let fallback_plan = compute_updated_clock_plan(&cfg_same_on, |_| None, |_| true);
    assert_eq!(fallback_plan.mode, IoClockMode::OutputCallbackDirect);
    assert!(!fallback_plan.direct_input_slots[0]);
    assert!(!should_reconfigure_clock_plan(&base_plan, &fallback_plan));

    // Non-direct physical input and virtual input do NOT require reconfigure.
    let mut cfg_other_on = cfg.clone();
    cfg_other_on.inputs[1].enabled = true;
    cfg_other_on.inputs[2].enabled = true;
    let other_on_plan = compute_updated_clock_plan(&cfg_other_on, |_| None, |_| false);
    assert!(!should_reconfigure_clock_plan(&base_plan, &other_on_plan));

    // TimerThread (virtual-only) toggling inputs keeps TimerFallback without hardware reconfigure.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut timer_cfg = VoxidConfig::default();
        let mut timer_same = InputDevice::new("in-virt", "Virtual In");
        timer_same.source_kind = InputSourceKind::Virtual;
        timer_same.enabled = false;
        timer_cfg.inputs.push(timer_same);
        let mut timer_out = OutputDevice::new("out-virt", "Virtual Out");
        timer_out.target_kind = OutputTargetKind::Virtual;
        timer_cfg.outputs.push(timer_out);

        let graph = make_graph(&timer_cfg);
        let mut driver = PlatformAudioIoDriver::new(128);
        common::isolate_driver(&mut driver);
        driver
            .start_timer_fallback(graph, &timer_cfg)
            .map_err(|(_, e)| e)
            .expect("start_timer_fallback");
        assert!(driver.uses_timer_thread());
        driver
            .set_input_enabled(0, true)
            .expect("enable virtual input in timer mode");
        assert!(driver.uses_timer_thread());
        driver
            .set_input_enabled(0, false)
            .expect("disable virtual input in timer mode");
        assert!(driver.uses_timer_thread());
        let _ = driver.stop();
    }
}
