//! Browser trial mode types, WebAudio AudioWorklet bridge configuration,
//! and zero-allocation 128-frame worklet mixer processor
//! (docs/adr/0007-wasm-browser-trial-and-wasi-build.md).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::config::VoxidConfig;
use crate::engine::{AudioEngineRuntime, EngineError, RuntimeMode};
use crate::mixer::StereoFrame;

/// Fixed sampling rate required by the WebAudio trial bridge (48 kHz).
pub const SUPPORTED_SAMPLE_RATE_HZ: u32 = 48_000;

/// Fixed WebAudio `AudioWorklet` render quantum size in frames.
pub const RENDER_QUANTUM_FRAMES: usize = 128;

/// Maximum number of input or output channels supported in a single worklet step
/// without heap allocation.
const MAX_WORKLET_CHANNELS: usize = 32;

/// Default bundled sample preset identifier.
pub const DEFAULT_BUNDLED_PRESET_ID: &str = "default-48k-stereo";

/// Execution environment target kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeTarget {
    Native,
    BrowserDemo,
    WasiHeadless,
}

/// Feature availability and restriction reasons for a given runtime target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureAvailability {
    pub virtual_audio_devices: CapabilityStatus,
    pub obs_integration: CapabilityStatus,
    pub mic_input: CapabilityStatus,
    pub bundled_sample_sources: CapabilityStatus,
    pub local_fs_config_sync: CapabilityStatus,
}

impl FeatureAvailability {
    /// Returns the static capability matrix for `target`.
    #[must_use]
    pub const fn for_target(target: RuntimeTarget) -> Self {
        match target {
            RuntimeTarget::Native => Self {
                virtual_audio_devices: CapabilityStatus::Available,
                obs_integration: CapabilityStatus::Available,
                mic_input: CapabilityStatus::Available,
                bundled_sample_sources: CapabilityStatus::Available,
                local_fs_config_sync: CapabilityStatus::Available,
            },
            RuntimeTarget::BrowserDemo => Self {
                virtual_audio_devices: CapabilityStatus::Unavailable {
                    reason: UnavailableReason::RequiresNativeDriver,
                },
                obs_integration: CapabilityStatus::Unavailable {
                    reason: UnavailableReason::RequiresNativeDriver,
                },
                mic_input: CapabilityStatus::Available,
                bundled_sample_sources: CapabilityStatus::Available,
                local_fs_config_sync: CapabilityStatus::Unavailable {
                    reason: UnavailableReason::BrowserSandboxRestriction,
                },
            },
            RuntimeTarget::WasiHeadless => Self {
                virtual_audio_devices: CapabilityStatus::Unavailable {
                    reason: UnavailableReason::HeadlessEnvironment,
                },
                obs_integration: CapabilityStatus::Unavailable {
                    reason: UnavailableReason::HeadlessEnvironment,
                },
                mic_input: CapabilityStatus::Unavailable {
                    reason: UnavailableReason::HeadlessEnvironment,
                },
                bundled_sample_sources: CapabilityStatus::Available,
                local_fs_config_sync: CapabilityStatus::Unavailable {
                    reason: UnavailableReason::HeadlessEnvironment,
                },
            },
        }
    }
}

/// Availability state of an individual capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CapabilityStatus {
    Available,
    Unavailable { reason: UnavailableReason },
}

impl CapabilityStatus {
    /// Returns `true` when the capability is available.
    #[must_use]
    pub const fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }
}

/// Classification of why a capability is unavailable on the current target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    BrowserSandboxRestriction,
    RequiresNativeDriver,
    HeadlessEnvironment,
}

/// Selectable input audio sources in browser trial mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DemoAudioSource {
    /// Browser microphone input via `getUserMedia`.
    Microphone,
    /// Bundled 48 kHz stereo looping sample source (no mic permission required).
    BundledSample { preset_id: String },
}

/// Telemetry transport selected for `WaveformBucket` delivery from `AudioWorklet`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryTransport {
    /// Lock-free SPSC `SharedArrayBuffer` ring buffer (requires COOP/COEP).
    SharedArrayBufferRing,
    /// Batched transfer over `AudioWorkletNode.port` `MessagePort`.
    MessagePortBatch,
}

/// Errors returned when validating [`WebAudioBridgeConfig`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebAudioConfigError {
    UnsupportedSampleRate { got: u32, expected: u32 },
    UnsupportedRenderQuantum { got: usize, expected: usize },
}

impl fmt::Display for WebAudioConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedSampleRate { got, expected } => {
                write!(
                    f,
                    "unsupported WebAudio sample rate {got} Hz (expected {expected} Hz)"
                )
            }
            Self::UnsupportedRenderQuantum { got, expected } => {
                write!(
                    f,
                    "unsupported WebAudio render quantum {got} frames (expected {expected} frames)"
                )
            }
        }
    }
}

impl std::error::Error for WebAudioConfigError {}

/// Configuration for the WebAudio `AudioWorklet` bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebAudioBridgeConfig {
    /// Fixed sampling rate (only `48_000` Hz is permitted).
    pub sample_rate_hz: u32,
    /// Fixed WebAudio render quantum (`128` frames).
    pub render_quantum_frames: usize,
    /// Whether `SharedArrayBuffer` is available under COOP/COEP isolation.
    pub cross_origin_isolated: bool,
}

impl WebAudioBridgeConfig {
    /// Validates and constructs a [`WebAudioBridgeConfig`].
    pub fn new(
        sample_rate_hz: u32,
        render_quantum_frames: usize,
        cross_origin_isolated: bool,
    ) -> Result<Self, WebAudioConfigError> {
        let cfg = Self {
            sample_rate_hz,
            render_quantum_frames,
            cross_origin_isolated,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// Validates that sample rate is 48 kHz and render quantum is 128 frames.
    pub const fn validate(&self) -> Result<(), WebAudioConfigError> {
        if self.sample_rate_hz != SUPPORTED_SAMPLE_RATE_HZ {
            return Err(WebAudioConfigError::UnsupportedSampleRate {
                got: self.sample_rate_hz,
                expected: SUPPORTED_SAMPLE_RATE_HZ,
            });
        }
        if self.render_quantum_frames != RENDER_QUANTUM_FRAMES {
            return Err(WebAudioConfigError::UnsupportedRenderQuantum {
                got: self.render_quantum_frames,
                expected: RENDER_QUANTUM_FRAMES,
            });
        }
        Ok(())
    }

    /// Selects the telemetry transport based on cross-origin isolation.
    #[must_use]
    pub const fn telemetry_transport(&self) -> TelemetryTransport {
        if self.cross_origin_isolated {
            TelemetryTransport::SharedArrayBufferRing
        } else {
            TelemetryTransport::MessagePortBatch
        }
    }
}

/// UI state for the browser trial banner, badge, and disabled native feature notices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserTrialBannerState {
    pub target: RuntimeTarget,
    pub active_source: DemoAudioSource,
    pub audio_context_running: bool,
    pub availability: FeatureAvailability,
}

impl BrowserTrialBannerState {
    /// Creates a new [`BrowserTrialBannerState`] for `target`.
    #[must_use]
    pub fn new(target: RuntimeTarget) -> Self {
        Self {
            target,
            active_source: DemoAudioSource::BundledSample {
                preset_id: DEFAULT_BUNDLED_PRESET_ID.to_string(),
            },
            audio_context_running: false,
            availability: FeatureAvailability::for_target(target),
        }
    }

    /// Switches the active trial audio source (valid both before and after `AudioContext` starts).
    pub fn set_active_source(&mut self, source: DemoAudioSource) {
        self.active_source = source;
    }

    /// Updates whether the browser `AudioContext` is currently running.
    pub const fn set_audio_context_running(&mut self, running: bool) {
        self.audio_context_running = running;
    }

    /// Returns `true` when native-only driver and OBS controls must be disabled.
    #[must_use]
    pub const fn is_native_only_disabled(&self) -> bool {
        !self.availability.virtual_audio_devices.is_available()
            || !self.availability.obs_integration.is_available()
    }

    /// Returns the Japanese top-bar notice text for browser trial mode.
    #[must_use]
    pub const fn banner_notice(&self) -> &'static str {
        "ブラウザ試用モード: 仮想デバイスおよび OBS 接続はネイティブ版のみ対応"
    }

    /// Returns the short label for disabled native-only controls.
    #[must_use]
    pub const fn native_only_label(&self) -> &'static str {
        "ネイティブ版限定"
    }

    /// Returns the tooltip explaining why native driver/OBS controls are disabled.
    #[must_use]
    pub const fn native_only_tooltip(&self) -> &'static str {
        "ブラウザのサンドボックス制約により仮想音声ドライバ登録および OBS 連携はネイティブ版でのみ利用できます。"
    }
}

/// Real-time 128-frame `AudioWorklet` mixer processor backed by [`AudioEngineRuntime`]
/// in [`RuntimeMode::WasmInProcess`] with pre-allocated fixed-size scratch buffers.
pub struct WorkletMixerProcessor {
    runtime: AudioEngineRuntime,
    in_buffers: Vec<[StereoFrame; RENDER_QUANTUM_FRAMES]>,
    out_buffers: Vec<[StereoFrame; RENDER_QUANTUM_FRAMES]>,
    monitor_buffer: [StereoFrame; RENDER_QUANTUM_FRAMES],
    sample_phase: f32,
}

impl WorkletMixerProcessor {
    /// Initializes the processor from a validated [`VoxidConfig`].
    pub fn new(config: VoxidConfig) -> Result<Self, EngineError> {
        let runtime = AudioEngineRuntime::new_in_process(config, RuntimeMode::WasmInProcess)?;
        let n_in = runtime.config().inputs.len().clamp(1, MAX_WORKLET_CHANNELS);
        let n_out = runtime
            .config()
            .outputs
            .len()
            .clamp(1, MAX_WORKLET_CHANNELS);
        Ok(Self {
            runtime,
            in_buffers: vec![[[0.0_f32; 2]; RENDER_QUANTUM_FRAMES]; n_in],
            out_buffers: vec![[[0.0_f32; 2]; RENDER_QUANTUM_FRAMES]; n_out],
            monitor_buffer: [[0.0_f32; 2]; RENDER_QUANTUM_FRAMES],
            sample_phase: 0.0,
        })
    }

    /// Returns a reference to the underlying [`AudioEngineRuntime`].
    #[must_use]
    pub const fn runtime(&self) -> &AudioEngineRuntime {
        &self.runtime
    }

    /// Returns a mutable reference to the underlying [`AudioEngineRuntime`].
    pub const fn runtime_mut(&mut self) -> &mut AudioEngineRuntime {
        &mut self.runtime
    }

    /// Generates one 128-frame stereo bundled sample block (48 kHz) into `interleaved_out`
    /// without heap allocation.
    pub fn fill_bundled_sample_interleaved(&mut self, interleaved_out: &mut [f32]) {
        let frames = (interleaved_out.len() / 2).min(RENDER_QUANTUM_FRAMES);
        let phase_inc_l = 220.0 / SUPPORTED_SAMPLE_RATE_HZ as f32;
        let phase_inc_r = 330.0 / SUPPORTED_SAMPLE_RATE_HZ as f32;
        for frame in 0..frames {
            let t = self.sample_phase;
            let l = (t * core::f32::consts::TAU * 220.0).sin() * 0.2;
            let r = (t * core::f32::consts::TAU * 330.0).sin() * 0.2;
            interleaved_out[frame * 2] = l;
            interleaved_out[frame * 2 + 1] = r;
            self.sample_phase = (self.sample_phase + 1.0 / SUPPORTED_SAMPLE_RATE_HZ as f32) % 1.0;
            let _ = (phase_inc_l, phase_inc_r);
        }
    }

    /// Processes one 128-frame interleaved stereo quantum without heap allocation or locking.
    pub fn process_quantum_interleaved(
        &mut self,
        input_interleaved: &[f32],
        output_interleaved: &mut [f32],
    ) {
        let frames = (input_interleaved.len() / 2)
            .min(output_interleaved.len() / 2)
            .min(RENDER_QUANTUM_FRAMES);
        if frames == 0 {
            return;
        }

        if let Some(first_in) = self.in_buffers.first_mut() {
            for i in 0..frames {
                first_in[i] = [input_interleaved[i * 2], input_interleaved[i * 2 + 1]];
            }
        }

        let n_in = self
            .runtime
            .config()
            .inputs
            .len()
            .min(self.in_buffers.len());
        let n_out = self
            .runtime
            .config()
            .outputs
            .len()
            .min(self.out_buffers.len());

        let mut in_refs: [&[StereoFrame]; MAX_WORKLET_CHANNELS] = [&[]; MAX_WORKLET_CHANNELS];
        for (slot, buf) in in_refs.iter_mut().zip(self.in_buffers.iter()).take(n_in) {
            *slot = &buf[..frames];
        }

        let mut out_refs: [&mut [StereoFrame]; MAX_WORKLET_CHANNELS] =
            core::array::from_fn(|_| &mut [][..]);
        for (slot, buf) in out_refs
            .iter_mut()
            .zip(self.out_buffers.iter_mut())
            .take(n_out)
        {
            *slot = &mut buf[..frames];
        }

        self.runtime.process_block(
            &in_refs[..n_in],
            &mut out_refs[..n_out],
            &mut self.monitor_buffer[..frames],
            frames,
        );

        for i in 0..frames {
            let m = self.monitor_buffer[i];
            output_interleaved[i * 2] = m[0];
            output_interleaved[i * 2 + 1] = m[1];
        }
    }
}
