//! Engine tests for root ADR 0230: the preview slot reaches only the monitor bus, its load
//! counter survives a graph rebuild, and the preview messages use the JSON frames.

use std::sync::Arc;

use voxid::config::{InputDevice, MixerSend, OutputDevice, SendTap, VoxidConfig};
use voxid::engine::{
    AudioEngineRuntime, AudioGraph, EngineCommand, EngineCommandQueue, IpcRequest, IpcResponse,
    PreviewPhase, PreviewSnapshot, RuntimeMode,
};
use voxid::file_source::DecodedAudioClip;
use voxid::mixer::StereoFrame;
use voxid::recording::{RecordingRing, RecordingTap};
use voxid::telemetry::WaveformRing;

const BLOCK: usize = 64;

fn clip(value: f32, frames: usize) -> DecodedAudioClip {
    DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(vec![[value, -value]; frames]),
    }
}

fn config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("out", "Out"));
    cfg.sends.push(MixerSend {
        input_id: "mic".to_string(),
        output_id: "out".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg
}

/// Returns `(output bus, monitor, recording)` samples of 4 blocks.
fn render(with_preview: bool, tap: RecordingTap) -> [Vec<StereoFrame>; 3] {
    let cfg = config().normalized();
    let (mut tx, rx) = EngineCommandQueue::new(16);
    let (wf_tx, _wf_rx) = WaveformRing::new(256);
    let (rec_tx, mut rec_rx, _telemetry) = RecordingRing::new(4_096);
    let mut graph = AudioGraph::from_config(&cfg, rx, wf_tx).unwrap();
    graph.set_recording_producer(rec_tx);
    tx.push(EngineCommand::StartRecording { tap }).unwrap();
    if with_preview {
        tx.push(EngineCommand::LoadPreviewClip {
            clip: clip(0.4, BLOCK * 4),
            auto_play: true,
        })
        .unwrap();
    }
    let mic = vec![[0.2_f32; 2]; BLOCK];
    let mut all: [Vec<StereoFrame>; 3] = Default::default();
    for _ in 0..4 {
        let mut out = vec![[0.0_f32; 2]; BLOCK];
        let mut monitor = vec![[0.0_f32; 2]; BLOCK];
        graph.process_block(&[&mic], &mut [out.as_mut_slice()], &mut monitor, BLOCK);
        let mut recorded = vec![[0.0_f32; 2]; BLOCK];
        assert_eq!(rec_rx.pop_chunk(&mut recorded), BLOCK);
        all[0].extend(out);
        all[1].extend(monitor);
        all[2].extend(recorded);
    }
    all
}

#[test]
fn adr0230_i2_preview_reaches_monitor_only() {
    let runtime =
        AudioEngineRuntime::new_in_process(config(), RuntimeMode::HeadlessDaemon).unwrap();
    let bus = runtime.bus_id("out").unwrap();
    for tap in [RecordingTap::MonitorOutput, RecordingTap::OutputBus(bus)] {
        let [out_off, mon_off, rec_off] = render(false, tap);
        let [out_on, mon_on, rec_on] = render(true, tap);
        assert!(
            out_off.iter().any(|f| f[0] != 0.0),
            "the bus carries the input"
        );
        assert_eq!(out_on, out_off, "output bus");
        assert_eq!(rec_on, rec_off, "recording {tap:?}");
        for (on, off) in mon_on.iter().zip(&mon_off) {
            assert!((on[0] - off[0] - 0.4).abs() < 1e-6);
            assert!((on[1] - off[1] + 0.4).abs() < 1e-6);
        }
    }
}

#[test]
fn adr0230_i7_load_seq_survives_graph_rebuild() {
    let cfg = config();
    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let silent = vec![[0.0_f32; 2]; BLOCK];
    let block = |runtime: &mut AudioEngineRuntime, outputs: usize| {
        let mut outs = vec![vec![[0.0_f32; 2]; BLOCK]; outputs];
        let mut out_refs: Vec<&mut [StereoFrame]> =
            outs.iter_mut().map(Vec::as_mut_slice).collect();
        let mut monitor = vec![[0.0_f32; 2]; BLOCK];
        runtime.process_block(&[&silent], &mut out_refs, &mut monitor, BLOCK);
        monitor
    };
    runtime
        .send_command(EngineCommand::LoadPreviewClip {
            clip: clip(0.4, BLOCK * 3),
            auto_play: true,
        })
        .unwrap();
    assert_eq!(runtime.preview_load_seq(), 0);
    block(&mut runtime, 1);
    assert_eq!(runtime.preview_load_seq(), 1);
    assert_eq!(runtime.preview_cursor_frames(), BLOCK as u64);

    let mut next = cfg;
    next.outputs.push(OutputDevice::new("out-2", "Out 2"));
    runtime.reload_config(next).unwrap();
    assert_eq!(runtime.preview_load_seq(), 1);
    assert!(runtime.is_preview_playing());

    // Resumes where it was and ends after the remaining two blocks.
    assert!((block(&mut runtime, 2)[0][0] - 0.4).abs() < 1e-6);
    assert_eq!(runtime.preview_cursor_frames(), 2 * BLOCK as u64);
    block(&mut runtime, 2);
    assert!(!runtime.is_preview_playing());

    // The rebuilt graph still advances the counter the runtime reads.
    runtime
        .send_command(EngineCommand::LoadPreviewClip {
            clip: clip(0.0, 1),
            auto_play: false,
        })
        .unwrap();
    block(&mut runtime, 2);
    assert_eq!(runtime.preview_load_seq(), 2);
}

#[cfg(all(any(unix, windows), feature = "ipc"))]
#[test]
fn adr0230_a1_preview_frames_roundtrip() {
    use voxid::engine::IpcFrameKind;
    use voxid::engine::ipc::{
        decode_frame_to_request, decode_frame_to_response, encode_request_to_frame,
        encode_response_to_frame,
    };

    for req in [
        IpcRequest::PreviewPlay {
            path: "/音/効果 音.wav".to_string(),
        },
        IpcRequest::PreviewStop {
            preview_id: u64::MAX,
        },
        IpcRequest::PreviewStatus { preview_id: 0 },
    ] {
        let (kind, payload) = encode_request_to_frame(&req).unwrap();
        assert_eq!(kind, IpcFrameKind::LegacyJsonReq);
        assert_eq!(decode_frame_to_request(kind, &payload).unwrap(), req);
    }
    for phase in [
        PreviewPhase::Loading,
        PreviewPhase::Playing,
        PreviewPhase::Ended,
        PreviewPhase::Stopped,
        PreviewPhase::Failed,
    ] {
        let resp = IpcResponse::Preview(PreviewSnapshot {
            preview_id: 1_790_000_000_000,
            phase,
            cursor_frames: 7,
            total_frames: u64::MAX,
            monitor_audible: true,
            error: (phase == PreviewPhase::Failed).then(|| "壊れたファイル".to_string()),
        });
        let (kind, payload) = encode_response_to_frame(&resp).unwrap();
        assert_eq!(kind, IpcFrameKind::LegacyJsonResp);
        assert_eq!(decode_frame_to_response(kind, &payload).unwrap(), resp);
    }
}
