//! Lock-free SPSC audio recording ring buffer and background WAV writer (ADR 0026).

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::backend::SAMPLE_RATE_HZ;
use crate::mixer::{BusId, InputId, StereoFrame};

/// Default preallocated SPSC ring capacity: 4 seconds at 48 kHz.
pub const DEFAULT_RECORDING_RING_FRAMES: usize = 192_000;

/// Standard RIFF WAVE header size in bytes.
pub const WAV_HEADER_SIZE: usize = 44;

/// RIFF WAVE format tag for 32-bit IEEE floating-point PCM.
pub const WAV_FORMAT_IEEE_FLOAT: u16 = 3;

/// Resolved recording tap selected on the audio thread (copyable, zero-allocation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RecordingTap {
    #[default]
    MonitorOutput,
    Input(InputId),
    OutputBus(BusId),
}

/// Builds a 44-byte RIFF WAVE header for 48 kHz, 2-channel, 32-bit IEEE float audio.
#[must_use]
pub fn write_wav_header_bytes(data_bytes: u32) -> [u8; WAV_HEADER_SIZE] {
    let channels: u16 = 2;
    let bits_per_sample: u16 = 32;
    let block_align: u16 = channels * (bits_per_sample / 8);
    let byte_rate: u32 = SAMPLE_RATE_HZ * u32::from(block_align);
    let riff_size: u32 = 36u32.saturating_add(data_bytes);

    let mut hdr = [0u8; WAV_HEADER_SIZE];
    hdr[0..4].copy_from_slice(b"RIFF");
    hdr[4..8].copy_from_slice(&riff_size.to_le_bytes());
    hdr[8..12].copy_from_slice(b"WAVE");
    hdr[12..16].copy_from_slice(b"fmt ");
    hdr[16..20].copy_from_slice(&16u32.to_le_bytes());
    hdr[20..22].copy_from_slice(&WAV_FORMAT_IEEE_FLOAT.to_le_bytes());
    hdr[22..24].copy_from_slice(&channels.to_le_bytes());
    hdr[24..28].copy_from_slice(&SAMPLE_RATE_HZ.to_le_bytes());
    hdr[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    hdr[32..34].copy_from_slice(&block_align.to_le_bytes());
    hdr[34..36].copy_from_slice(&bits_per_sample.to_le_bytes());
    hdr[36..40].copy_from_slice(b"data");
    hdr[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    hdr
}

/// Lock-free atomic telemetry shared between the audio thread, writer thread, and UI/control thread.
#[derive(Debug, Default)]
pub struct RecordingTelemetry {
    active: AtomicBool,
    recorded_frames: AtomicU64,
    dropped_frames: AtomicU64,
}

impl RecordingTelemetry {
    /// Returns `true` while the audio thread is actively tapping frames.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// Returns the number of frames captured during the current or last recording.
    #[must_use]
    pub fn recorded_frames(&self) -> u64 {
        self.recorded_frames.load(Ordering::Relaxed)
    }

    /// Returns the number of frames dropped due to ring overrun.
    #[must_use]
    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames.load(Ordering::Relaxed)
    }
}

struct RingInner {
    buffer: Box<[UnsafeCell<StereoFrame>]>,
    capacity: usize,
    write_pos: AtomicU64,
    read_pos: AtomicU64,
    telemetry: Arc<RecordingTelemetry>,
}

// Safety: SPSC access guarantees only the producer advances `write_pos` and writes
// slots in `[write_pos, write_pos + free)`, while only the consumer advances `read_pos`
// and reads slots in `[read_pos, write_pos)`, synchronized via Acquire/Release.
unsafe impl Sync for RingInner {}
unsafe impl Send for RingInner {}

/// Preallocated lock-free SPSC ring buffer for stereo `f32` recording frames.
pub struct RecordingRing;

impl RecordingRing {
    /// Allocates a fixed-capacity recording ring buffer and returns
    /// `(producer, consumer, telemetry)`.
    #[must_use]
    #[allow(clippy::new_ret_no_self)]
    pub fn new(
        requested_capacity: usize,
    ) -> (
        RecordingProducer,
        RecordingConsumer,
        Arc<RecordingTelemetry>,
    ) {
        let capacity = requested_capacity.max(1);
        let mut vec = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            vec.push(UnsafeCell::new([0.0, 0.0]));
        }
        let telemetry = Arc::new(RecordingTelemetry::default());
        let inner = Arc::new(RingInner {
            buffer: vec.into_boxed_slice(),
            capacity,
            write_pos: AtomicU64::new(0),
            read_pos: AtomicU64::new(0),
            telemetry: Arc::clone(&telemetry),
        });
        (
            RecordingProducer {
                inner: Arc::clone(&inner),
            },
            RecordingConsumer { inner },
            telemetry,
        )
    }
}

/// Audio-thread producer half of [`RecordingRing`].
pub struct RecordingProducer {
    inner: Arc<RingInner>,
}

impl RecordingProducer {
    /// Marks recording active or inactive from the audio thread.
    pub fn set_active(&self, active: bool) {
        self.inner.telemetry.active.store(active, Ordering::Release);
    }

    /// Resets per-session frame and drop counters on recording start.
    pub fn reset_counters(&self) {
        self.inner
            .telemetry
            .recorded_frames
            .store(0, Ordering::Relaxed);
        self.inner
            .telemetry
            .dropped_frames
            .store(0, Ordering::Relaxed);
    }

    /// Returns shared recording telemetry.
    #[must_use]
    pub fn telemetry(&self) -> &Arc<RecordingTelemetry> {
        &self.inner.telemetry
    }

    /// Pushes as many frames as fit without blocking, allocating, or locking.
    /// Overflowing frames are dropped and counted in `dropped_frames`.
    pub fn push_frames(&mut self, frames: &[StereoFrame]) -> usize {
        if frames.is_empty() {
            return 0;
        }
        let cap = self.inner.capacity;
        let w = self.inner.write_pos.load(Ordering::Relaxed);
        let r = self.inner.read_pos.load(Ordering::Acquire);
        let used = (w.wrapping_sub(r)) as usize;
        let free = cap.saturating_sub(used);
        let to_write = frames.len().min(free);
        let dropped = frames.len() - to_write;

        if to_write > 0 {
            let start_idx = (w as usize) % cap;
            let first = to_write.min(cap - start_idx);
            let second = to_write - first;
            for (offset, &frame) in frames[..first].iter().enumerate() {
                // Safety: slot is exclusively owned by producer until `write_pos` is stored.
                unsafe {
                    *self.inner.buffer[start_idx + offset].get() = frame;
                }
            }
            for (offset, &frame) in frames[first..first + second].iter().enumerate() {
                // Safety: slot is exclusively owned by producer until `write_pos` is stored.
                unsafe {
                    *self.inner.buffer[offset].get() = frame;
                }
            }
            self.inner
                .write_pos
                .store(w + to_write as u64, Ordering::Release);
            self.inner
                .telemetry
                .recorded_frames
                .fetch_add(to_write as u64, Ordering::Relaxed);
        }

        if dropped > 0 {
            self.inner
                .telemetry
                .dropped_frames
                .fetch_add(dropped as u64, Ordering::Relaxed);
        }

        to_write
    }
}

/// Background-writer consumer half of [`RecordingRing`].
pub struct RecordingConsumer {
    inner: Arc<RingInner>,
}

impl RecordingConsumer {
    /// Returns the number of frames currently queued in the ring buffer.
    #[must_use]
    pub fn available(&self) -> usize {
        let r = self.inner.read_pos.load(Ordering::Relaxed);
        let w = self.inner.write_pos.load(Ordering::Acquire);
        (w.wrapping_sub(r)) as usize
    }

    /// Returns shared recording telemetry.
    #[must_use]
    pub fn telemetry(&self) -> &Arc<RecordingTelemetry> {
        &self.inner.telemetry
    }

    /// Pops up to `dst.len()` frames into `dst` and returns the number of frames read.
    pub fn pop_chunk(&mut self, dst: &mut [StereoFrame]) -> usize {
        if dst.is_empty() {
            return 0;
        }
        let cap = self.inner.capacity;
        let r = self.inner.read_pos.load(Ordering::Relaxed);
        let w = self.inner.write_pos.load(Ordering::Acquire);
        let avail = (w.wrapping_sub(r)) as usize;
        let to_read = avail.min(dst.len());

        if to_read > 0 {
            let start_idx = (r as usize) % cap;
            let first = to_read.min(cap - start_idx);
            let second = to_read - first;
            for (offset, slot) in dst[..first].iter_mut().enumerate() {
                // Safety: slot was written by producer before `write_pos` Release store.
                *slot = unsafe { *self.inner.buffer[start_idx + offset].get() };
            }
            for (offset, slot) in dst[first..first + second].iter_mut().enumerate() {
                // Safety: slot was written by producer before `write_pos` Release store.
                *slot = unsafe { *self.inner.buffer[offset].get() };
            }
            self.inner
                .read_pos
                .store(r + to_read as u64, Ordering::Release);
        }

        to_read
    }

    /// Discards any unread frames currently queued in the ring buffer.
    pub fn clear(&mut self) {
        let w = self.inner.write_pos.load(Ordering::Acquire);
        self.inner.read_pos.store(w, Ordering::Release);
    }
}

#[cfg(feature = "fs")]
mod fs_writer {
    use std::fs::{self, File, OpenOptions};
    use std::io::{Seek, SeekFrom, Write};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use crate::engine::EngineError;
    use crate::mixer::StereoFrame;

    use super::{RecordingConsumer, WAV_HEADER_SIZE, write_wav_header_bytes};

    const WRITER_CHUNK_FRAMES: usize = 4096;

    /// Summary returned after stopping a [`RecordingWriter`].
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RecordingSummary {
        pub path: PathBuf,
        pub frames_written: u64,
        pub dropped_frames: u64,
    }

    /// Background thread WAV writer draining a [`RecordingConsumer`].
    pub struct RecordingWriter {
        path: PathBuf,
        stop_flag: Arc<AtomicBool>,
        handle: Option<JoinHandle<Result<(RecordingConsumer, RecordingSummary), EngineError>>>,
    }

    impl RecordingWriter {
        /// Creates `output_dir`, opens a unique `voxid-rec-YYYYMMDD-HHMMSS.wav` file,
        /// writes the initial 44-byte 32-bit IEEE float WAV header, and spawns the
        /// background writer thread.
        pub fn start(
            mut consumer: RecordingConsumer,
            output_dir: &Path,
        ) -> Result<Self, EngineError> {
            fs::create_dir_all(output_dir).map_err(|e| {
                EngineError::InvalidConfig(format!(
                    "failed to create recording directory `{}`: {e}",
                    output_dir.display()
                ))
            })?;

            // Discard any stale frames from before this session began.
            consumer.clear();

            let (path, mut file) = create_unique_wav_file(output_dir)?;
            let header = write_wav_header_bytes(0);
            file.write_all(&header).map_err(|e| {
                EngineError::InvalidConfig(format!(
                    "failed to write WAV header to `{}`: {e}",
                    path.display()
                ))
            })?;

            let stop_flag = Arc::new(AtomicBool::new(false));
            let stop_clone = Arc::clone(&stop_flag);
            let thread_path = path.clone();

            let handle = thread::Builder::new()
                .name("voxid-rec-writer".to_string())
                .spawn(move || writer_loop(consumer, file, thread_path, stop_clone))
                .map_err(|e| {
                    EngineError::InvalidConfig(format!("failed to spawn recording writer: {e}"))
                })?;

            Ok(Self {
                path,
                stop_flag,
                handle: Some(handle),
            })
        }

        /// Returns the path of the WAV file being written.
        #[must_use]
        pub fn path(&self) -> &Path {
            &self.path
        }

        /// Signals the writer thread to drain remaining frames, patches RIFF/data sizes,
        /// syncs the file, and returns the [`RecordingConsumer`] and [`RecordingSummary`].
        pub fn stop(mut self) -> Result<(RecordingConsumer, RecordingSummary), EngineError> {
            self.stop_flag.store(true, Ordering::Release);
            let handle = self
                .handle
                .take()
                .ok_or_else(|| EngineError::InvalidConfig("writer already stopped".to_string()))?;
            handle.join().map_err(|_| {
                EngineError::InvalidConfig("recording writer thread panicked".to_string())
            })?
        }
    }

    impl Drop for RecordingWriter {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                self.stop_flag.store(true, Ordering::Release);
                let _ = handle.join();
            }
        }
    }

    fn writer_loop(
        mut consumer: RecordingConsumer,
        mut file: File,
        path: PathBuf,
        stop_flag: Arc<AtomicBool>,
    ) -> Result<(RecordingConsumer, RecordingSummary), EngineError> {
        let mut frame_buf = vec![[0.0f32; 2]; WRITER_CHUNK_FRAMES];
        let mut byte_buf = vec![0u8; WRITER_CHUNK_FRAMES * 8];
        let mut frames_written: u64 = 0;

        loop {
            let count = consumer.pop_chunk(&mut frame_buf);
            if count > 0 {
                write_frames_to_file(&mut file, &frame_buf[..count], &mut byte_buf, &path)?;
                frames_written = frames_written.saturating_add(count as u64);
                continue;
            }

            if stop_flag.load(Ordering::Acquire) {
                // Wait briefly for the audio thread to process StopRecording if still active,
                // then drain any final frames.
                let mut waits = 0;
                while consumer.telemetry().is_active() && waits < 10 {
                    thread::sleep(Duration::from_millis(5));
                    waits += 1;
                }
                loop {
                    let tail = consumer.pop_chunk(&mut frame_buf);
                    if tail == 0 {
                        break;
                    }
                    write_frames_to_file(&mut file, &frame_buf[..tail], &mut byte_buf, &path)?;
                    frames_written = frames_written.saturating_add(tail as u64);
                }
                break;
            }

            thread::sleep(Duration::from_millis(5));
        }

        let data_bytes_u64 = frames_written.saturating_mul(8);
        let data_bytes = u32::try_from(data_bytes_u64).unwrap_or(u32::MAX);
        let header = write_wav_header_bytes(data_bytes);

        file.seek(SeekFrom::Start(0)).map_err(|e| {
            EngineError::InvalidConfig(format!(
                "failed to seek WAV header `{}`: {e}",
                path.display()
            ))
        })?;
        file.write_all(&header[..WAV_HEADER_SIZE]).map_err(|e| {
            EngineError::InvalidConfig(format!(
                "failed to patch WAV header `{}`: {e}",
                path.display()
            ))
        })?;
        file.sync_all().map_err(|e| {
            EngineError::InvalidConfig(format!("failed to sync WAV file `{}`: {e}", path.display()))
        })?;

        let dropped_frames = consumer.telemetry().dropped_frames();
        Ok((
            consumer,
            RecordingSummary {
                path,
                frames_written,
                dropped_frames,
            },
        ))
    }

    fn write_frames_to_file(
        file: &mut File,
        frames: &[StereoFrame],
        byte_buf: &mut [u8],
        path: &Path,
    ) -> Result<(), EngineError> {
        for (i, &[l, r]) in frames.iter().enumerate() {
            let off = i * 8;
            byte_buf[off..off + 4].copy_from_slice(&l.to_le_bytes());
            byte_buf[off + 4..off + 8].copy_from_slice(&r.to_le_bytes());
        }
        file.write_all(&byte_buf[..frames.len() * 8]).map_err(|e| {
            EngineError::InvalidConfig(format!(
                "failed to write WAV samples to `{}`: {e}",
                path.display()
            ))
        })
    }

    fn create_unique_wav_file(output_dir: &Path) -> Result<(PathBuf, File), EngineError> {
        let stem = format_timestamp_stem(SystemTime::now());
        for idx in 0u32..10_000 {
            let name = if idx == 0 {
                format!("{stem}.wav")
            } else {
                format!("{stem}-{idx}.wav")
            };
            let candidate = output_dir.join(name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => return Ok((candidate, file)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(EngineError::InvalidConfig(format!(
                        "failed to create recording file `{}`: {e}",
                        candidate.display()
                    )));
                }
            }
        }
        Err(EngineError::InvalidConfig(
            "failed to allocate unique recording filename".to_string(),
        ))
    }

    fn format_timestamp_stem(now: SystemTime) -> String {
        let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        let hour = rem / 3_600;
        let min = (rem % 3_600) / 60;
        let sec = rem % 60;
        let (year, month, day) = civil_from_days(days);
        format!("voxid-rec-{year:04}{month:02}{day:02}-{hour:02}{min:02}{sec:02}")
    }

    /// Howard Hinnant's `civil_from_days` algorithm (UTC date from Unix days).
    fn civil_from_days(z: i64) -> (i64, u32, u32) {
        let z = z + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = (yoe as i64) + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = y + i64::from(m <= 2);
        (year, m as u32, d as u32)
    }
}

#[cfg(feature = "fs")]
pub use fs_writer::{RecordingSummary, RecordingWriter};
