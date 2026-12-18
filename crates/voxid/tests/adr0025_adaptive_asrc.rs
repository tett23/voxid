use voxid::capture::{AsrcConfig, CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    InputDevice, InputSoloMode, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};
use voxid::mixer::StereoFrame;

fn make_test_config(input_id: &str) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        id: input_id.to_string(),
        name: "Test Input".to_string(),
        enabled: true,
        source_kind: InputSourceKind::PhysicalDevice,
        app_selector: None,
        driver_device: Some("test-uid".to_string()),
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
        id: "main".to_string(),
        name: "Main Out".to_string(),
        enabled: true,
        target_kind: OutputTargetKind::Virtual,
        driver_device: None,
        gain_db: 0.0,
        mute: false,
        monitor: true,
        eq: Default::default(),
    });
    cfg
}

fn make_test_runtime(input_id: &str) -> AudioEngineRuntime {
    AudioEngineRuntime::new_in_process(make_test_config(input_id), RuntimeMode::HeadlessDaemon)
        .expect("runtime")
}

#[test]
fn adr0025_i1_rate_adjust_clamped_within_bounds() {
    let block_frames = 128;
    let ring_capacity = 1024;
    let mut asrc = AsrcConfig::for_block_frames(block_frames, ring_capacity);
    asrc.high_watermark_frames = asrc.target_fill_frames + block_frames * 2;
    let slot_cfg = CaptureSlotConfig {
        id: "mic-1".to_string(),
        source_sample_rate_hz: 48_000,
        ring_capacity_frames: ring_capacity,
        asrc,
    };

    let mut pool = CaptureBridgePool::new(&[slot_cfg], block_frames);
    let producer = pool.producer(0).expect("producer");

    let mut runtime = make_test_runtime("mic-1");
    let mut out_main = vec![[0.0_f32; 2]; block_frames];
    let mut out_mon = vec![[0.0_f32; 2]; block_frames];

    // Initialize consumer state, then maintain fill at target_fill_frames + block_frames (<= high_watermark_frames)
    // so positive error accumulates to +max_rate_adjust without triggering high-watermark reset or xrun.
    producer.push_stereo_frames(&vec![
        [0.1_f32, 0.1_f32];
        asrc.target_fill_frames + block_frames
    ]);
    pool.process_runtime_block(
        &mut runtime,
        &mut [&mut out_main],
        &mut out_mon,
        block_frames,
    );
    producer.push_stereo_frames(&vec![[0.1_f32, 0.1_f32]; block_frames]);

    let chunk = vec![[0.1_f32, 0.1_f32]; block_frames];
    for _ in 0..1000 {
        producer.push_stereo_frames(&chunk);
        pool.process_runtime_block(
            &mut runtime,
            &mut [&mut out_main],
            &mut out_mon,
            block_frames,
        );
        let adj = producer.current_rate_adjust();
        assert!(
            adj >= -asrc.max_rate_adjust && adj <= asrc.max_rate_adjust,
            "rate_adjust {adj} out of bounds [-{0}, +{0}]",
            asrc.max_rate_adjust
        );
    }
    assert!(
        (producer.current_rate_adjust() - asrc.max_rate_adjust).abs() < 1e-6,
        "expected positive saturation near +max_rate_adjust, got {}",
        producer.current_rate_adjust()
    );

    // Drain the ring below `target_fill_frames` (to `block_frames / 2`)
    // and maintain low fill without underrunning so integral saturates negatively.
    while pool.slot_available_frames(0).unwrap() > block_frames {
        pool.process_runtime_block(
            &mut runtime,
            &mut [&mut out_main],
            &mut out_mon,
            block_frames,
        );
    }
    producer.push_stereo_frames(&vec![[0.1_f32, 0.1_f32]; block_frames / 2]);
    pool.process_runtime_block(
        &mut runtime,
        &mut [&mut out_main],
        &mut out_mon,
        block_frames,
    );

    for _ in 0..1000 {
        producer.push_stereo_frames(&chunk);
        pool.process_runtime_block(
            &mut runtime,
            &mut [&mut out_main],
            &mut out_mon,
            block_frames,
        );
        let adj = producer.current_rate_adjust();
        assert!(
            adj >= -asrc.max_rate_adjust && adj <= asrc.max_rate_adjust,
            "rate_adjust {adj} out of bounds [-{0}, +{0}]",
            asrc.max_rate_adjust
        );
    }
    assert!(
        (producer.current_rate_adjust() + asrc.max_rate_adjust).abs() < 1e-6,
        "expected negative saturation near -max_rate_adjust, got {}",
        producer.current_rate_adjust()
    );
}

fn run_drift_simulation(source_sample_rate_hz: u32, drift_ppm: f64) {
    let block_frames = 128;
    let ring_capacity = 2048;
    let mut asrc = AsrcConfig::for_block_frames(block_frames, ring_capacity);
    asrc.high_watermark_frames = asrc.target_fill_frames + block_frames * 2;
    let slot_cfg = CaptureSlotConfig {
        id: "mic-1".to_string(),
        source_sample_rate_hz,
        ring_capacity_frames: ring_capacity,
        asrc,
    };

    let cfg = make_test_config("mic-1");
    let (_cmd_tx, cmd_rx) =
        voxid::engine::EngineCommandQueue::new(voxid::engine::DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = voxid::ui_state::WaveformRing::new(64);
    let mut graph = voxid::engine::AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("graph");
    let mut pool = CaptureBridgePool::new(&[slot_cfg], block_frames);
    let producer = pool.producer(0).expect("producer");

    // Pre-fill target_fill_frames at nominal source rate.
    let prefill_source_frames = ((asrc.target_fill_frames as f64)
        * (f64::from(source_sample_rate_hz) / 48_000.0))
        .round() as usize;
    let prefill = vec![[0.25_f32, -0.25_f32]; prefill_source_frames];
    producer.push_stereo_frames(&prefill);

    let mut out_main = vec![[0.0_f32; 2]; block_frames];
    let mut out_mon = vec![[0.0_f32; 2]; block_frames];

    // 60 seconds at 48 kHz with 128-frame blocks = 22,500 blocks.
    let total_blocks = 22_500usize;
    let settle_blocks = total_blocks / 2;
    let frames_per_block = f64::from(source_sample_rate_hz)
        * (1.0 + drift_ppm * 1e-6)
        * (block_frames as f64 / 48_000.0);

    let mut phase_acc = 0.0_f64;
    let mut input_buf = vec![[0.25_f32, -0.25_f32]; 512];
    let mut xruns_at_settle = 0_u64;

    for block_idx in 0..total_blocks {
        phase_acc += frames_per_block;
        let to_push = phase_acc.floor() as usize;
        phase_acc -= to_push as f64;
        if to_push > 0 {
            if input_buf.len() < to_push {
                input_buf.resize(to_push, [0.25_f32, -0.25_f32]);
            }
            producer.push_stereo_frames(&input_buf[..to_push]);
        }

        pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);

        let adj = producer.current_rate_adjust();
        assert!(
            adj >= -asrc.max_rate_adjust && adj <= asrc.max_rate_adjust,
            "rate_adjust {adj} exceeded bounds at block {block_idx}"
        );

        if block_idx == settle_blocks {
            xruns_at_settle = pool.xrun_count();
        }

        if block_idx >= settle_blocks {
            let fill = pool.slot_available_frames(0).expect("slot 0");
            let min_fill = asrc.target_fill_frames.saturating_sub(block_frames);
            let max_fill = asrc.target_fill_frames + block_frames;
            assert!(
                fill >= min_fill && fill <= max_fill,
                "drift {drift_ppm} ppm @ {source_sample_rate_hz} Hz: fill {fill} outside [{min_fill}, {max_fill}] at block {block_idx}"
            );
        }
    }

    let final_xruns = pool.xrun_count();
    assert_eq!(
        final_xruns, xruns_at_settle,
        "xrun_count increased during steady state for drift {drift_ppm} ppm @ {source_sample_rate_hz} Hz"
    );
    if drift_ppm == 0.0 {
        assert_eq!(final_xruns, 0, "zero-ppm simulation must have 0 xruns");
    }
}

#[test]
fn adr0025_i2_a1_zero_ppm_maintains_target_fill_without_xruns() {
    run_drift_simulation(48_000, 0.0);
    run_drift_simulation(44_100, 0.0);
}

#[test]
fn adr0025_i1_i3_a1_positive_100ppm_drift_converges_within_one_block() {
    run_drift_simulation(48_000, 100.0);
    run_drift_simulation(44_100, 100.0);
}

#[test]
fn adr0025_i1_i3_a1_negative_100ppm_drift_converges_within_one_block() {
    run_drift_simulation(48_000, -100.0);
    run_drift_simulation(44_100, -100.0);
}

#[test]
fn adr0025_i4_initial_overfill_and_overrun_reset_to_target_fill() {
    let block_frames = 128;
    let ring_capacity = 2048;
    let mut asrc = AsrcConfig::for_block_frames(block_frames, ring_capacity);
    asrc.high_watermark_frames = asrc.target_fill_frames + block_frames * 2;
    let slot_cfg = CaptureSlotConfig {
        id: "mic-1".to_string(),
        source_sample_rate_hz: 48_000,
        ring_capacity_frames: ring_capacity,
        asrc,
    };

    let cfg = make_test_config("mic-1");
    let (_cmd_tx, cmd_rx) =
        voxid::engine::EngineCommandQueue::new(voxid::engine::DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = voxid::ui_state::WaveformRing::new(64);
    let mut graph = voxid::engine::AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("graph");
    let mut pool = CaptureBridgePool::new(&[slot_cfg], block_frames);
    let producer = pool.producer(0).expect("producer");

    // 1. Initial overfill: push 8 * block_frames before first consumer read.
    let overfill: Vec<StereoFrame> = vec![[0.5, 0.5]; 8 * block_frames];
    producer.push_stereo_frames(&overfill);

    let mut out_main = vec![[0.0_f32; 2]; block_frames];
    let mut out_mon = vec![[0.0_f32; 2]; block_frames];
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);

    let fill_after_init = pool.slot_available_frames(0).expect("slot 0");
    let min_fill = asrc.target_fill_frames.saturating_sub(block_frames);
    let max_fill = asrc.target_fill_frames + block_frames;
    assert!(
        fill_after_init >= min_fill && fill_after_init <= max_fill,
        "initial overfill reset failed: fill {fill_after_init} not in [{min_fill}, {max_fill}]"
    );

    // 2. Intentional overrun / high-watermark breach during steady state.
    let extra: Vec<StereoFrame> = vec![[0.25, 0.25]; asrc.high_watermark_frames + block_frames];
    producer.push_stereo_frames(&extra);
    assert!(
        pool.slot_available_frames(0).unwrap() > asrc.high_watermark_frames,
        "ring must exceed high_watermark_frames before reset check"
    );

    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);
    let fill_after_overrun = pool.slot_available_frames(0).expect("slot 0");
    assert!(
        fill_after_overrun >= min_fill && fill_after_overrun <= max_fill,
        "overrun reset failed: fill {fill_after_overrun} not in [{min_fill}, {max_fill}]"
    );
}
