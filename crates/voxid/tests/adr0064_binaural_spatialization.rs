use std::collections::BTreeMap;
use std::f32::consts::TAU;

use voxid::config::{
    AudioGraphConfig, BinauralDirectionPreset, BinauralMode, GraphEdgeConfig, GraphNodeConfig,
    GraphNodeKind, GraphPortRef, GraphValidationError, InputDevice, NodePosition, OutputDevice,
    ValidationError, VoxidConfig, binaural_preset_target_azimuth, effective_binaural_azimuth_deg,
    wrap_azimuth_deg,
};
use voxid::engine::{
    AudioEngineRuntime, CompiledAudioGraph, EngineCommand, GraphNodeParamKey, RuntimeMode,
};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn binaural_graph_config(sample_rate: u32, params: BTreeMap<String, toml::Value>) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = sample_rate;
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("in-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 0.0, y: 0.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-bin".to_string(),
                kind: GraphNodeKind::BinauralPanner,
                label: None,
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 160.0, y: 0.0 },
                params,
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 320.0, y: 0.0 },
                params: BTreeMap::new(),
            },
        ],
        node_groups: Vec::new(),
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-bin".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-bin".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
    });
    cfg
}

fn make_binaural_params(
    azimuth_deg: f64,
    elevation_deg: f64,
    distance_m: f64,
    reference_yaw_deg: f64,
    mode: BinauralMode,
) -> BTreeMap<String, toml::Value> {
    let mut params = BTreeMap::new();
    params.insert("azimuth_deg".to_string(), toml::Value::Float(azimuth_deg));
    params.insert(
        "elevation_deg".to_string(),
        toml::Value::Float(elevation_deg),
    );
    params.insert("distance_m".to_string(), toml::Value::Float(distance_m));
    params.insert(
        "reference_yaw_deg".to_string(),
        toml::Value::Float(reference_yaw_deg),
    );
    params.insert(
        "binaural_mode".to_string(),
        toml::Value::String(mode.as_str().to_string()),
    );
    params
}

fn run_sine_rms(cfg: &VoxidConfig, freq_hz: f32, frames: usize, skip_warmup: usize) -> (f32, f32) {
    let mut graph = CompiledAudioGraph::compile(cfg, frames).unwrap();
    let sr = cfg.audio.sample_rate as f32;
    let mut input = vec![[0.0_f32; 2]; frames];
    for (i, frame) in input.iter_mut().enumerate() {
        let s = 0.5 * (TAU * freq_hz * (i as f32) / sr).sin();
        *frame = [s, s];
    }
    let mut out = vec![[0.0_f32; 2]; frames];
    let in_refs = [input.as_slice()];
    let mut out_refs = [out.as_mut_slice()];
    graph.process_block(&in_refs, &mut out_refs, frames);

    let active = &out[skip_warmup..];
    let n = active.len() as f32;
    let rms_l = (active.iter().map(|f| f[0] * f[0]).sum::<f32>() / n).sqrt();
    let rms_r = (active.iter().map(|f| f[1] * f[1]).sum::<f32>() / n).sqrt();
    (rms_l, rms_r)
}

#[test]
fn adr0064_i1_a1_config_validation_and_toml_roundtrip() {
    assert!(GraphNodeKind::intermediate_kinds().contains(&GraphNodeKind::BinauralPanner));
    assert_eq!(
        GraphNodeKind::BinauralPanner.display_name(),
        "Binaural Panner"
    );
    assert_eq!(
        GraphNodeKind::BinauralPanner.ports(),
        (&["in"][..], &["out"][..])
    );

    // Valid boundary values + TOML roundtrip
    let params = make_binaural_params(180.0, -90.0, 20.0, -180.0, BinauralMode::Hrtf);
    let cfg = binaural_graph_config(48_000, params);
    cfg.validate().unwrap();
    let toml_str = toml::to_string_pretty(&cfg).unwrap();
    assert!(toml_str.contains("binaural_panner"));
    let parsed: VoxidConfig = toml::from_str(&toml_str).unwrap();
    parsed.validate().unwrap();
    assert_eq!(parsed.graph, cfg.graph);

    // Lower boundaries and omitted reference_yaw_deg / binaural_mode
    let mut min_params = BTreeMap::new();
    min_params.insert("azimuth_deg".to_string(), toml::Value::Float(-180.0));
    min_params.insert("elevation_deg".to_string(), toml::Value::Float(90.0));
    min_params.insert("distance_m".to_string(), toml::Value::Float(0.2));
    let min_cfg = binaural_graph_config(48_000, min_params);
    min_cfg.validate().unwrap();

    // Invalid parameters must be rejected
    let invalid_cases = [
        ("azimuth_deg", toml::Value::Float(180.1)),
        ("azimuth_deg", toml::Value::Float(-180.1)),
        ("azimuth_deg", toml::Value::Float(f64::NAN)),
        ("elevation_deg", toml::Value::Float(91.0)),
        ("elevation_deg", toml::Value::Float(-91.0)),
        ("distance_m", toml::Value::Float(0.19)),
        ("distance_m", toml::Value::Float(20.1)),
        ("distance_m", toml::Value::Float(f64::INFINITY)),
        ("reference_yaw_deg", toml::Value::Float(200.0)),
        (
            "binaural_mode",
            toml::Value::String("unknown_mode".to_string()),
        ),
        ("binaural_mode", toml::Value::Float(f64::NAN)),
        ("binaural_mode", toml::Value::Boolean(true)),
    ];

    for (key, bad_val) in invalid_cases {
        let mut p = BTreeMap::new();
        p.insert(key.to_string(), bad_val);
        let bad_cfg = binaural_graph_config(48_000, p);
        let err = bad_cfg.validate().unwrap_err();
        assert!(
            matches!(
                err,
                ValidationError::InvalidGraph(GraphValidationError::InvalidParameter { .. })
            ),
            "expected InvalidParameter for {key}, got {err:?}"
        );
    }

    // Legacy config without BinauralPanner continues to validate cleanly
    let legacy = VoxidConfig::default();
    legacy.validate().unwrap();
}

#[test]
fn adr0064_i2_i3_a4_zero_alloc_and_nan_sanitization() {
    let cfg = binaural_graph_config(
        48_000,
        make_binaural_params(15.0, 10.0, 1.5, 0.0, BinauralMode::ItdIld),
    );
    let mut graph = CompiledAudioGraph::compile(&cfg, 128).unwrap();
    let bin_idx = graph.node_index("n-bin").unwrap();

    let mut input: Vec<StereoFrame> = (0..128)
        .map(|i| {
            let s = (i as f32 * 0.05).sin() * 0.4;
            [s, s]
        })
        .collect();
    input[10] = [f32::NAN, f32::INFINITY];
    input[11] = [f32::NEG_INFINITY, f32::NAN];

    let mut out = vec![[0.0_f32; 2]; 128];

    // Warmup once
    {
        let in_refs = [input.as_slice()];
        let mut out_refs = [out.as_mut_slice()];
        graph.process_block(&in_refs, &mut out_refs, 128);
    }

    reset_thread_counters();
    set_thread_counting(true);

    for step in 0..10 {
        let mode = if step % 2 == 0 {
            BinauralMode::ItdIld
        } else {
            BinauralMode::Hrtf
        };
        graph.set_node_param(
            bin_idx,
            GraphNodeParamKey::AzimuthDeg,
            -90.0 + step as f32 * 20.0,
        );
        graph.set_node_param(
            bin_idx,
            GraphNodeParamKey::ElevationDeg,
            -30.0 + step as f32 * 6.0,
        );
        graph.set_node_param(
            bin_idx,
            GraphNodeParamKey::DistanceM,
            0.4 + step as f32 * 1.5,
        );
        graph.set_node_param(
            bin_idx,
            GraphNodeParamKey::ReferenceYawDeg,
            -45.0 + step as f32 * 10.0,
        );
        graph.set_node_param(
            bin_idx,
            GraphNodeParamKey::BinauralMode,
            mode.to_param_f32(),
        );
        // Inject non-finite parameter updates as well
        graph.set_node_param(bin_idx, GraphNodeParamKey::AzimuthDeg, f32::NAN);
        graph.set_node_param(bin_idx, GraphNodeParamKey::DistanceM, f32::INFINITY);

        let in_refs = [input.as_slice()];
        let mut out_refs = [out.as_mut_slice()];
        graph.process_block(&in_refs, &mut out_refs, 128);

        for frame in &out {
            assert!(frame[0].is_finite() && frame[1].is_finite());
        }
    }

    set_thread_counting(false);
    assert_eq!(thread_alloc_count(), 0);
    assert_eq!(thread_dealloc_count(), 0);

    // Also verify AudioEngineRuntime SetGraphNodeParam path
    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let compiled = CompiledAudioGraph::compile(&cfg, 128).unwrap();
    let rt_bin_idx = compiled.node_index("n-bin").unwrap();
    rt.send_command(EngineCommand::SwapCompiledGraph(compiled))
        .unwrap();
    let mut out_buf = vec![[0.0_f32; 2]; 128];
    let mut mon_buf = vec![[0.0_f32; 2]; 128];
    rt.process_block(&[&input], &mut [&mut out_buf], &mut mon_buf, 128);

    rt.send_command(EngineCommand::SetGraphNodeParam {
        node_index: rt_bin_idx,
        key: GraphNodeParamKey::ReferenceYawDeg,
        value: 30.0,
    })
    .unwrap();
    rt.send_command(EngineCommand::SetGraphNodeParam {
        node_index: rt_bin_idx,
        key: GraphNodeParamKey::BinauralMode,
        value: BinauralMode::Hrtf.to_param_f32(),
    })
    .unwrap();

    reset_thread_counters();
    set_thread_counting(true);
    rt.process_block(&[&input], &mut [&mut out_buf], &mut mon_buf, 128);
    set_thread_counting(false);
    assert_eq!(thread_alloc_count(), 0);
    assert_eq!(thread_dealloc_count(), 0);
}

#[test]
fn adr0064_i4_i5_a2_a3_symmetry_and_itd_delay() {
    for mode in [BinauralMode::ItdIld, BinauralMode::Hrtf] {
        // I4: Front 0° symmetry
        let cfg_front =
            binaural_graph_config(48_000, make_binaural_params(0.0, 0.0, 1.0, 0.0, mode));
        let mut g_front = CompiledAudioGraph::compile(&cfg_front, 256).unwrap();
        let input: Vec<StereoFrame> = (0..256)
            .map(|i| {
                let s = (TAU * 1000.0 * i as f32 / 48_000.0).sin() * 0.5;
                [s, s]
            })
            .collect();
        let mut out_front = vec![[0.0_f32; 2]; 256];
        g_front.process_block(&[&input], &mut [&mut out_front], 256);
        for frame in &out_front {
            assert!(
                (frame[0] - frame[1]).abs() <= 1e-5,
                "mode {mode:?} front mismatch: {} vs {}",
                frame[0],
                frame[1]
            );
        }

        // I4: azimuth_deg == reference_yaw_deg != 0.0 -> effective 0°
        let cfg_yaw =
            binaural_graph_config(48_000, make_binaural_params(30.0, 0.0, 1.0, 30.0, mode));
        let mut g_yaw = CompiledAudioGraph::compile(&cfg_yaw, 256).unwrap();
        let mut out_yaw = vec![[0.0_f32; 2]; 256];
        g_yaw.process_block(&[&input], &mut [&mut out_yaw], 256);
        for frame in &out_yaw {
            assert!(
                (frame[0] - frame[1]).abs() <= 1e-5,
                "mode {mode:?} yaw-aligned front mismatch: {} vs {}",
                frame[0],
                frame[1]
            );
        }

        // I5: Mirror symmetry for ±30° and ±135°
        for alpha in [30.0_f64, 135.0_f64] {
            let cfg_pos =
                binaural_graph_config(48_000, make_binaural_params(alpha, 20.0, 1.5, 0.0, mode));
            let cfg_neg =
                binaural_graph_config(48_000, make_binaural_params(-alpha, 20.0, 1.5, 0.0, mode));
            let mut g_pos = CompiledAudioGraph::compile(&cfg_pos, 256).unwrap();
            let mut g_neg = CompiledAudioGraph::compile(&cfg_neg, 256).unwrap();
            let mut out_pos = vec![[0.0_f32; 2]; 256];
            let mut out_neg = vec![[0.0_f32; 2]; 256];
            g_pos.process_block(&[&input], &mut [&mut out_pos], 256);
            g_neg.process_block(&[&input], &mut [&mut out_neg], 256);
            for (p, n) in out_pos.iter().zip(out_neg.iter()) {
                assert!(
                    (p[0] - n[1]).abs() <= 1e-5 && (p[1] - n[0]).abs() <= 1e-5,
                    "mode {mode:?} alpha {alpha} mirror symmetry failed: {p:?} vs {n:?}"
                );
            }
        }

        // ITD peak delay at ±90° (~0.655 ms => ~31 samples at 48 kHz)
        let mut impulse = vec![[0.0_f32; 2]; 128];
        impulse[4] = [1.0, 1.0];
        let cfg_right =
            binaural_graph_config(48_000, make_binaural_params(90.0, 0.0, 1.0, 0.0, mode));
        let mut g_right = CompiledAudioGraph::compile(&cfg_right, 128).unwrap();
        let mut out_right = vec![[0.0_f32; 2]; 128];
        g_right.process_block(&[&impulse], &mut [&mut out_right], 128);

        let peak_l = out_right
            .iter()
            .enumerate()
            .max_by(|a, b| a.1[0].abs().total_cmp(&b.1[0].abs()))
            .unwrap()
            .0;
        let peak_r = out_right
            .iter()
            .enumerate()
            .max_by(|a, b| a.1[1].abs().total_cmp(&b.1[1].abs()))
            .unwrap()
            .0;
        let diff = peak_l as isize - peak_r as isize;
        assert!(
            (28..=34).contains(&diff),
            "mode {mode:?} expected ~31 sample ITD delay at +90°, got diff={diff} (L={peak_l}, R={peak_r})"
        );
    }
}

#[test]
fn adr0064_i6_distance_attenuation_and_air_absorption() {
    for mode in [BinauralMode::ItdIld, BinauralMode::Hrtf] {
        let mut rms_250 = Vec::new();
        let mut rms_8000 = Vec::new();
        for dist in [1.0_f64, 5.0, 10.0, 20.0] {
            let cfg =
                binaural_graph_config(48_000, make_binaural_params(0.0, 0.0, dist, 0.0, mode));
            let (l_250, _) = run_sine_rms(&cfg, 250.0, 2048, 512);
            let (l_8k, _) = run_sine_rms(&cfg, 8_000.0, 2048, 512);
            rms_250.push(l_250);
            rms_8000.push(l_8k);
        }

        // Monotonic decrease with distance
        for w in rms_250.windows(2) {
            assert!(w[1] < w[0], "mode {mode:?} 250 Hz did not decrease: {w:?}");
        }
        for w in rms_8000.windows(2) {
            assert!(w[1] < w[0], "mode {mode:?} 8000 Hz did not decrease: {w:?}");
        }

        // Air absorption: 8000 Hz attenuates strictly more than 250 Hz between 1m and 10m
        let ratio_250 = rms_250[2] / rms_250[0];
        let ratio_8k = rms_8000[2] / rms_8000[0];
        assert!(
            ratio_8k < ratio_250,
            "mode {mode:?} expected 8 kHz ratio ({ratio_8k}) < 250 Hz ratio ({ratio_250})"
        );
    }
}

#[test]
fn adr0064_i7_enabled_and_bypass_semantics() {
    let mut cfg = binaural_graph_config(
        48_000,
        make_binaural_params(90.0, 0.0, 2.0, 0.0, BinauralMode::ItdIld),
    );
    let input = [[0.25_f32, -0.5_f32], [f32::NAN, 0.125_f32], [0.5, 0.5]];

    // enabled == false -> silence
    cfg.graph.as_mut().unwrap().nodes[1].enabled = false;
    let mut g_disabled = CompiledAudioGraph::compile(&cfg, 8).unwrap();
    let mut out = vec![[1.0_f32; 2]; 3];
    g_disabled.process_block(&[&input], &mut [&mut out], 3);
    assert_eq!(out, [[0.0, 0.0]; 3]);

    // enabled == true && bypass == true -> sanitized pass-through
    cfg.graph.as_mut().unwrap().nodes[1].enabled = true;
    cfg.graph.as_mut().unwrap().nodes[1].bypass = true;
    let mut g_bypass = CompiledAudioGraph::compile(&cfg, 8).unwrap();
    g_bypass.process_block(&[&input], &mut [&mut out], 3);
    assert_eq!(out[0], [0.25, -0.5]);
    assert_eq!(out[1], [0.0, 0.125]);
    assert_eq!(out[2], [0.5, 0.5]);
}

#[test]
fn adr0064_i9_direction_presets_and_mic_reference_mapping() {
    assert_eq!(wrap_azimuth_deg(f32::NAN), 0.0);
    assert_eq!(wrap_azimuth_deg(f32::INFINITY), 0.0);
    assert_eq!(wrap_azimuth_deg(270.0), -90.0);
    assert_eq!(wrap_azimuth_deg(-270.0), 90.0);
    assert_eq!(wrap_azimuth_deg(180.0), 180.0);
    assert_eq!(wrap_azimuth_deg(-180.0), -180.0);

    let boundary_cases = [
        (-22.5, BinauralDirectionPreset::Front),
        (22.5, BinauralDirectionPreset::Front),
        (67.5, BinauralDirectionPreset::Right),
        (157.5, BinauralDirectionPreset::Back),
        (-180.0, BinauralDirectionPreset::Back),
        (180.0, BinauralDirectionPreset::Back),
        (-67.5, BinauralDirectionPreset::Left),
        (-157.5, BinauralDirectionPreset::Back),
        (45.0, BinauralDirectionPreset::FrontRight),
        (-45.0, BinauralDirectionPreset::FrontLeft),
        (135.0, BinauralDirectionPreset::BackRight),
        (-135.0, BinauralDirectionPreset::BackLeft),
    ];
    for (deg, expected) in boundary_cases {
        assert_eq!(
            BinauralDirectionPreset::from_effective_azimuth(deg),
            expected,
            "failed at {deg}°"
        );
    }

    let all_presets = [
        BinauralDirectionPreset::Front,
        BinauralDirectionPreset::FrontRight,
        BinauralDirectionPreset::Right,
        BinauralDirectionPreset::BackRight,
        BinauralDirectionPreset::Back,
        BinauralDirectionPreset::BackLeft,
        BinauralDirectionPreset::Left,
        BinauralDirectionPreset::FrontLeft,
    ];
    for yaw in [-180.0_f32, -135.0, -45.0, 0.0, 30.0, 90.0, 165.0, 180.0] {
        for preset in all_presets {
            let target = binaural_preset_target_azimuth(preset, yaw);
            let eff = effective_binaural_azimuth_deg(target, yaw);
            assert_eq!(
                BinauralDirectionPreset::from_effective_azimuth(eff),
                preset,
                "roundtrip failed for preset {preset:?} with yaw {yaw}"
            );
        }
    }
}
