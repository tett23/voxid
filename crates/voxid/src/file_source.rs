//! Pre-decoded file audio sources (Loop BGM and One-Shot SFX) and
//! zero-allocation playback state machine (ADR 0015).

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::backend::SAMPLE_RATE_HZ;
use crate::config::{
    BGM_FADE_SECONDS_MIN, BgmDeckConfig, BgmTransitionMode, DEFAULT_BGM_FADE_SECONDS,
    DEFAULT_SE_QUEUE_CAPACITY, MAX_SE_QUEUE_CAPACITY,
};
use crate::engine::{BgmPlaybackPhase, EngineError};
use crate::mixer::StereoFrame;

/// Supported audio file extensions (lowercase, without leading dot) for decode,
/// asset catalog scanning, and external file drop (ADR 0126).
pub const SUPPORTED_AUDIO_EXTENSIONS: &[&str] = &["wav", "flac", "mp3", "ogg", "m4a", "aac"];

/// Returns `true` if `ext` (case-insensitive, with or without leading dot) is a supported audio format.
#[must_use]
pub fn is_supported_audio_extension(ext: &str) -> bool {
    let trimmed = ext.trim_start_matches('.');
    SUPPORTED_AUDIO_EXTENSIONS
        .iter()
        .any(|candidate| trimmed.eq_ignore_ascii_case(candidate))
}

/// Returns `true` if `path` has a supported audio file extension (ADR 0126).
#[must_use]
pub fn is_supported_audio_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(is_supported_audio_extension)
}

/// Supported audio container and codec formats (ADR 0126).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioFormat {
    Wav,
    Flac,
    Mp3,
    OggVorbis,
    M4a,
}

impl AudioFormat {
    /// Determines format from a file extension (case-insensitive, with or without leading dot).
    #[must_use]
    pub fn from_extension(ext: &str) -> Option<Self> {
        let ext = ext.trim_start_matches('.');
        if ext.eq_ignore_ascii_case("wav") {
            Some(Self::Wav)
        } else if ext.eq_ignore_ascii_case("flac") {
            Some(Self::Flac)
        } else if ext.eq_ignore_ascii_case("mp3") {
            Some(Self::Mp3)
        } else if ext.eq_ignore_ascii_case("ogg") {
            Some(Self::OggVorbis)
        } else if ext.eq_ignore_ascii_case("m4a") || ext.eq_ignore_ascii_case("aac") {
            Some(Self::M4a)
        } else {
            None
        }
    }

    /// Determines format from a file path's extension.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|e| e.to_str())
            .and_then(Self::from_extension)
    }

    /// Returns the canonical lowercase file extension without a leading dot.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
            Self::OggVorbis => "ogg",
            Self::M4a => "m4a",
        }
    }
}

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

    fn decode_bytes(
        &self,
        bytes: &[u8],
        format_hint: Option<AudioFormat>,
    ) -> Result<DecodedAudioClip, EngineError>;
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

    fn decode_bytes(
        &self,
        bytes: &[u8],
        format_hint: Option<AudioFormat>,
    ) -> Result<DecodedAudioClip, EngineError> {
        if let Some(fmt) = format_hint
            && fmt != AudioFormat::Wav
        {
            return Err(EngineError::InvalidConfig(format!(
                "WavFileDecoder only supports WAV, got {}",
                fmt.extension()
            )));
        }
        self.decode_bytes(bytes)
    }
}

/// Returns `true` if `bytes` is a valid RIFF WAVE container with a parseable `fmt ` chunk
/// and a `data` chunk containing less than one complete audio frame (e.g. 0 bytes) (ADR 0207).
///
/// Returns `false` for truncated headers, non-WAV bytes, or files containing at least 1 frame.
#[must_use]
pub fn is_zero_frame_wav_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return false;
    }

    let mut offset = 12usize;
    let mut fmt: Option<WavFmt> = None;
    let mut data_len: Option<usize> = None;

    while offset + 8 <= bytes.len() {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let Some(payload_start) = offset.checked_add(8) else {
            return false;
        };
        let Some(payload_end) = payload_start.checked_add(chunk_size) else {
            return false;
        };
        if payload_end > bytes.len() {
            return false;
        }

        if chunk_id == b"fmt " {
            let Ok(parsed) = parse_fmt_chunk(&bytes[payload_start..payload_end]) else {
                return false;
            };
            fmt = Some(parsed);
        } else if chunk_id == b"data" {
            data_len = Some(chunk_size);
        }

        let Some(next_offset) = payload_end.checked_add(chunk_size & 1) else {
            return false;
        };
        offset = next_offset;
    }

    let (Some(fmt), Some(data_len)) = (fmt, data_len) else {
        return false;
    };
    let frame_bytes =
        usize::from(fmt.bits_per_sample / 8).saturating_mul(usize::from(fmt.channels));
    if frame_bytes == 0 {
        return false;
    }
    data_len < frame_bytes
}

/// Reads `path` and returns `true` when [`is_zero_frame_wav_bytes`] identifies it as a
/// 0-frame WAV file (ADR 0207). Returns `false` if reading fails.
#[cfg(feature = "fs")]
#[must_use]
pub fn is_zero_frame_wav_file(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| is_zero_frame_wav_bytes(&bytes))
}

/// Pure-Rust multi-format audio decoder backed by `symphonia` (ADR 0126).
///
/// Supports WAV, FLAC, MP3, Ogg Vorbis, and AAC/M4A across all targets including `wasm32`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SymphoniaAudioDecoder;

impl SymphoniaAudioDecoder {
    /// Decodes an in-memory audio byte slice into a 48 kHz stereo [`DecodedAudioClip`].
    pub fn decode_bytes(
        &self,
        bytes: &[u8],
        format_hint: Option<AudioFormat>,
    ) -> Result<DecodedAudioClip, EngineError> {
        if bytes.is_empty() {
            return Err(EngineError::InvalidConfig(
                "audio input is empty".to_string(),
            ));
        }
        if matches!(format_hint, None | Some(AudioFormat::Wav)) && is_zero_frame_wav_bytes(bytes) {
            return Err(EngineError::InvalidConfig(
                "audio file contains 0 frames of audio data".to_string(),
            ));
        }

        let cursor = std::io::Cursor::new(bytes.to_vec());
        let mss = MediaSourceStream::new(Box::new(cursor), Default::default());
        let mut hint = Hint::new();
        if let Some(fmt) = format_hint {
            hint.with_extension(fmt.extension());
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|e| {
                EngineError::InvalidConfig(format!("failed to probe audio format: {e}"))
            })?;

        let mut format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| {
                EngineError::InvalidConfig("no supported audio track found".to_string())
            })?;

        let track_id = track.id;
        let mut detected_rate = track.codec_params.sample_rate;
        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(|e| {
                EngineError::InvalidConfig(format!("failed to create audio decoder: {e}"))
            })?;

        let mut raw_stereo: Vec<StereoFrame> = Vec::new();
        loop {
            let packet = match format.next_packet() {
                Ok(packet) => packet,
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                Err(SymphoniaError::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(err) => {
                    return Err(EngineError::InvalidConfig(format!(
                        "audio demux error: {err}"
                    )));
                }
            };

            if packet.track_id() != track_id {
                continue;
            }

            match decoder.decode(&packet) {
                Ok(audio_buf) => {
                    let spec = *audio_buf.spec();
                    if detected_rate.is_none() && spec.rate > 0 {
                        detected_rate = Some(spec.rate);
                    }
                    let ch = spec.channels.count();
                    if ch == 0 {
                        return Err(EngineError::InvalidConfig(
                            "audio stream has 0 channels".to_string(),
                        ));
                    }
                    let mut sample_buf =
                        SampleBuffer::<f32>::new(audio_buf.capacity() as u64, spec);
                    sample_buf.copy_interleaved_ref(audio_buf);
                    let samples = sample_buf.samples();
                    raw_stereo.reserve(samples.len() / ch);
                    for frame in samples.chunks_exact(ch) {
                        let l = if frame[0].is_finite() { frame[0] } else { 0.0 };
                        let r = if ch == 1 {
                            l
                        } else if frame[1].is_finite() {
                            frame[1]
                        } else {
                            0.0
                        };
                        raw_stereo.push([l, r]);
                    }
                }
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                Err(SymphoniaError::DecodeError(msg)) => {
                    return Err(EngineError::InvalidConfig(format!(
                        "audio decode error: {msg}"
                    )));
                }
                Err(err) => {
                    return Err(EngineError::InvalidConfig(format!(
                        "audio decode error: {err}"
                    )));
                }
            }
        }

        if raw_stereo.is_empty() {
            return Err(EngineError::InvalidConfig(
                "audio file contains 0 frames of audio data".to_string(),
            ));
        }

        let src_rate = detected_rate.filter(|&r| r > 0).ok_or_else(|| {
            EngineError::InvalidConfig("audio stream has unknown or 0 Hz sample rate".to_string())
        })?;

        let resampled = if src_rate == SAMPLE_RATE_HZ {
            raw_stereo
        } else {
            resample_stereo_linear(&raw_stereo, src_rate, SAMPLE_RATE_HZ)
        };
        if resampled.is_empty() {
            return Err(EngineError::InvalidConfig(
                "audio file contains 0 frames of audio data".to_string(),
            ));
        }

        Ok(DecodedAudioClip {
            sample_rate_hz: SAMPLE_RATE_HZ,
            frames: Arc::from(resampled),
        })
    }
}

impl AudioFileDecoder for SymphoniaAudioDecoder {
    fn decode_stereo_48khz(&self, path: &Path) -> Result<DecodedAudioClip, EngineError> {
        #[cfg(feature = "fs")]
        {
            let bytes = std::fs::read(path).map_err(|e| {
                EngineError::InvalidConfig(format!(
                    "failed to read audio file `{}`: {e}",
                    path.display()
                ))
            })?;
            self.decode_bytes(&bytes, AudioFormat::from_path(path))
        }
        #[cfg(not(feature = "fs"))]
        {
            let _ = path;
            Err(EngineError::InvalidConfig(
                "filesystem audio decoding is unavailable without `fs` feature".to_string(),
            ))
        }
    }

    fn decode_bytes(
        &self,
        bytes: &[u8],
        format_hint: Option<AudioFormat>,
    ) -> Result<DecodedAudioClip, EngineError> {
        self.decode_bytes(bytes, format_hint)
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

    /// Returns `true` while the slot advances through audio data (root ADR 0238).
    #[must_use]
    pub fn is_audible(&self) -> bool {
        self.playing
            && self
                .clip
                .as_ref()
                .is_some_and(|clip| !clip.frames.is_empty())
    }

    /// Installs a loop clip without changing whether the slot plays, and returns the clip to drop
    /// off-thread. Reloading the audio already loaded keeps the playhead (ADR 0223).
    pub fn load_loop_clip(&mut self, clip: DecodedAudioClip) -> Option<DecodedAudioClip> {
        self.replace_clip_preserving_playback(FilePlaybackMode::Loop, clip)
    }

    pub(crate) fn replace_clip_preserving_playback(
        &mut self,
        mode: FilePlaybackMode,
        clip: DecodedAudioClip,
    ) -> Option<DecodedAudioClip> {
        let same_audio = self
            .clip
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(&current.frames, &clip.frames));
        if same_audio {
            return Some(clip);
        }
        let playing = self.playing;
        self.load_clip(mode, clip, playing)
    }

    /// Adds this slot's output onto `out` without allocating or locking. The sum stays finite.
    pub fn mix_into(&mut self, out: &mut [StereoFrame]) {
        for dst in out {
            let frame = self.next_frame();
            dst[0] = sanitize_sample(dst[0] + frame[0]);
            dst[1] = sanitize_sample(dst[1] + frame[1]);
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

#[inline]
fn sanitize_sample(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

impl FilePlaybackSlot {
    /// Reads one stereo frame advancing the cursor, without allocating or locking.
    #[inline]
    fn next_frame(&mut self) -> StereoFrame {
        let Some(ref clip) = self.clip else {
            return [0.0, 0.0];
        };
        let frames = &clip.frames;
        if !self.playing || frames.is_empty() {
            return [0.0, 0.0];
        }
        let len = frames.len();
        if self.cursor >= len {
            match self.mode {
                FilePlaybackMode::Loop => self.cursor = 0,
                FilePlaybackMode::OneShot => {
                    self.playing = false;
                    self.cursor = 0;
                    return [0.0, 0.0];
                }
            }
        }
        let raw = frames[self.cursor];
        let frame = [sanitize_sample(raw[0]), sanitize_sample(raw[1])];
        self.cursor += 1;
        if self.cursor >= len {
            match self.mode {
                FilePlaybackMode::Loop => self.cursor = 0,
                FilePlaybackMode::OneShot => {
                    self.playing = false;
                    self.cursor = 0;
                }
            }
        }
        frame
    }
}

/// Dual-slot zero-allocation BGM deck with sample-accurate instant/fade transitions (ADR 0041).
#[derive(Debug, Clone)]
pub struct BgmDeckProcessor {
    sample_rate_hz: u32,
    default_fade_seconds: f32,
    active_track_idx: Option<usize>,
    next_track_idx: Option<usize>,
    current: FilePlaybackSlot,
    next: FilePlaybackSlot,
    fade_remaining_samples: usize,
    fade_total_samples: usize,
    /// Volumes `[current, next]` at which a fade-out started; `None` unless one is running.
    /// `next` then holds the outgoing track of the cross-fade that the stop interrupted.
    fade_out_from: Option<[f32; 2]>,
    /// Volume of `current` at which the running cross-fade started; below `1.0` when the switch
    /// interrupted a fade-out.
    cross_fade_from: f32,
    track_clips: Vec<Option<DecodedAudioClip>>,
}

impl BgmDeckProcessor {
    /// Preallocates track slots for `num_tracks` candidate BGM tracks.
    #[must_use]
    pub fn new(sample_rate_hz: u32, num_tracks: usize) -> Self {
        Self {
            sample_rate_hz: sample_rate_hz.max(1),
            default_fade_seconds: DEFAULT_BGM_FADE_SECONDS,
            active_track_idx: None,
            next_track_idx: None,
            current: FilePlaybackSlot::default(),
            next: FilePlaybackSlot::default(),
            fade_remaining_samples: 0,
            fade_total_samples: 0,
            fade_out_from: None,
            cross_fade_from: 1.0,
            track_clips: vec![None; num_tracks],
        }
    }

    /// Installs a pre-decoded clip for `track_idx` off or on the audio thread (preallocated).
    /// Returns any replaced clip so the caller can drop it off the audio thread.
    pub fn load_track_clip(
        &mut self,
        track_idx: usize,
        clip: DecodedAudioClip,
    ) -> Option<DecodedAudioClip> {
        let Some(slot) = self.track_clips.get_mut(track_idx) else {
            return Some(clip);
        };
        let prev = slot.replace(clip.clone());
        if self.active_track_idx == Some(track_idx) && self.current.clip.is_none() {
            self.current.clip = Some(clip);
        }
        prev
    }

    /// Takes over the playback state of `previous` after the track list changed. `new_index` maps
    /// an old track index to its new one, or `None` when the track is gone, which stops it
    /// (ADR 0223). `self` must be new, so that moving the clips frees nothing: the audio thread
    /// calls this (root ADR 0252).
    pub fn take_over_playback(
        &mut self,
        previous: &mut Self,
        new_index: impl Fn(usize) -> Option<usize>,
    ) {
        let active = previous.active_track_idx.and_then(&new_index);
        let next = previous.next_track_idx.and_then(&new_index);
        if active.is_none() && next.is_none() {
            return;
        }
        // Without the incoming track a cross-fade has no destination, so it ends as a fade-out.
        self.fade_out_from = previous.fade_out_from.or_else(|| {
            (previous.fade_remaining_samples > 0 && next.is_none())
                .then_some([previous.cross_fade_from, 0.0])
        });
        self.cross_fade_from = previous.cross_fade_from;
        self.fade_remaining_samples = previous.fade_remaining_samples;
        self.fade_total_samples = previous.fade_total_samples;
        self.active_track_idx = active;
        self.next_track_idx = next;
        if active.is_some() {
            self.current = std::mem::take(&mut previous.current);
        }
        if next.is_some() {
            self.next = std::mem::take(&mut previous.next);
        }
        for (old_index, clip) in previous.track_clips.iter_mut().enumerate() {
            if let Some(slot) = new_index(old_index).and_then(|i| self.track_clips.get_mut(i)) {
                *slot = clip.take();
            }
        }
    }

    /// Returns the currently active track index, if any.
    #[must_use]
    pub const fn active_track_idx(&self) -> Option<usize> {
        self.active_track_idx
    }

    /// Tracks that play or fade, the outgoing one first.
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    pub(crate) const fn track_indices(&self) -> [Option<usize>; 2] {
        [self.active_track_idx, self.next_track_idx]
    }

    /// Returns `true` when audio is currently playing or fading out.
    #[must_use]
    pub const fn is_playing(&self) -> bool {
        self.current.playing || self.next.playing || self.fade_remaining_samples > 0
    }

    /// Returns the audible phase and the track it refers to; the track is `None` exactly when
    /// stopped. A cross-fade already reports its destination (root ADR 0238).
    #[must_use]
    pub fn playback_state(&self) -> (BgmPlaybackPhase, Option<usize>) {
        let fading = self.fade_remaining_samples > 0;
        let (phase, track) = if fading && self.fade_out_from.is_some() {
            // Only the outgoing track is left when the other one was removed during the fade-out.
            let track = self.active_track_idx.or(self.next_track_idx);
            (BgmPlaybackPhase::FadingOut, track)
        } else if fading && self.next.is_audible() {
            (BgmPlaybackPhase::Playing, self.next_track_idx)
        } else if self.current.is_audible() {
            (BgmPlaybackPhase::Playing, self.active_track_idx)
        } else {
            (BgmPlaybackPhase::Stopped, None)
        };
        match track {
            Some(_) => (phase, track),
            None => (BgmPlaybackPhase::Stopped, None),
        }
    }

    /// Returns `true` when a sample-accurate fade transition is in progress.
    #[must_use]
    pub const fn is_fading(&self) -> bool {
        self.fade_remaining_samples > 0
    }

    /// Returns the default fade duration in seconds (clamped to `[0.1, 10.0]`).
    #[must_use]
    pub const fn default_fade_seconds(&self) -> f32 {
        self.default_fade_seconds
    }

    /// Sets the default fade duration in seconds, clamped to `[0.1, 10.0]`.
    pub fn set_default_fade_seconds(&mut self, seconds: f32) {
        self.default_fade_seconds = BgmDeckConfig::clamp_fade_seconds(seconds);
    }

    fn fade_samples(&self, fade_seconds: f32) -> usize {
        let clamped = BgmDeckConfig::clamp_fade_seconds(fade_seconds);
        let samples = (clamped * self.sample_rate_hz as f32).round() as usize;
        let min_samples =
            ((BGM_FADE_SECONDS_MIN * self.sample_rate_hz as f32).round() as usize).max(1);
        samples.max(min_samples)
    }

    fn return_next_to_table(&mut self) {
        if let Some(idx) = self.next_track_idx.take()
            && let Some(clip) = self.next.clip.take()
            && let Some(slot) = self.track_clips.get_mut(idx)
            && slot.is_none()
        {
            *slot = Some(clip);
        }
        self.next.stop();
        self.next.clip = None;
    }

    fn return_current_to_table(&mut self) {
        if let Some(idx) = self.active_track_idx.take()
            && let Some(clip) = self.current.clip.take()
            && let Some(slot) = self.track_clips.get_mut(idx)
            && slot.is_none()
        {
            *slot = Some(clip);
        }
        self.current.stop();
        self.current.clip = None;
    }

    /// Starts or resumes playback on `track_idx` (or current track when `None`).
    pub fn play(&mut self, track_idx: Option<usize>, mode: BgmTransitionMode, fade_seconds: f32) {
        if let Some(idx) = track_idx {
            self.switch(idx, mode, fade_seconds);
            return;
        }
        if self.current.clip.is_none()
            && let Some(idx) = self.active_track_idx
            && let Some(clip) = self.track_clips.get(idx).and_then(Clone::clone)
        {
            self.current.clip = Some(clip);
            self.current.mode = FilePlaybackMode::Loop;
        }
        if self.current.clip.is_some() {
            self.current.mode = FilePlaybackMode::Loop;
            self.current.playing = true;
            if self.fade_out_from.take().is_some() {
                self.return_next_to_table();
            }
            self.fade_remaining_samples = 0;
        }
    }

    /// Switches to `track_idx` using `Instant` or `Fade` transition without allocating.
    pub fn switch(&mut self, track_idx: usize, mode: BgmTransitionMode, fade_seconds: f32) {
        let Some(new_clip) = self.track_clips.get(track_idx).and_then(Clone::clone) else {
            return;
        };
        match mode {
            BgmTransitionMode::Instant => {
                self.return_next_to_table();
                self.return_current_to_table();
                self.current.mode = FilePlaybackMode::Loop;
                self.current.clip = Some(new_clip);
                self.current.cursor = 0;
                self.current.playing = true;
                self.active_track_idx = Some(track_idx);
                self.fade_remaining_samples = 0;
                self.fade_total_samples = 0;
                self.fade_out_from = None;
            }
            BgmTransitionMode::Fade => {
                // A track that is fading out goes on from the volume it has now.
                self.cross_fade_from = if self.fade_out_from.is_some() {
                    self.gains()[0]
                } else {
                    1.0
                };
                self.return_next_to_table();
                let total = self.fade_samples(fade_seconds);
                self.next.mode = FilePlaybackMode::Loop;
                self.next.clip = Some(new_clip);
                self.next.cursor = 0;
                self.next.playing = true;
                self.next_track_idx = Some(track_idx);
                self.fade_total_samples = total;
                self.fade_remaining_samples = total;
                self.fade_out_from = None;
            }
        }
    }

    /// Volumes of `[current, next]` for the next sample.
    #[inline]
    fn gains(&self) -> [f32; 2] {
        if self.fade_remaining_samples == 0 || self.fade_total_samples == 0 {
            return [1.0, 0.0];
        }
        let total = self.fade_total_samples as f32;
        let remaining = self.fade_remaining_samples as f32;
        let t = (1.0 - (remaining / total)).clamp(0.0, 1.0);
        let g_out = 1.0 - t;
        match self.fade_out_from {
            Some([current, next]) => [current * g_out, next * g_out],
            None => [self.cross_fade_from * g_out, t],
        }
    }

    /// Stops playback immediately (`Instant`) or via sample-accurate fade-out (`Fade`), which
    /// starts from the volume heard now even in the middle of another fade.
    pub fn stop(&mut self, mode: BgmTransitionMode, fade_seconds: f32) {
        match mode {
            BgmTransitionMode::Instant => self.finish_stop(),
            BgmTransitionMode::Fade => {
                let mut from = self.gains();
                if self.fade_out_from.is_none() {
                    if from[1] > 0.0 && self.next.is_audible() {
                        // The destination of the cross-fade is the deck's track from here on.
                        std::mem::swap(&mut self.current, &mut self.next);
                        std::mem::swap(&mut self.active_track_idx, &mut self.next_track_idx);
                        from.reverse();
                    }
                    if from[1] == 0.0 || !self.next.is_audible() {
                        self.return_next_to_table();
                    }
                }
                if self.current.playing || self.next.playing {
                    let total = self.fade_samples(fade_seconds);
                    self.fade_total_samples = total;
                    self.fade_remaining_samples = total;
                    self.fade_out_from = Some(from);
                } else {
                    self.finish_stop();
                }
            }
        }
    }

    fn finish_stop(&mut self) {
        self.return_next_to_table();
        self.current.stop();
        self.fade_remaining_samples = 0;
        self.fade_total_samples = 0;
        self.fade_out_from = None;
    }

    /// Renders `out.len()` stereo frames without allocating, locking, or emitting non-finite floats.
    pub fn fill_block(&mut self, out: &mut [StereoFrame]) {
        for dst in out.iter_mut() {
            if self.fade_remaining_samples > 0 && self.fade_total_samples > 0 {
                let [g_cur, g_nxt] = self.gains();
                let cur = self.current.next_frame();
                let nxt = self.next.next_frame();
                *dst = [
                    sanitize_sample(cur[0] * g_cur + nxt[0] * g_nxt),
                    sanitize_sample(cur[1] * g_cur + nxt[1] * g_nxt),
                ];
                self.fade_remaining_samples -= 1;
                if self.fade_remaining_samples == 0 {
                    if self.fade_out_from.is_some() {
                        self.finish_stop();
                    } else {
                        self.return_current_to_table();
                        std::mem::swap(&mut self.current, &mut self.next);
                        self.active_track_idx = self.next_track_idx.take();
                    }
                }
            } else {
                *dst = self.current.next_frame();
            }
        }
    }
}

/// Error returned when an SE FIFO queue has reached its fixed capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeQueueFullError;

/// Fixed-capacity, zero-allocation FIFO sound-effect queue (ADR 0041).
/// Plays at most 1 clip at a time and automatically advances on clip completion.
#[derive(Debug, Clone)]
pub struct SeQueueSlot {
    capacity: usize,
    ring: [usize; MAX_SE_QUEUE_CAPACITY],
    head: usize,
    len: usize,
    active_clip_index: Option<usize>,
    active_cursor: usize,
}

impl Default for SeQueueSlot {
    fn default() -> Self {
        Self::new(DEFAULT_SE_QUEUE_CAPACITY)
    }
}

impl SeQueueSlot {
    /// Creates a preallocated FIFO SE queue bounded to `1..=MAX_SE_QUEUE_CAPACITY`.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.clamp(1, MAX_SE_QUEUE_CAPACITY),
            ring: [0; MAX_SE_QUEUE_CAPACITY],
            head: 0,
            len: 0,
            active_clip_index: None,
            active_cursor: 0,
        }
    }

    /// Returns the configured maximum number of queued waiting items.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the currently playing clip index, if any.
    #[must_use]
    pub const fn active_clip_index(&self) -> Option<usize> {
        self.active_clip_index
    }

    /// Returns `1` when an SE clip is actively playing, else `0`.
    #[must_use]
    pub const fn active_count(&self) -> usize {
        if self.active_clip_index.is_some() {
            1
        } else {
            0
        }
    }

    /// Returns the number of queued waiting SE items.
    #[must_use]
    pub const fn queued_count(&self) -> usize {
        self.len
    }

    /// Sounds that wait already stay when there are more of them.
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    pub(crate) fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity.clamp(1, MAX_SE_QUEUE_CAPACITY);
    }

    /// Enqueues a clip index without allocating; starts immediately if idle.
    pub fn enqueue(&mut self, clip_idx: usize) -> Result<(), SeQueueFullError> {
        if self.active_clip_index.is_none() {
            self.active_clip_index = Some(clip_idx);
            self.active_cursor = 0;
            return Ok(());
        }
        if self.len >= self.capacity {
            return Err(SeQueueFullError);
        }
        let tail = (self.head + self.len) % MAX_SE_QUEUE_CAPACITY;
        self.ring[tail] = clip_idx;
        self.len += 1;
        Ok(())
    }

    /// Clears all waiting items in the FIFO queue while letting the active clip finish.
    pub fn clear_queued(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    /// Stops the active clip and clears all waiting items.
    pub fn clear_all(&mut self) {
        self.clear_queued();
        self.active_clip_index = None;
        self.active_cursor = 0;
    }

    fn pop_next(&mut self) -> Option<usize> {
        if self.len == 0 {
            return None;
        }
        let item = self.ring[self.head];
        self.head = (self.head + 1) % MAX_SE_QUEUE_CAPACITY;
        self.len -= 1;
        Some(item)
    }

    /// Renders `out.len()` stereo frames from the active SE and advances FIFO items seamlessly.
    pub fn fill_block(&mut self, out: &mut [StereoFrame], clip_table: &[Option<DecodedAudioClip>]) {
        for dst in out.iter_mut() {
            loop {
                let Some(idx) = self.active_clip_index else {
                    *dst = [0.0, 0.0];
                    break;
                };
                let Some(clip) = clip_table.get(idx).and_then(|c| c.as_ref()) else {
                    self.active_clip_index = self.pop_next();
                    self.active_cursor = 0;
                    continue;
                };
                let frames = &clip.frames;
                if self.active_cursor < frames.len() {
                    let raw = frames[self.active_cursor];
                    *dst = [sanitize_sample(raw[0]), sanitize_sample(raw[1])];
                    self.active_cursor += 1;
                    if self.active_cursor >= frames.len() {
                        self.active_clip_index = self.pop_next();
                        self.active_cursor = 0;
                    }
                    break;
                }
                self.active_clip_index = self.pop_next();
                self.active_cursor = 0;
            }
        }
    }
}
