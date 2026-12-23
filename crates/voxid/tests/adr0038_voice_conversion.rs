use std::collections::BTreeMap;
use std::f32::consts::TAU;
#[cfg(feature = "fs")]
use std::fs;
#[cfg(feature = "fs")]
use std::path::PathBuf;
#[cfg(feature = "fs")]
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, SCHEMA_VERSION, VoiceProfileConfig, VoiceTuningMode, VoxidConfig,
};
use voxid::edit;
use voxid::engine::{
    CompiledAudioGraph, GraphNodeParamKey, VoiceConversionProcessor, calibrate_speaker_baseline,
};
#[cfg(feature = "fs")]
use voxid::fs as vfs;
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[cfg(feature = "fs")]
static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "fs")]
fn lock(config_path: &std::path::Path) -> vfs::ConfigLock {
    vfs::ConfigLock::acquire(config_path, vfs::CONFIG_LOCK_WAIT).unwrap()
}

#[cfg(feature = "fs")]
fn temp_config_path(label: &str) -> (PathBuf, PathBuf) {
    let n = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0038-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");
    (dir, cfg_path)
}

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

fn voiced_signal(freq_hz: f32, frames: usize, sr: u32) -> Vec<f32> {
    (0..frames)
        .map(|i| {
            let t = i as f32 / sr as f32;
            0.35 * (TAU * freq_hz * t).sin() + 0.15 * (TAU * 2.0 * freq_hz * t).sin()
        })
        .collect()
}

#[test]
fn adr0038_i1_a1_zero_alloc_processing_and_non_finite_sanitization() {
    let mut params = BTreeMap::new();
    params.insert("pitch_semitones".to_string(), toml::Value::Float(3.0));
    params.insert("formant_shift_st".to_string(), toml::Value::Float(-2.0));
    let cfg = vc_graph_config(48_000, params);
    let mut graph = CompiledAudioGraph::compile(&cfg, 256).unwrap();
    let vc_idx = graph.node_index("n-vc").unwrap();

    let mut input = vec![[0.0_f32, 0.0_f32]; 256];
    for (i, frame) in input.iter_mut().enumerate() {
        let s = 0.25 * (TAU * 180.0 * (i as f32) / 48_000.0).sin();
        *frame = [s, s];
    }
    input[17] = [f32::NAN, f32::INFINITY];
    input[93] = [f32::NEG_INFINITY, f32::NAN];

    let mut out = vec![[0.0_f32, 0.0_f32]; 256];

    // Warm up one block, then measure zero allocations on audio thread.
    let in_slices = [input.as_slice()];
    {
        let mut out_slices = [out.as_mut_slice()];
        graph.process_block(&in_slices, &mut out_slices, 256);
    }

    reset_thread_counters();
    set_thread_counting(true);

    for step in 0..32 {
        let pitch = ((step % 5) as f32) - 2.0;
        graph.set_node_param(vc_idx, GraphNodeParamKey::PitchSemitones, pitch);
        graph.set_node_param(vc_idx, GraphNodeParamKey::FormantShiftSt, -pitch * 0.5);
        graph.set_node_param(vc_idx, GraphNodeParamKey::StereoWidthPct, 120.0);
        graph.set_node_param(vc_idx, GraphNodeParamKey::MixPct, 85.0);
        graph.set_node_param(vc_idx, GraphNodeParamKey::PitchSemitones, f32::NAN);

        let mut out_slices = [out.as_mut_slice()];
        graph.process_block(&in_slices, &mut out_slices, 256);
        assert!(
            out.iter().all(|[l, r]| l.is_finite() && r.is_finite()),
            "non-finite output at step {step}"
        );
    }

    set_thread_counting(false);
    assert_eq!(thread_alloc_count(), 0, "audio thread must not allocate");
    assert_eq!(
        thread_dealloc_count(),
        0,
        "audio thread must not deallocate"
    );
}

#[test]
fn adr0038_i2_a1_algorithmic_latency_within_15ms_and_bypass() {
    for sr in [44_100_u32, 48_000_u32] {
        let mut vc = VoiceConversionProcessor::new(sr);
        assert!(
            vc.latency_ms() <= 15.0,
            "latency at {sr} Hz was {} ms (> 15 ms)",
            vc.latency_ms()
        );
        assert!(vc.latency_samples() > 0);

        let input: Vec<StereoFrame> = (0..256)
            .map(|i| {
                if i == 10 {
                    [f32::NAN, 0.5]
                } else {
                    [0.25, -0.25]
                }
            })
            .collect();
        let mut output = vec![[1.0_f32, 1.0_f32]; 256];

        // Disabled -> silence
        vc.process_block(&input, &mut output, false, false);
        assert!(output.iter().all(|&f| f == [0.0, 0.0]));

        // Bypass -> sanitized passthrough once enable ramp settles (ADR 0133)
        for _ in 0..3 {
            vc.process_block(&input, &mut output, true, true);
        }
        assert_eq!(output[10], [0.0, 0.5]);
        assert_eq!(output[11], [0.25, -0.25]);
    }
}

#[test]
fn adr0038_i3_a2_manual_clamping_sampled_calibration_and_live_dynamic() {
    // 1. Out-of-range manual clamping
    let mut vc = VoiceConversionProcessor::new(48_000);
    vc.set_param(GraphNodeParamKey::PitchSemitones, 24.0);
    vc.set_param(GraphNodeParamKey::FormantShiftSt, -30.0);
    vc.set_param(GraphNodeParamKey::StereoWidthPct, 300.0);
    vc.set_param(GraphNodeParamKey::MixPct, 150.0);
    let eff = vc.effective_params();
    assert_eq!(eff.pitch_semitones, 12.0);
    assert_eq!(eff.formant_shift_st, -12.0);
    assert_eq!(eff.stereo_width_pct, 200.0);
    assert_eq!(eff.mix_pct, 100.0);

    // 2. Sampled calibration on known F0s (120 Hz and 220 Hz)
    for target_f0 in [120.0_f32, 220.0_f32] {
        let mono = voiced_signal(target_f0, 24_000, 48_000);
        let baseline = calibrate_speaker_baseline(&mono, 48_000).expect("voiced baseline");
        assert!(
            (baseline.f0_median_hz - target_f0).abs() < 6.0,
            "expected ~{target_f0} Hz, got {}",
            baseline.f0_median_hz
        );
        assert!(baseline.f0_median_hz.is_finite() && baseline.f0_median_hz > 0.0);

        vc.set_param(
            GraphNodeParamKey::VoiceTuningMode,
            VoiceTuningMode::Sampled.to_param_f32(),
        );
        vc.set_calibration(Some(baseline), Some(240.0));
        let sampled_eff = vc.effective_params();
        assert!((-12.0..=12.0).contains(&sampled_eff.pitch_semitones));
    }

    // 3. LiveDynamic voiced tracking and unvoiced suppression
    let mut live_vc = VoiceConversionProcessor::new(48_000);
    live_vc.set_param(
        GraphNodeParamKey::VoiceTuningMode,
        VoiceTuningMode::LiveDynamic.to_param_f32(),
    );
    live_vc.set_param(GraphNodeParamKey::PitchSemitones, 6.0);

    let voiced_mono = voiced_signal(180.0, 2048, 48_000);
    let voiced_stereo: Vec<StereoFrame> = voiced_mono.iter().map(|&s| [s, s]).collect();
    let mut out = vec![[0.0_f32, 0.0_f32]; 2048];
    live_vc.process_block(&voiced_stereo, &mut out, true, false);
    assert!(
        live_vc.live_voiced_prob() >= 0.60,
        "expected voiced detection, got {}",
        live_vc.live_voiced_prob()
    );
    let voiced_pitch = live_vc.effective_params().pitch_semitones.abs();
    assert!(voiced_pitch > 0.5);

    // Feed silence / unvoiced frames -> pitch shift suppresses toward 0
    let silence = vec![[0.0_f32, 0.0_f32]; 4096];
    let mut silence_out = vec![[0.0_f32, 0.0_f32]; 4096];
    live_vc.process_block(&silence, &mut silence_out, true, false);
    let unvoiced_pitch = live_vc.effective_params().pitch_semitones.abs();
    assert!(
        unvoiced_pitch < voiced_pitch,
        "expected unvoiced suppression ({unvoiced_pitch} < {voiced_pitch})"
    );
}

#[test]
fn adr0038_i4_a3_profile_toml_roundtrip_and_validation() {
    let base_cfg = vc_graph_config(48_000, BTreeMap::new());
    let mut warm =
        edit::create_voice_profile("warm", Some("Warm Voice"), VoiceTuningMode::Manual).unwrap();
    warm = edit::update_voice_profile_params(
        &warm,
        Some(VoiceTuningMode::LiveDynamic),
        Some(-2.5),
        Some(-1.5),
        Some(120.0),
        Some(90.0),
    )
    .unwrap();
    let toml_text = warm.to_toml_string().unwrap();
    let parsed = VoiceProfileConfig::from_toml_str(&toml_text).unwrap();
    assert_eq!(parsed, warm);

    let applied = edit::apply_voice_profile_to_config(&base_cfg, &warm).unwrap();
    assert_eq!(applied.active_profile.as_deref(), Some("warm"));

    // Invalid ID, out-of-range, NaN, and corrupt TOML are rejected without mutating `warm`/`base_cfg`.
    assert!(edit::create_voice_profile("", None, VoiceTuningMode::Manual).is_err());
    assert!(edit::create_voice_profile("../escape", None, VoiceTuningMode::Manual).is_err());
    assert!(edit::update_voice_profile_params(&warm, None, Some(24.0), None, None, None).is_err());
    assert!(
        edit::update_voice_profile_params(&warm, None, None, None, None, Some(f32::NAN)).is_err()
    );
    assert!(VoiceProfileConfig::from_toml_str("schema_version = \"bad\"\n").is_err());
    assert_eq!(SCHEMA_VERSION, 1);
}

#[cfg(feature = "fs")]
#[test]
fn adr0038_i4_a3_profile_toml_crud_and_atomic_rollback() {
    let (dir, cfg_path) = temp_config_path("crud");
    let base_cfg = vc_graph_config(48_000, BTreeMap::new());
    vfs::save_config(&cfg_path, &base_cfg).unwrap();

    // Create & TOML round-trip
    let mut warm =
        edit::create_voice_profile("warm", Some("Warm Voice"), VoiceTuningMode::Manual).unwrap();
    warm = edit::update_voice_profile_params(
        &warm,
        Some(VoiceTuningMode::LiveDynamic),
        Some(-2.5),
        Some(-1.5),
        Some(120.0),
        Some(90.0),
    )
    .unwrap();
    let toml_text = warm.to_toml_string().unwrap();
    let parsed = VoiceProfileConfig::from_toml_str(&toml_text).unwrap();
    assert_eq!(parsed, warm);
    vfs::save_profile(&cfg_path, &warm).unwrap();

    let bright =
        edit::create_voice_profile("bright", Some("Bright"), VoiceTuningMode::Sampled).unwrap();
    vfs::save_profile(&cfg_path, &bright).unwrap();

    let listed = vfs::list_profiles(&cfg_path).unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, "bright");
    assert_eq!(listed[1].id, "warm");

    // Atomic switch to `warm`
    let (switched_cfg, loaded_warm) =
        vfs::switch_active_profile(&lock(&cfg_path), &base_cfg, "warm").unwrap();
    assert_eq!(switched_cfg.active_profile.as_deref(), Some("warm"));
    assert_eq!(loaded_warm.id, "warm");

    // Rollback checks (I4):
    // 1) Empty ID
    assert!(edit::create_voice_profile("", None, VoiceTuningMode::Manual).is_err());
    // 2) Path traversal / invalid ID
    assert!(vfs::profile_path(&cfg_path, "../escape").is_err());
    // 3) Switch to nonexistent ID leaves config.toml untouched
    assert!(vfs::switch_active_profile(&lock(&cfg_path), &switched_cfg, "missing").is_err());
    let reloaded = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(reloaded.active_profile.as_deref(), Some("warm"));
    // 4) Delete active profile is rejected and file remains
    assert!(vfs::delete_profile(&cfg_path, "warm", &switched_cfg).is_err());
    assert!(vfs::profile_path(&cfg_path, "warm").unwrap().exists());
    // 5) Out-of-range / NaN parameter update fails without modifying profile
    assert!(edit::update_voice_profile_params(&warm, None, Some(24.0), None, None, None).is_err());
    assert!(
        edit::update_voice_profile_params(&warm, None, None, None, None, Some(f32::NAN)).is_err()
    );
    // 6) Corrupt TOML fails cleanly
    let corrupt_path = dir.join("profiles").join("corrupt.toml");
    fs::write(&corrupt_path, "schema_version = \"not_a_number\"\n").unwrap();
    assert!(vfs::load_profile(&cfg_path, "corrupt").is_err());
    let _ = fs::remove_file(&corrupt_path);

    // Delete inactive profile succeeds
    vfs::delete_profile(&cfg_path, "bright", &switched_cfg).unwrap();
    assert!(!vfs::profile_path(&cfg_path, "bright").unwrap().exists());
    assert_eq!(SCHEMA_VERSION, 1);

    let _ = fs::remove_dir_all(&dir);
}
