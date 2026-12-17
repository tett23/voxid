//! Real-time audio I/O driver abstraction, deterministic `MemoryIoDriver`,
//! and platform audio thread runner (ADR 0015).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::backend::DeviceLifecycleState;
use crate::backend::ring::OwnedSharedRing;
use crate::engine::{AudioGraph, EngineError};
use crate::mixer::StereoFrame;

/// Maximum input or output buses handled without dynamic slice-table allocation.
const MAX_IO_SLOTS: usize = 32;

/// Runtime statistics reported by an [`AudioIoDriver`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoDriverStats {
    pub callbacks_processed: u64,
    pub input_xruns: u64,
    pub output_xruns: u64,
    pub faulted_slots: u32,
}

/// Control-plane trait driving an [`AudioGraph`] from OS audio callbacks or synthetic I/O.
pub trait AudioIoDriver: Send {
    fn start(&mut self, graph: AudioGraph) -> Result<(), EngineError>;
    fn stop(&mut self) -> Result<Option<AudioGraph>, EngineError>;
    fn stats(&self) -> IoDriverStats;
}

struct MemoryInputSlot {
    ring: Arc<OwnedSharedRing>,
    read_scratch: Vec<f32>,
    stereo_scratch: Vec<StereoFrame>,
    state: DeviceLifecycleState,
    faulted: bool,
}

/// Deterministic, zero-allocation synthetic I/O driver for automated tests (ADR 0015).
pub struct MemoryIoDriver {
    block_frames: usize,
    input_slots: Vec<MemoryInputSlot>,
    output_buffers: Vec<Vec<StereoFrame>>,
    monitor_buffer: Vec<StereoFrame>,
    graph: Option<AudioGraph>,
    stats: IoDriverStats,
}

impl MemoryIoDriver {
    /// Preallocates all input SPSC rings, scratch buffers, and output/monitor buffers.
    #[must_use]
    pub fn new(block_frames: usize, input_count: usize, output_count: usize) -> Self {
        let block_frames = block_frames.max(1);
        let ring_cap = (block_frames * 8).max(1024);
        let in_count = input_count.min(MAX_IO_SLOTS);
        let out_count = output_count.min(MAX_IO_SLOTS);

        let mut input_slots = Vec::with_capacity(in_count);
        for _ in 0..in_count {
            let ring = Arc::new(OwnedSharedRing::new(ring_cap));
            ring.reset(true);
            input_slots.push(MemoryInputSlot {
                ring,
                read_scratch: vec![0.0_f32; block_frames * 2],
                stereo_scratch: vec![[0.0, 0.0]; block_frames],
                state: DeviceLifecycleState::Enabled,
                faulted: false,
            });
        }

        let mut output_buffers = Vec::with_capacity(out_count);
        for _ in 0..out_count {
            output_buffers.push(vec![[0.0, 0.0]; block_frames]);
        }

        Self {
            block_frames,
            input_slots,
            output_buffers,
            monitor_buffer: vec![[0.0, 0.0]; block_frames],
            graph: None,
            stats: IoDriverStats::default(),
        }
    }

    /// Injects stereo frames into input slot `slot` (non-finite values sanitized).
    pub fn push_input_frames(&self, slot: usize, frames: &[StereoFrame]) -> usize {
        let Some(s) = self.input_slots.get(slot) else {
            return 0;
        };
        if s.faulted {
            return 0;
        }
        let view = s.ring.as_view();
        if !view.header().peer_alive.load(Ordering::Acquire) {
            return 0;
        }
        let mut buf = [0.0_f32; 512];
        let mut total = 0;
        for chunk in frames.chunks(256) {
            for (i, &[l, r]) in chunk.iter().enumerate() {
                buf[i * 2] = if l.is_finite() { l } else { 0.0 };
                buf[i * 2 + 1] = if r.is_finite() { r } else { 0.0 };
            }
            total += view.write_frames(&buf[..chunk.len() * 2]);
        }
        total
    }

    /// Marks input slot `slot` as faulted (e.g. device disconnected) or recovers it.
    pub fn set_input_faulted(&mut self, slot: usize, faulted: bool) {
        if let Some(s) = self.input_slots.get_mut(slot) {
            s.faulted = faulted;
            let view = s.ring.as_view();
            view.header().peer_alive.store(!faulted, Ordering::Release);
            s.state = if faulted {
                DeviceLifecycleState::Faulted
            } else {
                DeviceLifecycleState::Enabled
            };
        }
    }

    /// Returns the observed lifecycle state of input slot `slot`.
    #[must_use]
    pub fn input_slot_state(&self, slot: usize) -> Option<DeviceLifecycleState> {
        self.input_slots.get(slot).map(|s| s.state)
    }

    /// Returns the output frames captured from the most recent [`Self::process_once`] call.
    #[must_use]
    pub fn last_output_frames(&self, bus_idx: usize) -> &[StereoFrame] {
        self.output_buffers.get(bus_idx).map_or(&[], Vec::as_slice)
    }

    /// Returns the monitor output frames captured from the most recent [`Self::process_once`] call.
    #[must_use]
    pub fn last_monitor_frames(&self) -> &[StereoFrame] {
        &self.monitor_buffer
    }

    /// Processes a single audio block without heap allocation or locking.
    pub fn process_once(&mut self) -> Result<usize, EngineError> {
        let Some(ref mut graph) = self.graph else {
            return Err(EngineError::NotRunning);
        };

        let n = self.block_frames;
        let sample_len = n * 2;
        let mut xruns = 0_u64;
        let mut faulted_count = 0_u32;

        for slot in &mut self.input_slots {
            let view = slot.ring.as_view();
            if slot.faulted || !view.header().peer_alive.load(Ordering::Acquire) {
                slot.state = DeviceLifecycleState::Faulted;
                slot.stereo_scratch[..n].fill([0.0, 0.0]);
                faulted_count += 1;
                continue;
            }
            let before_xrun = view.header().xrun_count.load(Ordering::Relaxed);
            let _read = view.read_frames(&mut slot.read_scratch[..sample_len]);
            let after_xrun = view.header().xrun_count.load(Ordering::Relaxed);
            xruns += after_xrun.saturating_sub(before_xrun);
            for f in 0..n {
                slot.stereo_scratch[f] = [slot.read_scratch[f * 2], slot.read_scratch[f * 2 + 1]];
            }
            slot.state = DeviceLifecycleState::Enabled;
        }

        let mut in_slices: [&[StereoFrame]; MAX_IO_SLOTS] = [&[]; MAX_IO_SLOTS];
        let in_count = self.input_slots.len().min(MAX_IO_SLOTS);
        for (dst, slot) in in_slices.iter_mut().zip(self.input_slots.iter()) {
            *dst = &slot.stereo_scratch[..n];
        }

        let mut out_slices: [&mut [StereoFrame]; MAX_IO_SLOTS] = Default::default();
        let out_count = self.output_buffers.len().min(MAX_IO_SLOTS);
        for (dst, buf) in out_slices.iter_mut().zip(self.output_buffers.iter_mut()) {
            *dst = &mut buf[..n];
        }

        let processed = graph.process_block(
            &in_slices[..in_count],
            &mut out_slices[..out_count],
            &mut self.monitor_buffer[..n],
            n,
        );

        self.stats.callbacks_processed = self.stats.callbacks_processed.wrapping_add(1);
        self.stats.input_xruns += xruns;
        self.stats.faulted_slots = faulted_count;
        Ok(processed)
    }
}

impl AudioIoDriver for MemoryIoDriver {
    fn start(&mut self, graph: AudioGraph) -> Result<(), EngineError> {
        if self.graph.is_some() {
            return Err(EngineError::AlreadyRunning);
        }
        self.graph = Some(graph);
        Ok(())
    }

    fn stop(&mut self) -> Result<Option<AudioGraph>, EngineError> {
        Ok(self.graph.take())
    }

    fn stats(&self) -> IoDriverStats {
        self.stats
    }
}

/// Native background audio I/O driver thread (128-frame master clock / SHM bridge).
#[cfg(not(target_arch = "wasm32"))]
pub struct PlatformAudioIoDriver {
    block_frames: usize,
    stop_flag: Arc<std::sync::atomic::AtomicBool>,
    callbacks_processed: Arc<std::sync::atomic::AtomicU64>,
    thread: Option<std::thread::JoinHandle<AudioGraph>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl PlatformAudioIoDriver {
    /// Creates a new platform audio I/O driver with the requested block size (defaults to 128 frames).
    #[must_use]
    pub fn new(block_frames: usize) -> Self {
        Self {
            block_frames: block_frames.max(64),
            stop_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            callbacks_processed: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            thread: None,
        }
    }

    /// Starts real-time audio I/O with OS capture and monitor output streams configured from `config`.
    pub fn start_with_config(
        &mut self,
        mut graph: AudioGraph,
        config: &crate::config::VoxidConfig,
    ) -> Result<(), EngineError> {
        if self.thread.is_some() {
            return Err(EngineError::AlreadyRunning);
        }
        self.stop_flag.store(false, Ordering::Release);
        let stop = Arc::clone(&self.stop_flag);
        let callbacks = Arc::clone(&self.callbacks_processed);
        let n = self.block_frames;
        let period = std::time::Duration::from_nanos(
            ((n as u64) * 1_000_000_000) / u64::from(crate::backend::SAMPLE_RATE_HZ),
        );

        let slot_configs: Vec<crate::capture::CaptureSlotConfig> = config
            .inputs
            .iter()
            .map(|inp| {
                let ring_capacity = n * 16;
                crate::capture::CaptureSlotConfig::with_asrc(
                    inp.id.clone(),
                    crate::backend::SAMPLE_RATE_HZ,
                    ring_capacity,
                    crate::capture::AsrcConfig::for_block_frames(n, ring_capacity),
                )
            })
            .collect();
        let mut pool = crate::capture::CaptureBridgePool::new(&slot_configs, n);

        #[cfg(target_os = "macos")]
        let mut input_streams = Vec::new();
        #[cfg(target_os = "macos")]
        for (idx, inp) in config.inputs.iter().enumerate() {
            if inp.source_kind == crate::config::InputSourceKind::PhysicalDevice
                && let Some(producer) = pool.producer(idx)
            {
                let uid_opt = inp.driver_device.as_deref().filter(|s| !s.is_empty());
                if let Ok(stream) = crate::io_macos::MacOsInputStream::open(uid_opt, producer) {
                    input_streams.push(stream);
                }
            }
        }

        let monitor_ring = Arc::new(OwnedSharedRing::new(n * 16));
        monitor_ring.reset(true);
        #[cfg(target_os = "macos")]
        let _output_stream = {
            let mon_uid = config
                .monitor_device
                .as_deref()
                .filter(|s| !s.is_empty() && *s != "System Default");
            crate::io_macos::MacOsOutputStream::open(mon_uid, Arc::clone(&monitor_ring)).ok()
        };

        let out_count = config.outputs.len().clamp(1, MAX_IO_SLOTS);
        let mut phys_output_rings: Vec<Option<Arc<OwnedSharedRing>>> = vec![None; out_count];
        #[cfg(target_os = "macos")]
        let mut phys_output_streams = Vec::new();
        #[cfg(target_os = "macos")]
        for (idx, out) in config.outputs.iter().enumerate().take(out_count) {
            if out.enabled && out.target_kind == crate::config::OutputTargetKind::PhysicalDevice {
                let ring = Arc::new(OwnedSharedRing::new(n * 16));
                ring.reset(true);
                let uid_opt = out.driver_device.as_deref().filter(|s| !s.is_empty());
                if let Ok(stream) =
                    crate::io_macos::MacOsOutputStream::open(uid_opt, Arc::clone(&ring))
                {
                    phys_output_rings[idx] = Some(ring);
                    phys_output_streams.push(stream);
                }
            }
        }

        let handle = std::thread::Builder::new()
            .name("voxid-audio-io".to_string())
            .spawn(move || {
                #[cfg(target_os = "macos")]
                let _keep_inputs = input_streams;
                #[cfg(target_os = "macos")]
                let _keep_output = _output_stream;
                #[cfg(target_os = "macos")]
                let _keep_phys_outputs = phys_output_streams;

                let mut monitor = vec![[0.0_f32, 0.0_f32]; n];
                let mut monitor_interleaved = vec![0.0_f32; n * 2];
                let mut out_interleaved = vec![0.0_f32; n * 2];
                let mut out_bufs = vec![vec![[0.0_f32, 0.0_f32]; n]; out_count];
                let mut next_tick = std::time::Instant::now();
                while !stop.load(Ordering::Acquire) {
                    let mut out_slices: [&mut [StereoFrame]; MAX_IO_SLOTS] =
                        [(); MAX_IO_SLOTS].map(|()| &mut [][..]);
                    for (dst, buf) in out_slices[..out_count].iter_mut().zip(out_bufs.iter_mut()) {
                        *dst = &mut buf[..n];
                    }
                    let _ = pool.process_graph_block(
                        &mut graph,
                        &mut out_slices[..out_count],
                        &mut monitor[..n],
                        n,
                    );
                    for (idx, ring_opt) in phys_output_rings.iter().enumerate() {
                        if let Some(ring) = ring_opt {
                            for (f, &[l, r]) in out_bufs[idx][..n].iter().enumerate() {
                                out_interleaved[f * 2] = if l.is_finite() { l } else { 0.0 };
                                out_interleaved[f * 2 + 1] = if r.is_finite() { r } else { 0.0 };
                            }
                            let _ = ring.as_view().write_frames(&out_interleaved);
                        }
                    }
                    for (f, &[l, r]) in monitor[..n].iter().enumerate() {
                        monitor_interleaved[f * 2] = if l.is_finite() { l } else { 0.0 };
                        monitor_interleaved[f * 2 + 1] = if r.is_finite() { r } else { 0.0 };
                    }
                    let _ = monitor_ring.as_view().write_frames(&monitor_interleaved);

                    callbacks.fetch_add(1, Ordering::Relaxed);
                    next_tick += period;
                    let now = std::time::Instant::now();
                    if next_tick > now {
                        std::thread::sleep(next_tick - now);
                    } else {
                        next_tick = now;
                    }
                }
                graph
            })
            .map_err(|e| EngineError::Ipc(format!("spawn audio thread: {e}")))?;

        self.thread = Some(handle);
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for PlatformAudioIoDriver {
    fn default() -> Self {
        Self::new(128)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl AudioIoDriver for PlatformAudioIoDriver {
    fn start(&mut self, mut graph: AudioGraph) -> Result<(), EngineError> {
        if self.thread.is_some() {
            return Err(EngineError::AlreadyRunning);
        }
        self.stop_flag.store(false, Ordering::Release);
        let stop = Arc::clone(&self.stop_flag);
        let callbacks = Arc::clone(&self.callbacks_processed);
        let n = self.block_frames;
        let period = std::time::Duration::from_nanos(
            ((n as u64) * 1_000_000_000) / u64::from(crate::backend::SAMPLE_RATE_HZ),
        );

        let handle = std::thread::Builder::new()
            .name("voxid-audio-io".to_string())
            .spawn(move || {
                let mut monitor = vec![[0.0_f32, 0.0_f32]; n];
                let mut out_bufs = vec![vec![[0.0_f32, 0.0_f32]; n]; 4];
                let mut next_tick = std::time::Instant::now();
                while !stop.load(Ordering::Acquire) {
                    let mut out_slices: [&mut [StereoFrame]; 4] = Default::default();
                    for (dst, buf) in out_slices.iter_mut().zip(out_bufs.iter_mut()) {
                        *dst = &mut buf[..n];
                    }
                    let _ = graph.process_block(&[], &mut out_slices, &mut monitor[..n], n);
                    callbacks.fetch_add(1, Ordering::Relaxed);
                    next_tick += period;
                    let now = std::time::Instant::now();
                    if next_tick > now {
                        std::thread::sleep(next_tick - now);
                    } else {
                        next_tick = now;
                    }
                }
                graph
            })
            .map_err(|e| EngineError::Ipc(format!("spawn audio thread: {e}")))?;

        self.thread = Some(handle);
        Ok(())
    }

    fn stop(&mut self) -> Result<Option<AudioGraph>, EngineError> {
        let Some(handle) = self.thread.take() else {
            return Ok(None);
        };
        self.stop_flag.store(true, Ordering::Release);
        match handle.join() {
            Ok(graph) => Ok(Some(graph)),
            Err(_) => Err(EngineError::Ipc("audio I/O thread panicked".to_string())),
        }
    }

    fn stats(&self) -> IoDriverStats {
        IoDriverStats {
            callbacks_processed: self.callbacks_processed.load(Ordering::Relaxed),
            input_xruns: 0,
            output_xruns: 0,
            faulted_slots: 0,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for PlatformAudioIoDriver {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
