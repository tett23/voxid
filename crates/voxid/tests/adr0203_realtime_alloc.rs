//! Zero-allocation real-time tests for root ADR 0203 (`I6`, `A5`).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use voxid::backend::SAMPLE_RATE_HZ;
use voxid::capture::{AsrcConfig, CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{InputDevice, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig};
use voxid::diagnostics::CaptureDiagnosticCounters;
use voxid::engine::{AudioGraph, EngineCommand, EngineCommandQueue};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::ui_state::WaveformRing;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[test]
fn adr0203_i6_a5_rt_xrun_isolation_and_startup_gate_zero_alloc() {
    let block = 128usize;
    let ring_cap = 4096usize;
    let asrc = AsrcConfig::for_matched_io_block_frames(block, block, ring_cap);

    let slot_configs = vec![
        CaptureSlotConfig::with_asrc("disabled", SAMPLE_RATE_HZ, ring_cap, asrc)
            .with_enabled(false)
            .with_uses_capture_ring(true),
        CaptureSlotConfig::with_asrc("loop", SAMPLE_RATE_HZ, ring_cap, asrc)
            .with_enabled(true)
            .with_uses_capture_ring(false),
        CaptureSlotConfig::with_asrc("unfed", SAMPLE_RATE_HZ, ring_cap, asrc)
            .with_enabled(true)
            .with_uses_capture_ring(true)
            .with_prime_wait(true),
        CaptureSlotConfig::with_asrc("active", SAMPLE_RATE_HZ, ring_cap, asrc)
            .with_enabled(true)
            .with_uses_capture_ring(true),
    ];

    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = block as u32;
    for (id, kind, enabled) in [
        ("disabled", InputSourceKind::PhysicalDevice, false),
        ("loop", InputSourceKind::FoleyLoops, true),
        ("unfed", InputSourceKind::PhysicalDevice, true),
        ("active", InputSourceKind::PhysicalDevice, true),
    ] {
        let mut inp = InputDevice::new(id, id);
        inp.source_kind = kind;
        inp.enabled = enabled;
        cfg.inputs.push(inp);
    }
    let mut out = OutputDevice::new("main", "Main");
    out.target_kind = OutputTargetKind::Virtual;
    cfg.outputs.push(out);

    let (_tx, rx) = EngineCommandQueue::new(64);
    let (wf_tx, _wf_rx) = WaveformRing::new(16);
    let mut graph = AudioGraph::from_config(&cfg, rx, wf_tx).expect("graph");

    let counters = Arc::new(CaptureDiagnosticCounters::default());
    let mut pool =
        CaptureBridgePool::new_with_counters(&slot_configs, block, Arc::clone(&counters));
    pool.enable_startup_gate();
    let producer = pool.producer(3).expect("active producer");
    let flag0 = pool.slot_enabled_handle(0).expect("flag0");

    let frames = vec![[0.25_f32, -0.25_f32]; block];
    let interleaved = vec![0.25_f32; block * 2];
    let mut out_bus = vec![[0.0_f32; 2]; block];
    let mut out_mon = vec![[0.0_f32; 2]; block];

    reset_thread_counters();
    set_thread_counting(true);

    // Gated producer writes (dropped before first consume_slots).
    let _ = producer.push_stereo_frames(&frames);
    let _ = producer.push_interleaved_frames(&interleaved, 2);

    // First consume_slots opens the gate and skips disabled/non-ring/unfed slots.
    let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block);

    // Toggle slot 0 on/off and feed active slot then trigger real underrun.
    flag0.store(true, Ordering::Release);
    let _ = producer.push_stereo_frames(&frames);
    let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block);
    // Underrun on active slot.
    let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block);
    flag0.store(false, Ordering::Release);
    let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block);

    let allocs = thread_alloc_count();
    let deallocs = thread_dealloc_count();
    set_thread_counting(false);

    assert_eq!(allocs, 0, "ADR 0203 RT path must not allocate");
    assert_eq!(deallocs, 0, "ADR 0203 RT path must not deallocate");

    // Also verify VirtualShmIo::pump_inputs zero-alloc on unfed & active SHM slots (ADR 0203 I6).
    #[cfg(unix)]
    {
        use std::sync::atomic::AtomicU64;
        use voxid::backend::{
            AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend, ShmArena,
            VirtualDeviceSpec,
        };
        use voxid::io::{DirectCallbackProcessor, select_clock_plan_with_resolver};

        let mut vcfg = VoxidConfig::default();
        vcfg.audio.buffer_frames = block as u32;
        for id in ["v-unfed", "v-active"] {
            let mut inp = InputDevice::new(id, id);
            inp.source_kind = InputSourceKind::Virtual;
            inp.enabled = true;
            vcfg.inputs.push(inp);
        }
        let mut out = OutputDevice::new("main", "Main");
        out.target_kind = OutputTargetKind::Virtual;
        vcfg.outputs.push(out);

        let plan = select_clock_plan_with_resolver(&vcfg, |_| None);
        let (mut vtx, vrx) = EngineCommandQueue::new(64);
        let (vwf_tx, _vwf_rx) = WaveformRing::new(16);
        let vgraph = AudioGraph::from_config(&vcfg, vrx, vwf_tx).expect("vgraph");
        let mut proc = DirectCallbackProcessor::from_plan_with_counters(
            vgraph,
            &vcfg,
            block,
            plan.mode,
            &plan,
            Arc::new(AtomicU64::new(0)),
            Arc::new(CaptureDiagnosticCounters::default()),
        );
        let shm_path =
            std::env::temp_dir().join(format!("voxid-adr0203-alloc-{}.shm", std::process::id()));
        let _ = std::fs::remove_file(&shm_path);
        let mut backend = MacOsShmAudioBackend::open_file(&shm_path).expect("open shm backend");
        for (idx, name) in [(0, "v-unfed"), (1, "v-active")] {
            backend
                .add_device(VirtualDeviceSpec {
                    id: DeviceId(idx),
                    name: name.to_string(),
                    direction: DeviceDirection::Input,
                    format: AudioFormat::stereo_48khz(block),
                    enabled: true,
                })
                .unwrap();
        }
        let arena = Arc::new(ShmArena::open_existing_file(&shm_path).expect("shm arena"));
        proc.set_virtual_shm_arena(
            Arc::clone(&arena),
            &voxid::engine::VirtualSlotTable::default().assign(&vcfg),
            &vcfg,
        );
        let active_samples = vec![0.25_f32; block * 2];
        assert_eq!(arena.slot(1).unwrap().write_frames(&active_samples), block);

        reset_thread_counters();
        set_thread_counting(true);
        let _ = proc.process_single_chunk(None, block);
        let _ = proc.process_single_chunk(None, block);
        let v_allocs = thread_alloc_count();
        let v_deallocs = thread_dealloc_count();
        set_thread_counting(false);

        // Clearing old sound and the switches of a device (root ADR 0290 I8).
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(2),
                name: "Main".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(block),
                enabled: true,
            })
            .unwrap();
        let out_slot = arena.slot(voxid::backend::SHM_ARENA_INPUT_SLOTS).unwrap();
        let old = vec![0.75_f32; voxid::backend::SHM_SLOT_FRAMES * 2];
        let _ = out_slot.write_frames(&old);
        let mut switch = |enabled| {
            let id = voxid::mixer::InputId(1);
            vtx.push(EngineCommand::SetInputEnabled { id, enabled })
                .unwrap();
        };
        reset_thread_counters();
        for round in 0..200 {
            match round {
                50 => switch(false),
                100 => switch(true),
                _ => {}
            }
            set_thread_counting(true);
            let _ = proc.process_single_chunk(None, block);
            set_thread_counting(false);
        }
        assert_eq!((thread_alloc_count(), thread_dealloc_count()), (0, 0));
        assert!(
            out_slot
                .samples_bits
                .iter()
                .all(|bits| f32::from_bits(bits.load(Ordering::Relaxed)) == 0.0),
            "the old sound must be gone, or this measured nothing"
        );

        let _ = std::fs::remove_file(&shm_path);
        assert_eq!(
            v_allocs, 0,
            "VirtualShmIo::pump_inputs path must not allocate"
        );
        assert_eq!(
            v_deallocs, 0,
            "VirtualShmIo::pump_inputs path must not deallocate"
        );
    }
}
