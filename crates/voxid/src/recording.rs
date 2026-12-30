//! Lock-free SPSC audio recording ring buffer and background WAV writer (ADR 0026),
//! with periodic header updates and header repair (root ADR 0233), and waveform buckets of
//! the written samples (root ADR 0237). Long recordings roll over to a new WAV
//! before reaching 4 GiB (root ADR 0270).

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::backend::SAMPLE_RATE_HZ;
use crate::mixer::{BusId, InputId, StereoFrame};

/// Default preallocated SPSC ring capacity: 4 seconds at 48 kHz.
pub const DEFAULT_RECORDING_RING_FRAMES: usize = 192_000;

/// Capacity of the waveform ring of one recording: holds the 2,000 buckets of a full
/// [`DEFAULT_RECORDING_RING_FRAMES`] ring (root ADR 0237).
pub const RECORDING_WAVEFORM_RING_BUCKETS: usize = 2_048;

/// Standard RIFF WAVE header size in bytes.
pub const WAV_HEADER_SIZE: usize = 44;

/// RIFF WAVE format tag for 32-bit IEEE floating-point PCM.
pub const WAV_FORMAT_IEEE_FLOAT: u16 = 3;

/// Bytes of one 32-bit float stereo frame.
const BYTES_PER_FRAME: u64 = 8;

/// Largest `data` length that the 44-byte header can describe (a multiple of 8).
pub const MAX_WAV_DATA_BYTES: u32 = 4_294_967_256;

/// Frames written between two header updates of a running recording (1 second).
pub const HEADER_UPDATE_INTERVAL_FRAMES: u64 = 48_000;

/// Frames written between two storage syncs of a running recording (10 seconds).
pub const SYNC_INTERVAL_FRAMES: u64 = 480_000;

/// A periodic sync taking at least this long disables further periodic syncs.
pub const SLOW_SYNC_THRESHOLD: Duration = Duration::from_secs(1);

/// Returns the `data` chunk size of `frames` stereo frames, capped at [`MAX_WAV_DATA_BYTES`].
#[must_use]
pub fn wav_data_bytes_for_frames(frames: u64) -> u32 {
    u32::try_from(frames.saturating_mul(BYTES_PER_FRAME))
        .map_or(MAX_WAV_DATA_BYTES, |bytes| bytes.min(MAX_WAV_DATA_BYTES))
}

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
    use std::io::{self, Seek, SeekFrom, Write};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use crate::backend::SAMPLE_RATE_HZ;
    use crate::engine::{Bs1770MeteringTap, EngineError, MeteringTap};
    use crate::mixer::StereoFrame;
    use crate::telemetry::{RECORDING_CHANNEL_ID, WaveformProducer};

    use super::{
        BYTES_PER_FRAME, HEADER_UPDATE_INTERVAL_FRAMES, RecordingConsumer, SLOW_SYNC_THRESHOLD,
        SYNC_INTERVAL_FRAMES, WAV_HEADER_SIZE, wav_data_bytes_for_frames, write_wav_header_bytes,
    };

    const WRITER_CHUNK_FRAMES: usize = 4096;
    /// Complete stereo frames that fit in a WAV strictly smaller than 4 GiB.
    const MAX_RECORDING_SEGMENT_FRAMES: u64 =
        ((1_u64 << 32) - 1 - WAV_HEADER_SIZE as u64) / BYTES_PER_FRAME;

    /// Summary returned after stopping a [`RecordingWriter`].
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RecordingSummary {
        /// The first WAV path, which identifies the recording session.
        pub path: PathBuf,
        /// The most recently written WAV path.
        pub last_path: PathBuf,
        pub frames_written: u64,
        pub dropped_frames: u64,
        /// Periodic header updates and syncs that failed while recording (root ADR 0233).
        pub checkpoint_failures: u64,
    }

    /// Destination of the recorded bytes. Unit tests replace it to log operations and
    /// inject failures.
    trait RecordingSink: Write + Seek {
        fn sync_data(&mut self) -> io::Result<()>;
        fn sync_all(&mut self) -> io::Result<()>;
    }

    impl RecordingSink for File {
        fn sync_data(&mut self) -> io::Result<()> {
            File::sync_data(self)
        }

        fn sync_all(&mut self) -> io::Result<()> {
            File::sync_all(self)
        }
    }

    /// Why a header update did not complete.
    enum HeaderUpdateError {
        /// The write position is back at the end of the samples; recording can go on.
        Recoverable(io::Error),
        /// The write position could not be restored; more samples would corrupt the file.
        PositionLost(io::Error),
    }

    /// Turns written samples into waveform buckets, dropping those that do not fit the ring.
    struct WaveformTap {
        meter: Bs1770MeteringTap,
        producer: WaveformProducer,
    }

    impl WaveformTap {
        fn new(producer: WaveformProducer) -> Self {
            Self {
                meter: Bs1770MeteringTap::new(1),
                producer,
            }
        }

        fn push(&mut self, frames: &[StereoFrame]) {
            self.meter.process_channel(
                0,
                RECORDING_CHANNEL_ID,
                frames,
                SAMPLE_RATE_HZ,
                &mut self.producer,
            );
        }
    }

    /// WAV byte stream that keeps the header in step with the written samples.
    struct WavStream<S> {
        sink: S,
        path: PathBuf,
        clock: Box<dyn Fn() -> Instant + Send>,
        byte_buf: Vec<u8>,
        frames_written: u64,
        /// Frames described by the last header that was written successfully.
        header_frames: u64,
        /// `frames_written` at the last header update attempt.
        last_update_frames: u64,
        /// `frames_written` at the last periodic sync attempt.
        last_sync_frames: u64,
        periodic_sync: bool,
        checkpoint_failures: u64,
        waveform: Option<WaveformTap>,
    }

    impl<S: RecordingSink> WavStream<S> {
        /// Wraps `sink`, which already holds the 44-byte header of an empty recording.
        fn new(
            sink: S,
            path: PathBuf,
            clock: Box<dyn Fn() -> Instant + Send>,
            waveform: Option<WaveformTap>,
        ) -> Self {
            Self {
                sink,
                path,
                clock,
                byte_buf: Vec::with_capacity(WRITER_CHUNK_FRAMES * BYTES_PER_FRAME as usize),
                frames_written: 0,
                header_frames: 0,
                last_update_frames: 0,
                last_sync_frames: 0,
                periodic_sync: true,
                checkpoint_failures: 0,
                waveform,
            }
        }

        fn error(&self, action: &str, err: &io::Error) -> EngineError {
            recording_file_error(action, &self.path, err)
        }

        /// Appends `frames` and updates the header when an interval has passed.
        fn write_frames(&mut self, frames: &[StereoFrame]) -> Result<(), EngineError> {
            self.byte_buf.clear();
            for [l, r] in frames {
                self.byte_buf.extend_from_slice(&l.to_le_bytes());
                self.byte_buf.extend_from_slice(&r.to_le_bytes());
            }
            if let Err(err) = self.sink.write_all(&self.byte_buf) {
                // Describe the frames that did reach the file; the sample error is the one to
                // report.
                let _ = self.write_header();
                return Err(self.error("write WAV samples to", &err));
            }
            self.frames_written = self.frames_written.saturating_add(frames.len() as u64);
            if let Some(waveform) = &mut self.waveform {
                waveform.push(frames);
            }
            if self.frames_written - self.last_update_frames >= HEADER_UPDATE_INTERVAL_FRAMES {
                self.update_header()?;
            }
            Ok(())
        }

        /// Syncs the file when an interval has passed. Call it while the ring is empty, so
        /// that the whole ring can absorb the audio arriving during the sync.
        fn sync_if_due(&mut self) -> Result<(), EngineError> {
            if !self.periodic_sync
                || self.frames_written - self.last_sync_frames < SYNC_INTERVAL_FRAMES
            {
                return Ok(());
            }
            self.last_sync_frames = self.frames_written;
            if self.header_frames != self.frames_written {
                self.update_header()?;
            }
            let started = (self.clock)();
            let result = self.sink.sync_data();
            if (self.clock)().saturating_duration_since(started) >= SLOW_SYNC_THRESHOLD {
                self.periodic_sync = false;
            }
            if let Err(err) = result {
                self.note_checkpoint_failure("sync", &err);
            }
            Ok(())
        }

        /// Writes the final sizes and syncs the file.
        fn finish(&mut self) -> Result<(), EngineError> {
            self.sink
                .seek(SeekFrom::Start(0))
                .map_err(|e| self.error("seek WAV header", &e))?;
            if let Err(err) = self.sink.write_all(&self.header()) {
                // A short write can leave the RIFF and data sizes inconsistent. Restore the
                // previous header if possible so the repair command can recognize the file.
                let previous =
                    write_wav_header_bytes(wav_data_bytes_for_frames(self.header_frames));
                let _ = self
                    .sink
                    .seek(SeekFrom::Start(0))
                    .and_then(|_| self.sink.write_all(&previous));
                return Err(self.error("patch WAV header", &err));
            }
            self.sink
                .sync_all()
                .map_err(|e| self.error("sync WAV file", &e))
        }

        fn header(&self) -> [u8; WAV_HEADER_SIZE] {
            write_wav_header_bytes(wav_data_bytes_for_frames(self.frames_written))
        }

        /// Periodic header update: a failure is counted unless the write position is lost.
        fn update_header(&mut self) -> Result<(), EngineError> {
            self.last_update_frames = self.frames_written;
            match self.write_header() {
                Ok(()) => Ok(()),
                Err(HeaderUpdateError::Recoverable(err)) => {
                    self.note_checkpoint_failure("update the WAV header of", &err);
                    Ok(())
                }
                Err(HeaderUpdateError::PositionLost(err)) => {
                    Err(self.error("return to the end of WAV samples in", &err))
                }
            }
        }

        /// Writes the header for `frames_written` and returns to the end of the samples.
        fn write_header(&mut self) -> Result<(), HeaderUpdateError> {
            let header = self.header();
            let written = self
                .sink
                .seek(SeekFrom::Start(0))
                .and_then(|_| self.sink.write_all(&header));
            if written.is_ok() {
                self.header_frames = self.frames_written;
            }
            let end = (WAV_HEADER_SIZE as u64)
                .saturating_add(self.frames_written.saturating_mul(BYTES_PER_FRAME));
            self.sink
                .seek(SeekFrom::Start(end))
                .map_err(HeaderUpdateError::PositionLost)?;
            written.map_err(HeaderUpdateError::Recoverable)
        }

        fn note_checkpoint_failure(&mut self, action: &str, err: &io::Error) {
            if self.checkpoint_failures == 0 {
                eprintln!(
                    "voxid: warning: {}; recording continues",
                    self.error(action, err)
                );
            }
            self.checkpoint_failures += 1;
        }
    }

    /// Session-wide state around the WAV stream that is currently open.
    struct RecordingSession<S> {
        /// Empty only while switching files or after a fatal rollover failure.
        stream: Option<WavStream<S>>,
        first_path: PathBuf,
        current_path: Arc<Mutex<PathBuf>>,
        create_part: fn(&Path) -> io::Result<S>,
        max_frames_per_part: u64,
        next_part: u64,
        finished_frames: u64,
    }

    impl<S: RecordingSink> RecordingSession<S> {
        fn new(
            stream: WavStream<S>,
            max_frames_per_part: u64,
            create_part: fn(&Path) -> io::Result<S>,
        ) -> Self {
            assert!((1..=MAX_RECORDING_SEGMENT_FRAMES).contains(&max_frames_per_part));
            let first_path = stream.path.clone();
            let current_path = Arc::new(Mutex::new(first_path.clone()));
            Self {
                stream: Some(stream),
                first_path,
                current_path,
                create_part,
                max_frames_per_part,
                next_part: 2,
                finished_frames: 0,
            }
        }

        fn stream_mut(&mut self) -> &mut WavStream<S> {
            self.stream.as_mut().expect("recording has an open WAV")
        }

        fn write_frames(&mut self, mut frames: &[StereoFrame]) -> Result<(), EngineError> {
            while !frames.is_empty() {
                if self.stream_mut().frames_written == self.max_frames_per_part {
                    self.roll_over()?;
                }
                let available = self.max_frames_per_part - self.stream_mut().frames_written;
                let len = frames.len().min(available as usize);
                let (part, remaining) = frames.split_at(len);
                self.stream_mut().write_frames(part)?;
                frames = remaining;
            }
            Ok(())
        }

        fn roll_over(&mut self) -> Result<(), EngineError> {
            let mut previous = self.stream.take().expect("recording has an open WAV");
            previous.finish()?;
            self.finished_frames += previous.frames_written;

            // Close the finalized file before opening the next. The meter moves with the
            // session, including the samples of the bucket that is still being accumulated.
            let WavStream {
                sink,
                clock,
                waveform,
                periodic_sync,
                checkpoint_failures,
                ..
            } = previous;
            drop(sink);

            let (path, file) = self.open_next_part()?;
            let mut next = WavStream::new(file, path.clone(), clock, waveform);
            // A slow sync disables subsequent periodic syncs for this session (ADR 0233).
            next.periodic_sync = periodic_sync;
            next.checkpoint_failures = checkpoint_failures;
            self.stream = Some(next);
            *self.current_path.lock().unwrap() = path;
            Ok(())
        }

        fn open_next_part(&mut self) -> Result<(PathBuf, S), EngineError> {
            let stem = self.first_path.file_stem().expect("initial WAV filename");
            loop {
                let mut name = stem.to_os_string();
                name.push(format!("-part-{:04}.wav", self.next_part));
                let path = self.first_path.with_file_name(name);
                self.next_part = self.next_part.checked_add(1).ok_or_else(|| {
                    EngineError::InvalidConfig(format!(
                        "failed to allocate the next recording part for `{}`",
                        self.first_path.display()
                    ))
                })?;
                match (self.create_part)(&path) {
                    Ok(mut file) => {
                        write_empty_wav_header(&mut file, &path)?;
                        return Ok((path, file));
                    }
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(err) => {
                        return Err(recording_file_error("create recording file", &path, &err));
                    }
                }
            }
        }

        fn finish(&mut self, dropped_frames: u64) -> Result<RecordingSummary, EngineError> {
            let stream = self.stream_mut();
            stream.finish()?;
            let last_path = stream.path.clone();
            let last_frames = stream.frames_written;
            let checkpoint_failures = stream.checkpoint_failures;
            Ok(RecordingSummary {
                path: self.first_path.clone(),
                last_path,
                frames_written: self.finished_frames + last_frames,
                dropped_frames,
                checkpoint_failures,
            })
        }
    }

    type WriterResult = (RecordingConsumer, Result<RecordingSummary, EngineError>);
    type RecoveredWriterResult = (
        RecordingConsumer,
        PathBuf,
        Result<RecordingSummary, EngineError>,
    );

    /// Background thread WAV writer draining a [`RecordingConsumer`].
    pub struct RecordingWriter {
        path: PathBuf,
        current_path: Arc<Mutex<PathBuf>>,
        stop_flag: Arc<AtomicBool>,
        handle: Option<JoinHandle<WriterResult>>,
    }

    impl RecordingWriter {
        /// Creates `output_dir`, opens a unique `voxid-rec-YYYYMMDD-HHMMSS.wav` file,
        /// writes the initial 44-byte 32-bit IEEE float WAV header, and spawns the
        /// background writer thread.
        pub fn start(consumer: RecordingConsumer, output_dir: &Path) -> Result<Self, EngineError> {
            Self::spawn(consumer, output_dir, None, MAX_RECORDING_SEGMENT_FRAMES)
        }

        /// Records like [`Self::start`] and also pushes a waveform bucket for every 96
        /// written frames to `waveform`, under [`RECORDING_CHANNEL_ID`] (root ADR 0237).
        /// Buckets that do not fit are dropped; writing never waits for the reader.
        pub fn start_with_waveform(
            consumer: RecordingConsumer,
            output_dir: &Path,
            waveform: WaveformProducer,
        ) -> Result<Self, EngineError> {
            Self::spawn(
                consumer,
                output_dir,
                Some(WaveformTap::new(waveform)),
                MAX_RECORDING_SEGMENT_FRAMES,
            )
        }

        #[cfg(test)]
        pub(crate) fn start_with_waveform_and_limit(
            consumer: RecordingConsumer,
            output_dir: &Path,
            waveform: WaveformProducer,
            max_frames_per_part: u64,
        ) -> Result<Self, EngineError> {
            Self::spawn(
                consumer,
                output_dir,
                Some(WaveformTap::new(waveform)),
                max_frames_per_part,
            )
        }

        fn spawn(
            mut consumer: RecordingConsumer,
            output_dir: &Path,
            waveform: Option<WaveformTap>,
            max_frames_per_part: u64,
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
            write_empty_wav_header(&mut file, &path)?;

            let mut session = RecordingSession::new(
                WavStream::new(file, path.clone(), Box::new(Instant::now), waveform),
                max_frames_per_part,
                open_new_recording_file,
            );
            let current_path = Arc::clone(&session.current_path);
            let stop_flag = Arc::new(AtomicBool::new(false));
            let stop_clone = Arc::clone(&stop_flag);

            let handle = thread::Builder::new()
                .name("voxid-rec-writer".to_string())
                .spawn(move || {
                    let result = writer_loop(&mut consumer, &mut session, &stop_clone);
                    (consumer, result)
                })
                .map_err(|e| {
                    EngineError::InvalidConfig(format!("failed to spawn recording writer: {e}"))
                })?;

            Ok(Self {
                path,
                current_path,
                stop_flag,
                handle: Some(handle),
            })
        }

        /// Returns the first WAV path, which stays stable across rollovers.
        #[must_use]
        pub fn path(&self) -> &Path {
            &self.path
        }

        /// Returns the path of the latest WAV file opened successfully.
        #[must_use]
        pub fn current_path(&self) -> PathBuf {
            self.current_path.lock().unwrap().clone()
        }

        /// Returns whether the writer thread has exited.
        #[must_use]
        pub fn is_finished(&self) -> bool {
            self.handle.as_ref().is_none_or(JoinHandle::is_finished)
        }

        /// Stops the writer, finalizes the last WAV, and returns the consumer and summary.
        pub fn stop(self) -> Result<(RecordingConsumer, RecordingSummary), EngineError> {
            let (consumer, _, summary) = self.stop_recovering_consumer()?;
            Ok((consumer, summary?))
        }

        /// Stops the writer and returns the consumer and latest path even if WAV writing failed.
        pub(crate) fn stop_recovering_consumer(
            mut self,
        ) -> Result<RecoveredWriterResult, EngineError> {
            self.stop_flag.store(true, Ordering::Release);
            let handle = self
                .handle
                .take()
                .ok_or_else(|| EngineError::InvalidConfig("writer already stopped".to_string()))?;
            let (consumer, summary) = handle.join().map_err(|_| {
                EngineError::InvalidConfig("recording writer thread panicked".to_string())
            })?;
            Ok((consumer, self.current_path(), summary))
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

    fn writer_loop<S: RecordingSink>(
        consumer: &mut RecordingConsumer,
        session: &mut RecordingSession<S>,
        stop_flag: &AtomicBool,
    ) -> Result<RecordingSummary, EngineError> {
        let mut frame_buf = vec![[0.0f32; 2]; WRITER_CHUNK_FRAMES];

        loop {
            let count = consumer.pop_chunk(&mut frame_buf);
            if count > 0 {
                session.write_frames(&frame_buf[..count])?;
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
                    session.write_frames(&frame_buf[..tail])?;
                }
                break;
            }

            session.stream_mut().sync_if_due()?;
            thread::sleep(Duration::from_millis(5));
        }

        session.finish(consumer.telemetry().dropped_frames())
    }

    fn open_new_recording_file(path: &Path) -> io::Result<File> {
        OpenOptions::new().write(true).create_new(true).open(path)
    }

    fn recording_file_error(action: &str, path: &Path, err: &io::Error) -> EngineError {
        EngineError::InvalidConfig(format!("failed to {action} `{}`: {err}", path.display()))
    }

    fn write_empty_wav_header(file: &mut impl Write, path: &Path) -> Result<(), EngineError> {
        file.write_all(&write_wav_header_bytes(0))
            .map_err(|err| recording_file_error("write WAV header to", path, &err))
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
            match open_new_recording_file(&candidate) {
                Ok(file) => return Ok((candidate, file)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(recording_file_error(
                        "create recording file",
                        &candidate,
                        &e,
                    ));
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

    #[cfg(test)]
    mod tests {
        use std::io::Cursor;
        use std::sync::atomic::AtomicU64;

        use super::super::{
            MAX_WAV_DATA_BYTES, RECORDING_WAVEFORM_RING_BUCKETS, RecordingProducer, RecordingRing,
        };
        use super::*;
        use crate::telemetry::{WaveformBucket, WaveformConsumer, WaveformRing};

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum Op {
            Samples,
            Header { frames: u64 },
            SyncData,
            SyncAll,
        }

        /// In-memory sink that logs every operation and fails on request.
        struct TestSink {
            file: Cursor<Vec<u8>>,
            ops: Vec<Op>,
            /// Called after each header or sample write with the current file contents.
            check: fn(&[u8]),
            header_writes_to_fail: u32,
            syncs_to_fail: u32,
            fail_sync_all: bool,
            fail_return_to_end: bool,
            /// File length at which sample writes start to fail.
            capacity: usize,
            /// Milliseconds added to `clock_ms` by each `sync_data`.
            sync_takes_ms: u64,
            clock_ms: Arc<AtomicU64>,
            on_sync: Box<dyn FnMut()>,
        }

        impl TestSink {
            fn new() -> Self {
                let mut file = Cursor::new(Vec::new());
                file.write_all(&write_wav_header_bytes(0)).unwrap();
                Self {
                    file,
                    ops: Vec::new(),
                    check: |_| {},
                    header_writes_to_fail: 0,
                    syncs_to_fail: 0,
                    fail_sync_all: false,
                    fail_return_to_end: false,
                    capacity: usize::MAX,
                    sync_takes_ms: 0,
                    clock_ms: Arc::new(AtomicU64::new(0)),
                    on_sync: Box::new(|| {}),
                }
            }

            fn bytes(&self) -> &[u8] {
                self.file.get_ref()
            }

            fn syncs(&self) -> usize {
                self.ops.iter().filter(|op| **op == Op::SyncData).count()
            }
        }

        impl Write for TestSink {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.file.position() == 0 {
                    assert_eq!(buf.len(), WAV_HEADER_SIZE, "whole header in one write");
                    if self.header_writes_to_fail > 0 {
                        self.header_writes_to_fail -= 1;
                        return Err(io::Error::other("injected header failure"));
                    }
                    self.ops.push(Op::Header {
                        frames: u64::from(header_sizes(buf).1) / 8,
                    });
                    self.file.write_all(buf)?;
                    (self.check)(self.bytes());
                    return Ok(buf.len());
                }
                assert_eq!(
                    self.file.position(),
                    self.bytes().len() as u64,
                    "samples must be appended"
                );
                let room = self.capacity.saturating_sub(self.bytes().len());
                if room == 0 {
                    return Err(io::Error::other("injected sample failure"));
                }
                let n = buf.len().min(room);
                self.file.write_all(&buf[..n])?;
                self.ops.push(Op::Samples);
                (self.check)(self.bytes());
                Ok(n)
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        impl Seek for TestSink {
            fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
                if self.fail_return_to_end && pos != SeekFrom::Start(0) {
                    return Err(io::Error::other("injected seek failure"));
                }
                self.file.seek(pos)
            }
        }

        impl RecordingSink for TestSink {
            fn sync_data(&mut self) -> io::Result<()> {
                self.ops.push(Op::SyncData);
                self.clock_ms
                    .fetch_add(self.sync_takes_ms, Ordering::Relaxed);
                (self.on_sync)();
                if self.syncs_to_fail > 0 {
                    self.syncs_to_fail -= 1;
                    return Err(io::Error::other("injected sync failure"));
                }
                Ok(())
            }

            fn sync_all(&mut self) -> io::Result<()> {
                self.ops.push(Op::SyncAll);
                if self.fail_sync_all {
                    return Err(io::Error::other("injected final sync failure"));
                }
                Ok(())
            }
        }

        /// Returns the `RIFF` and `data` sizes of a WAV file.
        fn header_sizes(bytes: &[u8]) -> (u32, u32) {
            let at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
            (at(4), at(40))
        }

        fn stream(sink: TestSink) -> WavStream<TestSink> {
            let base = Instant::now();
            let clock_ms = Arc::clone(&sink.clock_ms);
            WavStream::new(
                sink,
                PathBuf::from("test.wav"),
                Box::new(move || base + Duration::from_millis(clock_ms.load(Ordering::Relaxed))),
                None,
            )
        }

        fn single_file_session<S: RecordingSink>(stream: WavStream<S>) -> RecordingSession<S> {
            RecordingSession::new(stream, MAX_RECORDING_SEGMENT_FRAMES, |_| {
                panic!("single-file test must not roll over")
            })
        }

        fn ramp(frames: usize) -> Vec<StereoFrame> {
            (0..frames).map(|i| [i as f32, -(i as f32)]).collect()
        }

        fn sample_bytes(frames: &[StereoFrame]) -> Vec<u8> {
            frames
                .iter()
                .flatten()
                .flat_map(|sample| sample.to_le_bytes())
                .collect()
        }

        fn write_all_frames(stream: &mut WavStream<TestSink>, frames: &[StereoFrame]) {
            for chunk in frames.chunks(WRITER_CHUNK_FRAMES) {
                stream.write_frames(chunk).unwrap();
                assert!(stream.frames_written - stream.header_frames < 48_000);
            }
        }

        fn ring_with(frames: &[StereoFrame]) -> (RecordingProducer, RecordingConsumer) {
            let (mut producer, consumer, _) = RecordingRing::new(frames.len());
            assert_eq!(producer.push_frames(frames), frames.len());
            (producer, consumer)
        }

        struct TestDirectory(PathBuf);

        impl TestDirectory {
            fn new() -> Self {
                static SERIAL: AtomicU64 = AtomicU64::new(0);
                loop {
                    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
                    let path = std::env::temp_dir()
                        .join(format!("voxid-adr0270-{}-{serial}", std::process::id()));
                    match fs::create_dir(&path) {
                        Ok(()) => return Self(path),
                        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                        Err(err) => panic!("create test directory: {err}"),
                    }
                }
            }
        }

        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        fn disk_session(directory: &Path, limit: u64) -> RecordingSession<File> {
            let path = directory.join("test-1.wav");
            let mut file = open_new_recording_file(&path).unwrap();
            write_empty_wav_header(&mut file, &path).unwrap();
            RecordingSession::new(
                WavStream::new(file, path, Box::new(Instant::now), None),
                limit,
                open_new_recording_file,
            )
        }

        fn assert_wav_contents(path: &Path, samples: &[StereoFrame]) {
            use crate::file_source::WavFileDecoder;

            let bytes = fs::read(path).unwrap();
            let data = (samples.len() * 8) as u32;
            assert_eq!(bytes.len(), WAV_HEADER_SIZE + data as usize);
            assert_eq!(header_sizes(&bytes), (data + 36, data));
            assert_eq!(&bytes[WAV_HEADER_SIZE..], sample_bytes(samples));
            if !samples.is_empty() {
                let decoded = WavFileDecoder.decode_bytes(&bytes).unwrap();
                let expected: Vec<_> = samples
                    .iter()
                    .map(|frame| frame.map(|v| if v.is_finite() { v } else { 0.0 }))
                    .collect();
                assert_eq!(decoded.frames.as_ref(), expected);
            }
        }

        #[test]
        fn root_adr0270_i1_i2_i3_a1_rollover_boundary_and_collision() {
            const LIMIT: u64 = 5;
            let length = WAV_HEADER_SIZE as u64 + MAX_RECORDING_SEGMENT_FRAMES * BYTES_PER_FRAME;
            assert_eq!(MAX_RECORDING_SEGMENT_FRAMES, 536_870_906);
            assert_eq!(length, 4_294_967_292);
            assert!(length < 1_u64 << 32 && length + BYTES_PER_FRAME >= 1_u64 << 32);

            for frame_count in [0, 4, 5, 6, 16] {
                let dir = TestDirectory::new();
                let mut session = disk_session(&dir.0, LIMIT);
                session.stream_mut().checkpoint_failures = 1;
                let occupied = dir.0.join("test-1-part-0002.wav");
                fs::write(&occupied, b"existing recording").unwrap();
                let input = ramp(frame_count);
                let (mut producer, mut consumer) = ring_with(&input);
                if frame_count != 0 {
                    assert_eq!(producer.push_frames(&[[0.0; 2]; 2]), 0);
                }
                let summary =
                    writer_loop(&mut consumer, &mut session, &AtomicBool::new(true)).unwrap();

                assert_eq!(summary.frames_written, frame_count as u64);
                assert_eq!(summary.checkpoint_failures, 1);
                assert_eq!(summary.dropped_frames, if frame_count == 0 { 0 } else { 2 });
                assert_eq!(
                    summary.frames_written,
                    consumer.telemetry().recorded_frames()
                );
                assert_eq!(summary.path, dir.0.join("test-1.wav"));
                assert_eq!(fs::read(&occupied).unwrap(), b"existing recording");
                assert_wav_contents(&summary.path, &input[..frame_count.min(LIMIT as usize)]);
                let tail = &input[frame_count.min(LIMIT as usize)..];
                let mut last = summary.path.clone();
                for (index, part) in tail.chunks(LIMIT as usize).enumerate() {
                    last = dir.0.join(format!("test-1-part-{:04}.wav", index + 3));
                    assert_wav_contents(&last, part);
                }
                assert_eq!(summary.last_path, last);
                assert_eq!(
                    fs::read_dir(&dir.0).unwrap().count(),
                    2 + tail.len().div_ceil(LIMIT as usize)
                );
            }
        }

        #[test]
        fn root_adr0270_i4_a2_rollover_preserves_waveform_and_current_file_is_repairable() {
            use super::super::{WavRepairDiagnosis, diagnose_wav_header, repair_wav_header};

            let directory = TestDirectory::new();
            let mut session = disk_session(&directory.0, 143);
            let first = directory.0.join("test-1.wav");
            let second = directory.0.join("test-1-part-0002.wav");
            let input = signal(192);
            let (tx, rx) = WaveformRing::new(2);
            session.stream_mut().waveform = Some(WaveformTap::new(tx));
            session.write_frames(&input).unwrap();
            assert_eq!(*session.current_path.lock().unwrap(), second);
            assert_buckets_match_wav(
                &drain(rx),
                &[
                    write_wav_header_bytes((input.len() * 8) as u32).as_slice(),
                    &sample_bytes(&input),
                ]
                .concat(),
            );

            // Drop the current file without finalizing it, just as after a process crash.
            drop(session);
            assert_wav_contents(&first, &input[..143]);
            assert_eq!(
                diagnose_wav_header(&first).unwrap(),
                WavRepairDiagnosis::Intact
            );
            let diagnosis = WavRepairDiagnosis::Repairable {
                header_data_bytes: 0,
                actual_data_bytes: 49 * 8,
            };
            assert_eq!(diagnose_wav_header(&second).unwrap(), diagnosis);
            assert_eq!(repair_wav_header(&second).unwrap(), diagnosis);
            assert_wav_contents(&second, &input[143..]);
            assert_eq!(
                diagnose_wav_header(&second).unwrap(),
                WavRepairDiagnosis::Intact
            );
        }

        #[test]
        fn root_adr0270_i5_rollover_finalize_create_and_header_errors() {
            fn unexpected_create(_path: &Path) -> io::Result<TestSink> {
                panic!("must finish and sync before allocating another file");
            }
            fn fail_to_create(_path: &Path) -> io::Result<File> {
                Err(io::Error::other("injected create failure"))
            }
            fn fail_to_write_header(_path: &Path) -> io::Result<TestSink> {
                let mut sink = TestSink::new();
                sink.file.set_position(0);
                sink.header_writes_to_fail = 1;
                Ok(sink)
            }

            let input = signal(3);
            let mut sink = TestSink::new();
            sink.header_writes_to_fail = 1;
            let mut session = RecordingSession::new(stream(sink), 2, unexpected_create);
            let error = session.write_frames(&input).unwrap_err().to_string();
            assert!(error.contains("patch WAV header `test.wav`"), "{error}");
            assert!(error.contains("injected header failure"), "{error}");

            let mut sink = TestSink::new();
            sink.fail_sync_all = true;
            let mut session = RecordingSession::new(stream(sink), 2, unexpected_create);
            let error = session.write_frames(&input).unwrap_err().to_string();
            assert!(error.contains("sync WAV file `test.wav`"), "{error}");

            let dir = TestDirectory::new();
            let mut session = disk_session(&dir.0, 2);
            session.create_part = fail_to_create;
            let error = session.write_frames(&input).unwrap_err().to_string();
            assert!(error.contains("create recording file"), "{error}");
            assert!(error.contains("test-1-part-0002.wav"), "{error}");
            assert!(error.contains("injected create failure"), "{error}");
            assert_wav_contents(&dir.0.join("test-1.wav"), &input[..2]);
            assert_eq!(
                *session.current_path.lock().unwrap(),
                dir.0.join("test-1.wav")
            );

            let mut session =
                RecordingSession::new(stream(TestSink::new()), 2, fail_to_write_header);
            let error = session.write_frames(&input).unwrap_err().to_string();
            assert!(
                error.contains("write WAV header to `test-part-0002.wav`"),
                "{error}"
            );
            assert!(error.contains("injected header failure"), "{error}");
            assert_eq!(*session.current_path.lock().unwrap(), Path::new("test.wav"));
        }

        #[test]
        fn adr0233_i1_i2_i3_header_never_exceeds_written_data() {
            for (frames, in_header) in [(47_999, 0), (48_000, 48_000), (100_000, 98_304)] {
                let mut sink = TestSink::new();
                sink.check = |file| {
                    let (riff, data) = header_sizes(file);
                    assert!(data as usize <= file.len() - WAV_HEADER_SIZE);
                    assert_eq!(data % 8, 0);
                    assert_eq!(riff, data + 36);
                };
                let mut stream = stream(sink);
                write_all_frames(&mut stream, &ramp(frames));
                assert_eq!(
                    u64::from(header_sizes(stream.sink.bytes()).1) / 8,
                    in_header,
                    "{frames} frames"
                );
            }
        }

        #[test]
        fn adr0233_i1_i2_zero_frames_stop_keeps_an_empty_wav() {
            let (_producer, mut consumer, _) = RecordingRing::new(1);
            let path =
                std::env::temp_dir().join(format!("voxid-adr0233-zero-{}.wav", std::process::id()));
            let mut file = File::create(&path).unwrap();
            file.write_all(&write_wav_header_bytes(0)).unwrap();
            let stream = WavStream::new(file, path.clone(), Box::new(Instant::now), None);
            let mut session = single_file_session(stream);
            let summary = writer_loop(&mut consumer, &mut session, &AtomicBool::new(true)).unwrap();
            assert_eq!(summary.frames_written, 0);
            assert_eq!(fs::read(&path).unwrap(), write_wav_header_bytes(0));
            let _ = fs::remove_file(&path);
        }

        #[test]
        fn adr0233_i4_sync_follows_header() {
            let (_producer, mut consumer) = ring_with(&ramp(480_000));
            let stop = Arc::new(AtomicBool::new(false));
            let mut sink = TestSink::new();
            let stop_on_sync = Arc::clone(&stop);
            sink.on_sync = Box::new(move || stop_on_sync.store(true, Ordering::Release));
            let mut session = single_file_session(stream(sink));
            writer_loop(&mut consumer, &mut session, &stop).unwrap();

            let ops = &session.stream_mut().sink.ops;
            let sync = ops.iter().position(|op| *op == Op::SyncData).unwrap();
            let full = Op::Header { frames: 480_000 };
            assert_eq!(ops[sync - 2..=sync], [Op::Samples, full, Op::SyncData]);
            // Only the final header and `sync_all` of the stop follow.
            assert_eq!(ops[sync + 1..], [full, Op::SyncAll]);
        }

        #[test]
        fn adr0233_i5_checkpoint_failure_keeps_samples() {
            let input = ramp(600_000);
            let mut sink = TestSink::new();
            sink.header_writes_to_fail = 2;
            sink.syncs_to_fail = 1;
            let mut stream = stream(sink);
            for chunk in input.chunks(WRITER_CHUNK_FRAMES) {
                stream.write_frames(chunk).unwrap();
                stream.sync_if_due().unwrap();
            }
            stream.finish().unwrap();

            assert_eq!(stream.checkpoint_failures, 3);
            assert_eq!(stream.sink.syncs(), 1);
            let file = stream.sink.bytes();
            assert_eq!(header_sizes(file).1 as usize, input.len() * 8);
            assert!(file[WAV_HEADER_SIZE..] == sample_bytes(&input)[..]);
        }

        #[test]
        fn adr0233_i5_lost_write_position_ends_the_recording() {
            let input = ramp(100_000);
            let (_producer, mut consumer) = ring_with(&input);
            let mut sink = TestSink::new();
            sink.fail_return_to_end = true;
            let mut session = single_file_session(stream(sink));
            let err = writer_loop(&mut consumer, &mut session, &AtomicBool::new(true))
                .expect_err("recording must end with an error");
            assert!(err.to_string().contains("injected seek failure"), "{err}");
        }

        #[test]
        fn adr0233_i6_legacy_header_stops_at_the_size_limit() {
            let limit = u64::from(MAX_WAV_DATA_BYTES) / BYTES_PER_FRAME;
            assert_eq!(wav_data_bytes_for_frames(limit - 1), MAX_WAV_DATA_BYTES - 8);
            assert_eq!(wav_data_bytes_for_frames(limit), MAX_WAV_DATA_BYTES);
            assert_eq!(wav_data_bytes_for_frames(limit + 1), MAX_WAV_DATA_BYTES);
        }

        #[test]
        fn adr0233_i8_slow_sync_disables_periodic_sync() {
            for (sync_takes_ms, expected_syncs) in [(999, 2), (1_000, 1)] {
                let mut sink = TestSink::new();
                sink.sync_takes_ms = sync_takes_ms;
                let mut stream = stream(sink);
                for _ in 0..2 {
                    write_all_frames(&mut stream, &ramp(480_000));
                    stream.sync_if_due().unwrap();
                }
                assert_eq!(stream.sink.syncs(), expected_syncs, "{sync_takes_ms} ms");
                // Header updates go on either way.
                assert!(stream.frames_written - stream.header_frames < 48_000);
                assert_eq!(stream.checkpoint_failures, 0);
            }
        }

        #[test]
        fn adr0233_i1_i9_write_failure_finalizes_header() {
            let input = ramp(10_000);
            let mut sink = TestSink::new();
            // The next write stores 100 bytes and then fails.
            sink.capacity = WAV_HEADER_SIZE + input.len() * 8 + 100;
            let mut stream = stream(sink);
            write_all_frames(&mut stream, &input);
            let err = stream.write_frames(&ramp(4_096)).unwrap_err();
            assert!(err.to_string().contains("injected sample failure"), "{err}");

            let file = stream.sink.bytes();
            assert_eq!(header_sizes(file), (80_036, 80_000));
            assert!(file[WAV_HEADER_SIZE..][..80_000] == sample_bytes(&input)[..]);
        }

        /// Quiet varying samples with silent, tiny, and non-finite ones mixed in.
        fn signal(frames: usize) -> Vec<StereoFrame> {
            (0..frames)
                .map(|i| match i % 500 {
                    0..100 => [0.0, 0.0],
                    100 => [f32::NAN, 0.25],
                    101 => [1e-8, -1e-8],
                    n => [n as f32 / 1_000.0, -(n as f32) / 2_000.0],
                })
                .collect()
        }

        fn drain(mut consumer: WaveformConsumer) -> Vec<WaveformBucket> {
            let mut buckets = Vec::new();
            consumer.drain_into(|bucket| buckets.push(bucket));
            buckets
        }

        /// Asserts that `buckets` describe the complete 96-frame blocks of the WAV `file`.
        fn assert_buckets_match_wav(buckets: &[WaveformBucket], file: &[u8]) {
            let samples: Vec<f32> = file[WAV_HEADER_SIZE..]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .map(|x| if x.is_finite() { x } else { 0.0 })
                .collect();
            let blocks = samples.as_chunks::<{ 96 * 2 }>().0;
            assert_eq!(buckets.len(), blocks.len());
            for (k, (bucket, block)) in buckets.iter().zip(blocks).enumerate() {
                assert_eq!(bucket.channel_id, RECORDING_CHANNEL_ID);
                for (channel, peak, rms) in [
                    (0, bucket.peak_l_linear, bucket.rms_l_linear),
                    (1, bucket.peak_r_linear, bucket.rms_r_linear),
                ] {
                    let channel = || block.iter().skip(channel).step_by(2);
                    let expected_peak = channel().fold(0.0f32, |max, x| max.max(x.abs()));
                    let sum: f64 = channel().map(|x| f64::from(*x).powi(2)).sum();
                    let expected_rms = (sum / 96.0).sqrt() as f32;
                    assert!((peak - expected_peak).abs() <= 1e-6, "peak of bucket {k}");
                    assert!((rms - expected_rms).abs() <= 1e-6, "RMS of bucket {k}");
                }
            }
        }

        #[test]
        fn root_adr0237_i1_buckets_match_written_frames() {
            for (frames, expected) in [(0, 0), (95, 0), (96, 1), (97, 1), (4_097, 42)] {
                let (_producer, mut consumer) = ring_with(&signal(frames));
                let (tx, rx) = WaveformRing::new(RECORDING_WAVEFORM_RING_BUCKETS);
                let mut session = single_file_session(stream(TestSink::new()));
                session.stream_mut().waveform = Some(WaveformTap::new(tx));
                writer_loop(&mut consumer, &mut session, &AtomicBool::new(true)).unwrap();
                let buckets = drain(rx);
                assert_eq!(buckets.len(), expected, "{frames} frames");
                assert_buckets_match_wav(&buckets, session.stream_mut().sink.bytes());
            }

            // The bucket boundaries do not depend on how the samples were split into writes.
            let input = signal(5_000);
            let (tx, rx) = WaveformRing::new(RECORDING_WAVEFORM_RING_BUCKETS);
            let mut split = stream(TestSink::new());
            split.waveform = Some(WaveformTap::new(tx));
            for chunk in input.chunks(77) {
                split.write_frames(chunk).unwrap();
            }
            assert_buckets_match_wav(&drain(rx), split.sink.bytes());

            // A failed write adds no bucket, although a part of it reached the file.
            let (tx, rx) = WaveformRing::new(RECORDING_WAVEFORM_RING_BUCKETS);
            let mut sink = TestSink::new();
            sink.capacity = WAV_HEADER_SIZE + (960 + 200) * 8;
            let mut failing = stream(sink);
            failing.waveform = Some(WaveformTap::new(tx));
            failing.write_frames(&signal(960)).unwrap();
            failing.write_frames(&signal(960)).unwrap_err();
            let written = &failing.sink.bytes()[..WAV_HEADER_SIZE + 960 * 8];
            assert_buckets_match_wav(&drain(rx), written);
        }

        #[test]
        fn root_adr0237_i2_wav_bytes_do_not_depend_on_waveform() {
            let frames = (RECORDING_WAVEFORM_RING_BUCKETS + 1) * 96;
            let input = signal(frames);
            let record = |waveform: Option<WaveformProducer>| {
                let (_producer, mut consumer) = ring_with(&input);
                let mut session = single_file_session(stream(TestSink::new()));
                session.stream_mut().waveform = waveform.map(WaveformTap::new);
                writer_loop(&mut consumer, &mut session, &AtomicBool::new(true)).unwrap();
                session.stream.take().unwrap().sink.file.into_inner()
            };
            let without = record(None);
            assert_eq!(without.len(), WAV_HEADER_SIZE + frames * 8);

            let (tx, rx) = WaveformRing::new(RECORDING_WAVEFORM_RING_BUCKETS + 1);
            assert!(record(Some(tx)) == without);
            let all = drain(rx);
            assert_eq!(all.len(), RECORDING_WAVEFORM_RING_BUCKETS + 1);

            // One bucket more than the ring holds: the newest one is dropped.
            let (tx, rx) = WaveformRing::new(RECORDING_WAVEFORM_RING_BUCKETS);
            assert!(record(Some(tx)) == without);
            assert_eq!(drain(rx), all[..RECORDING_WAVEFORM_RING_BUCKETS]);
        }
    }
}

#[cfg(feature = "fs")]
pub use fs_writer::{RecordingSummary, RecordingWriter};

#[cfg(feature = "fs")]
mod repair;

#[cfg(feature = "fs")]
pub use repair::{
    WavRepairDiagnosis, diagnose_wav_header, is_active_recording_file, repair_wav_header,
};
