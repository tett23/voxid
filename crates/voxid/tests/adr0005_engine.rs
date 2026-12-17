//! Tests for ADR 0005: audio engine runtime and control plane
//! (docs/adr/0005-audio-engine-runtime-and-control-plane.md).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use voxid::config::{
    AudioSettings, InputDevice, InputSoloMode, MixerSend, OutputDevice, SendTap, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, AudioGraph, DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommand,
    EngineCommandQueue, EngineError, RuntimeMode, SmoothedParam,
};
use voxid::mixer::{BusId, ConversionStage, InputId, StereoFrame};
use voxid::ui_state::WaveformRing;

struct CountingAllocator;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
    static DEALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNTING.with(|c| {
            if c.get() {
                ALLOC_COUNT.with(|n| n.set(n.get() + 1));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        COUNTING.with(|c| {
            if c.get() {
                DEALLOC_COUNT.with(|n| n.set(n.get() + 1));
            }
        });
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn sample_config(num_inputs: usize, num_outputs: usize) -> VoxidConfig {
    let inputs = (0..num_inputs)
        .map(|i| InputDevice {
            id: format!("in-{i}"),
            name: format!("Input {i}"),
            enabled: true,
            source_kind: voxid::config::InputSourceKind::Virtual,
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
        })
        .collect();
    let outputs = (0..num_outputs)
        .map(|i| OutputDevice {
            id: format!("bus-{i}"),
            name: format!("Bus {i}"),
            enabled: true,
            target_kind: voxid::config::OutputTargetKind::Virtual,
            driver_device: None,
            gain_db: 0.0,
            mute: false,
            monitor: false,
        })
        .collect();
    let sends = if num_inputs > 0 && num_outputs > 0 {
        (0..num_inputs.min(num_outputs))
            .map(|i| MixerSend {
                input_id: format!("in-{i}"),
                output_id: format!("bus-{i}"),
                level_db: 0.0,
                tap: SendTap::PostFader,
                enabled: true,
            })
            .collect()
    } else {
        Vec::new()
    };

    VoxidConfig {
        schema_version: 1,
        audio: AudioSettings {
            sample_rate: 48_000,
            buffer_frames: 128,
        },
        active_snapshot: None,
        active_profile: None,
        monitor_device: None,
        inputs,
        outputs,
        groups: Vec::new(),
        sends,
        graph: None,
    }
}

struct InvertHook;

impl ConversionStage for InvertHook {
    fn process(&mut self, _input: InputId, block: &mut [StereoFrame]) {
        for frame in block {
            frame[0] = -frame[0];
            frame[1] = -frame[1];
        }
    }
}

#[test]
fn adr0005_i2_a2_audio_graph_order_and_zero_allocations() {
    // Boundary 1: 0 inputs, 0 outputs, 128 frames
    {
        let cfg = sample_config(0, 0);
        let (mut cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
        let (wf_tx, _wf_rx) = WaveformRing::new(64);
        let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).unwrap();
        cmd_tx.push(EngineCommand::SetMasterBypass(false)).unwrap();

        let empty_inputs: [&[StereoFrame]; 0] = [];
        let mut empty_outputs: [&mut [StereoFrame]; 0] = [];
        let mut monitor = [[0.0_f32; 2]; 128];

        ALLOC_COUNT.with(|n| n.set(0));
        DEALLOC_COUNT.with(|n| n.set(0));
        COUNTING.with(|c| c.set(true));

        graph.process_block(&empty_inputs, &mut empty_outputs, &mut monitor, 128);

        COUNTING.with(|c| c.set(false));
        assert_eq!(ALLOC_COUNT.with(|n| n.get()), 0);
        assert_eq!(DEALLOC_COUNT.with(|n| n.get()), 0);
    }

    // Boundary 2: 10 inputs, 10 outputs, 128 frames + 480 frames (10 ms) metering
    let cfg = sample_config(10, 10);
    let (mut cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, mut wf_rx) = WaveformRing::new(128);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).unwrap();
    graph.set_conversion_stage(Some(Box::new(InvertHook)));

    // Enable monitor on bus 0 and set input 0 bypass=false so InvertHook runs.
    cmd_tx
        .push(EngineCommand::SetBusMonitor {
            id: BusId(0),
            monitor: true,
        })
        .unwrap();
    cmd_tx
        .push(EngineCommand::SetInputBypass {
            id: InputId(0),
            bypass: false,
        })
        .unwrap();

    let in_block = [[0.5_f32, 0.5_f32]; 128];
    let in_slices: Vec<&[StereoFrame]> = (0..10).map(|_| in_block.as_slice()).collect();
    let mut out_storage = vec![[[0.0_f32; 2]; 128]; 10];
    let mut monitor = [[0.0_f32; 2]; 128];

    ALLOC_COUNT.with(|n| n.set(0));
    DEALLOC_COUNT.with(|n| n.set(0));
    COUNTING.with(|c| c.set(true));

    // Process 4 blocks = 512 frames (>= 480 frames = 10 ms) to trigger WaveformBucket emission.
    for _ in 0..4 {
        let mut out_refs: Vec<&mut [StereoFrame]> =
            out_storage.iter_mut().map(|b| b.as_mut_slice()).collect();
        graph.process_block(&in_slices, &mut out_refs, &mut monitor, 128);
    }

    COUNTING.with(|c| c.set(false));

    // Note: Vec::collect above happened outside? Wait: out_refs was created inside the loop!
    // We must construct out_refs outside COUNTING or reuse it without allocating.
    // Let's re-verify with pre-split slices outside COUNTING:
    let mut out_storage2 = vec![[[0.0_f32; 2]; 128]; 10];
    let mut out_refs2: Vec<&mut [StereoFrame]> =
        out_storage2.iter_mut().map(|b| b.as_mut_slice()).collect();

    ALLOC_COUNT.with(|n| n.set(0));
    DEALLOC_COUNT.with(|n| n.set(0));
    COUNTING.with(|c| c.set(true));

    graph.process_block(&in_slices, &mut out_refs2, &mut monitor, 128);

    COUNTING.with(|c| c.set(false));
    assert_eq!(
        ALLOC_COUNT.with(|n| n.get()),
        0,
        "audio block processing must not allocate"
    );
    assert_eq!(
        DEALLOC_COUNT.with(|n| n.get()),
        0,
        "audio block processing must not deallocate"
    );

    // ConversionStage inverted input 0 (+0.5 -> -0.5), equal-power center pan (~0.7071),
    // so bus 0 and monitor should be negative.
    assert!(
        out_storage2[0][0][0] < -0.1,
        "expected inverted signal on bus 0"
    );
    assert!(monitor[0][0] < -0.1, "expected bus 0 on monitor");

    // 512 + 128 = 640 frames processed -> at least 1 WaveformBucket per channel emitted.
    let mut buckets = 0;
    wf_rx.drain_into(|_| buckets += 1);
    assert!(
        buckets >= 20,
        "expected waveform buckets for 10 inputs + 10 buses, got {buckets}"
    );
}

#[test]
fn adr0005_i3_command_queue_capacity_and_fifo_order() {
    let (mut tx, mut rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    assert_eq!(DEFAULT_COMMAND_QUEUE_CAPACITY, 1024);

    for i in 0..DEFAULT_COMMAND_QUEUE_CAPACITY {
        tx.push(EngineCommand::SetInputGainDb {
            id: InputId(i as u32),
            gain_db: i as f32,
        })
        .expect("capacity 1024 must accept 1024 items");
    }

    let overflow = tx.push(EngineCommand::SetMasterBypass(true));
    assert_eq!(overflow, Err(EngineError::CommandQueueFull));

    for i in 0..DEFAULT_COMMAND_QUEUE_CAPACITY {
        let cmd = rx.pop().expect("must pop in FIFO order");
        assert_eq!(
            cmd,
            EngineCommand::SetInputGainDb {
                id: InputId(i as u32),
                gain_db: i as f32,
            }
        );
    }
    assert!(rx.pop().is_none());
}

#[test]
fn adr0005_i4_parameter_smoothing_avoids_step_discontinuity() {
    let mut param = SmoothedParam::new(0.0);
    param.set_target(1.0, 480);

    let first = param.next_sample();
    assert!(
        first > 0.0 && first < 1.0,
        "first sample must be between 0.0 and 1.0, got {first}"
    );

    let mut prev = first;
    for _ in 1..479 {
        let next = param.next_sample();
        assert!(next >= prev && next <= 1.0, "must increase monotonically");
        prev = next;
    }

    let at_480 = param.next_sample();
    assert!(
        (at_480 - 1.0).abs() <= f32::EPSILON,
        "must reach target 1.0 after 480 samples, got {at_480}"
    );
}

#[test]
fn adr0005_i5_a3_invalid_hot_reload_preserves_previous_state() {
    let cfg = sample_config(1, 1);
    let mut runtime = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("valid initial config");

    // Syntax error
    let syntax_err = runtime.reload_config_str("not = valid = toml [");
    assert!(syntax_err.is_err(), "invalid TOML must be rejected");
    assert_eq!(runtime.config(), &cfg);

    // Unknown output bus reference in sends
    let invalid_ref_toml = r#"schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 128

[[inputs]]
id = "in-0"
name = "Input 0"
enabled = true
gain_db = -12.0
pan = 0.0
mute = false
solo = false
phase_invert = false
delay_ms = 0.0
bypass = false

[[outputs]]
id = "bus-0"
name = "Bus 0"
enabled = true
gain_db = 0.0
mute = false

[[sends]]
input_id = "in-0"
output_id = "missing-bus"
level_db = 0.0
tap = "post_fader"
enabled = true
"#;
    let ref_err = runtime.reload_config_str(invalid_ref_toml);
    assert!(ref_err.is_err(), "unknown bus reference must be rejected");
    assert_eq!(runtime.config(), &cfg, "previous valid config must remain");
}

#[test]
fn adr0005_i7_a5_wasm_in_process_mode_builds_and_processes() {
    let cfg = sample_config(1, 1);
    let mut runtime = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::WasmInProcess)
        .expect("in-process runtime");
    assert_eq!(runtime.mode(), RuntimeMode::WasmInProcess);

    runtime
        .send_command(EngineCommand::SetInputGainDb {
            id: InputId(0),
            gain_db: -6.0,
        })
        .unwrap();

    let in_block = [[0.8_f32, 0.8_f32]; 128];
    let in_slices = [in_block.as_slice()];
    let mut out_bus = [[0.0_f32; 2]; 128];
    let mut out_slices = [out_bus.as_mut_slice()];
    let mut monitor = [[0.0_f32; 2]; 128];

    // Process 4 blocks (512 frames > 480 frames = 10 ms)
    for _ in 0..4 {
        runtime.process_block(&in_slices, &mut out_slices, &mut monitor, 128);
    }

    assert!(out_bus[0][0].abs() > 0.0, "output bus must contain audio");
    let mut buckets = Vec::new();
    runtime.drain_waveform_buckets(|b| buckets.push(b));
    assert!(
        !buckets.is_empty(),
        "expected WaveformBucket in in-process mode"
    );
}

#[cfg(all(unix, feature = "fs"))]
#[test]
fn adr0005_i1_a1_single_instance_lock_prevents_duplicate_engine() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("voxid-lock-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let lock1 = voxid::engine::RuntimeLock::acquire(&dir).expect("first lock must succeed");
    let lock2 = voxid::engine::RuntimeLock::acquire(&dir);
    assert!(
        matches!(lock2, Err(EngineError::AlreadyRunning)),
        "second lock must fail with AlreadyRunning"
    );

    drop(lock1);
    let _lock3 = voxid::engine::RuntimeLock::acquire(&dir)
        .expect("lock must be acquirable after first is dropped");

    let _ = std::fs::remove_dir_all(&dir);
}
