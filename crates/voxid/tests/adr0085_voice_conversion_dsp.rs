//! Integration tests for ADR 0085: voice conversion DSP quality and Moe/Ikemen tuning
//! (docs/adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md).

use std::collections::BTreeMap;
use std::f32::consts::TAU;

use voxid::config::{
    AudioGraphConfig, BuiltInVoicePreset, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind,
    GraphPortRef, InputDevice, NodePosition, OutputDevice, ValidationError, VoiceConversionParams,
    VoiceProfileConfig, VoxidConfig,
};
use voxid::edit;
use voxid::engine::{
    CompiledAudioGraph, GraphNodeParamKey, VoiceConversionProcessor, calibrate_speaker_baseline,
};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn vc_graph_config(sample_rate: u32, params: BTreeMap<String, toml::Value>) -> VoxidConfig {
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
                id: "n-vc".to_string(),
                kind: GraphNodeKind::VoiceConversion,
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
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-vc".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-vc".to_string(),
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
    cfg
}

fn rich_voiced_signal(f0_hz: f32, frames: usize, sr: u32) -> Vec<f32> {
    (0..frames)
        .map(|i| {
            let t = i as f32 / sr as f32;
            let mut s = 0.0_f32;
            for h in 1..=8 {
                let freq = f0_hz * h as f32;
                if freq < sr as f32 * 0.45 {
                    let amp = 0.25 / (h as f32);
                    s += amp * (TAU * freq * t).sin();
                }
            }
            s
        })
        .collect()
}

fn deterministic_white_noise(frames: usize) -> Vec<f32> {
    let mut rng = 0x1234_5678_u32;
    (0..frames)
        .map(|_| {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            let norm = (rng as f32) / (u32::MAX as f32);
            (norm * 2.0 - 1.0) * 0.25
        })
        .collect()
}

fn goertzel_power(samples: &[f32], freq_hz: f32, sr: u32) -> f32 {
    let omega = TAU * freq_hz / sr as f32;
    let coeff = 2.0 * omega.cos();
    let mut q1 = 0.0_f32;
    let mut q2 = 0.0_f32;
    for &x in samples {
        let q0 = coeff * q1 - q2 + x;
        q2 = q1;
        q1 = q0;
    }
    (q1 * q1 + q2 * q2 - coeff * q1 * q2).max(0.0)
}

#[test]
fn adr0085_i1_a1_zero_alloc_dsp_and_nan_inf_guard() {
    for sr in [44_100_u32, 48_000_u32, 96_000_u32] {
        let mut params = BTreeMap::new();
        params.insert("pitch_semitones".to_string(), toml::Value::Float(5.0));
        params.insert("formant_shift_st".to_string(), toml::Value::Float(3.5));
        params.insert("breathiness_pct".to_string(), toml::Value::Float(25.0));
        params.insert("spectral_tilt_db".to_string(), toml::Value::Float(3.0));
        let cfg = vc_graph_config(sr, params);
        let mut graph = CompiledAudioGraph::compile(&cfg, 256).unwrap();
        let vc_idx = graph.node_index("n-vc").unwrap();

        let mono = rich_voiced_signal(160.0, 256, sr);
        let mut input: Vec<StereoFrame> = mono.iter().map(|&s| [s, s]).collect();
        input[7] = [f32::NAN, f32::INFINITY];
        input[63] = [f32::NEG_INFINITY, f32::NAN];
        let mut out = vec![[0.0_f32, 0.0_f32]; 256];

        // Warm up before counting allocations.
        {
            let in_slices = [input.as_slice()];
            let mut out_slices = [out.as_mut_slice()];
            graph.process_block(&in_slices, &mut out_slices, 256);
        }

        reset_thread_counters();
        set_thread_counting(true);

        for step in 0..24 {
            let breath = ((step * 10) % 100) as f32;
            let tilt = ((step % 13) as f32) - 6.0;
            graph.set_node_param(vc_idx, GraphNodeParamKey::BreathinessPct, breath);
            graph.set_node_param(vc_idx, GraphNodeParamKey::SpectralTiltDb, tilt);
            graph.set_node_param(vc_idx, GraphNodeParamKey::BreathinessPct, f32::NAN);
            graph.set_node_param(vc_idx, GraphNodeParamKey::SpectralTiltDb, f32::INFINITY);

            let in_slices = [input.as_slice()];
            let mut out_slices = [out.as_mut_slice()];
            graph.process_block(&in_slices, &mut out_slices, 256);
            assert!(
                out.iter().all(|[l, r]| l.is_finite() && r.is_finite()),
                "non-finite output at sr={sr}, step={step}"
            );
        }

        set_thread_counting(false);
        assert_eq!(thread_alloc_count(), 0, "sr={sr} must not allocate");
        assert_eq!(thread_dealloc_count(), 0, "sr={sr} must not deallocate");
    }
}

#[test]
fn adr0085_i2_a1_latency_within_15ms_and_low_f0_yin_47hz() {
    for sr in [44_100_u32, 48_000_u32] {
        let vc = VoiceConversionProcessor::new(sr);
        assert!(
            vc.latency_ms() <= 15.0,
            "latency at {sr} Hz was {} ms (> 15 ms)",
            vc.latency_ms()
        );

        for target_f0 in [50.0_f32, 75.0_f32, 220.0_f32] {
            let mono = rich_voiced_signal(target_f0, 8192, sr);
            let stereo: Vec<StereoFrame> = mono.iter().map(|&s| [s, s]).collect();
            let mut out = vec![[0.0_f32, 0.0_f32]; stereo.len()];

            let mut proc = VoiceConversionProcessor::new(sr);
            proc.process_block(&stereo, &mut out, true, false);
            let live_f0 = proc.live_f0_hz();
            assert!(
                (live_f0 - target_f0).abs() <= 3.0,
                "live_f0_hz at sr={sr}, target={target_f0} Hz: got {live_f0} Hz"
            );

            let baseline = calibrate_speaker_baseline(&mono, sr)
                .unwrap_or_else(|| panic!("expected baseline at sr={sr}, target={target_f0} Hz"));
            assert!(
                (baseline.f0_median_hz - target_f0).abs() <= 3.0,
                "calibrate_speaker_baseline at sr={sr}, target={target_f0} Hz: got {} Hz",
                baseline.f0_median_hz
            );
        }
    }
}

#[test]
fn adr0085_i3_a3_toml_backward_compat_validation_and_moe_preset() {
    // 1. Legacy 4-field TOML deserializes with 0.0 defaults for new fields.
    let legacy_toml = r#"
schema_version = 1
id = "legacy-warm"
name = "Legacy Warm"
mode = "manual"

[params]
pitch_semitones = -2.0
formant_shift_st = -1.5
stereo_width_pct = 110.0
mix_pct = 90.0
"#;
    let parsed = VoiceProfileConfig::from_toml_str(legacy_toml).unwrap();
    parsed.validate().unwrap();
    assert_eq!(parsed.params.breathiness_pct, 0.0);
    assert_eq!(parsed.params.spectral_tilt_db, 0.0);

    // 2. Out-of-range / NaN validation & clamped()
    let bad_breath = VoiceConversionParams {
        breathiness_pct: 120.0,
        ..VoiceConversionParams::default()
    };
    assert_eq!(
        bad_breath.validate(),
        Err(ValidationError::InvalidVoiceConversionParam {
            field: "breathiness_pct"
        })
    );
    assert_eq!(bad_breath.clamped().breathiness_pct, 100.0);

    let bad_tilt = VoiceConversionParams {
        spectral_tilt_db: -8.0,
        ..VoiceConversionParams::default()
    };
    assert_eq!(
        bad_tilt.validate(),
        Err(ValidationError::InvalidVoiceConversionParam {
            field: "spectral_tilt_db"
        })
    );
    assert_eq!(bad_tilt.clamped().spectral_tilt_db, -6.0);

    let nan_breath = VoiceConversionParams {
        breathiness_pct: f32::NAN,
        ..VoiceConversionParams::default()
    };
    assert!(nan_breath.validate().is_err());
    assert_eq!(nan_breath.clamped().breathiness_pct, 0.0);

    let nan_tilt = VoiceConversionParams {
        spectral_tilt_db: f32::NAN,
        ..VoiceConversionParams::default()
    };
    assert!(nan_tilt.validate().is_err());
    assert_eq!(nan_tilt.clamped().spectral_tilt_db, 0.0);

    // 3. BuiltInVoicePreset::MoeVoice defaults and apply_voice_profile_to_config
    let moe = BuiltInVoicePreset::MoeVoice.to_profile_config();
    assert_eq!(moe.params.pitch_semitones, 5.0);
    assert_eq!(moe.params.formant_shift_st, 3.5);
    assert_eq!(moe.params.stereo_width_pct, 100.0);
    assert_eq!(moe.params.mix_pct, 100.0);
    assert_eq!(moe.params.breathiness_pct, 10.0);
    assert_eq!(moe.params.spectral_tilt_db, 1.5);

    let applied =
        edit::apply_voice_profile_to_config(&vc_graph_config(48_000, BTreeMap::new()), &moe)
            .unwrap();
    let vc_node = applied
        .graph
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.kind == GraphNodeKind::VoiceConversion)
        .unwrap();
    let proc = VoiceConversionProcessor::from_params(&vc_node.params, 48_000);
    let eff = proc.effective_params();
    assert_eq!(eff.pitch_semitones, 5.0);
    assert_eq!(eff.formant_shift_st, 3.5);
    assert_eq!(eff.breathiness_pct, 10.0);
    assert_eq!(eff.spectral_tilt_db, 1.5);

    // 4. update_voice_profile_params_extended preserves and updates new fields
    let updated = edit::update_voice_profile_params_extended(
        &moe,
        None,
        None,
        None,
        None,
        None,
        Some(22.5),
        Some(-2.0),
    )
    .unwrap();
    assert_eq!(updated.params.breathiness_pct, 22.5);
    assert_eq!(updated.params.spectral_tilt_db, -2.0);
    assert_eq!(updated.params.pitch_semitones, 5.0);
}

#[test]
fn adr0085_i4_a2_unvoiced_protect_cepstrum_tilt_and_breathiness() {
    let sr = 48_000_u32;
    let frames = 4096usize;
    let voiced_mono = rich_voiced_signal(150.0, frames, sr);
    let voiced_stereo: Vec<StereoFrame> = voiced_mono.iter().map(|&s| [s, s]).collect();

    // 1. Spectral tilt +6 dB vs -6 dB increases high/low energy ratio on voiced signal.
    let run_tilt = |tilt_db: f32| -> f32 {
        let mut vc = VoiceConversionProcessor::new(sr);
        vc.set_param(GraphNodeParamKey::SpectralTiltDb, tilt_db);
        let mut out = vec![[0.0_f32, 0.0_f32]; frames];
        vc.process_block(&voiced_stereo, &mut out, true, false);
        let tail: Vec<f32> = out[2048..].iter().map(|f| f[0]).collect();
        let low_e = goertzel_power(&tail, 150.0, sr) + goertzel_power(&tail, 300.0, sr);
        let high_e = goertzel_power(&tail, 1050.0, sr) + goertzel_power(&tail, 1200.0, sr);
        high_e / low_e.max(1e-9)
    };
    let ratio_pos = run_tilt(6.0);
    let ratio_neg = run_tilt(-6.0);
    assert!(
        ratio_pos > ratio_neg * 1.5,
        "expected +6dB tilt high/low ratio ({ratio_pos}) > 1.5 * -6dB ({ratio_neg})"
    );

    // 2. Breathiness 50% vs 0% adds high-frequency aspiration energy on voiced signal,
    //    and outputs exact 0.0 on silence.
    let run_voiced_high_energy = |breath_pct: f32| -> f32 {
        let mut vc = VoiceConversionProcessor::new(sr);
        vc.set_param(GraphNodeParamKey::BreathinessPct, breath_pct);
        let mut out = vec![[0.0_f32, 0.0_f32]; frames];
        vc.process_block(&voiced_stereo, &mut out, true, false);
        let tail_len = frames - 2048;
        let tail: Vec<f32> = out[2048..]
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let w = 0.5 * (1.0 - (TAU * i as f32 / tail_len as f32).cos());
                f[0] * w
            })
            .collect();
        goertzel_power(&tail, 3700.0, sr) + goertzel_power(&tail, 5300.0, sr)
    };
    let high_0 = run_voiced_high_energy(0.0);
    let high_50 = run_voiced_high_energy(50.0);
    assert!(
        high_50 > high_0 + 1e-4,
        "expected breathiness 50% high-band energy ({high_50}) > 0% ({high_0})"
    );

    let mut vc_silence = VoiceConversionProcessor::new(sr);
    vc_silence.set_param(GraphNodeParamKey::BreathinessPct, 80.0);
    vc_silence.set_param(GraphNodeParamKey::PitchSemitones, 5.0);
    let silence = vec![[0.0_f32, 0.0_f32]; frames];
    let mut silence_out = vec![[0.0_f32, 0.0_f32]; frames];
    vc_silence.process_block(&silence, &mut silence_out, true, false);
    assert!(
        silence_out.iter().all(|&[l, r]| l == 0.0 && r == 0.0),
        "silence input must produce exact 0.0 output even with breathiness_pct > 0"
    );

    // 3. Unvoiced protection in Manual mode: wideband noise should suppress pitch shift.
    let noise_mono = deterministic_white_noise(frames);
    let noise_stereo: Vec<StereoFrame> = noise_mono.iter().map(|&s| [s, s]).collect();
    let mut vc_noise = VoiceConversionProcessor::new(sr);
    vc_noise.set_param(GraphNodeParamKey::PitchSemitones, 12.0);
    vc_noise.set_param(GraphNodeParamKey::FormantShiftSt, 6.0);
    let mut noise_out = vec![[0.0_f32, 0.0_f32]; frames];
    vc_noise.process_block(&noise_stereo, &mut noise_out, true, false);
    assert!(
        vc_noise.live_voiced_prob() < 0.55,
        "expected white noise to be classified as unvoiced, got {}",
        vc_noise.live_voiced_prob()
    );
    // Effective params contract remains intact (ADR 0038), while internal voicing_gate protects output.
    assert_eq!(vc_noise.effective_params().pitch_semitones, 12.0);

    // 4. Voiced pitch +5.0 st and formant +3.5 st produce finite non-zero conversion.
    let mut vc_voiced = VoiceConversionProcessor::new(sr);
    vc_voiced.set_param(GraphNodeParamKey::PitchSemitones, 5.0);
    vc_voiced.set_param(GraphNodeParamKey::FormantShiftSt, 3.5);
    let mut voiced_out = vec![[0.0_f32, 0.0_f32]; frames];
    vc_voiced.process_block(&voiced_stereo, &mut voiced_out, true, false);
    let out_rms = (voiced_out[2048..].iter().map(|f| f[0] * f[0]).sum::<f32>() / 2048.0).sqrt();
    assert!(out_rms > 0.01, "expected non-zero converted voiced output");
}
