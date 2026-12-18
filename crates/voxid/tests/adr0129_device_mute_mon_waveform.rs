use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use voxid::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend,
    SHM_ARENA_INPUT_SLOTS, ShmArena, VirtualDeviceSpec,
};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    InputSoloMode, InputSourceKind, MixerSend, NodePosition, OutputDevice, OutputTargetKind,
    SendTap as ConfigSendTap, VoxidConfig,
};
use voxid::engine::{AudioGraph, EngineCommand, EngineCommandQueue};
use voxid::io::{DirectCallbackProcessor, IoClockMode, select_clock_plan_with_resolver};
use voxid::mixer::{BusId, InputId, SoloMode};
use voxid::ui_state::WaveformRing;

fn input_dev(id: &str, kind: InputSourceKind, driver: Option<&str>, enabled: bool) -> InputDevice {
    InputDevice {
        id: id.to_string(),
        name: id.to_string(),
        enabled,
        source_kind: kind,
        app_selector: None,
        driver_device: driver.map(str::to_string),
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

fn output_dev(
    id: &str,
    kind: OutputTargetKind,
    driver: Option<&str>,
    enabled: bool,
) -> OutputDevice {
    OutputDevice {
        id: id.to_string(),
        name: id.to_string(),
        enabled,
        target_kind: kind,
        driver_device: driver.map(str::to_string),
        gain_db: 0.0,
        mute: false,
        monitor: false,
        eq: Default::default(),
    }
}

fn send_post(input_id: &str, output_id: &str) -> MixerSend {
    MixerSend {
        input_id: input_id.to_string(),
        output_id: output_id.to_string(),
        level_db: 0.0,
        tap: ConfigSendTap::PostFader,
        enabled: true,
    }
}

#[test]
fn adr0129_a1_bus_mute_unmute_restores_master_gain_linear() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 64;
    cfg.inputs
        .push(input_dev("in-1", InputSourceKind::Virtual, None, true));
    let mut out = output_dev("bus-1", OutputTargetKind::Virtual, None, true);
    out.gain_db = -6.0;
    cfg.outputs.push(out);
    cfg.sends.push(send_post("in-1", "bus-1"));

    let (mut cmd_tx, cmd_rx) = EngineCommandQueue::new(32);
    let (wf_tx, _wf_rx) = WaveformRing::new(32);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("graph");

    let n = 64;
    let in_block = vec![[0.5_f32, 0.5_f32]; n];
    let mut out_block = vec![[0.0_f32, 0.0_f32]; n];
    let mut mon_block = vec![[0.0_f32, 0.0_f32]; n];

    // 1. Mute bus -> output settles to 0.0
    cmd_tx
        .push(EngineCommand::SetBusMute {
            id: BusId(0),
            muted: true,
        })
        .unwrap();
    for _ in 0..32 {
        graph.process_block(&[&in_block], &mut [&mut out_block], &mut mon_block, n);
    }
    let muted_peak = out_block
        .iter()
        .map(|f| f[0].abs().max(f[1].abs()))
        .fold(0.0_f32, f32::max);
    assert!(
        muted_peak < 1e-4,
        "muted bus output should settle to 0, got {muted_peak}"
    );

    // 2. Unmute bus -> output restores to initial -6 dB gain (~0.5 * 0.501187 = ~0.2506)
    cmd_tx
        .push(EngineCommand::SetBusMute {
            id: BusId(0),
            muted: false,
        })
        .unwrap();
    for _ in 0..32 {
        graph.process_block(&[&in_block], &mut [&mut out_block], &mut mon_block, n);
    }
    let restored_peak = out_block
        .iter()
        .map(|f| f[0].abs().max(f[1].abs()))
        .fold(0.0_f32, f32::max);
    let expected_initial = 0.5 * std::f32::consts::FRAC_1_SQRT_2 * 10.0_f32.powf(-6.0 / 20.0);
    assert!(
        (restored_peak - expected_initial).abs() < 1e-3,
        "unmuted bus output should restore to {expected_initial}, got {restored_peak}"
    );

    // 3. Mute bus, change gain to 0 dB while muted, then unmute -> output restores to new 0 dB gain (0.5)
    cmd_tx
        .push(EngineCommand::SetBusMute {
            id: BusId(0),
            muted: true,
        })
        .unwrap();
    cmd_tx
        .push(EngineCommand::SetBusGainDb {
            id: BusId(0),
            gain_db: 0.0,
        })
        .unwrap();
    for _ in 0..32 {
        graph.process_block(&[&in_block], &mut [&mut out_block], &mut mon_block, n);
    }
    let still_muted_peak = out_block
        .iter()
        .map(|f| f[0].abs().max(f[1].abs()))
        .fold(0.0_f32, f32::max);
    assert!(
        still_muted_peak < 1e-4,
        "SetBusGainDb while muted must keep output muted, got {still_muted_peak}"
    );

    cmd_tx
        .push(EngineCommand::SetBusMute {
            id: BusId(0),
            muted: false,
        })
        .unwrap();
    for _ in 0..32 {
        graph.process_block(&[&in_block], &mut [&mut out_block], &mut mon_block, n);
    }
    let updated_peak = out_block
        .iter()
        .map(|f| f[0].abs().max(f[1].abs()))
        .fold(0.0_f32, f32::max);
    let expected_updated = 0.5 * std::f32::consts::FRAC_1_SQRT_2;
    assert!(
        (updated_peak - expected_updated).abs() < 1e-3,
        "unmuting after SetBusGainDb while muted should restore new 0 dB gain ({expected_updated}), got {updated_peak}"
    );
}

#[test]
fn adr0129_a2_disabled_channels_preallocate_slots_and_resume_waveform() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 64;
    // Physical input (same device as physical output 0 -> direct input slot) initially disabled
    cfg.inputs.push(input_dev(
        "phys-in",
        InputSourceKind::PhysicalDevice,
        Some("dev-main"),
        false,
    ));
    // Virtual input initially disabled
    cfg.inputs.push(input_dev(
        "virt-in",
        InputSourceKind::Virtual,
        None,
        false,
    ));
    // Physical master output initially disabled
    cfg.outputs.push(output_dev(
        "phys-out-main",
        OutputTargetKind::PhysicalDevice,
        Some("dev-main"),
        false,
    ));
    // Extra physical output initially disabled
    cfg.outputs.push(output_dev(
        "phys-out-extra",
        OutputTargetKind::PhysicalDevice,
        Some("dev-extra"),
        false,
    ));
    // Virtual output initially disabled
    cfg.outputs.push(output_dev(
        "virt-out",
        OutputTargetKind::Virtual,
        None,
        false,
    ));
    cfg.sends.push(send_post("phys-in", "phys-out-main"));
    cfg.sends.push(send_post("virt-in", "virt-out"));

    let plan = select_clock_plan_with_resolver(&cfg, |_| Some("dev-main".to_string()));
    assert_eq!(plan.mode, IoClockMode::OutputCallbackDirect);
    assert_eq!(plan.master_output_bus, Some(0));
    assert!(!plan.direct_input_slots[0]);

    let (mut cmd_tx, cmd_rx) = EngineCommandQueue::new(32);
    let (wf_tx, mut wf_rx) = WaveformRing::new(64);
    let graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("graph");

    let mut proc = DirectCallbackProcessor::from_plan(
        graph,
        &cfg,
        64,
        plan.mode,
        &plan,
        Arc::new(AtomicU64::new(0)),
    );
    assert!(
        proc.extra_output_ring(1).is_some(),
        "disabled extra physical output must still preallocate extra_output_ring"
    );

    let shm_path =
        std::env::temp_dir().join(format!("voxid-adr0129-test-{}.shm", std::process::id()));
    let _ = std::fs::remove_file(&shm_path);
    let mut backend = MacOsShmAudioBackend::open_file(&shm_path).expect("open shm backend");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "virt-in".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(64),
            enabled: false,
        })
        .unwrap();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "virt-out".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(64),
            enabled: false,
        })
        .unwrap();
    let arena = Arc::new(ShmArena::open_existing_file(&shm_path).expect("shm arena"));
    proc.set_virtual_shm_arena(Arc::clone(&arena), &cfg);

    // Write audio into virtual input SHM slot 0
    let virt_samples = vec![0.4_f32; 64 * 2];
    arena.slot(0).unwrap().write_frames(&virt_samples);

    // Enable virtual input and virtual output at runtime without rebuilding processor
    cmd_tx
        .push(EngineCommand::SetInputEnabled {
            id: InputId(1),
            enabled: true,
        })
        .unwrap();
    cmd_tx
        .push(EngineCommand::SetBusMute {
            id: BusId(2),
            muted: false,
        })
        .unwrap();

    let n = 64;
    let direct_in = vec![[0.0_f32, 0.0_f32]; n];
    let mut out_mon = vec![[0.0_f32, 0.0_f32]; n];
    for _ in 0..16 {
        let _ = arena.slot(0).unwrap().write_frames(&virt_samples);
        proc.process_callback(Some(&direct_in), &mut out_mon);
    }

    // Virtual output SHM slot should receive non-zero audio
    let mut read_back = vec![0.0_f32; n * 2];
    let out_shm_slot = SHM_ARENA_INPUT_SLOTS;
    let mut virt_out_peak = 0.0_f32;
    for _ in 0..16 {
        let read_n = arena
            .slot(out_shm_slot)
            .unwrap()
            .read_frames_or_silence(&mut read_back);
        if read_n > 0 {
            let peak = read_back[..read_n * 2]
                .iter()
                .map(|s| s.abs())
                .fold(0.0_f32, f32::max);
            virt_out_peak = virt_out_peak.max(peak);
        }
    }
    assert!(
        virt_out_peak > 0.01,
        "enabling initially-disabled virtual channel must pass audio to virtual SHM, got {virt_out_peak}"
    );

    // Waveform frames should be emitted with non-zero peak for enabled virtual input
    let mut saw_nonzero_wf = false;
    while let Some(frame) = wf_rx.pop() {
        if frame.channel_id.0 == 1 && frame.peak_l_linear.max(frame.peak_r_linear) > 0.01 {
            saw_nonzero_wf = true;
            break;
        }
    }
    assert!(
        saw_nonzero_wf,
        "waveform_tx must emit non-zero peak after enabling initially-disabled virtual input"
    );
    let _ = std::fs::remove_file(&shm_path);
}

#[test]
fn adr0129_a3_compiled_graph_solo_routes_only_solo_to_monitor() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 64;

    let mut in0 = input_dev("in-0", InputSourceKind::Virtual, None, true);
    in0.gain_db = -12.0; // distinguish PFL (pre-fader) vs AFL (post-fader)
    let in1 = input_dev("in-1", InputSourceKind::Virtual, None, true);
    cfg.inputs.push(in0);
    cfg.inputs.push(in1);

    let mut out0 = output_dev("bus-0", OutputTargetKind::Virtual, None, true);
    out0.monitor = true;
    cfg.outputs.push(out0);

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in0".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("in-0".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 0.0, y: 0.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-in1".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("in-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 0.0, y: 100.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-out0".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("bus-0".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 200.0, y: 0.0 },
                params: BTreeMap::new(),
            },
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in0".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out0".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out0".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: Vec::new(),
    });

    let (mut cmd_tx, cmd_rx) = EngineCommandQueue::new(32);
    let (wf_tx, _wf_rx) = WaveformRing::new(32);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("compiled graph");

    let n = 64;
    let in0_buf = vec![[0.5_f32, 0.5_f32]; n];
    let in1_buf = vec![[0.25_f32, 0.25_f32]; n];
    let mut out_buf = vec![[0.0_f32, 0.0_f32]; n];
    let mut mon_buf = vec![[0.0_f32, 0.0_f32]; n];

    // 1. PFL on in-0: monitor must receive ONLY in-0 pre-fader (0.5), NOT in-1 (0.25) or bus-0
    cmd_tx
        .push(EngineCommand::SetInputSolo {
            id: InputId(0),
            solo: SoloMode::Pfl,
        })
        .unwrap();
    for _ in 0..8 {
        graph.process_block(
            &[&in0_buf, &in1_buf],
            &mut [&mut out_buf],
            &mut mon_buf,
            n,
        );
    }
    let pfl_peak = mon_buf
        .iter()
        .map(|f| f[0].abs().max(f[1].abs()))
        .fold(0.0_f32, f32::max);
    assert!(
        (pfl_peak - 0.5).abs() < 1e-3,
        "compiled graph PFL monitor should be pre-fader in-0 (0.5), got {pfl_peak}"
    );

    // 2. AFL on in-0: monitor must receive ONLY in-0 post-fader (0.5 * 10^(-12/20) ~= 0.1256)
    cmd_tx
        .push(EngineCommand::SetInputSolo {
            id: InputId(0),
            solo: SoloMode::Afl,
        })
        .unwrap();
    for _ in 0..8 {
        graph.process_block(
            &[&in0_buf, &in1_buf],
            &mut [&mut out_buf],
            &mut mon_buf,
            n,
        );
    }
    let afl_peak = mon_buf
        .iter()
        .map(|f| f[0].abs().max(f[1].abs()))
        .fold(0.0_f32, f32::max);
    let expected_afl = 0.5 * std::f32::consts::FRAC_1_SQRT_2 * 10.0_f32.powf(-12.0 / 20.0);
    assert!(
        (afl_peak - expected_afl).abs() < 1e-3,
        "compiled graph AFL monitor should be post-fader in-0 ({expected_afl}), got {afl_peak}"
    );

    // 3. Solo Off: bus.monitor is true -> monitor receives bus-0 (in0*fader*pan + in1*pan)
    cmd_tx
        .push(EngineCommand::SetInputSolo {
            id: InputId(0),
            solo: SoloMode::Off,
        })
        .unwrap();
    for _ in 0..8 {
        graph.process_block(
            &[&in0_buf, &in1_buf],
            &mut [&mut out_buf],
            &mut mon_buf,
            n,
        );
    }
    let bus_mon_peak = mon_buf
        .iter()
        .map(|f| f[0].abs().max(f[1].abs()))
        .fold(0.0_f32, f32::max);
    let expected_bus_mon = expected_afl + 0.25 * std::f32::consts::FRAC_1_SQRT_2;
    assert!(
        (bus_mon_peak - expected_bus_mon).abs() < 1e-3,
        "when solo is off, bus.monitor should output ({expected_bus_mon}), got {bus_mon_peak}"
    );
}
