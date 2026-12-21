//! Integration tests for root ADR 0210: incremental file source load cache,
//! predecoded clip staging, fault recovery, and stable 256-slot SE lightweight reload.
#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    AudioFileSourceConfig, InputDevice, InputSourceKind, MixerSend, OutputDevice, SeButtonConfig,
    SeQueueConfig, SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, EngineCommand, FaultedSourceKind, RuntimeMode};
use voxid::file_source::{AudioFileDecoder, AudioFormat, DecodedAudioClip, SymphoniaAudioDecoder};
use voxid::mixer::StereoFrame;
use voxid::recording::write_wav_header_bytes;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v0210-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn wav_bytes_f32_stereo_48k(frames: &[[f32; 2]]) -> Vec<u8> {
    let data_bytes = (frames.len() * 8) as u32;
    let mut bytes = Vec::with_capacity(44 + data_bytes as usize);
    bytes.extend_from_slice(&write_wav_header_bytes(data_bytes));
    for frame in frames {
        bytes.extend_from_slice(&frame[0].to_le_bytes());
        bytes.extend_from_slice(&frame[1].to_le_bytes());
    }
    bytes
}

fn write_const_wav(path: &Path, amp: f32, frame_count: usize) {
    let frames = vec![[amp, amp]; frame_count];
    fs::write(path, wav_bytes_f32_stereo_48k(&frames)).unwrap();
}

struct CountingAudioDecoder {
    inner: SymphoniaAudioDecoder,
    counts: Mutex<BTreeMap<PathBuf, usize>>,
}

impl CountingAudioDecoder {
    fn new() -> Self {
        Self {
            inner: SymphoniaAudioDecoder,
            counts: Mutex::new(BTreeMap::new()),
        }
    }

    fn reset(&self) {
        self.counts.lock().unwrap().clear();
    }

    fn count_for(&self, path: &Path) -> usize {
        let key = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.counts.lock().unwrap().get(&key).copied().unwrap_or(0)
    }

    fn total_calls(&self) -> usize {
        self.counts.lock().unwrap().values().sum()
    }
}

impl AudioFileDecoder for CountingAudioDecoder {
    fn decode_stereo_48khz(
        &self,
        path: &Path,
    ) -> Result<DecodedAudioClip, voxid::engine::EngineError> {
        let key = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        *self.counts.lock().unwrap().entry(key).or_insert(0) += 1;
        self.inner.decode_stereo_48khz(path)
    }

    fn decode_bytes(
        &self,
        bytes: &[u8],
        format_hint: Option<AudioFormat>,
    ) -> Result<DecodedAudioClip, voxid::engine::EngineError> {
        self.inner.decode_bytes(bytes, format_hint)
    }
}

fn base_se_config(queue_id: &str) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut se_in = InputDevice::new(queue_id, "SE Queue");
    se_in.source_kind = InputSourceKind::SeQueue;
    cfg.inputs.push(se_in);
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.se_queues.push(SeQueueConfig {
        id: queue_id.to_string(),
        name: "Main SE".to_string(),
        max_queue_len: 16,
    });
    cfg.sends.push(MixerSend {
        input_id: queue_id.to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg
}

fn add_file_input(
    cfg: &mut VoxidConfig,
    id: &str,
    path: &Path,
    kind: InputSourceKind,
    auto_play: bool,
) {
    let mut input = InputDevice::new(id, id);
    input.source_kind = kind;
    input.audio_file = Some(AudioFileSourceConfig {
        path: path.display().to_string(),
        auto_play,
        role: voxid::config::LoopAudioRole::Bgm,
    });
    cfg.inputs.push(input);
    cfg.sends.push(MixerSend {
        input_id: id.to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
}

fn make_se_button(id: &str, queue_id: &str, path: &Path) -> SeButtonConfig {
    SeButtonConfig {
        id: id.to_string(),
        label: id.to_string(),
        queue_id: queue_id.to_string(),
        asset_path: path.display().to_string(),
        shortcut: None,
    }
}

fn render_output_max_abs(rt: &mut AudioEngineRuntime, blocks: usize) -> f32 {
    let frames = 256;
    let in_count = rt.config().inputs.len();
    let out_count = rt.config().outputs.len();
    let in_bufs: Vec<Vec<StereoFrame>> = (0..in_count).map(|_| vec![[0.0, 0.0]; frames]).collect();
    let in_slices: Vec<&[StereoFrame]> = in_bufs.iter().map(Vec::as_slice).collect();
    let mut out_bufs: Vec<Vec<StereoFrame>> =
        (0..out_count).map(|_| vec![[0.0, 0.0]; frames]).collect();
    let mut monitor = vec![[0.0, 0.0]; frames];
    let mut max_abs = 0.0_f32;
    for _ in 0..blocks {
        let mut out_slices: Vec<&mut [StereoFrame]> =
            out_bufs.iter_mut().map(Vec::as_mut_slice).collect();
        rt.process_block(&in_slices, &mut out_slices, &mut monitor, frames);
        for out in &out_bufs {
            for s in out {
                max_abs = max_abs.max(s[0].abs()).max(s[1].abs());
            }
        }
    }
    max_abs
}

#[test]
fn adr0210_i1_a1_incremental_load_skips_unchanged_inputs_and_se_buttons() {
    let dir = temp_dir("incremental");
    let loop1 = dir.join("loop1.wav");
    let loop2 = dir.join("loop2.wav");
    let one1 = dir.join("one1.wav");
    let one2 = dir.join("one2.wav");
    write_const_wav(&loop1, 0.1, 512);
    write_const_wav(&loop2, 0.2, 512);
    write_const_wav(&one1, 0.3, 512);
    write_const_wav(&one2, 0.4, 512);

    let mut cfg = base_se_config("q-main");
    add_file_input(&mut cfg, "loop-1", &loop1, InputSourceKind::LoopAudio, true);
    add_file_input(
        &mut cfg,
        "loop-2",
        &loop2,
        InputSourceKind::LoopAudio,
        false,
    );
    add_file_input(
        &mut cfg,
        "one-1",
        &one1,
        InputSourceKind::OneShotAudio,
        false,
    );
    add_file_input(
        &mut cfg,
        "one-2",
        &one2,
        InputSourceKind::OneShotAudio,
        false,
    );

    let mut se_paths = Vec::new();
    for i in 0..8 {
        let p = dir.join(format!("se-{i}.wav"));
        write_const_wav(&p, 0.15, 256);
        cfg.se_buttons
            .push(make_se_button(&format!("se-{i}"), "q-main", &p));
        se_paths.push(p);
    }

    let decoder = CountingAudioDecoder::new();
    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let failures = rt.load_file_sources(&decoder);
    assert!(failures.is_empty(), "unexpected failures: {failures:?}");
    assert_eq!(decoder.total_calls(), 12);
    let stats = rt.last_file_source_load_stats();
    assert_eq!(stats.decoded_inputs, 4);
    assert_eq!(stats.decoded_se_buttons, 8);
    assert_eq!(stats.reused_cached_clips, 0);

    // Unchanged reload: 0 decodes.
    decoder.reset();
    let failures = rt.load_file_sources(&decoder);
    assert!(failures.is_empty());
    assert_eq!(decoder.total_calls(), 0);
    assert_eq!(rt.last_file_source_load_stats().reused_cached_clips, 12);

    // Add 1 SE button: only the added file is decoded.
    let added = dir.join("se-added.wav");
    write_const_wav(&added, 0.5, 256);
    cfg.se_buttons
        .push(make_se_button("se-added", "q-main", &added));
    rt.reload_config(cfg.clone()).unwrap();
    decoder.reset();
    assert!(rt.load_file_sources(&decoder).is_empty());
    assert_eq!(decoder.total_calls(), 1);
    assert_eq!(decoder.count_for(&added), 1);
    assert_eq!(rt.last_file_source_load_stats().decoded_se_buttons, 1);
    assert_eq!(rt.last_file_source_load_stats().reused_cached_clips, 12);

    // Remove 1 SE button: 0 decodes.
    cfg.se_buttons.retain(|b| b.id != "se-3");
    rt.reload_config(cfg.clone()).unwrap();
    decoder.reset();
    assert!(rt.load_file_sources(&decoder).is_empty());
    assert_eq!(decoder.total_calls(), 0);

    // Update 1 SE button (size change guarantees cache key change even on coarse FS clocks).
    write_const_wav(&se_paths[1], 0.6, 512);
    decoder.reset();
    assert!(rt.load_file_sources(&decoder).is_empty());
    assert_eq!(decoder.total_calls(), 1);
    assert_eq!(decoder.count_for(&se_paths[1]), 1);
    assert_eq!(rt.last_file_source_load_stats().decoded_se_buttons, 1);

    // Force reload decodes everything again.
    decoder.reset();
    assert!(rt.load_file_sources_with_options(&decoder, true).is_empty());
    assert_eq!(decoder.total_calls(), 12);
}

#[test]
fn adr0210_i2_a2_stage_predecoded_clip_avoids_duplicate_decode_and_invalidation_forces_reload() {
    let dir = temp_dir("stage-invalidate");
    let se_path = dir.join("staged.wav");
    write_const_wav(&se_path, 0.2, 512);

    let mut cfg = base_se_config("q-main");
    cfg.se_buttons
        .push(make_se_button("se-staged", "q-main", &se_path));

    let decoder = CountingAudioDecoder::new();
    let predecoded = SymphoniaAudioDecoder.decode_stereo_48khz(&se_path).unwrap();

    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    // Non-existent path must be safely ignored without panicking.
    rt.stage_predecoded_clip(&dir.join("missing.wav"), predecoded.clone());
    rt.stage_predecoded_clip(&se_path, predecoded);

    decoder.reset();
    let failures = rt.load_file_sources(&decoder);
    assert!(failures.is_empty(), "unexpected failures: {failures:?}");
    assert_eq!(decoder.total_calls(), 0);
    assert_eq!(rt.last_file_source_load_stats().reused_predecoded_clips, 1);

    // Overwrite with identical byte length (simulating coarse filesystem timestamp granularity)
    // and verify invalidate_file_source_cache forces a re-decode and updates playback amplitude.
    write_const_wav(&se_path, 0.75, 512);
    rt.invalidate_file_source_cache(Some(&se_path));
    decoder.reset();
    assert!(rt.load_file_sources(&decoder).is_empty());
    assert_eq!(decoder.total_calls(), 1);
    assert_eq!(decoder.count_for(&se_path), 1);

    rt.se_enqueue("q-main", "se-staged").unwrap();
    let max_abs = render_output_max_abs(&mut rt, 2);
    assert!(
        max_abs > 0.65,
        "expected updated clip amplitude > 0.65, got {max_abs}"
    );
}

#[test]
fn adr0210_i3_a2_zero_frame_se_button_fault_and_recovery_on_update() {
    let dir = temp_dir("zero-frame-recover");
    let target = dir.join("pad.wav");
    fs::write(&target, wav_bytes_f32_stereo_48k(&[])).unwrap();

    let mut cfg = base_se_config("q-main");
    cfg.se_buttons
        .push(make_se_button("se-pad", "q-main", &target));

    let decoder = CountingAudioDecoder::new();
    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let failures = rt.load_file_sources(&decoder);
    assert_eq!(failures.len(), 1);
    assert_eq!(decoder.count_for(&target), 1);
    assert!(
        rt.file_source_faults()
            .iter()
            .any(|f| f.device_id == "se-pad" && f.source_kind == FaultedSourceKind::SeButton)
    );

    // Failed decode must not be cached.
    decoder.reset();
    let failures_again = rt.load_file_sources(&decoder);
    assert_eq!(failures_again.len(), 1);
    assert_eq!(decoder.count_for(&target), 1);

    // Overwrite with valid WAV -> fault clears and SE plays normally.
    write_const_wav(&target, 0.5, 512);
    rt.invalidate_file_source_cache(Some(&target));
    decoder.reset();
    let recovered = rt.load_file_sources(&decoder);
    assert!(recovered.is_empty(), "expected recovery, got {recovered:?}");
    assert!(rt.file_source_faults().is_empty());
    assert_eq!(decoder.count_for(&target), 1);

    rt.se_enqueue("q-main", "se-pad").unwrap();
    let max_abs = render_output_max_abs(&mut rt, 2);
    assert!(
        max_abs > 0.4,
        "expected recovered SE output > 0.4, got {max_abs}"
    );
}

#[test]
fn adr0210_i4_a3_se_buttons_only_reload_preserves_graph_up_to_256_and_falls_back_above() {
    let dir = temp_dir("slots-256");
    let loop_path = dir.join("loop.wav");
    let se_m_path = dir.join("se_m.wav");
    let se_z_path = dir.join("se_z.wav");
    let se_a_path = dir.join("se_a.wav");
    write_const_wav(&loop_path, 0.25, 1024);
    write_const_wav(&se_m_path, 0.4, 1024);
    write_const_wav(&se_z_path, 0.7, 1024);
    write_const_wav(&se_a_path, 0.1, 1024);

    let mut cfg = base_se_config("q-main");
    add_file_input(
        &mut cfg,
        "bgm-loop",
        &loop_path,
        InputSourceKind::LoopAudio,
        true,
    );
    cfg.se_buttons
        .push(make_se_button("se-m", "q-main", &se_m_path));
    cfg.se_buttons
        .push(make_se_button("se-z", "q-main", &se_z_path));

    let decoder = CountingAudioDecoder::new();
    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    assert!(rt.load_file_sources(&decoder).is_empty());

    let gen_initial = rt.graph_generation();
    let slot_m_before = rt.se_button_clip_index("se-m").unwrap();
    let slot_z_before = rt.se_button_clip_index("se-z").unwrap();
    let queue_idx = rt.se_queue_index("q-main").unwrap();

    // Verify LoopAudio is actively playing.
    assert!(render_output_max_abs(&mut rt, 1) > 0.15);

    // Add lexicographically earlier "se-a" and remove "se-m".
    cfg.se_buttons.retain(|b| b.id != "se-m");
    cfg.se_buttons
        .push(make_se_button("se-a", "q-main", &se_a_path));
    rt.reload_config(cfg.clone()).unwrap();
    assert_eq!(
        rt.graph_generation(),
        gen_initial,
        "se_buttons-only reload <= 256 must not rebuild AudioGraph"
    );
    assert_eq!(
        rt.se_button_clip_index("se-z").unwrap(),
        slot_z_before,
        "surviving SE button clip_idx must stay fixed"
    );
    let slot_a = rt.se_button_clip_index("se-a").unwrap();
    assert_ne!(
        slot_a, slot_m_before,
        "newly added button should prefer unused slot over just-freed slot"
    );

    decoder.reset();
    assert!(rt.load_file_sources(&decoder).is_empty());
    assert_eq!(decoder.total_calls(), 1);
    assert_eq!(decoder.count_for(&se_a_path), 1);

    // Freed slot must have been cleared by SeClearClip (mute LoopAudio first by checking delta).
    // Stop LoopAudio output contribution by checking against LoopAudio-only baseline.
    let loop_only_max = render_output_max_abs(&mut rt, 1);
    rt.send_command(EngineCommand::SeEnqueue {
        queue_idx,
        clip_idx: slot_m_before,
    })
    .unwrap();
    let after_freed_trigger = render_output_max_abs(&mut rt, 1);
    assert!(
        (after_freed_trigger - loop_only_max).abs() < 0.05,
        "freed slot {slot_m_before} should stay silent after SeClearClip (base={loop_only_max}, got={after_freed_trigger})"
    );

    // Surviving "se-z" still plays its exact clip (~0.7 + 0.25 loop).
    rt.se_enqueue("q-main", "se-z").unwrap();
    let after_z_trigger = render_output_max_abs(&mut rt, 1);
    assert!(
        after_z_trigger > 0.8,
        "surviving se-z should still play its original clip, got {after_z_trigger}"
    );

    // Expand to exactly 256 buttons (sharing se_a_path): graph_generation must still not advance.
    let mut i = 0;
    while cfg.se_buttons.len() < 256 {
        let id = format!("pad-{i:03}");
        if cfg.se_buttons.iter().all(|b| b.id != id) {
            cfg.se_buttons
                .push(make_se_button(&id, "q-main", &se_a_path));
        }
        i += 1;
    }
    rt.reload_config(cfg.clone()).unwrap();
    assert_eq!(rt.graph_generation(), gen_initial);
    // Stage se_a_path so even newly added IDs reusing se_a_path decode cleanly.
    let pre_a = SymphoniaAudioDecoder
        .decode_stereo_48khz(&se_a_path)
        .unwrap();
    rt.stage_predecoded_clip(&se_a_path, pre_a);
    assert!(rt.load_file_sources(&decoder).is_empty());

    // Add 257th button (using already-cached se_a_path via new button id -> fallback rebuild).
    cfg.se_buttons
        .push(make_se_button("pad-256", "q-main", &se_a_path));
    let pre_a2 = SymphoniaAudioDecoder
        .decode_stereo_48khz(&se_a_path)
        .unwrap();
    rt.stage_predecoded_clip(&se_a_path, pre_a2);
    rt.reload_config(cfg.clone()).unwrap();
    assert_eq!(
        rt.graph_generation(),
        gen_initial + 1,
        "257th SE button must fall back to rebuild_from_config"
    );

    // Load after rebuild: all 256 cached buttons + loop input reuse cache with 0 decodes!
    decoder.reset();
    assert!(rt.load_file_sources(&decoder).is_empty());
    assert_eq!(
        decoder.total_calls(),
        0,
        "after rebuild_from_config, cached/predecoded clips must be resent with 0 decodes"
    );

    // Both LoopAudio and SE playback must still work immediately after fallback rebuild.
    assert!(render_output_max_abs(&mut rt, 1) > 0.15);
    rt.se_enqueue("q-main", "se-z").unwrap();
    assert!(render_output_max_abs(&mut rt, 1) > 0.8);
}
