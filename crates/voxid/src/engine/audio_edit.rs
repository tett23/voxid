//! Pure, OS-independent audio buffer editing and 32-bit IEEE float WAV encoding (ADR 0063).

use std::f32::consts::{FRAC_1_SQRT_2, PI};
use std::fmt;

use crate::config::{
    EQ_DEFAULT_SLOPE_DB_OCT, EqBandConfig, EqFilterType, MAX_EQ_BANDS, ParametricEqConfig,
};
use crate::engine::compiled_graph::{ParametricEqProcessor, sanitize_sample};
use crate::mixer::StereoFrame;
use crate::recording::{WAV_FORMAT_IEEE_FLOAT, WAV_HEADER_SIZE};

/// Default silence threshold in dBFS used by `detect_non_silent_range`.
pub const DEFAULT_SILENCE_THRESHOLD_DB: f32 = -48.0;

/// Default padding in frames (10 ms at 48 kHz) kept around non-silent audio.
pub const DEFAULT_SILENCE_PAD_FRAMES: usize = 480;

/// Closed-open frame range `[start, end)` within a stereo frame buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRange {
    pub start: usize,
    pub end: usize,
}

impl FrameRange {
    /// Clamps `start` and `end` to `total_frames` and swaps them if `start > end`.
    #[must_use]
    pub fn normalized(self, total_frames: usize) -> Self {
        let a = self.start.min(total_frames);
        let b = self.end.min(total_frames);
        if a <= b {
            Self { start: a, end: b }
        } else {
            Self { start: b, end: a }
        }
    }

    /// Returns `end.saturating_sub(start)`.
    #[must_use]
    pub const fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// Returns `true` when `start >= end`.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.start >= self.end
    }
}

/// Fade envelope shape for `apply_fade_in` and `apply_fade_out`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FadeCurve {
    Linear,
    SmoothCosine,
}

/// Built-in EQ presets tailored for foley recordings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoleyEqPreset {
    Flat,
    FoleyRumbleCut,
    VoicePresence,
    CrispFoley,
}

impl FoleyEqPreset {
    /// Converts the preset into a [`ParametricEqConfig`].
    #[must_use]
    pub fn to_config(self) -> ParametricEqConfig {
        match self {
            Self::Flat => ParametricEqConfig {
                bypass: false,
                bands: Vec::new(),
            },
            Self::FoleyRumbleCut => ParametricEqConfig {
                bypass: false,
                bands: vec![EqBandConfig {
                    enabled: true,
                    filter_type: EqFilterType::HighPass,
                    freq_hz: 100.0,
                    gain_db: 0.0,
                    q: FRAC_1_SQRT_2,
                    slope_db_oct: EQ_DEFAULT_SLOPE_DB_OCT,
                }],
            },
            Self::VoicePresence => ParametricEqConfig {
                bypass: false,
                bands: vec![
                    EqBandConfig {
                        enabled: true,
                        filter_type: EqFilterType::HighPass,
                        freq_hz: 100.0,
                        gain_db: 0.0,
                        q: FRAC_1_SQRT_2,
                        slope_db_oct: EQ_DEFAULT_SLOPE_DB_OCT,
                    },
                    EqBandConfig {
                        enabled: true,
                        filter_type: EqFilterType::Peaking,
                        freq_hz: 3200.0,
                        gain_db: 3.0,
                        q: 1.0,
                        slope_db_oct: EQ_DEFAULT_SLOPE_DB_OCT,
                    },
                ],
            },
            Self::CrispFoley => ParametricEqConfig {
                bypass: false,
                bands: vec![
                    EqBandConfig {
                        enabled: true,
                        filter_type: EqFilterType::HighPass,
                        freq_hz: 80.0,
                        gain_db: 0.0,
                        q: FRAC_1_SQRT_2,
                        slope_db_oct: EQ_DEFAULT_SLOPE_DB_OCT,
                    },
                    EqBandConfig {
                        enabled: true,
                        filter_type: EqFilterType::HighShelf,
                        freq_hz: 5000.0,
                        gain_db: 2.5,
                        q: FRAC_1_SQRT_2,
                        slope_db_oct: EQ_DEFAULT_SLOPE_DB_OCT,
                    },
                ],
            },
        }
    }
}

/// Aggregated L/R peak bin for a single horizontal display column.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveformDisplayColumn {
    pub start_frame: usize,
    pub end_frame: usize,
    pub peak_l: f32,
    pub peak_r: f32,
}

/// Errors returned by pure audio editing and WAV encoding operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioEditError {
    EmptyResult,
    InvalidSampleRate(u32),
    DataTooLarge(usize),
}

impl fmt::Display for AudioEditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyResult => write!(f, "audio edit produced an empty buffer"),
            Self::InvalidSampleRate(sr) => write!(f, "invalid sample rate: {sr} Hz"),
            Self::DataTooLarge(bytes) => {
                write!(f, "WAV data size ({bytes} bytes) exceeds 4 GiB RIFF limit")
            }
        }
    }
}

impl std::error::Error for AudioEditError {}

/// Keeps only frames in the normalized `[start, end)` range.
pub fn trim_to_range(
    frames: &[StereoFrame],
    range: FrameRange,
) -> Result<Vec<StereoFrame>, AudioEditError> {
    let r = range.normalized(frames.len());
    if r.is_empty() {
        return Err(AudioEditError::EmptyResult);
    }
    Ok(frames[r.start..r.end].to_vec())
}

/// Removes frames in the normalized `[start, end)` range and concatenates the remaining audio.
pub fn cut_range(
    frames: &[StereoFrame],
    range: FrameRange,
) -> Result<Vec<StereoFrame>, AudioEditError> {
    if frames.is_empty() {
        return Err(AudioEditError::EmptyResult);
    }
    let r = range.normalized(frames.len());
    let remaining = frames.len().saturating_sub(r.len());
    if remaining == 0 {
        return Err(AudioEditError::EmptyResult);
    }
    let mut out = Vec::with_capacity(remaining);
    out.extend_from_slice(&frames[..r.start]);
    out.extend_from_slice(&frames[r.end..]);
    Ok(out)
}

/// Scans from both ends for finite samples at or above `threshold_db` and pads by `pad_frames`.
#[must_use]
pub fn detect_non_silent_range(
    frames: &[StereoFrame],
    threshold_db: f32,
    pad_frames: usize,
) -> Option<FrameRange> {
    if frames.is_empty() {
        return None;
    }
    let threshold = if threshold_db.is_finite() {
        10.0_f32.powf(threshold_db / 20.0)
    } else {
        0.0
    };
    let is_active = |&[l, r]: &StereoFrame| {
        let al = l.is_finite().then(|| l.abs());
        let ar = r.is_finite().then(|| r.abs());
        match (al, ar) {
            (Some(a), Some(b)) => a.max(b) >= threshold,
            (Some(a), None) => a >= threshold,
            (None, Some(b)) => b >= threshold,
            (None, None) => false,
        }
    };
    let first = frames.iter().position(is_active)?;
    let last = frames.iter().rposition(is_active)?;
    let start = first.saturating_sub(pad_frames);
    let end = last
        .saturating_add(1)
        .saturating_add(pad_frames)
        .min(frames.len());
    Some(FrameRange { start, end })
}

fn fade_gain(curve: FadeCurve, t: f32) -> f32 {
    match curve {
        FadeCurve::Linear => t,
        FadeCurve::SmoothCosine => 0.5 * (1.0 - (PI * t).cos()),
    }
}

fn apply_fade_impl(
    frames: &[StereoFrame],
    range: FrameRange,
    curve: FadeCurve,
    fade_in: bool,
) -> Vec<StereoFrame> {
    let mut out = frames.to_vec();
    let r = range.normalized(out.len());
    let len = r.len();
    if len == 0 {
        return out;
    }
    for (i, frame) in out[r.start..r.end].iter_mut().enumerate() {
        let base_t = if len == 1 {
            0.0
        } else {
            i as f32 / (len - 1) as f32
        };
        let t = if fade_in { base_t } else { 1.0 - base_t };
        let gain = fade_gain(curve, t);
        frame[0] *= gain;
        frame[1] *= gain;
    }
    out
}

/// Applies a fade-in envelope over the normalized `range` without altering frames outside it.
#[must_use]
pub fn apply_fade_in(
    frames: &[StereoFrame],
    range: FrameRange,
    curve: FadeCurve,
) -> Vec<StereoFrame> {
    apply_fade_impl(frames, range, curve, true)
}

/// Applies a fade-out envelope over the normalized `range` without altering frames outside it.
#[must_use]
pub fn apply_fade_out(
    frames: &[StereoFrame],
    range: FrameRange,
    curve: FadeCurve,
) -> Vec<StereoFrame> {
    apply_fade_impl(frames, range, curve, false)
}

/// Applies `eq` offline across `frames`, sanitizing non-finite samples to `0.0`.
#[must_use]
pub fn apply_parametric_eq_offline(
    frames: &[StereoFrame],
    eq: &ParametricEqConfig,
    sample_rate_hz: u32,
) -> Vec<StereoFrame> {
    let has_active_band = !eq.bypass && eq.bands.iter().take(MAX_EQ_BANDS).any(|b| b.enabled);
    if !has_active_band {
        return frames
            .iter()
            .map(|&[l, r]| [sanitize_sample(l), sanitize_sample(r)])
            .collect();
    }
    let mut proc = ParametricEqProcessor::new(eq, sample_rate_hz);
    frames
        .iter()
        .map(|&frame| proc.process_frame(frame))
        .collect()
}

/// Aggregates `[view_start, view_end)` into at most `max_cols` L/R peak columns.
#[must_use]
pub fn compute_waveform_columns(
    frames: &[StereoFrame],
    view_start: usize,
    view_end: usize,
    max_cols: usize,
) -> Vec<WaveformDisplayColumn> {
    if frames.is_empty() || max_cols == 0 {
        return Vec::new();
    }
    let range = FrameRange {
        start: view_start,
        end: view_end,
    }
    .normalized(frames.len());
    let total = range.len();
    if total == 0 {
        return Vec::new();
    }
    let cols = total.min(max_cols);
    let mut out = Vec::with_capacity(cols);
    for col in 0..cols {
        let start_frame = range.start + (col * total) / cols;
        let end_frame = range.start + ((col + 1) * total) / cols;
        let mut peak_l = 0.0_f32;
        let mut peak_r = 0.0_f32;
        for &[l, r] in &frames[start_frame..end_frame] {
            peak_l = peak_l.max(sanitize_sample(l).abs());
            peak_r = peak_r.max(sanitize_sample(r).abs());
        }
        out.push(WaveformDisplayColumn {
            start_frame,
            end_frame,
            peak_l,
            peak_r,
        });
    }
    out
}

/// Encodes stereo `f32` frames into a 32-bit IEEE float RIFF WAVE byte buffer.
pub fn encode_wav_f32_stereo(
    frames: &[StereoFrame],
    sample_rate_hz: u32,
) -> Result<Vec<u8>, AudioEditError> {
    if frames.is_empty() {
        return Err(AudioEditError::EmptyResult);
    }
    if sample_rate_hz == 0 {
        return Err(AudioEditError::InvalidSampleRate(sample_rate_hz));
    }
    let data_bytes_usize = frames
        .len()
        .checked_mul(8)
        .ok_or(AudioEditError::DataTooLarge(usize::MAX))?;
    let max_data_bytes = (u32::MAX - 36) as usize;
    if data_bytes_usize > max_data_bytes {
        return Err(AudioEditError::DataTooLarge(data_bytes_usize));
    }

    let data_bytes = data_bytes_usize as u32;
    let riff_size = 36u32.saturating_add(data_bytes);
    let channels: u16 = 2;
    let bits_per_sample: u16 = 32;
    let block_align: u16 = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate_hz.saturating_mul(u32::from(block_align));

    let mut out = Vec::with_capacity(WAV_HEADER_SIZE + data_bytes_usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&WAV_FORMAT_IEEE_FLOAT.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate_hz.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for &[l, r] in frames {
        out.extend_from_slice(&sanitize_sample(l).to_le_bytes());
        out.extend_from_slice(&sanitize_sample(r).to_le_bytes());
    }
    Ok(out)
}

/// Target audio export format for the foley waveform editor and export API (ADR 0126).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AudioExportFormat {
    #[default]
    WavF32,
    Flac,
    OggVorbis,
    Mp3,
    M4a,
}

impl AudioExportFormat {
    /// Returns the canonical lowercase file extension without a leading dot.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::WavF32 => "wav",
            Self::Flac => "flac",
            Self::OggVorbis => "ogg",
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
        }
    }

    /// Returns a human-readable label for UI selectors and error messages.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::WavF32 => "WAV (32-bit float)",
            Self::Flac => "FLAC (24-bit lossless)",
            Self::OggVorbis => "Ogg Vorbis",
            Self::Mp3 => "MP3",
            Self::M4a => "M4A (AAC)",
        }
    }

    /// Maps a decoded [`crate::file_source::AudioFormat`] to its corresponding export format.
    #[must_use]
    pub const fn from_audio_format(format: crate::file_source::AudioFormat) -> Self {
        match format {
            crate::file_source::AudioFormat::Wav => Self::WavF32,
            crate::file_source::AudioFormat::Flac => Self::Flac,
            crate::file_source::AudioFormat::Mp3 => Self::Mp3,
            crate::file_source::AudioFormat::OggVorbis => Self::OggVorbis,
            crate::file_source::AudioFormat::M4a => Self::M4a,
        }
    }

    /// Returns `true` if the current compilation target supports encoding this format.
    #[must_use]
    pub const fn is_supported_on_current_target(self) -> bool {
        matches!(self, Self::WavF32 | Self::Flac)
    }
}

/// Export format availability and encoding error (ADR 0126).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioExportError {
    UnsupportedExportFormat {
        format: AudioExportFormat,
        target: &'static str,
    },
    EncodingFailed(String),
    BufferTooLarge {
        bytes: usize,
    },
}

impl std::fmt::Display for AudioExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedExportFormat { format, target } => write!(
                f,
                "{} export is not supported on target `{target}`; save as WAV or FLAC instead",
                format.display_name()
            ),
            Self::EncodingFailed(msg) => write!(f, "audio encoding failed: {msg}"),
            Self::BufferTooLarge { bytes } => {
                write!(f, "audio buffer too large to encode ({bytes} bytes)")
            }
        }
    }
}

impl std::error::Error for AudioExportError {}

#[must_use]
const fn current_export_target_label() -> &'static str {
    #[cfg(target_arch = "wasm32")]
    {
        #[cfg(target_os = "wasi")]
        {
            "wasm32-wasi"
        }
        #[cfg(not(target_os = "wasi"))]
        {
            "wasm32-unknown-unknown"
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        #[cfg(target_os = "macos")]
        {
            "macos"
        }
        #[cfg(target_os = "windows")]
        {
            "windows"
        }
        #[cfg(target_os = "linux")]
        {
            "linux"
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            "native"
        }
    }
}

/// Encodes stereo `f32` frames into a pure-Rust 24-bit lossless FLAC byte buffer (ADR 0126).
pub fn encode_flac_i24_stereo(
    frames: &[StereoFrame],
    sample_rate_hz: u32,
) -> Result<Vec<u8>, AudioExportError> {
    use flacenc::component::BitRepr as _;
    use flacenc::error::Verify as _;

    if frames.is_empty() {
        return Err(AudioExportError::EncodingFailed(
            AudioEditError::EmptyResult.to_string(),
        ));
    }
    if sample_rate_hz == 0 {
        return Err(AudioExportError::EncodingFailed(
            AudioEditError::InvalidSampleRate(sample_rate_hz).to_string(),
        ));
    }

    const SCALE_24: f32 = 8_388_607.0;
    let mut interleaved = Vec::with_capacity(frames.len() * 2);
    for &[l, r] in frames {
        let ql = (sanitize_sample(l).clamp(-1.0, 1.0) * SCALE_24).round() as i32;
        let qr = (sanitize_sample(r).clamp(-1.0, 1.0) * SCALE_24).round() as i32;
        interleaved.push(ql);
        interleaved.push(qr);
    }

    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, e)| AudioExportError::EncodingFailed(format!("FLAC config error: {e:?}")))?;
    let source =
        flacenc::source::MemSource::from_samples(&interleaved, 2, 24, sample_rate_hz as usize);
    let block_size = frames.len().clamp(16, config.block_size);
    let flac_stream = flacenc::encode_with_fixed_block_size(&config, source, block_size)
        .map_err(|e| AudioExportError::EncodingFailed(format!("FLAC encode failed: {e}")))?;

    let mut sink = flacenc::bitsink::ByteSink::new();
    flac_stream
        .write(&mut sink)
        .map_err(|e| AudioExportError::EncodingFailed(format!("FLAC bitstream write: {e}")))?;
    Ok(sink.as_slice().to_vec())
}

/// Encodes stereo `f32` frames into the requested [`AudioExportFormat`] (ADR 0126).
pub fn encode_export_audio(
    frames: &[StereoFrame],
    sample_rate_hz: u32,
    format: AudioExportFormat,
) -> Result<Vec<u8>, AudioExportError> {
    match format {
        AudioExportFormat::WavF32 => encode_wav_f32_stereo(frames, sample_rate_hz).map_err(|e| {
            match e {
                AudioEditError::DataTooLarge(bytes) => AudioExportError::BufferTooLarge { bytes },
                other => AudioExportError::EncodingFailed(other.to_string()),
            }
        }),
        AudioExportFormat::Flac => encode_flac_i24_stereo(frames, sample_rate_hz),
        AudioExportFormat::OggVorbis | AudioExportFormat::Mp3 | AudioExportFormat::M4a => {
            Err(AudioExportError::UnsupportedExportFormat {
                format,
                target: current_export_target_label(),
            })
        }
    }
}
