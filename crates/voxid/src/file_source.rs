//! Pre-decoded file audio sources (Loop BGM and One-Shot SFX) and
//! zero-allocation playback state machine (ADR 0015).

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::backend::SAMPLE_RATE_HZ;
use crate::engine::EngineError;
use crate::mixer::StereoFrame;

/// Default capacity of the SPSC queue returning replaced clips to the control thread.
pub const DEFAULT_FILE_RETURN_CAPACITY: usize = 64;

/// Pre-decoded 48 kHz stereo PCM audio clip held by an immutable `Arc` slice.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedAudioClip {
    pub sample_rate_hz: u32,
    pub frames: Arc<[StereoFrame]>,
}

/// Non-real-time audio file decoder producing 48 kHz stereo clips.
pub trait AudioFileDecoder: Send + Sync {
    fn decode_stereo_48khz(&self, path: &Path) -> Result<DecodedAudioClip, EngineError>;
}

/// Standard uncompressed RIFF WAVE decoder (16/24/32-bit PCM and 32-bit IEEE float).
#[derive(Debug, Clone, Copy, Default)]
pub struct WavFileDecoder;

impl WavFileDecoder {
    /// Decodes an in-memory RIFF WAVE byte slice into a 48 kHz stereo [`DecodedAudioClip`].
    pub fn decode_bytes(&self, bytes: &[u8]) -> Result<DecodedAudioClip, EngineError> {
        if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(EngineError::InvalidConfig(
                "invalid WAV header: expected RIFF/WAVE".to_string(),
            ));
        }

        let mut offset = 12usize;
        let mut fmt: Option<WavFmt> = None;
        let mut data_slice: Option<&[u8]> = None;

        while offset + 8 <= bytes.len() {
            let chunk_id = &bytes[offset..offset + 4];
            let chunk_size = u32::from_le_bytes(
                bytes[offset + 4..offset + 8]
                    .try_into()
                    .map_err(|_| EngineError::InvalidConfig("truncated WAV chunk".to_string()))?,
            ) as usize;
            let payload_start = offset + 8;
            let payload_end = payload_start.saturating_add(chunk_size);
            if payload_end > bytes.len() {
                return Err(EngineError::InvalidConfig(
                    "truncated WAV chunk payload".to_string(),
                ));
            }

            if chunk_id == b"fmt " {
                fmt = Some(parse_fmt_chunk(&bytes[payload_start..payload_end])?);
            } else if chunk_id == b"data" {
                data_slice = Some(&bytes[payload_start..payload_end]);
            }

            // RIFF chunks are word-aligned (padded to even byte count).
            offset = payload_end + (chunk_size & 1);
        }

        let fmt = fmt
            .ok_or_else(|| EngineError::InvalidConfig("WAV file missing fmt chunk".to_string()))?;
        let data = data_slice
            .ok_or_else(|| EngineError::InvalidConfig("WAV file missing data chunk".to_string()))?;

        let raw_stereo = decode_pcm_to_stereo(fmt, data)?;
        let resampled = if fmt.sample_rate_hz == SAMPLE_RATE_HZ {
            raw_stereo
        } else {
            resample_stereo_linear(&raw_stereo, fmt.sample_rate_hz, SAMPLE_RATE_HZ)
        };

        Ok(DecodedAudioClip {
            sample_rate_hz: SAMPLE_RATE_HZ,
            frames: Arc::from(resampled),
        })
    }
}

impl AudioFileDecoder for WavFileDecoder {
    fn decode_stereo_48khz(&self, path: &Path) -> Result<DecodedAudioClip, EngineError> {
        #[cfg(feature = "fs")]
        {
            let bytes = std::fs::read(path).map_err(|e| {
                EngineError::InvalidConfig(format!(
                    "failed to read WAV file `{}`: {e}",
                    path.display()
                ))
            })?;
            self.decode_bytes(&bytes)
        }
        #[cfg(not(feature = "fs"))]
        {
            let _ = path;
            Err(EngineError::InvalidConfig(
                "filesystem WAV decoding is unavailable without `fs` feature".to_string(),
            ))
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct WavFmt {
    format_tag: u16,
    channels: u16,
    sample_rate_hz: u32,
    bits_per_sample: u16,
}

fn parse_fmt_chunk(payload: &[u8]) -> Result<WavFmt, EngineError> {
    if payload.len() < 16 {
        return Err(EngineError::InvalidConfig(
            "WAV fmt chunk smaller than 16 bytes".to_string(),
        ));
    }
    let mut format_tag = u16::from_le_bytes([payload[0], payload[1]]);
    let channels = u16::from_le_bytes([payload[2], payload[3]]);
    let sample_rate_hz = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
    let bits_per_sample = u16::from_le_bytes([payload[14], payload[15]]);

    if format_tag == 0xFFFE {
        if payload.len() < 40 {
            return Err(EngineError::InvalidConfig(
                "WAVE_FORMAT_EXTENSIBLE fmt chunk truncated".to_string(),
            ));
        }
        format_tag = u16::from_le_bytes([payload[24], payload[25]]);
    }

    if channels == 0 {
        return Err(EngineError::InvalidConfig(
            "WAV file has 0 channels".to_string(),
        ));
    }
    if sample_rate_hz == 0 {
        return Err(EngineError::InvalidConfig(
            "WAV file has 0 Hz sample rate".to_string(),
        ));
    }
    match (format_tag, bits_per_sample) {
        (1, 16 | 24 | 32) | (3, 32) => {}
        _ => {
            return Err(EngineError::InvalidConfig(format!(
                "unsupported WAV format tag {format_tag} with {bits_per_sample} bits/sample"
            )));
        }
    }

    Ok(WavFmt {
        format_tag,
        channels,
        sample_rate_hz,
        bits_per_sample,
    })
}

fn decode_pcm_to_stereo(fmt: WavFmt, data: &[u8]) -> Result<Vec<StereoFrame>, EngineError> {
    let bytes_per_sample = usize::from(fmt.bits_per_sample / 8);
    let ch = usize::from(fmt.channels);
    let frame_bytes = bytes_per_sample * ch;
    if frame_bytes == 0 {
        return Err(EngineError::InvalidConfig(
            "invalid WAV frame size".to_string(),
        ));
    }
    let frame_count = data.len() / frame_bytes;
    let mut frames = Vec::with_capacity(frame_count);

    for f in 0..frame_count {
        let base = f * frame_bytes;
        let read_sample = |channel_idx: usize| -> f32 {
            let s_off = base + channel_idx * bytes_per_sample;
            let raw = match (fmt.format_tag, fmt.bits_per_sample) {
                (1, 16) => {
                    let v = i16::from_le_bytes([data[s_off], data[s_off + 1]]);
                    f32::from(v) / 32768.0
                }
                (1, 24) => {
                    let sign = if (data[s_off + 2] & 0x80) != 0 {
                        0xFF
                    } else {
                        0x00
                    };
                    let v =
                        i32::from_le_bytes([data[s_off], data[s_off + 1], data[s_off + 2], sign]);
                    (v as f32) / 8_388_608.0
                }
                (1, 32) => {
                    let v = i32::from_le_bytes([
                        data[s_off],
                        data[s_off + 1],
                        data[s_off + 2],
                        data[s_off + 3],
                    ]);
                    ((v as f64) / 2_147_483_648.0) as f32
                }
                (3, 32) => f32::from_le_bytes([
                    data[s_off],
                    data[s_off + 1],
                    data[s_off + 2],
                    data[s_off + 3],
                ]),
                _ => 0.0,
            };
            if raw.is_finite() { raw } else { 0.0 }
        };

        let l = read_sample(0);
        let r = if ch == 1 { l } else { read_sample(1) };
        frames.push([l, r]);
    }

    Ok(frames)
}

fn resample_stereo_linear(
    frames: &[StereoFrame],
    src_rate: u32,
    dst_rate: u32,
) -> Vec<StereoFrame> {
    if frames.is_empty() || src_rate == dst_rate {
        return frames.to_vec();
    }
    let ratio = f64::from(src_rate) / f64::from(dst_rate);
    let out_len = ((frames.len() as f64) / ratio).ceil().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);

    for i in 0..out_len {
        let pos = (i as f64) * ratio;
        let idx = (pos as usize).min(frames.len() - 1);
        let next_idx = (idx + 1).min(frames.len() - 1);
        let frac = (pos - (idx as f64)) as f32;
        let a = frames[idx];
        let b = frames[next_idx];
        let l = a[0] + (b[0] - a[0]) * frac;
        let r = a[1] + (b[1] - a[1]) * frac;
        out.push([
            if l.is_finite() { l } else { 0.0 },
            if r.is_finite() { r } else { 0.0 },
        ]);
    }
    out
}

/// Playback mode for a pre-decoded file audio source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePlaybackMode {
    Loop,
    OneShot,
}

/// Real-time playback state for one pre-decoded file audio slot.
#[derive(Debug, Clone)]
pub struct FilePlaybackSlot {
    pub mode: FilePlaybackMode,
    pub playing: bool,
    pub cursor: usize,
    pub clip: Option<DecodedAudioClip>,
}

impl Default for FilePlaybackSlot {
    fn default() -> Self {
        Self {
            mode: FilePlaybackMode::Loop,
            playing: false,
            cursor: 0,
            clip: None,
        }
    }
}

impl FilePlaybackSlot {
    /// Installs a new clip and returns the previous clip (if any) for off-thread drop.
    pub fn load_clip(
        &mut self,
        mode: FilePlaybackMode,
        clip: DecodedAudioClip,
        auto_play: bool,
    ) -> Option<DecodedAudioClip> {
        let prev = self.clip.replace(clip);
        self.mode = mode;
        self.cursor = 0;
        self.playing = match mode {
            FilePlaybackMode::Loop => auto_play,
            FilePlaybackMode::OneShot => auto_play,
        };
        prev
    }

    /// Triggers one-shot playback from frame index `0` (or restarts loop from `0`).
    pub fn trigger_one_shot(&mut self) {
        self.cursor = 0;
        if self.clip.is_some() {
            self.playing = true;
        }
    }

    /// Stops playback and rewinds cursor to `0`.
    pub fn stop(&mut self) {
        self.playing = false;
        self.cursor = 0;
    }

    /// Toggles loop playback state without reallocating.
    pub fn set_loop_playing(&mut self, playing: bool) {
        if self.mode == FilePlaybackMode::Loop && self.clip.is_some() {
            self.playing = playing;
            if !playing {
                self.cursor = 0;
            }
        }
    }

    /// Fills `out` with stereo frames without allocating or locking.
    pub fn fill_block(&mut self, out: &mut [StereoFrame]) {
        let Some(ref clip) = self.clip else {
            out.fill([0.0, 0.0]);
            return;
        };
        let frames = &clip.frames;
        if !self.playing || frames.is_empty() {
            out.fill([0.0, 0.0]);
            return;
        }

        let len = frames.len();
        match self.mode {
            FilePlaybackMode::Loop => {
                for dst in out.iter_mut() {
                    if self.cursor >= len {
                        self.cursor = 0;
                    }
                    *dst = frames[self.cursor];
                    self.cursor += 1;
                    if self.cursor >= len {
                        self.cursor = 0;
                    }
                }
            }
            FilePlaybackMode::OneShot => {
                for dst in out.iter_mut() {
                    if self.cursor < len {
                        *dst = frames[self.cursor];
                        self.cursor += 1;
                        if self.cursor >= len {
                            self.playing = false;
                        }
                    } else {
                        *dst = [0.0, 0.0];
                        self.playing = false;
                    }
                }
                if !self.playing {
                    self.cursor = 0;
                }
            }
        }
    }
}

/// Lock-free SPSC ring returning replaced [`DecodedAudioClip`]s to the control thread.
pub struct FileClipReturnQueue {
    buf: Vec<UnsafeCell<MaybeUninit<DecodedAudioClip>>>,
    capacity: usize,
    write_pos: AtomicUsize,
    read_pos: AtomicUsize,
}

// SAFETY: Single-producer (`FileClipReturnProducer`) writes while single-consumer
// (`FileClipReturnConsumer`) reads and drops on the control thread.
unsafe impl Send for FileClipReturnQueue {}
unsafe impl Sync for FileClipReturnQueue {}

impl FileClipReturnQueue {
    /// Creates a preallocated SPSC return queue returning `(producer, consumer)`.
    #[must_use]
    #[allow(clippy::new_ret_no_self)]
    pub fn new(capacity: usize) -> (FileClipReturnProducer, FileClipReturnConsumer) {
        let cap = capacity.max(8);
        let mut buf = Vec::with_capacity(cap);
        for _ in 0..cap {
            buf.push(UnsafeCell::new(MaybeUninit::uninit()));
        }
        let shared = Arc::new(Self {
            buf,
            capacity: cap,
            write_pos: AtomicUsize::new(0),
            read_pos: AtomicUsize::new(0),
        });
        (
            FileClipReturnProducer {
                inner: Arc::clone(&shared),
            },
            FileClipReturnConsumer { inner: shared },
        )
    }
}

impl Drop for FileClipReturnQueue {
    fn drop(&mut self) {
        let r = *self.read_pos.get_mut();
        let w = *self.write_pos.get_mut();
        for i in r..w {
            let idx = i % self.capacity;
            unsafe {
                (*self.buf[idx].get()).assume_init_drop();
            }
        }
    }
}

/// Audio-thread producer handle for [`FileClipReturnQueue`].
pub struct FileClipReturnProducer {
    inner: Arc<FileClipReturnQueue>,
}

impl FileClipReturnProducer {
    /// Pushes a replaced [`DecodedAudioClip`] for off-thread deallocation.
    pub fn push(&self, clip: DecodedAudioClip) -> Result<(), DecodedAudioClip> {
        let w = self.inner.write_pos.load(Ordering::Relaxed);
        let r = self.inner.read_pos.load(Ordering::Acquire);
        if w.wrapping_sub(r) >= self.inner.capacity {
            return Err(clip);
        }
        let idx = w % self.inner.capacity;
        unsafe {
            (*self.inner.buf[idx].get()).write(clip);
        }
        self.inner
            .write_pos
            .store(w.wrapping_add(1), Ordering::Release);
        Ok(())
    }
}

/// Control-thread consumer handle for [`FileClipReturnQueue`].
pub struct FileClipReturnConsumer {
    inner: Arc<FileClipReturnQueue>,
}

impl FileClipReturnConsumer {
    /// Pops and drops all returned clips on the control thread.
    pub fn drain_drop(&self) -> usize {
        let mut dropped = 0;
        let mut r = self.inner.read_pos.load(Ordering::Relaxed);
        let w = self.inner.write_pos.load(Ordering::Acquire);
        while r != w {
            let idx = r % self.inner.capacity;
            let _clip = unsafe { (*self.inner.buf[idx].get()).assume_init_read() };
            r = r.wrapping_add(1);
            dropped += 1;
        }
        if dropped > 0 {
            self.inner.read_pos.store(r, Ordering::Release);
        }
        dropped
    }
}
