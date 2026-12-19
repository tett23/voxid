//! `wasm-bindgen` bridge for browser trial mode, WebAudio `AudioWorklet`
//! configuration, and in-process `WorkletMixerProcessor`
//! (docs/adr/0007-wasm-browser-trial-and-wasi-build.md).

use voxid::config::{
    AudioSettings, InputDevice, InputSoloMode, MixerSend, OutputDevice, SendTap, VoxidConfig,
};
use voxid::web_trial::{
    BrowserTrialBannerState, DEFAULT_BUNDLED_PRESET_ID, DemoAudioSource, RuntimeTarget,
    TelemetryTransport, WebAudioBridgeConfig, WorkletMixerProcessor,
};
use wasm_bindgen::prelude::*;

/// Browser-facing handle to the Wasm in-process audio engine and trial UI state.
#[wasm_bindgen]
pub struct WebTrialEngineBridge {
    config: WebAudioBridgeConfig,
    processor: WorkletMixerProcessor,
    banner: BrowserTrialBannerState,
}

#[wasm_bindgen]
impl WebTrialEngineBridge {
    /// Initializes the browser trial bridge, rejecting any sample rate other than 48 kHz
    /// or render quantum other than 128 frames.
    #[wasm_bindgen(constructor)]
    pub fn new(
        sample_rate_hz: u32,
        render_quantum_frames: usize,
        cross_origin_isolated: bool,
    ) -> Result<Self, JsValue> {
        let config =
            WebAudioBridgeConfig::new(sample_rate_hz, render_quantum_frames, cross_origin_isolated)
                .map_err(|err| JsValue::from_str(&err.to_string()))?;
        let processor = WorkletMixerProcessor::new(default_trial_config())
            .map_err(|err| JsValue::from_str(&err.to_string()))?;
        let banner = BrowserTrialBannerState::new(RuntimeTarget::BrowserDemo);
        Ok(Self {
            config,
            processor,
            banner,
        })
    }

    /// Processes one 128-frame interleaved stereo quantum without heap allocation.
    pub fn process_quantum(&mut self, input_interleaved: &[f32], output_interleaved: &mut [f32]) {
        self.processor
            .process_quantum_interleaved(input_interleaved, output_interleaved);
    }

    /// Fills `output_interleaved` with one 128-frame block of the bundled 48 kHz stereo sample.
    pub fn fill_bundled_sample(&mut self, output_interleaved: &mut [f32]) {
        self.processor
            .fill_bundled_sample_interleaved(output_interleaved);
    }

    /// Switches the active demo audio source to `getUserMedia` microphone input.
    pub fn set_source_microphone(&mut self) {
        self.banner.set_active_source(DemoAudioSource::Microphone);
    }

    /// Switches the active demo audio source to a bundled 48 kHz stereo sample preset.
    pub fn set_source_bundled(&mut self, preset_id: &str) {
        let id = if preset_id.is_empty() {
            DEFAULT_BUNDLED_PRESET_ID.to_string()
        } else {
            preset_id.to_string()
        };
        self.banner
            .set_active_source(DemoAudioSource::BundledSample { preset_id: id });
    }

    /// Updates whether the WebAudio `AudioContext` is running.
    pub fn set_audio_context_running(&mut self, running: bool) {
        self.banner.set_audio_context_running(running);
    }

    /// Returns the selected telemetry transport (`shared_array_buffer_ring` or `message_port_batch`).
    #[must_use]
    pub fn telemetry_transport(&self) -> String {
        match self.config.telemetry_transport() {
            TelemetryTransport::SharedArrayBufferRing => "shared_array_buffer_ring".to_string(),
            TelemetryTransport::MessagePortBatch => "message_port_batch".to_string(),
        }
    }

    /// Returns the top-bar trial mode notice string.
    #[must_use]
    pub fn banner_notice(&self) -> String {
        self.banner.banner_notice().to_string()
    }

    /// Exports the current configuration as deterministic TOML for browser download.
    pub fn export_config_toml(&self) -> Result<String, JsValue> {
        self.processor
            .runtime()
            .config()
            .to_toml_string()
            .map_err(|err| JsValue::from_str(&err.to_string()))
    }

    /// Imports and validates a TOML configuration string selected by the user.
    pub fn import_config_toml(&mut self, toml_str: &str) -> Result<(), JsValue> {
        self.processor
            .runtime_mut()
            .reload_config_str(toml_str)
            .map_err(|err| JsValue::from_str(&err.to_string()))
    }
}

fn default_trial_config() -> VoxidConfig {
    VoxidConfig {
        schema_version: 1,
        audio: AudioSettings {
            sample_rate: 48_000,
            buffer_frames: 128,
            ..Default::default()
        },
        active_snapshot: Some("default".to_string()),
        active_profile: None,
        monitor_device: None,
        inputs: vec![InputDevice {
            id: "demo-in-1".to_string(),
            name: "Demo Input".to_string(),
            enabled: true,
            source_kind: voxid::config::InputSourceKind::Virtual,
            app_selector: None,
            driver_device: None,
            audio_file: None,
            gain_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: InputSoloMode::Off,
            phase_invert: false,
            delay_ms: 0.0,
            bypass: false,
            channel_mode: Default::default(),
            eq: Default::default(),
            mute_system_output: false,
        }],
        outputs: vec![OutputDevice {
            id: "demo-main".to_string(),
            name: "Main Out".to_string(),
            enabled: true,
            target_kind: voxid::config::OutputTargetKind::Virtual,
            driver_device: None,
            gain_db: 0.0,
            mute: false,
            monitor: true,
            eq: Default::default(),
        }],
        groups: Vec::new(),
        sends: vec![MixerSend {
            input_id: "demo-in-1".to_string(),
            output_id: "demo-main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        }],
        graph: None,
        assets: Default::default(),
        howling_guard: Default::default(),
        window_bounds: None,
        recording: Default::default(),
        ducking: Vec::new(),
        master_eq: Default::default(),
        ..Default::default()
    }
}
