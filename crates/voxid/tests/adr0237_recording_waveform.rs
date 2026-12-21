//! Tests for root ADR 0237: waveform buckets of the written recording samples reach
//! `AudioEngineRuntime::drain_waveform_buckets`
//! (docs/adr/0237-live-recording-waveform-row.md).
#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::path::{Path, PathBuf};

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, RecordingTarget, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};
use voxid::mixer::StereoFrame;
use voxid::recording::WAV_HEADER_SIZE;
use voxid::telemetry::{RECORDING_CHANNEL_ID, WaveformBucket};

const BLOCK_FRAMES: usize = 128;

/// `mic` connected to the monitored bus `main`.
fn connected_config() -> VoxidConfig {
    let node = |id: &str, kind, device: &str| GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: Some(device.to_string()),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 0.0, y: 0.0 },
        params: Default::default(),
    };
    let port = |node_id: &str, port: &str| GraphPortRef {
        node_id: node_id.to_string(),
        port: port.to_string(),
    };
    let mut config = VoxidConfig::default();
    config.inputs.push(InputDevice::new("mic", "Mic"));
    let mut output = OutputDevice::new("main", "Main");
    output.monitor = true;
    config.outputs.push(output);
    config.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-in", GraphNodeKind::Input, "mic"),
            node("n-out", GraphNodeKind::Output, "main"),
        ],
        edges: vec![GraphEdgeConfig {
            from: port("n-in", "out"),
            to: port("n-out", "in"),
            enabled: true,
        }],
        node_groups: Vec::new(),
    });
    config
}

/// Processes `blocks` blocks of a tone whose level grows by `gain` per frame.
fn process(rt: &mut AudioEngineRuntime, blocks: usize, gain: f32) {
    let mut out = vec![[0.0f32; 2]; BLOCK_FRAMES];
    let mut monitor = vec![[0.0f32; 2]; BLOCK_FRAMES];
    for block in 0..blocks {
        let input: Vec<StereoFrame> = (0..BLOCK_FRAMES)
            .map(|i| {
                let level = (block * BLOCK_FRAMES + i) as f32 * gain;
                [level, -level * 0.5]
            })
            .collect();
        rt.process_block(&[&input], &mut [&mut out], &mut monitor, BLOCK_FRAMES);
    }
}

/// Records `blocks` blocks and returns the path of the WAV file.
fn record(
    rt: &mut AudioEngineRuntime,
    config_path: &Path,
    target: &RecordingTarget,
    blocks: usize,
    gain: f32,
) -> PathBuf {
    let path = rt
        .start_recording(config_path, Some(target.clone()))
        .unwrap();
    process(rt, blocks, gain);
    let summary = rt.stop_recording().unwrap();
    assert_eq!(summary.frames_written, (blocks * BLOCK_FRAMES) as u64);
    // Let the audio graph handle the stop command.
    process(rt, 1, 0.0);
    PathBuf::from(path)
}

/// Peaks of the complete 96-frame blocks of a WAV file, as `[left, right]`.
fn wav_peaks(path: &Path) -> Vec<[f32; 2]> {
    let samples: Vec<f32> = std::fs::read(path).unwrap()[WAV_HEADER_SIZE..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    samples
        .as_chunks::<{ 96 * 2 }>()
        .0
        .iter()
        .map(|block| {
            [0, 1].map(|channel| {
                block
                    .iter()
                    .skip(channel)
                    .step_by(2)
                    .fold(0.0f32, |max, x| max.max(x.abs()))
            })
        })
        .collect()
}

fn recording_buckets(rt: &mut AudioEngineRuntime) -> Vec<WaveformBucket> {
    let mut buckets = Vec::new();
    rt.drain_waveform_buckets(|bucket| {
        if bucket.channel_id == RECORDING_CHANNEL_ID {
            buckets.push(bucket);
        }
    });
    buckets
}

fn assert_peaks(buckets: &[WaveformBucket], expected: &[[f32; 2]], label: &str) {
    assert_eq!(buckets.len(), expected.len(), "{label}");
    for (k, (bucket, [left, right])) in buckets.iter().zip(expected).enumerate() {
        assert!(
            (bucket.peak_l_linear - left).abs() <= 1e-6
                && (bucket.peak_r_linear - right).abs() <= 1e-6,
            "{label}: bucket {k}: {bucket:?} != [{left}, {right}]"
        );
    }
}

#[test]
fn root_adr0237_a1_all_targets_emit_recording_buckets() {
    let dir = std::env::temp_dir().join(format!("voxid-adr0237-a1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.toml");

    for target in [
        RecordingTarget::MonitorOutput,
        RecordingTarget::Input {
            id: "mic".to_string(),
        },
        RecordingTarget::OutputBus {
            id: "main".to_string(),
        },
    ] {
        let label = format!("{target:?}");
        let mut config = connected_config();
        config.recording.output_dir = Some(dir.display().to_string());
        let mut rt =
            AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon).unwrap();

        process(&mut rt, 4, 1e-4);
        assert!(recording_buckets(&mut rt).is_empty(), "{label}: idle");

        // The buckets left after the stop are still delivered.
        let wav = record(&mut rt, &config_path, &target, 32, 1e-4);
        let peaks = wav_peaks(&wav);
        assert_eq!(peaks.len(), 32 * BLOCK_FRAMES / 96);
        assert!(
            peaks.iter().any(|[l, r]| *l > 0.05 && *r > 0.02),
            "{label}: the recording must not be silent"
        );
        assert_peaks(&recording_buckets(&mut rt), &peaks, &label);
        assert!(recording_buckets(&mut rt).is_empty(), "{label}: drained");

        // The next recording discards undelivered buckets of the previous one.
        record(&mut rt, &config_path, &target, 32, 1e-4);
        let last = record(&mut rt, &config_path, &target, 8, 2e-4);
        assert_peaks(&recording_buckets(&mut rt), &wav_peaks(&last), &label);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
