//! Engine-produced telemetry and status types shared by the engine, I/O
//! drivers, IPC, metering, and every front end: channel identity, the
//! waveform/meter bucket and its SPSC ring, I/O clock mode, latency
//! metrics, and the engine status snapshot
//! (docs/adr/0004-gpui-shell-and-2d-waveform-view.md,
//! docs/adr/0022-callback-driven-low-latency-audio-io.md).
//!
//! This module sits below [`crate::ui_state`]: the engine and I/O layers
//! depend on it, and `ui_state` re-exports these types for the GUI.

pub mod ring;

use crate::config::HowlingProtectionMode;
pub use ring::{WaveformConsumer, WaveformProducer, WaveformRing};

/// Shared SPSC ring buffer capacity for high-resolution waveform sub-buckets (ADR 0165).
pub const WAVEFORM_RING_CAPACITY: usize = 8_192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ChannelId(pub u32);

/// ID of the buckets made from the samples written to a recording (root ADR 0237).
/// Distinct from every input (from 0) and output bus (from 10,000).
pub const RECORDING_CHANNEL_ID: ChannelId = ChannelId(u32::MAX);

/// オーディオ I/O ドライバのクロック駆動モード (ADR 0022)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IoClockMode {
    /// 入力と出力が同一物理デバイス UID のときに使用する全二重コールバック直接駆動。
    FullDuplexCallback,
    /// マスター出力デバイスのハードウェアコールバックから直接グラフを駆動するモード。
    OutputCallbackDirect,
    /// 物理出力が存在しない仮想出力専用またはヘッドレス環境向けのタイマー駆動フォールバック。
    #[default]
    TimerFallback,
}

/// ハードウェアおよびグラフから収集した遅延内訳（フレーム単位、ADR 0023、ADR 0108）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct DeviceLatencyMetrics {
    pub actual_buffer_frames: u32,
    pub device_latency_frames: u32,
    pub safety_offset_frames: u32,
    pub graph_latency_frames: u32,
    #[serde(default)]
    pub input_device_latency_frames: u32,
    #[serde(default)]
    pub asrc_buffer_frames: u32,
}

impl DeviceLatencyMetrics {
    /// 指定されたサンプルレート（Hz）から総推定遅延（ms）を算出する。
    #[must_use]
    pub fn total_latency_ms(self, sample_rate_hz: u32) -> f32 {
        let sr = f64::from(sample_rate_hz.max(1));
        let total_frames = u64::from(self.actual_buffer_frames)
            + u64::from(self.device_latency_frames)
            + u64::from(self.safety_offset_frames)
            + u64::from(self.graph_latency_frames)
            + u64::from(self.input_device_latency_frames)
            + u64::from(self.asrc_buffer_frames);
        ((total_frames as f64) * 1000.0 / sr) as f32
    }

    /// 出力デバイスのハードウェア遅延が 10.0 ms（`sample_rate_hz / 100` フレーム）を超えるか判定する（ADR 0108）。
    #[must_use]
    pub fn is_high_output_device_latency(self, sample_rate_hz: u32) -> bool {
        let threshold_frames = sample_rate_hz.max(1) / 100; // 10.0 ms
        self.device_latency_frames > threshold_frames
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AudioEngineStatus {
    pub running: bool,
    pub sample_rate_hz: u32,
    pub block_size_frames: u32,
    pub estimated_latency_ms: f32,
    #[serde(default)]
    pub latency_metrics: DeviceLatencyMetrics,
    #[serde(default)]
    pub clock_mode: IoClockMode,
    #[serde(default)]
    pub howling_mode: HowlingProtectionMode,
    #[serde(default)]
    pub howling_tripped: bool,
    #[serde(default)]
    pub current_attenuation_db: f32,
    #[serde(default)]
    pub recording_active: bool,
    #[serde(default)]
    pub recording_elapsed_ms: u64,
    #[serde(default)]
    pub recording_dropped_frames: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_output_path: Option<String>,
    /// First WAV path of the active recording, used as a stable session identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_start_path: Option<String>,
    /// Failure that ended the last recording, cleared at the next successful start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_error: Option<String>,
    #[serde(default)]
    pub config_revision: u64,
}

impl AudioEngineStatus {
    /// Stable identity for the active session, with compatibility for older daemons.
    #[must_use]
    pub fn recording_session_path(&self) -> &Option<String> {
        if self.recording_start_path.is_some() {
            &self.recording_start_path
        } else {
            &self.recording_output_path
        }
    }
}

/// Fixed-size telemetry bucket sent from the audio thread over an SPSC ring buffer.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WaveformBucket {
    pub channel_id: ChannelId,
    pub seq: u64,
    pub peak_l_linear: f32,
    pub peak_r_linear: f32,
    pub rms_l_linear: f32,
    pub rms_r_linear: f32,
    pub true_peak_dbtp: f32,
    pub lufs_momentary: f32,
    pub clipped: bool,
}
