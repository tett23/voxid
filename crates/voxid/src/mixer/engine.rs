//! Real-time mixing engine.

use std::collections::BTreeMap;

use super::gain::{db_to_linear, pan_gains};
use super::types::{BusId, InputId, MixerError, MixerSnapshot, SendTap, SoloMode, StereoFrame};

/// Hook of the voice conversion stage. Called once per input and block
/// unless the input has `conversion_bypass == true`.
pub trait ConversionStage {
    fn process(&mut self, input: InputId, block: &mut [StereoFrame]);
}

/// Fixed engine parameters used to size buffers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineSettings {
    pub sample_rate: u32,
    pub max_delay_ms: f32,
    pub max_block_frames: usize,
}

impl Default for EngineSettings {
    fn default() -> Self {
        EngineSettings {
            sample_rate: 48_000,
            max_delay_ms: 500.0,
            max_block_frames: 1024,
        }
    }
}

struct PreparedSend {
    bus_index: usize,
    gain: f32,
    tap: SendTap,
}

struct PreparedInput {
    id: InputId,
    active: bool,
    phase_sign: f32,
    delay_samples: usize,
    delay_ring: Vec<StereoFrame>,
    delay_write_pos: usize,
    conversion_bypass: bool,
    solo: SoloMode,
    group_solo: bool,
    fader_gain: f32,
    pan_left: f32,
    pan_right: f32,
    sends: Vec<PreparedSend>,
}

struct PreparedBus {
    master_gain: f32,
    muted: bool,
    monitor: bool,
    buffer: Vec<StereoFrame>,
}

/// A validated snapshot with all buffers allocated.
pub struct PreparedMixer {
    snapshot: MixerSnapshot,
    inputs: Vec<PreparedInput>,
    buses: Vec<PreparedBus>,
    bus_index: BTreeMap<BusId, usize>,
    monitor_buffer: Vec<StereoFrame>,
    scratch: Vec<StereoFrame>,
    any_solo: bool,
    last_frames: usize,
}

/// The mixing engine.
pub struct MixerEngine {
    settings: EngineSettings,
    prepared: PreparedMixer,
    conversion_stage: Option<Box<dyn ConversionStage + Send>>,
}

impl MixerEngine {
    /// Creates a new mixing engine with an empty snapshot.
    pub fn new(settings: EngineSettings) -> Result<Self, MixerError> {
        if settings.sample_rate == 0 {
            return Err(MixerError::InvalidSampleRate(settings.sample_rate));
        }
        if !settings.max_delay_ms.is_finite() || settings.max_delay_ms < 0.0 {
            return Err(MixerError::InvalidDelayMs(format!(
                "max_delay_ms {} must be finite and >= 0.0",
                settings.max_delay_ms
            )));
        }
        let empty = MixerSnapshot::new("default");
        let prepared = prepare_with_settings(settings, &empty)?;
        Ok(MixerEngine {
            settings,
            prepared,
            conversion_stage: None,
        })
    }

    /// Returns the fixed engine settings.
    pub fn settings(&self) -> EngineSettings {
        self.settings
    }

    /// Returns the currently installed snapshot.
    pub fn snapshot(&self) -> &MixerSnapshot {
        &self.prepared.snapshot
    }

    /// Validates a snapshot and pre-allocates all processing buffers for it.
    pub fn prepare(&self, snapshot: &MixerSnapshot) -> Result<PreparedMixer, MixerError> {
        prepare_with_settings(self.settings, snapshot)
    }

    /// Installs a prepared mixer, returning the previous one.
    pub fn install(&mut self, prepared: PreparedMixer) -> PreparedMixer {
        std::mem::replace(&mut self.prepared, prepared)
    }

    /// Validates, prepares, and installs a snapshot atomically.
    pub fn apply_snapshot(&mut self, snapshot: &MixerSnapshot) -> Result<(), MixerError> {
        let prepared = self.prepare(snapshot)?;
        self.install(prepared);
        Ok(())
    }

    /// Installs or clears the voice conversion stage hook.
    pub fn set_conversion_stage(
        &mut self,
        stage: Option<Box<dyn ConversionStage + Send>>,
    ) -> Option<Box<dyn ConversionStage + Send>> {
        std::mem::replace(&mut self.conversion_stage, stage)
    }

    /// Processes up to `frames` stereo frames without allocating or locking.
    pub fn process(&mut self, inputs: &[&[StereoFrame]], frames: usize) -> usize {
        let n = frames.min(self.settings.max_block_frames);
        let prepared = &mut self.prepared;
        prepared.last_frames = n;

        for bus in &mut prepared.buses {
            bus.buffer[..n].fill([0.0, 0.0]);
        }
        prepared.monitor_buffer[..n].fill([0.0, 0.0]);

        for (idx, input) in prepared.inputs.iter_mut().enumerate() {
            let src = inputs.get(idx).copied().unwrap_or(&[]);
            let scratch = &mut prepared.scratch[..n];
            let ring_len = input.delay_ring.len();

            for (f, slot) in scratch.iter_mut().enumerate() {
                let sample = src.get(f).copied().unwrap_or([0.0, 0.0]);
                let phased = [sample[0] * input.phase_sign, sample[1] * input.phase_sign];
                input.delay_ring[input.delay_write_pos] = phased;
                let read_pos = (input.delay_write_pos + ring_len - input.delay_samples) % ring_len;
                *slot = input.delay_ring[read_pos];
                input.delay_write_pos = (input.delay_write_pos + 1) % ring_len;
            }

            if !input.conversion_bypass
                && let Some(stage) = self.conversion_stage.as_deref_mut()
            {
                stage.process(input.id, scratch);
            }

            if !input.active {
                continue;
            }

            for send in &input.sends {
                let bus_buf = &mut prepared.buses[send.bus_index].buffer[..n];
                match send.tap {
                    SendTap::PreFader => {
                        for (dst, &s) in bus_buf.iter_mut().zip(scratch.iter()) {
                            dst[0] += s[0] * send.gain;
                            dst[1] += s[1] * send.gain;
                        }
                    }
                    SendTap::PostFader => {
                        let gl = input.fader_gain * input.pan_left * send.gain;
                        let gr = input.fader_gain * input.pan_right * send.gain;
                        for (dst, &s) in bus_buf.iter_mut().zip(scratch.iter()) {
                            dst[0] += s[0] * gl;
                            dst[1] += s[1] * gr;
                        }
                    }
                }
            }

            if input.solo == SoloMode::Pfl {
                for (dst, &s) in prepared.monitor_buffer[..n].iter_mut().zip(scratch.iter()) {
                    dst[0] += s[0];
                    dst[1] += s[1];
                }
            } else if input.solo == SoloMode::Afl || input.group_solo {
                let gl = input.fader_gain * input.pan_left;
                let gr = input.fader_gain * input.pan_right;
                for (dst, &s) in prepared.monitor_buffer[..n].iter_mut().zip(scratch.iter()) {
                    dst[0] += s[0] * gl;
                    dst[1] += s[1] * gr;
                }
            }
        }

        for bus in &mut prepared.buses {
            let buf = &mut bus.buffer[..n];
            if bus.muted {
                buf.fill([0.0, 0.0]);
            } else if (bus.master_gain - 1.0).abs() > f32::EPSILON {
                for sample in buf.iter_mut() {
                    sample[0] *= bus.master_gain;
                    sample[1] *= bus.master_gain;
                }
            }
            if !prepared.any_solo && bus.monitor {
                for (dst, &b) in prepared.monitor_buffer[..n].iter_mut().zip(buf.iter()) {
                    dst[0] += b[0];
                    dst[1] += b[1];
                }
            }
        }

        n
    }

    /// Returns the most recently processed block for `bus`, if it exists.
    pub fn bus_output(&self, bus: BusId) -> Option<&[StereoFrame]> {
        let idx = *self.prepared.bus_index.get(&bus)?;
        Some(&self.prepared.buses[idx].buffer[..self.prepared.last_frames])
    }

    /// Returns the most recently processed monitor output block.
    pub fn monitor_output(&self) -> &[StereoFrame] {
        &self.prepared.monitor_buffer[..self.prepared.last_frames]
    }
}

fn delay_ms_to_samples(delay_ms: f32, sample_rate: u32) -> usize {
    (delay_ms * sample_rate as f32 / 1000.0).round() as usize
}

fn prepare_with_settings(
    settings: EngineSettings,
    snapshot: &MixerSnapshot,
) -> Result<PreparedMixer, MixerError> {
    snapshot.validate()?;

    let max_delay_samples = delay_ms_to_samples(settings.max_delay_ms, settings.sample_rate);
    let ring_len = max_delay_samples + 1;

    let group_map: BTreeMap<_, _> = snapshot.groups.iter().map(|g| (g.id, g)).collect();
    let mut bus_index = BTreeMap::new();
    let mut buses = Vec::with_capacity(snapshot.buses.len());
    for (idx, bus) in snapshot.buses.iter().enumerate() {
        bus_index.insert(bus.id, idx);
        buses.push(PreparedBus {
            master_gain: db_to_linear(bus.master_gain_db),
            muted: bus.muted,
            monitor: bus.monitor,
            buffer: vec![[0.0, 0.0]; settings.max_block_frames],
        });
    }

    let mut any_solo = snapshot.groups.iter().any(|g| g.solo);
    let mut inputs = Vec::with_capacity(snapshot.inputs.len());
    for input in &snapshot.inputs {
        if input.delay_ms > settings.max_delay_ms {
            return Err(MixerError::InvalidDelayMs(format!(
                "input {} delay_ms {} exceeds max_delay_ms {}",
                input.id.0, input.delay_ms, settings.max_delay_ms
            )));
        }
        if input.solo != SoloMode::Off {
            any_solo = true;
        }
        let group = input.group_id.and_then(|gid| group_map.get(&gid).copied());
        let (group_enabled, group_muted, group_solo, group_gain_db) = match group {
            Some(g) => (g.enabled, g.muted, g.solo, g.master_gain_db),
            None => (true, false, false, 0.0),
        };
        let (pan_left, pan_right) = pan_gains(input.pan);
        let sends = input
            .sends
            .values()
            .map(|s| PreparedSend {
                bus_index: bus_index[&s.bus_id],
                gain: db_to_linear(s.level_db),
                tap: s.tap,
            })
            .collect();

        inputs.push(PreparedInput {
            id: input.id,
            active: input.enabled && !input.muted && group_enabled && !group_muted,
            phase_sign: if input.phase_invert { -1.0 } else { 1.0 },
            delay_samples: delay_ms_to_samples(input.delay_ms, settings.sample_rate),
            delay_ring: vec![[0.0, 0.0]; ring_len],
            delay_write_pos: 0,
            conversion_bypass: input.conversion_bypass,
            solo: input.solo,
            group_solo,
            fader_gain: db_to_linear(input.gain_db + group_gain_db),
            pan_left,
            pan_right,
            sends,
        });
    }

    Ok(PreparedMixer {
        snapshot: snapshot.clone(),
        inputs,
        buses,
        bus_index,
        monitor_buffer: vec![[0.0, 0.0]; settings.max_block_frames],
        scratch: vec![[0.0, 0.0]; settings.max_block_frames],
        any_solo,
        last_frames: 0,
    })
}
