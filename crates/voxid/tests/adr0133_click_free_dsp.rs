use std::collections::BTreeMap;
use std::f32::consts::TAU;

use voxid::config::{
    AudioGraphConfig, DuckingTarget, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    HowlingGuardConfig, HowlingProtectionMode, InputDevice, NodePosition, OutputDevice,
    SidechainDuckingConfig, VoxidConfig,
};
use voxid::engine::{
    BinauralPannerProcessor, CompiledAudioGraph, GraphNodeParamKey, HowlingGuard,
    VoiceConversionProcessor,
};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

const SAMPLE_RATE: u32 = 48_000;
const BLOCK_FRAMES: usize = 128;

struct SineGen {
    phase: f32,
    freq_hz: f32,
    amp: f32,
}

impl SineGen {
    fn new(freq_hz: f32, amp: f32) -> Self {
        Self {
            phase: 0.0,
            freq_hz,
            amp,
        }
    }

    fn fill(&mut self, buf: &mut [StereoFrame]) {
        let inc = TAU * self.freq_hz / SAMPLE_RATE as f32;
        for frame in buf.iter_mut() {
            let s = self.amp * self.phase.sin();
            *frame = [s, s];
            self.phase = (self.phase + inc) % TAU;
        }
    }
}

fn measure_continuity(samples: &[StereoFrame]) -> (f32, f32) {
    let mut max_peak = 0.0_f32;
    let mut max_diff = 0.0_f32;
    for (i, frame) in samples.iter().enumerate() {
        max_peak = max_peak.max(frame[0].abs()).max(frame[1].abs());
        if i > 0 {
            let dl = (frame[0] - samples[i - 1][0]).abs();
            let dr = (frame[1] - samples[i - 1][1]).abs();
            max_diff = max_diff.max(dl).max(dr);
        }
    }
    (max_peak, max_diff)
}

#[test]
fn adr0133_a1_voice_conversion_and_profile_enable_bypass_click_free() {
    for (label, pitch_st, formant_st) in [
        ("voice_conversion", 3.0_f32, 1.5_f32),
        ("voice_profile_moe", 8.5_f32, 5.5_f32),
    ] {
        let mut vc = VoiceConversionProcessor::new(SAMPLE_RATE);
        vc.set_param(GraphNodeParamKey::PitchSemitones, pitch_st);
        vc.set_param(GraphNodeParamKey::FormantShiftSt, formant_st);
        vc.set_param(GraphNodeParamKey::MixPct, 100.0);

        let mut sine = SineGen::new(440.0, 0.5);
        let mut input = vec![[0.0, 0.0]; BLOCK_FRAMES];
        let mut output = vec![[0.0, 0.0]; BLOCK_FRAMES];
        let mut recorded = Vec::with_capacity(48 * BLOCK_FRAMES);

        // Warmup active
        for _ in 0..8 {
            sine.fill(&mut input);
            vc.process_block(&input, &mut output, true, false);
            recorded.extend_from_slice(&output);
        }

        set_thread_counting(true);
        reset_thread_counters();

        // Disable -> fade out
        for _ in 0..8 {
            sine.fill(&mut input);
            vc.process_block(&input, &mut output, false, false);
            recorded.extend_from_slice(&output);
        }
        // Re-enable from zero-crossing -> fade in
        sine.phase = 0.0;
        for _ in 0..8 {
            sine.fill(&mut input);
            vc.process_block(&input, &mut output, true, false);
            recorded.extend_from_slice(&output);
        }

        // Bypass -> fade to dry (continuous sine)
        for _ in 0..8 {
            sine.fill(&mut input);
            vc.process_block(&input, &mut output, true, true);
            recorded.extend_from_slice(&output);
        }

        let allocs = thread_alloc_count();
        let deallocs = thread_dealloc_count();
        set_thread_counting(false);

        assert_eq!(allocs, 0, "{label}: audio thread must not allocate");
        assert_eq!(deallocs, 0, "{label}: audio thread must not deallocate");

        let (peak, max_diff) = measure_continuity(&recorded);
        assert!(
            peak <= 0.6,
            "{label}: peak {peak} exceeded 0.6 CLIP threshold"
        );
        assert!(
            max_diff <= 0.08,
            "{label}: step discontinuity {max_diff} exceeded 0.08"
        );

        // Unbypass -> fade to wet after ring-buffer clear (peak remains <= 0.6)
        recorded.clear();
        for _ in 0..8 {
            sine.fill(&mut input);
            vc.process_block(&input, &mut output, true, false);
            recorded.extend_from_slice(&output);
        }
        let (unbypass_peak, _) = measure_continuity(&recorded);
        assert!(
            unbypass_peak <= 0.6,
            "{label}: unbypass peak {unbypass_peak} exceeded 0.6 CLIP threshold"
        );
    }
}

#[test]
fn adr0133_a2_compiled_nodes_and_binaural_enable_bypass_click_free() {
    let kinds = [
        (GraphNodeKind::GainPan, "gain"),
        (GraphNodeKind::Delay, "delay"),
        (GraphNodeKind::Equalizer, "eq"),
        (GraphNodeKind::Compressor, "comp"),
        (GraphNodeKind::Limiter, "lim"),
        (GraphNodeKind::NoiseGate, "gate"),
        (GraphNodeKind::NoiseSuppressor, "ns"),
        (GraphNodeKind::BinauralPanner, "bin"),
    ];

    for (kind, name) in kinds {
        let mut cfg = VoxidConfig::default();
        cfg.audio.sample_rate = SAMPLE_RATE;
        cfg.audio.buffer_frames = BLOCK_FRAMES as u32;
        cfg.inputs.push(InputDevice::new("in1", "In 1"));
        cfg.outputs.push(OutputDevice::new("out1", "Out 1"));

        let mut params = BTreeMap::new();
        match kind {
            GraphNodeKind::GainPan => {
                params.insert("gain_db".to_string(), toml::Value::Float(0.0));
            }
            GraphNodeKind::Delay => {
                params.insert("delay_ms".to_string(), toml::Value::Float(10.0));
            }
            GraphNodeKind::Equalizer => {
                params.insert("low_gain_db".to_string(), toml::Value::Float(1.0));
            }
            GraphNodeKind::Compressor => {
                params.insert("threshold_db".to_string(), toml::Value::Float(-12.0));
                params.insert("ratio".to_string(), toml::Value::Float(4.0));
            }
            GraphNodeKind::Limiter => {
                params.insert("ceiling_db".to_string(), toml::Value::Float(-3.0));
            }
            GraphNodeKind::NoiseGate => {
                params.insert("threshold_db".to_string(), toml::Value::Float(-60.0));
            }
            GraphNodeKind::BinauralPanner => {
                params.insert("azimuth_deg".to_string(), toml::Value::Float(30.0));
            }
            _ => {}
        }

        cfg.graph = Some(AudioGraphConfig {
            nodes: vec![
                GraphNodeConfig {
                    id: "n-in".to_string(),
                    kind: GraphNodeKind::Input,
                    label: None,
                    device_id: Some("in1".to_string()),
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 0.0, y: 0.0 },
                    params: BTreeMap::new(),
                },
                GraphNodeConfig {
                    id: "n-dsp".to_string(),
                    kind,
                    label: None,
                    device_id: None,
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 100.0, y: 0.0 },
                    params,
                },
                GraphNodeConfig {
                    id: "n-out".to_string(),
                    kind: GraphNodeKind::Output,
                    label: None,
                    device_id: Some("out1".to_string()),
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 200.0, y: 0.0 },
                    params: BTreeMap::new(),
                },
            ],
            edges: vec![
                GraphEdgeConfig {
                    from: GraphPortRef {
                        node_id: "n-in".to_string(),
                        port: "out".to_string(),
                    },
                    to: GraphPortRef {
                        node_id: "n-dsp".to_string(),
                        port: "in".to_string(),
                    },
                    enabled: true,
                },
                GraphEdgeConfig {
                    from: GraphPortRef {
                        node_id: "n-dsp".to_string(),
                        port: "out".to_string(),
                    },
                    to: GraphPortRef {
                        node_id: "n-out".to_string(),
                        port: "in".to_string(),
                    },
                    enabled: true,
                },
            ],
            node_groups: Vec::new(),
        });

        let mut graph = CompiledAudioGraph::compile(&cfg.normalized(), BLOCK_FRAMES).unwrap();
        let dsp_idx = graph.node_index("n-dsp").unwrap();

        let mut sine = SineGen::new(440.0, 0.5);
        let mut in_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];
        let mut out_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];
        let mut recorded = Vec::with_capacity(48 * BLOCK_FRAMES);

        for _ in 0..8 {
            sine.fill(&mut in_buf);
            let inputs: [&[StereoFrame]; 1] = [&in_buf];
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
            recorded.extend_from_slice(outputs[0]);
        }

        set_thread_counting(true);
        reset_thread_counters();

        // Toggle enabled: false -> true
        graph.set_node_enabled(dsp_idx, false);
        for _ in 0..8 {
            sine.fill(&mut in_buf);
            let inputs: [&[StereoFrame]; 1] = [&in_buf];
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
            recorded.extend_from_slice(outputs[0]);
        }
        graph.set_node_enabled(dsp_idx, true);
        sine.phase = 0.0;
        for _ in 0..8 {
            sine.fill(&mut in_buf);
            let inputs: [&[StereoFrame]; 1] = [&in_buf];
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
            recorded.extend_from_slice(outputs[0]);
        }

        // Toggle bypass: true -> false (continuous sine)
        graph.set_node_bypass(dsp_idx, true);
        for _ in 0..8 {
            sine.fill(&mut in_buf);
            let inputs: [&[StereoFrame]; 1] = [&in_buf];
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
            recorded.extend_from_slice(outputs[0]);
        }
        if kind != GraphNodeKind::Delay {
            graph.set_node_bypass(dsp_idx, false);
            for _ in 0..8 {
                sine.fill(&mut in_buf);
                let inputs: [&[StereoFrame]; 1] = [&in_buf];
                let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
                graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
                recorded.extend_from_slice(outputs[0]);
            }
        }

        let allocs = thread_alloc_count();
        let deallocs = thread_dealloc_count();
        set_thread_counting(false);

        assert_eq!(allocs, 0, "{name}: zero allocs");
        assert_eq!(deallocs, 0, "{name}: zero deallocs");

        let (peak, max_diff) = measure_continuity(&recorded);
        assert!(peak <= 0.6, "{name}: peak {peak} exceeded 0.6");
        assert!(
            max_diff <= 0.08,
            "{name}: step diff {max_diff} exceeded 0.08"
        );
    }

    // Direct BinauralPannerProcessor check
    let mut bin = BinauralPannerProcessor::from_params(&BTreeMap::new(), SAMPLE_RATE);
    let mut sine = SineGen::new(440.0, 0.5);
    let mut in_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];
    let mut out_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];
    let mut recorded = Vec::with_capacity(48 * BLOCK_FRAMES);
    for step in 0..24 {
        sine.fill(&mut in_buf);
        let enabled = !(6..12).contains(&step);
        let bypass = (16..20).contains(&step);
        bin.process_block(&in_buf, &mut out_buf, enabled, bypass);
        recorded.extend_from_slice(&out_buf);
    }
    let (peak, max_diff) = measure_continuity(&recorded);
    assert!(peak <= 0.6, "direct binaural peak {peak} > 0.6");
    assert!(max_diff <= 0.08, "direct binaural diff {max_diff} > 0.08");
}

#[test]
fn adr0133_a3_voice_conversion_clears_ring_buffers_after_fadeout() {
    let mut vc = VoiceConversionProcessor::new(SAMPLE_RATE);
    vc.set_param(GraphNodeParamKey::PitchSemitones, 4.0);
    vc.set_param(GraphNodeParamKey::MixPct, 100.0);

    let mut sine = SineGen::new(440.0, 0.5);
    let mut input = vec![[0.0, 0.0]; BLOCK_FRAMES];
    let mut output = vec![[0.0, 0.0]; BLOCK_FRAMES];

    // Fill ring buffers with active 440 Hz signal
    for _ in 0..16 {
        sine.fill(&mut input);
        vc.process_block(&input, &mut output, true, false);
    }

    // Disable and feed silence for > 480 samples (10 ms) so fade-out settles
    let silence = vec![[0.0, 0.0]; BLOCK_FRAMES];
    for _ in 0..8 {
        vc.process_block(&silence, &mut output, false, false);
    }

    // Re-enable with silence input: residual OLA/dry/side frames must be zeroed
    for block in 0..4 {
        vc.process_block(&silence, &mut output, true, false);
        let max_residual = output
            .iter()
            .flat_map(|f| [f[0].abs(), f[1].abs()])
            .fold(0.0_f32, f32::max);
        assert!(
            max_residual <= 1e-6,
            "block {block}: residual output {max_residual} leaked after re-enable"
        );
    }
}

#[test]
fn adr0133_a4_ducking_toggle_click_free() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = SAMPLE_RATE;
    cfg.audio.buffer_frames = BLOCK_FRAMES as u32;
    cfg.inputs.push(InputDevice::new("bgm", "BGM"));
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    cfg.ducking.push(SidechainDuckingConfig {
        id: "duck-a".to_string(),
        enabled: true,
        trigger_source_id: "mic".to_string(),
        target_id: DuckingTarget::Input("bgm".to_string()),
        threshold_db: -30.0,
        range_db: -18.0,
        ratio: 8.0,
        attack_ms: 2.0,
        hold_ms: 50.0,
        release_ms: 50.0,
    });
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-bgm".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("bgm".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 0.0, y: 0.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-mic".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("mic".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 0.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("stream".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 160.0, y: 0.0 },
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

    let mut graph = CompiledAudioGraph::compile(&cfg.normalized(), BLOCK_FRAMES).unwrap();
    let mut bgm_sine = SineGen::new(440.0, 0.5);
    let mut mic_sine = SineGen::new(300.0, 0.8);
    let mut bgm_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];
    let mut mic_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];
    let mut out_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];
    let mut recorded = Vec::with_capacity(48 * BLOCK_FRAMES);

    // Engage ducking
    for _ in 0..8 {
        bgm_sine.fill(&mut bgm_buf);
        mic_sine.fill(&mut mic_buf);
        let inputs: [&[StereoFrame]; 2] = [&bgm_buf, &mic_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
        recorded.extend_from_slice(outputs[0]);
    }
    assert!(
        graph.ducking_rules()[0].current_gain < 0.5,
        "ducking must be active before toggle"
    );

    set_thread_counting(true);
    reset_thread_counters();

    graph.set_ducking_rule_enabled(0, false);
    for _ in 0..8 {
        bgm_sine.fill(&mut bgm_buf);
        mic_sine.fill(&mut mic_buf);
        let inputs: [&[StereoFrame]; 2] = [&bgm_buf, &mic_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
        recorded.extend_from_slice(outputs[0]);
    }

    graph.set_ducking_rule_enabled(0, true);
    for _ in 0..8 {
        bgm_sine.fill(&mut bgm_buf);
        mic_sine.fill(&mut mic_buf);
        let inputs: [&[StereoFrame]; 2] = [&bgm_buf, &mic_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
        recorded.extend_from_slice(outputs[0]);
    }

    let allocs = thread_alloc_count();
    let deallocs = thread_dealloc_count();
    set_thread_counting(false);

    assert_eq!(allocs, 0);
    assert_eq!(deallocs, 0);

    let (peak, max_diff) = measure_continuity(&recorded);
    assert!(peak <= 0.6, "ducking toggle peak {peak} > 0.6");
    assert!(max_diff <= 0.08, "ducking toggle diff {max_diff} > 0.08");
}

#[test]
fn adr0133_a6_howling_guard_mode_switch_and_reset_click_free() {
    let cfg = HowlingGuardConfig {
        mode: HowlingProtectionMode::AutoDisable,
        threshold_dbfs: -10.0,
        sustain_ms: 5,
        attenuation_db: -12.0,
        safety_ceiling_dbfs: -1.0,
    };
    let mut guard = HowlingGuard::new(&cfg, SAMPLE_RATE);
    let mut sine = SineGen::new(440.0, 0.5);
    let mut out_bus = vec![[0.0, 0.0]; BLOCK_FRAMES];
    let mut mon_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];
    let mut recorded = Vec::with_capacity(48 * BLOCK_FRAMES);

    // Trip AutoDisable
    for _ in 0..8 {
        sine.fill(&mut out_bus);
        mon_buf.copy_from_slice(&out_bus);
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out_bus];
        guard.process(&mut outs, &mut mon_buf, BLOCK_FRAMES, SAMPLE_RATE);
        recorded.extend_from_slice(&mon_buf);
    }
    assert!(guard.telemetry().tripped());

    set_thread_counting(true);
    reset_thread_counters();

    // Switch AutoDisable -> AutoAttenuate -> Off
    guard.set_mode(HowlingProtectionMode::AutoAttenuate);
    for _ in 0..6 {
        sine.fill(&mut out_bus);
        mon_buf.copy_from_slice(&out_bus);
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out_bus];
        guard.process(&mut outs, &mut mon_buf, BLOCK_FRAMES, SAMPLE_RATE);
        recorded.extend_from_slice(&mon_buf);
    }

    guard.set_mode(HowlingProtectionMode::Off);
    for _ in 0..6 {
        sine.fill(&mut out_bus);
        mon_buf.copy_from_slice(&out_bus);
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out_bus];
        guard.process(&mut outs, &mut mon_buf, BLOCK_FRAMES, SAMPLE_RATE);
        recorded.extend_from_slice(&mon_buf);
    }

    // Re-trip in AutoDisable and test reset()
    guard.set_mode(HowlingProtectionMode::AutoDisable);
    for _ in 0..8 {
        sine.fill(&mut out_bus);
        mon_buf.copy_from_slice(&out_bus);
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out_bus];
        guard.process(&mut outs, &mut mon_buf, BLOCK_FRAMES, SAMPLE_RATE);
        recorded.extend_from_slice(&mon_buf);
    }
    assert!(guard.telemetry().tripped());
    guard.reset();
    for _ in 0..6 {
        sine.fill(&mut out_bus);
        mon_buf.copy_from_slice(&out_bus);
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out_bus];
        guard.process(&mut outs, &mut mon_buf, BLOCK_FRAMES, SAMPLE_RATE);
        recorded.extend_from_slice(&mon_buf);
    }

    let allocs = thread_alloc_count();
    let deallocs = thread_dealloc_count();
    set_thread_counting(false);

    assert_eq!(allocs, 0);
    assert_eq!(deallocs, 0);

    let (peak, max_diff) = measure_continuity(&recorded);
    assert!(peak <= 0.6, "howling guard peak {peak} > 0.6");
    assert!(max_diff <= 0.08, "howling guard diff {max_diff} > 0.08");
}
