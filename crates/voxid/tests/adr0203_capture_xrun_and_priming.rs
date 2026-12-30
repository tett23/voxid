//! Integration tests for root ADR 0203: capture xrun isolation, safe-default
//! `CaptureBlockPolicy::MatchOutput`, startup priming gate, and diagnostic log separation.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use voxid::backend::SAMPLE_RATE_HZ;
use voxid::capture::{AsrcConfig, CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    CaptureBlockPolicy, InputDevice, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig,
};
use voxid::diagnostics::{
    CaptureDiagnosticCounters, DiagLogLevel, DiagnosticMetricsTracker, IoDiagnosticSnapshot,
};
use voxid::engine::{AudioGraph, EngineCommandQueue};
use voxid::io::{
    CaptureStreamLatencyReport, DeviceLatencyMetrics, IoClockMode,
    build_asrc_slot_configs_for_policy, capture_block_frames_for_policy, capture_latency_warnings,
};
use voxid::ui_state::WaveformRing;

fn make_input(id: &str, kind: InputSourceKind, enabled: bool) -> InputDevice {
    let mut inp = InputDevice::new(id, id);
    inp.source_kind = kind;
    inp.enabled = enabled;
    inp
}

fn make_graph(cfg: &VoxidConfig) -> AudioGraph {
    let (_tx, rx) = EngineCommandQueue::new(64);
    let (wf_tx, _wf_rx) = WaveformRing::new(16);
    AudioGraph::from_config(cfg, rx, wf_tx).expect("build AudioGraph")
}

#[test]
fn adr0203_i1_a1_disabled_and_non_ring_inputs_never_increment_xruns() {
    let block = 128usize;
    let ring_cap = 4096usize;
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = block as u32;
    cfg.inputs.push(make_input(
        "in-phys-active",
        InputSourceKind::PhysicalDevice,
        true,
    ));
    cfg.inputs.push(make_input(
        "in-phys-off",
        InputSourceKind::PhysicalDevice,
        false,
    ));
    cfg.inputs
        .push(make_input("in-loop", InputSourceKind::BgmDeck, true));
    cfg.inputs
        .push(make_input("in-oneshot", InputSourceKind::FoleyLoops, true));
    cfg.inputs
        .push(make_input("in-se-queue", InputSourceKind::SeQueue, true));
    cfg.outputs.push(OutputDevice::new("main", "Main"));

    let slot_configs =
        build_asrc_slot_configs_for_policy(&cfg, block, true, CaptureBlockPolicy::MatchOutput);
    assert!(slot_configs[0].uses_capture_ring);
    assert!(slot_configs[1].uses_capture_ring);
    assert!(!slot_configs[2].uses_capture_ring);
    assert!(!slot_configs[3].uses_capture_ring);
    assert!(!slot_configs[4].uses_capture_ring);
    assert!(!slot_configs[2].startup_fade && !slot_configs[2].prime_wait);
    assert!(!slot_configs[3].startup_fade && !slot_configs[3].prime_wait);
    assert!(!slot_configs[4].startup_fade && !slot_configs[4].prime_wait);

    let counters = Arc::new(CaptureDiagnosticCounters::default());
    let mut pool =
        CaptureBridgePool::new_with_counters(&slot_configs, block, Arc::clone(&counters));
    let mut graph = make_graph(&cfg);
    let mut out_bus = vec![[0.0_f32; 2]; block];
    let mut out_mon = vec![[0.0_f32; 2]; block];

    // Before disabling active slot, it should still be included in asrc_buffer_frames.
    assert_eq!(pool.asrc_buffer_frames(&[]), block as u32);

    // Dynamically disable slot 0 via slot_enabled_handle.
    let slot0_flag = pool.slot_enabled_handle(0).expect("slot0 enabled handle");
    slot0_flag.store(false, Ordering::Release);
    assert_eq!(pool.asrc_buffer_frames(&[]), 0);

    for _ in 0..1000 {
        let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block);
    }
    assert_eq!(pool.xrun_count(), 0);
    assert_eq!(counters.xruns.load(Ordering::Relaxed), 0);
    for idx in 0..5 {
        assert!(
            pool.last_read_slice(idx)[..block]
                .iter()
                .all(|&[l, r]| l == 0.0 && r == 0.0),
            "slot {idx} must output silence"
        );
    }

    // Re-enable slot 0 with stale frames in its ring; stale frames must be discarded and re-primed.
    let p0 = pool.producer(0).expect("producer 0");
    let stale = vec![[0.75_f32, -0.75_f32]; 256];
    assert!(p0.push_stereo_frames(&stale) >= 256);
    slot0_flag.store(true, Ordering::Release);
    let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block);
    assert_eq!(pool.slot_available_frames(0), Some(0));
    assert_eq!(pool.xrun_count(), 0);
    assert_eq!(counters.xruns.load(Ordering::Relaxed), 0);
    assert_eq!(ring_cap, slot_configs[0].ring_capacity_frames);
}

#[test]
fn adr0203_i2_a1_unfed_idle_slot_separated_from_active_underrun() {
    let block = 128usize;
    let ring_cap = 4096usize;
    let asrc = AsrcConfig::for_matched_io_block_frames(block, block, ring_cap);
    let slot_cfg = CaptureSlotConfig::with_asrc("mic", SAMPLE_RATE_HZ, ring_cap, asrc)
        .with_enabled(true)
        .with_startup_fade(true)
        .with_prime_wait(true);

    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = block as u32;
    cfg.inputs
        .push(make_input("mic", InputSourceKind::PhysicalDevice, true));
    cfg.outputs.push(OutputDevice::new("main", "Main"));

    let counters = Arc::new(CaptureDiagnosticCounters::default());
    let mut pool = CaptureBridgePool::new_with_counters(&[slot_cfg], block, Arc::clone(&counters));
    let mut graph = make_graph(&cfg);
    let mut out_bus = vec![[0.0_f32; 2]; block];
    let mut out_mon = vec![[0.0_f32; 2]; block];

    // Exceed MAX_PRIME_WAIT_FRAMES (4800) with zero producer writes -> 0 xruns, inactive_skips > 0.
    for _ in 0..100 {
        let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block);
    }
    assert_eq!(pool.xrun_count(), 0);
    assert_eq!(counters.xruns.load(Ordering::Relaxed), 0);
    assert_eq!(counters.inactive_skips.load(Ordering::Relaxed), 100);

    // Feed enough frames to latch `has_streamed = true` and exit prime wait.
    let producer = pool.producer(0).expect("producer");
    let tone = vec![[0.25_f32, 0.25_f32]; block * 2];
    assert!(producer.push_stereo_frames(&tone) >= block * 2);
    let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block);
    assert_eq!(pool.xrun_count(), 0);

    // Now stop feeding -> real underrun must increment xrun_count.
    let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block);
    let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block);
    assert!(
        pool.xrun_count() > 0,
        "active slot underrun must increment xruns"
    );
    assert_eq!(counters.xruns.load(Ordering::Relaxed), pool.xrun_count());
    assert_eq!(counters.inactive_skips.load(Ordering::Relaxed), 100);
}

#[cfg(unix)]
#[test]
fn adr0203_i2_a2_virtual_shm_skips_unfed_slot_without_xrun() {
    use std::sync::atomic::AtomicU64;
    use voxid::backend::{
        AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend, ShmArena,
        VirtualDeviceSpec,
    };
    use voxid::io::{DirectCallbackProcessor, select_clock_plan_with_resolver};

    let block = 64usize;
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = block as u32;
    cfg.inputs
        .push(make_input("v-unfed", InputSourceKind::Virtual, true));
    cfg.inputs
        .push(make_input("v-active", InputSourceKind::Virtual, true));
    let mut out = OutputDevice::new("main", "Main");
    out.target_kind = OutputTargetKind::Virtual;
    cfg.outputs.push(out);

    let plan = select_clock_plan_with_resolver(&cfg, |_| None);
    let counters = Arc::new(CaptureDiagnosticCounters::default());
    let mut proc = DirectCallbackProcessor::from_plan_with_counters(
        make_graph(&cfg),
        &cfg,
        block,
        plan.mode,
        &plan,
        Arc::new(AtomicU64::new(0)),
        Arc::clone(&counters),
    );

    let shm_path =
        std::env::temp_dir().join(format!("voxid-adr0203-shm-{}.shm", std::process::id()));
    let _ = std::fs::remove_file(&shm_path);
    let mut backend = MacOsShmAudioBackend::open_file(&shm_path).expect("open shm backend");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "v-unfed".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(block),
            enabled: true,
        })
        .unwrap();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "v-active".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(block),
            enabled: true,
        })
        .unwrap();
    let arena = Arc::new(ShmArena::open_existing_file(&shm_path).expect("shm arena"));
    proc.set_virtual_shm_arena(
        Arc::clone(&arena),
        &voxid::engine::VirtualSlotTable::default().assign(&cfg),
        &cfg,
    );

    let active_samples = vec![0.4_f32; block * 2];
    for _ in 0..8 {
        assert_eq!(arena.slot(1).unwrap().write_frames(&active_samples), block);
        let _ = proc.process_single_chunk(None, block);
    }

    assert_eq!(
        arena
            .slot(0)
            .unwrap()
            .header
            .xrun_count
            .load(Ordering::Relaxed),
        0,
        "unfed SHM slot (write_pos == 0) must not increment xrun_count"
    );
    assert_eq!(
        counters.xruns.load(Ordering::Relaxed),
        0,
        "unfed SHM slot must not inject silence and trigger capture xruns"
    );
    assert!(
        arena
            .slot(1)
            .unwrap()
            .header
            .read_pos
            .load(Ordering::Acquire)
            > 0,
        "active SHM slot must be read and forwarded"
    );

    let _ = std::fs::remove_file(&shm_path);
}

#[cfg(unix)]
#[test]
fn adr0292_adr0203_i2_taken_over_shm_slot_is_unfed_until_someone_writes() {
    use std::sync::atomic::AtomicU64;
    use voxid::backend::{MacOsShmAudioBackend, ShmArena};
    use voxid::io::{DirectCallbackProcessor, select_clock_plan_with_resolver};

    const START: u64 = 1_000_000;
    let block = 64usize;
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = block as u32;
    cfg.inputs
        .push(make_input("v-unfed", InputSourceKind::Virtual, true));
    let mut out = OutputDevice::new("main", "Main");
    out.target_kind = OutputTargetKind::Virtual;
    cfg.outputs.push(out);
    let plan = select_clock_plan_with_resolver(&cfg, |_| None);
    let counters = Arc::new(CaptureDiagnosticCounters::default());
    let mut proc = DirectCallbackProcessor::from_plan_with_counters(
        make_graph(&cfg),
        &cfg,
        block,
        plan.mode,
        &plan,
        Arc::new(AtomicU64::new(0)),
        Arc::clone(&counters),
    );

    let shm_path =
        std::env::temp_dir().join(format!("voxid-adr0292-unfed-{}.shm", std::process::id()));
    let _ = std::fs::remove_file(&shm_path);
    let crashed = MacOsShmAudioBackend::open_file(&shm_path).expect("first start");
    let header = &crashed.arena().slot(0).unwrap().header;
    header.write_pos.store(START, Ordering::Release);
    header.read_pos.store(START, Ordering::Release);
    std::mem::forget(crashed);

    let _backend = MacOsShmAudioBackend::open_file(&shm_path).expect("second start");
    let arena = Arc::new(ShmArena::open_existing_file(&shm_path).expect("shm arena"));
    let slot = arena.slot(0).unwrap();
    assert_eq!(slot.header.write_pos.load(Ordering::Acquire), START);
    proc.set_virtual_shm_arena(
        Arc::clone(&arena),
        &voxid::engine::VirtualSlotTable::default().assign(&cfg),
        &cfg,
    );
    for _ in 0..8 {
        let _ = proc.process_single_chunk(None, block);
    }
    assert_eq!(
        slot.header.xrun_count.load(Ordering::Relaxed),
        0,
        "nobody has written since the start"
    );
    assert_eq!(counters.xruns.load(Ordering::Relaxed), 0);

    let samples = vec![0.4_f32; block * 2];
    assert_eq!(slot.write_frames(&samples), block);
    let _ = proc.process_single_chunk(None, block);
    assert_eq!(
        slot.header.read_pos.load(Ordering::Acquire),
        START + block as u64
    );

    // Sound that waits when the route is made is still read.
    assert_eq!(slot.write_frames(&samples), block);
    proc.set_virtual_shm_arena(
        Arc::clone(&arena),
        &voxid::engine::VirtualSlotTable::default().assign(&cfg),
        &cfg,
    );
    let _ = proc.process_single_chunk(None, block);
    assert_eq!(
        slot.header.read_pos.load(Ordering::Acquire),
        START + 2 * block as u64
    );
    let _ = std::fs::remove_file(&shm_path);
}

#[test]
fn adr0203_i3_a3_match_output_default_policy_and_explicit_decoupled_compat() {
    assert_eq!(
        CaptureBlockPolicy::default(),
        CaptureBlockPolicy::MatchOutput
    );

    let toml_omitted = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 512
"#;
    let parsed_omitted: VoxidConfig = toml::from_str(toml_omitted).expect("parse omitted");
    assert_eq!(
        parsed_omitted.audio.capture_block_policy,
        CaptureBlockPolicy::MatchOutput
    );
    assert_eq!(
        capture_block_frames_for_policy(512, parsed_omitted.audio.capture_block_policy),
        512
    );

    let report_512 = CaptureStreamLatencyReport {
        input_id: "in-3".to_string(),
        source_kind: InputSourceKind::SystemAudio,
        requested_buffer_frames: 512,
        latency_metrics: DeviceLatencyMetrics {
            actual_buffer_frames: 512,
            ..Default::default()
        },
    };
    assert!(
        capture_latency_warnings(&report_512, 512, CaptureBlockPolicy::MatchOutput).is_empty(),
        "MatchOutput with 512 frames must emit no warnings"
    );

    let toml_decoupled = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 512
capture_block_policy = "decoupled128"
"#;
    let parsed_decoupled: VoxidConfig = toml::from_str(toml_decoupled).expect("parse decoupled");
    assert_eq!(
        parsed_decoupled.audio.capture_block_policy,
        CaptureBlockPolicy::Decoupled128
    );
    assert_eq!(
        capture_block_frames_for_policy(512, parsed_decoupled.audio.capture_block_policy),
        128
    );
    let report_128 = CaptureStreamLatencyReport {
        input_id: "in-3".to_string(),
        source_kind: InputSourceKind::SystemAudio,
        requested_buffer_frames: 128,
        latency_metrics: DeviceLatencyMetrics {
            actual_buffer_frames: 128,
            ..Default::default()
        },
    };
    let warnings = capture_latency_warnings(&report_128, 512, CaptureBlockPolicy::Decoupled128);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("runs shorter cycle than output"));
}

#[test]
fn adr0203_i4_a4_startup_gate_prevents_pre_output_ring_overflow() {
    let block = 512usize;
    let ring_cap = 8192usize;
    let asrc = AsrcConfig::for_matched_io_block_frames(block, block, ring_cap);
    let slot_cfg = CaptureSlotConfig::with_asrc("in-3", SAMPLE_RATE_HZ, ring_cap, asrc)
        .with_enabled(true)
        .with_startup_fade(true)
        .with_prime_wait(true);

    // Default pool has gate disabled (`consumer_ready == true`).
    let default_pool = CaptureBridgePool::new(std::slice::from_ref(&slot_cfg), block);
    assert!(default_pool.is_consumer_ready());

    // Gated pool ignores producer writes until the first `consume_slots`.
    let counters = Arc::new(CaptureDiagnosticCounters::default());
    let mut pool = CaptureBridgePool::new_with_counters(&[slot_cfg], block, Arc::clone(&counters));
    pool.enable_startup_gate();
    assert!(!pool.is_consumer_ready());

    let producer = pool.producer(0).expect("producer");
    let burst = vec![[0.2_f32, -0.2_f32]; 4096];
    let burst_interleaved = vec![0.2_f32; 4096 * 2];
    assert_eq!(producer.push_stereo_frames(&burst), 0);
    assert_eq!(producer.push_interleaved_frames(&burst_interleaved, 2), 0);
    assert_eq!(pool.slot_available_frames(0), Some(0));

    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = block as u32;
    cfg.inputs
        .push(make_input("in-3", InputSourceKind::SystemAudio, true));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    let mut graph = make_graph(&cfg);
    let mut out_bus = vec![[0.0_f32; 2]; block];
    let mut out_mon = vec![[0.0_f32; 2]; block];

    let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block);
    assert!(pool.is_consumer_ready());
    assert_eq!(counters.xruns.load(Ordering::Relaxed), 0);
    assert_eq!(counters.startup_discard_events.load(Ordering::Relaxed), 0);

    // Subsequent writes succeed normally.
    let small = vec![[0.2_f32, -0.2_f32]; block];
    assert!(producer.push_stereo_frames(&small) > 0);
    assert!(pool.slot_available_frames(0).unwrap_or(0) > 0);
}

#[test]
fn adr0203_i5_a4_metrics_tracker_separates_startup_info_inactive_none_and_steady_warn() {
    let base = IoDiagnosticSnapshot {
        clock_mode: IoClockMode::OutputCallbackDirect,
        ..Default::default()
    };
    let mut tracker = DiagnosticMetricsTracker::new(base);

    // (1) Startup discard only -> INFO.
    let snap1 = IoDiagnosticSnapshot {
        callbacks_processed: 172,
        capture_discard_events: 1,
        capture_discard_frames: 128,
        startup_capture_discard_events: 1,
        startup_capture_discard_frames: 128,
        ..base
    };
    let (lvl1, msg1) = tracker.evaluate(snap1).expect("startup discard emits INFO");
    assert_eq!(lvl1, DiagLogLevel::Info);
    assert!(msg1.contains("startup_discard_events=1"));
    assert!(msg1.contains("startup_discard_frames=128"));

    // (2) Only inactive_capture_skips increases -> None.
    let snap2 = IoDiagnosticSnapshot {
        callbacks_processed: 346,
        inactive_capture_skips: 174,
        ..snap1
    };
    assert!(tracker.evaluate(snap2).is_none());

    // (3a) Real capture xrun -> WARN.
    let snap3 = IoDiagnosticSnapshot {
        callbacks_processed: 520,
        capture_xruns: 1,
        inactive_capture_skips: 348,
        ..snap2
    };
    let (lvl3, msg3) = tracker.evaluate(snap3).expect("real xrun emits WARN");
    assert_eq!(lvl3, DiagLogLevel::Warn);
    assert!(msg3.contains("delta_capture_xruns=1"));

    // (3b) Steady-state discard (total increases while startup stays fixed) -> WARN.
    let snap4 = IoDiagnosticSnapshot {
        callbacks_processed: 694,
        capture_discard_events: 2,
        capture_discard_frames: 256,
        inactive_capture_skips: 522,
        ..snap3
    };
    let (lvl4, msg4) = tracker.evaluate(snap4).expect("steady discard emits WARN");
    assert_eq!(lvl4, DiagLogLevel::Warn);
    assert!(msg4.contains("delta_discard_events=1"));
    assert!(msg4.contains("delta_discard_frames=128"));
}
