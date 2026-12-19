use voxid::backend::SAMPLE_RATE_HZ;
use voxid::capture::{
    AsrcConfig, CaptureBridgePool, CaptureSlotConfig, RING_CROSSFADE_MS,
    ring_crossfade_samples_for_rate,
};
use voxid::config::{
    InputDevice, InputSoloMode, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig,
};
use voxid::engine::{DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommandQueue};
use voxid::mixer::StereoFrame;
use voxid::ui_state::WaveformRing;

fn make_passthrough_graph(input_id: &str) -> voxid::engine::AudioGraph {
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
    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = WaveformRing::new(64);
    voxid::engine::AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("graph")
}

fn max_adjacent_diff(samples: &[StereoFrame]) -> f32 {
    let mut max_diff = 0.0_f32;
    for i in 1..samples.len() {
        let dl = (samples[i][0] - samples[i - 1][0]).abs();
        let dr = (samples[i][1] - samples[i - 1][1]).abs();
        max_diff = max_diff.max(dl).max(dr);
    }
    max_diff
}

fn assert_all_finite(samples: &[StereoFrame]) {
    for (i, &[l, r]) in samples.iter().enumerate() {
        assert!(
            l.is_finite() && r.is_finite(),
            "non-finite sample at {i}: [{l}, {r}]"
        );
    }
}

#[test]
fn adr0183_i1_crossfade_samples_for_rate() {
    assert!((RING_CROSSFADE_MS - 3.0).abs() < f32::EPSILON);
    assert_eq!(ring_crossfade_samples_for_rate(44_100), 132);
    assert_eq!(ring_crossfade_samples_for_rate(48_000), 144);
    assert_eq!(ring_crossfade_samples_for_rate(96_000), 288);
    assert_eq!(ring_crossfade_samples_for_rate(0), 1);
}

#[test]
fn adr0183_i2_a1_discard_crossfade_preserves_removal_count_and_continuity() {
    // 1. Steady-state overrun with excess >= 144 and opposite-polarity DC (+0.8 -> -0.8).
    let block_frames = 256;
    let ring_capacity = 4096;
    let mut asrc = AsrcConfig::for_block_frames(block_frames, ring_capacity);
    asrc.target_fill_frames = 256;
    asrc.high_watermark_frames = 600;
    // Disable rate_adjust drift during this test so source == 48 kHz stays exact.
    asrc.kp = 0.0;
    asrc.ki = 0.0;

    let slot_cfg = CaptureSlotConfig::with_asrc("mic", SAMPLE_RATE_HZ, ring_capacity, asrc);
    let mut pool = CaptureBridgePool::new(&[slot_cfg], block_frames);
    let producer = pool.producer(0).expect("producer");
    let mut graph = make_passthrough_graph("mic");
    let mut out_main = vec![[0.0_f32; 2]; block_frames];
    let mut out_mon = vec![[0.0_f32; 2]; block_frames];

    // Prime slot with +0.8 so initialization completes cleanly.
    let pos_frames = vec![[0.8_f32, 0.8_f32]; 512];
    producer.push_stereo_frames(&pos_frames);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);
    let prev_block: Vec<StereoFrame> = pool.last_read_slice(0)[..block_frames].to_vec();
    assert!((prev_block[block_frames - 1][0] - 0.8).abs() < 1e-6);

    // Push enough +0.8 frames for the crossfade tail (144+) plus -0.8 frames to exceed high_watermark.
    // avail before discard = 256 (leftover +0.8) + 200 (+0.8) + 1000 (-0.8) = 1456.
    // target_before_read = 256 + 256 = 512. excess = 1456 - 512 = 944 >= 144.
    // After discarding 944 (144 saved as old[0..144], 800 skipped), remaining stream is all -0.8.
    let tail_pos = vec![[0.8_f32, 0.8_f32]; 200];
    let new_neg = vec![[-0.8_f32, -0.8_f32]; 1000];
    producer.push_stereo_frames(&tail_pos);
    producer.push_stereo_frames(&new_neg);
    let avail_before = pool.slot_available_frames(0).unwrap();
    let target_before_read = asrc.target_fill_frames + block_frames;
    assert!(avail_before > asrc.high_watermark_frames);
    let excess = avail_before - target_before_read;
    assert!(excess >= 144);

    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);
    let xfade_block: Vec<StereoFrame> = pool.last_read_slice(0)[..block_frames].to_vec();
    let avail_after = pool.slot_available_frames(0).unwrap();
    // Removed before read = excess; read = block_frames; remaining = target_fill_frames.
    assert_eq!(avail_after, asrc.target_fill_frames);
    assert_all_finite(&xfade_block);
    // Sample 0 of crossfade block must equal old[0] (+0.8).
    assert!(
        (xfade_block[0][0] - 0.8).abs() < 1e-6 && (xfade_block[0][1] - 0.8).abs() < 1e-6,
        "expected crossfade start == old[0] (0.8), got {:?}",
        xfade_block[0]
    );
    // Full transition including boundary from prev block must have |s[i] - s[i-1]| <= 0.02.
    let mut joined = Vec::with_capacity(block_frames * 2);
    joined.extend_from_slice(&prev_block);
    joined.extend_from_slice(&xfade_block);
    let max_diff = max_adjacent_diff(&joined);
    assert!(
        max_diff <= 0.02,
        "discard crossfade max adjacent diff {max_diff} exceeds 0.02"
    );
    // After 144 frames, output must have settled to -0.8.
    assert!(
        (xfade_block[200][0] - (-0.8)).abs() < 1e-6,
        "expected settled -0.8 after crossfade, got {:?}",
        xfade_block[200]
    );

    // 2. excess == 1 edge case (no division by zero, total removed == 1, sample 0 == old[0]).
    let block_1 = 128;
    let mut asrc_1 = AsrcConfig::for_block_frames(block_1, 2048);
    asrc_1.target_fill_frames = 128;
    asrc_1.high_watermark_frames = 256;
    asrc_1.kp = 0.0;
    asrc_1.ki = 0.0;
    let slot_cfg_1 = CaptureSlotConfig::with_asrc("mic1", SAMPLE_RATE_HZ, 2048, asrc_1);
    let mut pool_1 = CaptureBridgePool::new(&[slot_cfg_1], block_1);
    let prod_1 = pool_1.producer(0).unwrap();
    let mut graph_1 = make_passthrough_graph("mic1");
    let mut out_m1 = vec![[0.0_f32; 2]; block_1];
    let mut out_mon1 = vec![[0.0_f32; 2]; block_1];

    // Producer linear interpolation delays transitions by 1 frame at frac == 0:
    // Ring[0..128] = 0.5, Ring[128] = 0.75 (becomes old[0] after init read), Ring[129..256] = -0.25.
    prod_1.push_stereo_frames(&vec![[0.5_f32, 0.5_f32]; 127]);
    prod_1.push_stereo_frames(&[[0.75_f32, 0.75_f32]]);
    prod_1.push_stereo_frames(&vec![[-0.25_f32, -0.25_f32]; 128]);
    pool_1.process_graph_block(&mut graph_1, &mut [&mut out_m1], &mut out_mon1, block_1);
    // avail = 128 (starting with 0.75); target_before_read = 256; push 129 frames => avail = 257 => excess = 1.
    prod_1.push_stereo_frames(&vec![[-0.25_f32, -0.25_f32]; 129]);
    assert_eq!(pool_1.slot_available_frames(0).unwrap(), 257);

    pool_1.process_graph_block(&mut graph_1, &mut [&mut out_m1], &mut out_mon1, block_1);
    assert_eq!(
        pool_1.slot_available_frames(0).unwrap(),
        asrc_1.target_fill_frames
    );
    let blk1 = &pool_1.last_read_slice(0)[..block_1];
    assert_all_finite(blk1);
    assert!((blk1[0][0] - 0.75).abs() < 1e-6);

    // 3. Multi-block crossfade when n = 64 < crossfade_frames (144).
    let n_small = 64;
    let mut asrc_s = AsrcConfig::for_block_frames(n_small, 4096);
    asrc_s.target_fill_frames = 128;
    asrc_s.high_watermark_frames = 300;
    asrc_s.kp = 0.0;
    asrc_s.ki = 0.0;
    let slot_cfg_s = CaptureSlotConfig::with_asrc("mics", SAMPLE_RATE_HZ, 4096, asrc_s);
    let mut pool_s = CaptureBridgePool::new(&[slot_cfg_s], n_small);
    let prod_s = pool_s.producer(0).unwrap();
    let mut graph_s = make_passthrough_graph("mics");
    let mut out_ms = vec![[0.0_f32; 2]; n_small];
    let mut out_mons = vec![[0.0_f32; 2]; n_small];

    prod_s.push_stereo_frames(&vec![[0.8_f32, 0.8_f32]; 192]);
    pool_s.process_graph_block(&mut graph_s, &mut [&mut out_ms], &mut out_mons, n_small);
    let mut recorded: Vec<StereoFrame> = pool_s.last_read_slice(0)[..n_small].to_vec();

    prod_s.push_stereo_frames(&vec![[0.8_f32, 0.8_f32]; 200]);
    prod_s.push_stereo_frames(&vec![[-0.8_f32, -0.8_f32]; 600]);
    assert!(pool_s.slot_available_frames(0).unwrap() > asrc_s.high_watermark_frames);

    // First block consumes frames 0..64 of crossfade; subsequent blocks consume 64..128, 128..144, and steady -0.8.
    pool_s.process_graph_block(&mut graph_s, &mut [&mut out_ms], &mut out_mons, n_small);
    assert_eq!(
        pool_s.slot_available_frames(0).unwrap(),
        asrc_s.target_fill_frames
    );
    recorded.extend_from_slice(&pool_s.last_read_slice(0)[..n_small]);

    for _ in 0..3 {
        prod_s.push_stereo_frames(&vec![[-0.8_f32, -0.8_f32]; n_small]);
        pool_s.process_graph_block(&mut graph_s, &mut [&mut out_ms], &mut out_mons, n_small);
        recorded.extend_from_slice(&pool_s.last_read_slice(0)[..n_small]);
    }
    assert_all_finite(&recorded);
    let max_diff_s = max_adjacent_diff(&recorded);
    assert!(
        max_diff_s <= 0.02,
        "multi-block discard crossfade (n=64) max adjacent diff {max_diff_s} exceeds 0.02"
    );
    assert!((recorded.last().unwrap()[0] - (-0.8)).abs() < 1e-6);
}

#[test]
fn adr0183_i3_a2_underrun_fade_out_silence_and_recovery_fade_in() {
    let n = 64; // < 144 crossfade_frames to cover multi-block fade-out and fade-in
    let ring_capacity = 2048;
    let mut asrc = AsrcConfig::for_block_frames(n, ring_capacity);
    asrc.target_fill_frames = 256;
    asrc.high_watermark_frames = 1024;
    asrc.kp = 0.0;
    asrc.ki = 0.0;

    let slot_cfg = CaptureSlotConfig::with_asrc("mic", SAMPLE_RATE_HZ, ring_capacity, asrc);
    let mut pool = CaptureBridgePool::new(&[slot_cfg], n);
    let producer = pool.producer(0).expect("producer");
    let mut graph = make_passthrough_graph("mic");
    let mut out_main = vec![[0.0_f32; 2]; n];
    let mut out_mon = vec![[0.0_f32; 2]; n];
    let mut recorded: Vec<StereoFrame> = Vec::new();

    // 1. Steady +0.8 (init + 1 block), leaving 20 frames for partial underrun.
    producer.push_stereo_frames(&vec![[0.8_f32, 0.8_f32]; n * 2 + 20]);
    for _ in 0..2 {
        pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
        recorded.extend_from_slice(&pool.last_read_slice(0)[..n]);
    }

    // 2. Partial underrun (read = 20 < 64), fade-out begins at frame 20 (pos 0..44).
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
    let partial_blk = &pool.last_read_slice(0)[..n];
    assert!(partial_blk[20][0] > 0.0 && partial_blk[20][0] < 0.8);
    recorded.extend_from_slice(partial_blk);

    // 3. Recovery mid-fade-out (pos was 44 < 144) with -0.8 (short burst of 32 frames -> re-underrun!).
    producer.push_stereo_frames(&vec![[-0.8_f32, -0.8_f32]; 32]);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
    recorded.extend_from_slice(&pool.last_read_slice(0)[..n]);

    // 4. Full underrun continuing past 144 frames to reach exact silence [0.0, 0.0].
    for _ in 0..4 {
        pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
        recorded.extend_from_slice(&pool.last_read_slice(0)[..n]);
    }
    let silent_blk = &pool.last_read_slice(0)[..n];
    for &frame in silent_blk {
        assert_eq!(
            frame,
            [0.0, 0.0],
            "expected exact silence after fade-out completes"
        );
    }

    // 5. Recovery after complete silence with +0.8 across multiple blocks (n = 64 < 144).
    producer.push_stereo_frames(&vec![[0.8_f32, 0.8_f32]; n * 4]);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
    let first_recovery = &pool.last_read_slice(0)[..n];
    assert_eq!(
        first_recovery[0],
        [0.0, 0.0],
        "recovery from complete silence must start at exact [0.0, 0.0]"
    );
    recorded.extend_from_slice(first_recovery);
    for _ in 0..3 {
        pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
        recorded.extend_from_slice(&pool.last_read_slice(0)[..n]);
    }
    assert!((recorded.last().unwrap()[0] - 0.8).abs() < 1e-6);

    assert_all_finite(&recorded);
    let max_diff = max_adjacent_diff(&recorded);
    assert!(
        max_diff <= 0.02,
        "underrun/recovery sequence max adjacent diff {max_diff} exceeds 0.02"
    );
}

#[test]
fn adr0183_i2_i3_multi_discard_transitions_smoothly_via_recovery() {
    let n = 64;
    let ring_capacity = 4096;
    let mut asrc = AsrcConfig::for_block_frames(n, ring_capacity);
    asrc.target_fill_frames = 128;
    asrc.high_watermark_frames = 256;
    asrc.kp = 0.0;
    asrc.ki = 0.0;

    let slot_cfg = CaptureSlotConfig::with_asrc("mic", SAMPLE_RATE_HZ, ring_capacity, asrc);
    let mut pool = CaptureBridgePool::new(&[slot_cfg], n);
    let producer = pool.producer(0).expect("producer");
    let mut graph = make_passthrough_graph("mic");
    let mut out_main = vec![[0.0_f32; 2]; n];
    let mut out_mon = vec![[0.0_f32; 2]; n];

    producer.push_stereo_frames(&vec![[0.8_f32, 0.8_f32]; 192]);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
    let mut recorded: Vec<StereoFrame> = pool.last_read_slice(0)[..n].to_vec();

    // First overrun starts a 144-frame crossfade; only 64 frames are consumed in this block.
    producer.push_stereo_frames(&vec![[0.8_f32, 0.8_f32]; 144]);
    producer.push_stereo_frames(&vec![[-0.4_f32, -0.4_f32]; 400]);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
    recorded.extend_from_slice(&pool.last_read_slice(0)[..n]);

    // Second overrun while crossfade is still active (pos = 64 < 144): must abort and enter recovery.
    producer.push_stereo_frames(&vec![[0.6_f32, 0.6_f32]; 500]);
    assert!(pool.slot_available_frames(0).unwrap() > asrc.high_watermark_frames);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
    assert_eq!(
        pool.slot_available_frames(0).unwrap(),
        asrc.target_fill_frames
    );
    recorded.extend_from_slice(&pool.last_read_slice(0)[..n]);

    for _ in 0..3 {
        producer.push_stereo_frames(&vec![[0.6_f32, 0.6_f32]; n]);
        pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
        recorded.extend_from_slice(&pool.last_read_slice(0)[..n]);
    }
    assert_all_finite(&recorded);
    let max_diff = max_adjacent_diff(&recorded);
    assert!(
        max_diff <= 0.02,
        "multi-discard recovery max adjacent diff {max_diff} exceeds 0.02"
    );
    assert!((recorded.last().unwrap()[0] - 0.6).abs() < 1e-6);
}

#[test]
fn adr0183_i2_i3_non_asrc_slot_keeps_adr0140_deterministic_read() {
    let n = 64;
    let asrc = AsrcConfig {
        enabled: false,
        ..AsrcConfig::for_block_frames(n, 1024)
    };
    let slot_cfg = CaptureSlotConfig::with_asrc("mic", SAMPLE_RATE_HZ, 1024, asrc);
    let mut pool = CaptureBridgePool::new(&[slot_cfg], n);
    let producer = pool.producer(0).expect("producer");
    let mut graph = make_passthrough_graph("mic");
    let mut out_main = vec![[0.0_f32; 2]; n];
    let mut out_mon = vec![[0.0_f32; 2]; n];

    producer.push_stereo_frames(&vec![[0.7_f32, 0.7_f32]; n + 10]);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
    assert_eq!(pool.last_read_slice(0)[n - 1], [0.7, 0.7]);

    // Partial underrun on non-ASRC slot must immediately zero-fill without fade.
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, n);
    let blk = &pool.last_read_slice(0)[..n];
    assert_eq!(blk[9], [0.7, 0.7]);
    assert_eq!(blk[10], [0.0, 0.0]);
}
