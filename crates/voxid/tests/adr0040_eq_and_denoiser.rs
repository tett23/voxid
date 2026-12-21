//! Parametric EQ and NoiseSuppressor tests for ADR 0040 (I1, I2, A1, A2)
//! (docs/adr/0040-device-and-master-eq-panel-and-denoiser.md).

use std::collections::BTreeMap;
use std::f32::consts::TAU;

use voxid::config::{
    AudioGraphConfig, EqBandConfig, EqFilterType, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind,
    GraphPortRef, InputDevice, MAX_EQ_BANDS, NodePosition, OutputDevice, ParametricEqConfig,
    VoxidConfig,
};
use voxid::engine::RuntimeMode;
use voxid::engine::compiled_graph::{CompiledAudioGraph, ParametricEqProcessor, eq_magnitude_db};
use voxid::engine::runtime::AudioEngineRuntime;
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator;

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    params: BTreeMap<String, toml::Value>,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 0.0, y: 0.0 },
        params,
    }
}

fn edge_cfg(from: &str, to: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to.to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    }
}

fn sample_eq_bands(count: usize) -> Vec<EqBandConfig> {
    (0..count)
        .map(|i| EqBandConfig {
            enabled: true,
            filter_type: match i % 5 {
                0 => EqFilterType::LowShelf,
                1 => EqFilterType::Peaking,
                2 => EqFilterType::HighShelf,
                3 => EqFilterType::LowPass,
                _ => EqFilterType::HighPass,
            },
            freq_hz: 80.0 * 1.6_f32.powi(i as i32),
            gain_db: if i % 2 == 0 { 6.0 } else { -4.0 },
            q: 1.2,
            ..EqBandConfig::default()
        })
        .collect()
}

fn rms_stereo(buf: &[StereoFrame]) -> f32 {
    if buf.is_empty() {
        return 0.0;
    }
    let sum: f32 = buf.iter().map(|[l, r]| 0.5 * (l * l + r * r)).sum();
    (sum / buf.len() as f32).sqrt()
}

#[test]
fn adr0040_i1_a1_parametric_eq_zero_alloc_and_finite_output() {
    let sr = 48_000_u32;
    for band_count in [0_usize, 8, 10] {
        let eq_cfg = ParametricEqConfig {
            bypass: false,
            bands: sample_eq_bands(band_count),
        };
        let mut proc = ParametricEqProcessor::new(&eq_cfg, sr);

        let mut cfg = VoxidConfig::default();
        let mut inp = InputDevice::new("in-1", "Mic");
        inp.eq = eq_cfg.clone();
        let mut out = OutputDevice::new("out-1", "Main");
        out.eq = eq_cfg.clone();
        cfg.inputs.push(inp);
        cfg.outputs.push(out);
        cfg.master_eq = eq_cfg.clone();
        cfg.graph = Some(AudioGraphConfig {
            nodes: vec![
                node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), BTreeMap::new()),
                node_cfg(
                    "n-out",
                    GraphNodeKind::Output,
                    Some("out-1"),
                    BTreeMap::new(),
                ),
            ],
            edges: vec![edge_cfg("n-in", "n-out")],
            node_groups: Vec::new(),
        });
        let mut compiled = CompiledAudioGraph::compile(&cfg, 128).unwrap();

        let mut input_block = vec![[0.25_f32, -0.25_f32]; 128];
        input_block[0] = [f32::NAN, f32::INFINITY];
        input_block[1] = [f32::NEG_INFINITY, f32::NAN];
        let mut proc_block = input_block.clone();
        let mut out_buf = vec![[0.0_f32; 2]; 128];

        reset_thread_counters();
        set_thread_counting(true);

        proc.process_block(&mut proc_block);
        proc.update_from_config(&eq_cfg, sr);
        let processed = {
            let in_refs: [&[StereoFrame]; 1] = [&input_block[..]];
            let mut out_refs: [&mut [StereoFrame]; 1] = [&mut out_buf[..]];
            compiled.process_block(&in_refs, &mut out_refs, 128)
        };

        set_thread_counting(false);
        assert_eq!(thread_alloc_count(), 0, "band_count={band_count} allocated");
        assert_eq!(
            thread_dealloc_count(),
            0,
            "band_count={band_count} deallocated"
        );
        assert_eq!(processed, 128);
        assert!(
            proc_block
                .iter()
                .all(|[l, r]| l.is_finite() && r.is_finite())
        );
        assert!(out_buf.iter().all(|[l, r]| l.is_finite() && r.is_finite()));
    }

    // Also verify AudioEngineRuntime live EQ update methods work without error.
    let mut rt_cfg = VoxidConfig::default();
    rt_cfg.inputs.push(InputDevice::new("in-1", "Mic"));
    rt_cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    let mut runtime =
        AudioEngineRuntime::new_in_process(rt_cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let new_eq = ParametricEqConfig {
        bypass: false,
        bands: sample_eq_bands(4),
    };
    runtime.set_input_eq("in-1", new_eq.clone()).unwrap();
    runtime.set_bus_eq("out-1", new_eq.clone()).unwrap();
    runtime.set_master_eq(new_eq).unwrap();
    assert_eq!(runtime.config().master_eq.bands.len(), 4);
}

#[test]
fn adr0040_i2_a1_eq_band_clamping_and_frequency_response() {
    let clamped = EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::Peaking,
        freq_hz: 5.0,
        gain_db: 50.0,
        q: 100.0,
        ..EqBandConfig::default()
    }
    .clamped();
    assert_eq!(clamped.freq_hz, 20.0);
    assert_eq!(clamped.gain_db, 24.0);
    assert_eq!(clamped.q, 18.0);

    let clamped_low = EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::Peaking,
        freq_hz: 50_000.0,
        gain_db: -50.0,
        q: 0.01,
        ..EqBandConfig::default()
    }
    .clamped();
    assert_eq!(clamped_low.freq_hz, 20_000.0);
    assert_eq!(clamped_low.gain_db, -24.0);
    assert_eq!(clamped_low.q, 0.1);

    let oversized = ParametricEqConfig {
        bypass: false,
        bands: sample_eq_bands(MAX_EQ_BANDS + 3),
    }
    .normalized();
    assert_eq!(oversized.bands.len(), MAX_EQ_BANDS);

    let sr = 48_000.0_f32;
    // Peaking boost at 1000 Hz
    let peaking = [EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::Peaking,
        freq_hz: 1000.0,
        gain_db: 12.0,
        q: 1.0,
        ..EqBandConfig::default()
    }];
    assert!(eq_magnitude_db(&peaking, false, 1000.0, sr) > 10.0);
    assert!(eq_magnitude_db(&peaking, true, 1000.0, sr).abs() < 1e-4);

    // LowShelf boost at 100 Hz
    let low_shelf = [EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::LowShelf,
        freq_hz: 200.0,
        gain_db: 9.0,
        q: 0.707,
        ..EqBandConfig::default()
    }];
    assert!(eq_magnitude_db(&low_shelf, false, 40.0, sr) > 7.0);
    assert!(eq_magnitude_db(&low_shelf, false, 10_000.0, sr).abs() < 0.5);

    // HighShelf cut at 6000 Hz
    let high_shelf = [EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::HighShelf,
        freq_hz: 6000.0,
        gain_db: -9.0,
        q: 0.707,
        ..EqBandConfig::default()
    }];
    assert!(eq_magnitude_db(&high_shelf, false, 15_000.0, sr) < -6.0);
    assert!(eq_magnitude_db(&high_shelf, false, 100.0, sr).abs() < 0.5);

    // LowPass at 500 Hz
    let low_pass = [EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::LowPass,
        freq_hz: 500.0,
        gain_db: 0.0,
        q: 0.707,
        ..EqBandConfig::default()
    }];
    assert!(eq_magnitude_db(&low_pass, false, 100.0, sr) > -1.0);
    assert!(eq_magnitude_db(&low_pass, false, 5000.0, sr) < -20.0);

    // HighPass at 1000 Hz
    let high_pass = [EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::HighPass,
        freq_hz: 1000.0,
        gain_db: 0.0,
        q: 0.707,
        ..EqBandConfig::default()
    }];
    assert!(eq_magnitude_db(&high_pass, false, 100.0, sr) < -20.0);
    assert!(eq_magnitude_db(&high_pass, false, 8000.0, sr) > -1.0);

    // TOML round-trip
    let mut cfg = VoxidConfig::default();
    let mut inp = InputDevice::new("mic", "Mic");
    inp.eq = ParametricEqConfig {
        bypass: false,
        bands: peaking.to_vec(),
    };
    let mut out = OutputDevice::new("main", "Main");
    out.eq = ParametricEqConfig {
        bypass: true,
        bands: low_pass.to_vec(),
    };
    cfg.inputs.push(inp);
    cfg.outputs.push(out);
    cfg.master_eq = ParametricEqConfig {
        bypass: false,
        bands: high_shelf.to_vec(),
    };

    let toml_str = cfg.to_toml_string().unwrap();
    let parsed = VoxidConfig::from_toml_str(&toml_str).unwrap();
    assert_eq!(parsed.inputs[0].eq, cfg.inputs[0].eq);
    assert_eq!(parsed.outputs[0].eq, cfg.outputs[0].eq);
    assert_eq!(parsed.master_eq, cfg.master_eq);
}

#[test]
fn adr0040_i1_i2_a2_noise_suppressor_attenuation_and_bypass() {
    let mut params = BTreeMap::new();
    params.insert("strength".to_string(), toml::Value::Float(1.0));
    params.insert("threshold_db".to_string(), toml::Value::Float(-30.0));

    let make_cfg = |enabled: bool, bypass: bool| {
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("in-1", "Mic"));
        cfg.outputs.push(OutputDevice::new("out-1", "Main"));
        let mut ns = node_cfg("n-ns", GraphNodeKind::NoiseSuppressor, None, params.clone());
        ns.enabled = enabled;
        ns.bypass = bypass;
        cfg.graph = Some(AudioGraphConfig {
            nodes: vec![
                node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), BTreeMap::new()),
                ns,
                node_cfg(
                    "n-out",
                    GraphNodeKind::Output,
                    Some("out-1"),
                    BTreeMap::new(),
                ),
            ],
            edges: vec![edge_cfg("n-in", "n-ns"), edge_cfg("n-ns", "n-out")],
            node_groups: Vec::new(),
        });
        cfg
    };

    let mut active_graph = CompiledAudioGraph::compile(&make_cfg(true, false), 256).unwrap();
    let mut bypass_graph = CompiledAudioGraph::compile(&make_cfg(true, true), 256).unwrap();
    let mut disabled_graph = CompiledAudioGraph::compile(&make_cfg(false, false), 256).unwrap();

    // Stationary low-level noise (-46 dB ≈ 0.005)
    let noise_block: Vec<StereoFrame> = (0..256)
        .map(|i| {
            let s = 0.005 * ((i as f32 * 0.37).sin());
            [s, s]
        })
        .collect();
    // Speech-level signal (-6 dB ≈ 0.5)
    let speech_block: Vec<StereoFrame> = (0..256)
        .map(|i| {
            let s = 0.5 * (TAU * 440.0 * i as f32 / 48_000.0).sin();
            [s, s]
        })
        .collect();
    let mut nan_block = vec![[0.1_f32; 2]; 256];
    nan_block[10] = [f32::NAN, f32::INFINITY];
    nan_block[11] = [f32::NEG_INFINITY, f32::NAN];

    let mut out_active = vec![[0.0_f32; 2]; 256];
    let mut out_bypass = vec![[0.0_f32; 2]; 256];
    let mut out_disabled = vec![[0.0_f32; 2]; 256];

    // Warm up noise floor for a few blocks (outside or inside alloc check)
    for _ in 0..8 {
        let in_refs: [&[StereoFrame]; 1] = [&noise_block[..]];
        let mut out_refs: [&mut [StereoFrame]; 1] = [&mut out_active[..]];
        active_graph.process_block(&in_refs, &mut out_refs, 256);
    }

    reset_thread_counters();
    set_thread_counting(true);

    {
        let in_refs: [&[StereoFrame]; 1] = [&noise_block[..]];
        let mut out_refs: [&mut [StereoFrame]; 1] = [&mut out_active[..]];
        active_graph.process_block(&in_refs, &mut out_refs, 256);
    }
    let noise_rms_out = rms_stereo(&out_active);
    let noise_rms_in = rms_stereo(&noise_block);

    {
        let in_refs: [&[StereoFrame]; 1] = [&noise_block[..]];
        let mut out_refs: [&mut [StereoFrame]; 1] = [&mut out_bypass[..]];
        bypass_graph.process_block(&in_refs, &mut out_refs, 256);
    }
    let bypass_rms_out = rms_stereo(&out_bypass);

    {
        let in_refs: [&[StereoFrame]; 1] = [&speech_block[..]];
        let mut out_refs: [&mut [StereoFrame]; 1] = [&mut out_disabled[..]];
        disabled_graph.process_block(&in_refs, &mut out_refs, 256);
    }

    // Feed speech into active_graph after noise
    for _ in 0..4 {
        let in_refs: [&[StereoFrame]; 1] = [&speech_block[..]];
        let mut out_refs: [&mut [StereoFrame]; 1] = [&mut out_active[..]];
        active_graph.process_block(&in_refs, &mut out_refs, 256);
    }
    let speech_rms_out = rms_stereo(&out_active);
    let speech_rms_in = rms_stereo(&speech_block);

    // Feed NaN block
    {
        let in_refs: [&[StereoFrame]; 1] = [&nan_block[..]];
        let mut out_refs: [&mut [StereoFrame]; 1] = [&mut out_active[..]];
        active_graph.process_block(&in_refs, &mut out_refs, 256);
    }

    set_thread_counting(false);
    assert_eq!(thread_alloc_count(), 0, "NoiseSuppressor allocated");
    assert_eq!(thread_dealloc_count(), 0, "NoiseSuppressor deallocated");

    assert!(
        noise_rms_out < noise_rms_in * 0.35,
        "stationary low-level noise should be attenuated: in={noise_rms_in} out={noise_rms_out}"
    );
    assert!(
        (bypass_rms_out - noise_rms_in).abs() < 1e-4,
        "bypass must pass signal through unattenuated: in={noise_rms_in} out={bypass_rms_out}"
    );
    assert!(
        rms_stereo(&out_disabled) < 1e-6,
        "disabled NoiseSuppressor must output silence"
    );
    assert!(
        speech_rms_out > speech_rms_in * 0.85,
        "speech signal should pass through largely unattenuated: in={speech_rms_in} out={speech_rms_out}"
    );
    assert!(
        out_active
            .iter()
            .all(|[l, r]| l.is_finite() && r.is_finite()),
        "NaN input must yield finite outputs"
    );
}
