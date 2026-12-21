//! Non-destructive foley waveform editor session, undo/redo, and the paint
//! helpers its modal uses (ADR 0063). The modal itself is rendered by the
//! `impl VoxidApp` adapter in `app::views::foley_editor`.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{Bounds, Pixels, Window, point, px, quad, rgb, rgba, size};
use voxid::config::{
    EQ_MAX_FREQ_HZ, EQ_MAX_GAIN_DB, EQ_MAX_Q, EQ_MIN_FREQ_HZ, EQ_MIN_GAIN_DB, EQ_MIN_Q,
    EqBandConfig, EqFilterType, MAX_EQ_BANDS, ParametricEqConfig,
};
use voxid::engine::audio_edit::{
    AudioExportFormat, DEFAULT_SILENCE_PAD_FRAMES, DEFAULT_SILENCE_THRESHOLD_DB, FadeCurve,
    FoleyEqPreset, FrameRange, apply_fade_in, apply_fade_out, apply_parametric_eq_offline,
    compute_waveform_columns, cut_range, detect_non_silent_range, encode_export_audio,
    encode_wav_f32_stereo, trim_to_range,
};
use voxid::file_source::{AudioFormat, DecodedAudioClip};
use voxid::mixer::StereoFrame;

use voxid::engine::compiled_graph::eq_magnitude_db;

use crate::ui::tokens::{
    ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BORDER_SUBTLE, EQ_CURVE_STEP_PX, WAVE_PEAK_L,
    WAVE_PEAK_R,
};

/// Maximum number of undo/redo snapshots retained by [`WaveformEditorSession`] (ADR 0063).
pub const FOLEY_EDIT_UNDO_LIMIT: usize = 64;

/// Minimum visible frame span when zoomed in maximally.
pub const FOLEY_MIN_VIEW_FRAMES: usize = 128;

/// Default fade duration in frames when no selection is active (100 ms at 48 kHz).
pub const FOLEY_DEFAULT_FADE_FRAMES: usize = 4_800;

/// Single undo/redo snapshot of the foley waveform editor state.
#[derive(Debug, Clone, PartialEq)]
pub struct WaveformEditSnapshot {
    pub working_frames: Vec<StereoFrame>,
    pub selection: Option<FrameRange>,
    pub eq_config: ParametricEqConfig,
}

/// Active numeric range input field in the Foley selection bar (root ADR 0200, SC 2.5.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoleyRangeField {
    StartSec,
    EndSec,
}

/// Non-destructive editing session for a single decoded foley WAV clip.
#[derive(Debug, Clone)]
pub struct WaveformEditorSession {
    pub source_path: PathBuf,
    pub asset_name: String,
    pub sample_rate_hz: u32,
    pub original_frames: Arc<[StereoFrame]>,
    pub working_frames: Vec<StereoFrame>,
    pub view_start: usize,
    pub view_end: usize,
    pub selection: Option<FrameRange>,
    pub active_range_field: Option<FoleyRangeField>,
    pub range_start_input: String,
    pub range_end_input: String,
    pub eq_config: ParametricEqConfig,
    pub eq_preview_enabled: bool,
    pub selected_eq_band: usize,
    pub undo_stack: VecDeque<WaveformEditSnapshot>,
    pub redo_stack: VecDeque<WaveformEditSnapshot>,
    pub dirty: bool,
    pub confirm_discard_on_close: bool,
    pub preview_playing: bool,
    pub preview_range_offset: usize,
    pub export_format: AudioExportFormat,
    pub status_message: Option<String>,
    pub(crate) eq_curve_cache: Rc<RefCell<EqCurveCache>>,
    eq_drag_snapshot_pending: bool,
    pub(crate) drag_anchor_frame: Option<usize>,
}

impl WaveformEditorSession {
    /// Creates a new non-destructive editing session from a decoded clip.
    #[must_use]
    pub fn from_clip(source_path: PathBuf, asset_name: String, clip: DecodedAudioClip) -> Self {
        let len = clip.frames.len();
        let export_format = AudioFormat::from_path(&source_path)
            .map(AudioExportFormat::from_audio_format)
            .filter(|fmt| fmt.is_supported_on_current_target())
            .unwrap_or(AudioExportFormat::WavF32);
        Self {
            source_path,
            asset_name,
            sample_rate_hz: clip.sample_rate_hz.max(1),
            working_frames: clip.frames.to_vec(),
            original_frames: clip.frames,
            view_start: 0,
            view_end: len,
            selection: None,
            active_range_field: None,
            range_start_input: "0.000".to_string(),
            range_end_input: format!("{:.3}", len as f64 / f64::from(clip.sample_rate_hz.max(1))),
            eq_config: FoleyEqPreset::Flat.to_config(),
            eq_preview_enabled: true,
            selected_eq_band: 0,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            dirty: false,
            confirm_discard_on_close: false,
            preview_playing: false,
            preview_range_offset: 0,
            export_format,
            status_message: None,
            eq_curve_cache: Rc::new(RefCell::new(EqCurveCache::new())),
            eq_drag_snapshot_pending: false,
            drag_anchor_frame: None,
        }
    }

    fn current_snapshot(&self) -> WaveformEditSnapshot {
        WaveformEditSnapshot {
            working_frames: self.working_frames.clone(),
            selection: self.selection,
            eq_config: self.eq_config.clone(),
        }
    }

    fn push_bounded(stack: &mut VecDeque<WaveformEditSnapshot>, snap: WaveformEditSnapshot) {
        if stack.len() >= FOLEY_EDIT_UNDO_LIMIT {
            stack.pop_front();
        }
        stack.push_back(snap);
    }

    fn push_undo_snapshot(&mut self) {
        let snap = self.current_snapshot();
        Self::push_bounded(&mut self.undo_stack, snap);
        self.redo_stack.clear();
        self.dirty = true;
        self.confirm_discard_on_close = false;
    }

    fn restore_snapshot(&mut self, snap: WaveformEditSnapshot) {
        self.working_frames = snap.working_frames;
        self.selection = snap
            .selection
            .map(|r| r.normalized(self.working_frames.len()))
            .filter(|r| !r.is_empty());
        self.eq_config = snap.eq_config;
        if self.selected_eq_band >= self.eq_config.bands.len() {
            self.selected_eq_band = self.eq_config.bands.len().saturating_sub(1);
        }
        self.clamp_view();
    }

    /// Restores the previous edit snapshot if available.
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop_back() else {
            return false;
        };
        let cur = self.current_snapshot();
        Self::push_bounded(&mut self.redo_stack, cur);
        self.restore_snapshot(prev);
        self.dirty = !self.undo_stack.is_empty();
        self.confirm_discard_on_close = false;
        true
    }

    /// Re-applies the next undone snapshot if available.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop_back() else {
            return false;
        };
        let cur = self.current_snapshot();
        Self::push_bounded(&mut self.undo_stack, cur);
        self.restore_snapshot(next);
        self.dirty = true;
        self.confirm_discard_on_close = false;
        true
    }

    /// Clamps `[view_start, view_end)` to `working_frames.len()`.
    pub fn clamp_view(&mut self) {
        let total = self.working_frames.len();
        if total == 0 {
            self.view_start = 0;
            self.view_end = 0;
            return;
        }
        self.view_end = self.view_end.clamp(1, total);
        self.view_start = self.view_start.min(self.view_end.saturating_sub(1));
        let min_span = FOLEY_MIN_VIEW_FRAMES.min(total);
        if self.view_end.saturating_sub(self.view_start) < min_span {
            let end = (self.view_start + min_span).min(total);
            self.view_start = end.saturating_sub(min_span);
            self.view_end = end;
        }
    }

    /// Zooms the view window by `factor` (`> 1.0` zooms in, `< 1.0` zooms out) around `anchor_ratio`.
    pub fn zoom_by(&mut self, factor: f32, anchor_ratio: f32) {
        let total = self.working_frames.len();
        if total == 0 || !factor.is_finite() || factor <= 0.0 {
            return;
        }
        self.clamp_view();
        let min_span = FOLEY_MIN_VIEW_FRAMES.min(total);
        let cur_span = self.view_end.saturating_sub(self.view_start).max(1);
        let target_span = ((cur_span as f32 / factor).round() as usize).clamp(min_span, total);
        let anchor = self.view_start as f32 + anchor_ratio.clamp(0.0, 1.0) * cur_span as f32;
        let new_start_f = (anchor - anchor_ratio.clamp(0.0, 1.0) * target_span as f32).round();
        let max_start = total.saturating_sub(target_span);
        self.view_start = (new_start_f.max(0.0) as usize).min(max_start);
        self.view_end = (self.view_start + target_span).min(total);
    }

    /// Zooms in 2x around the center of the current view.
    pub fn zoom_in(&mut self) {
        self.zoom_by(2.0, 0.5);
    }

    /// Zooms out 2x around the center of the current view.
    pub fn zoom_out(&mut self) {
        self.zoom_by(0.5, 0.5);
    }

    /// Resets the view window to the entire buffer (`1.0x`).
    pub fn zoom_fit(&mut self) {
        self.view_start = 0;
        self.view_end = self.working_frames.len();
    }

    /// Scrolls the view window so it starts at `new_start`, preserving the current span.
    pub fn scroll_to_start(&mut self, new_start: usize) {
        let total = self.working_frames.len();
        let span = self.view_end.saturating_sub(self.view_start).min(total);
        let max_start = total.saturating_sub(span);
        self.view_start = new_start.min(max_start);
        self.view_end = (self.view_start + span).min(total);
    }

    /// Scrolls horizontally by a fraction of the current view span.
    pub fn scroll_by_fraction(&mut self, delta_fraction: f32) {
        if !delta_fraction.is_finite() {
            return;
        }
        let span = self.view_end.saturating_sub(self.view_start);
        let delta = (span as f32 * delta_fraction).round() as isize;
        let next_start = (self.view_start as isize + delta).max(0) as usize;
        self.scroll_to_start(next_start);
    }

    /// Sets and normalizes the active selection range.
    pub fn set_selection(&mut self, range: Option<FrameRange>) {
        self.selection = range
            .map(|r| r.normalized(self.working_frames.len()))
            .filter(|r| !r.is_empty());
        self.sync_range_inputs();
    }

    /// Sets and normalizes selection bounds in frames clamped to `[0, working_frames.len()]`
    /// (root ADR 0200, SC 2.5.7).
    pub fn set_selection_bounds_frames(&mut self, start_frame: usize, end_frame: usize) {
        let total = self.working_frames.len();
        let a = start_frame.min(total);
        let b = end_frame.min(total);
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        if start == end || total == 0 {
            self.selection = None;
        } else {
            self.selection = Some(FrameRange { start, end });
        }
        self.sync_range_inputs();
    }

    /// Synchronizes the text input mirrors from the current selection and clip length.
    pub fn sync_range_inputs(&mut self) {
        let sr = f64::from(self.sample_rate_hz.max(1));
        let (start, end) = match self.selection {
            Some(sel) => (sel.start, sel.end),
            None => (0, self.working_frames.len()),
        };
        self.range_start_input = format!("{:.3}", start as f64 / sr);
        self.range_end_input = format!("{:.3}", end as f64 / sr);
    }

    /// Adjusts the selection start or end boundary by `delta_ms` milliseconds, clamped to clip bounds.
    pub fn step_selection_ms(&mut self, field: FoleyRangeField, delta_ms: f64) {
        let total = self.working_frames.len();
        if total == 0 || !delta_ms.is_finite() {
            return;
        }
        let delta_frames =
            (f64::from(self.sample_rate_hz.max(1)) * (delta_ms / 1000.0)).round() as isize;
        let (cur_start, cur_end) = match self.selection {
            Some(sel) => (sel.start, sel.end),
            None => (0, total),
        };
        let (next_start, next_end) = match field {
            FoleyRangeField::StartSec => {
                let s = (cur_start as isize + delta_frames).clamp(0, total as isize) as usize;
                (s, cur_end.max(s))
            }
            FoleyRangeField::EndSec => {
                let e = (cur_end as isize + delta_frames).clamp(0, total as isize) as usize;
                (cur_start.min(e), e)
            }
        };
        self.set_selection_bounds_frames(next_start, next_end);
    }

    /// Commits a parsed seconds string for `field` into the selection range.
    pub fn commit_range_input(&mut self, field: FoleyRangeField) -> bool {
        let raw = match field {
            FoleyRangeField::StartSec => self.range_start_input.trim(),
            FoleyRangeField::EndSec => self.range_end_input.trim(),
        };
        let Ok(secs) = raw.parse::<f64>() else {
            self.sync_range_inputs();
            return false;
        };
        if !secs.is_finite() {
            self.sync_range_inputs();
            return false;
        }
        let total = self.working_frames.len();
        let frame = ((secs.max(0.0)) * f64::from(self.sample_rate_hz.max(1)))
            .round()
            .clamp(0.0, total as f64) as usize;
        let (cur_start, cur_end) = match self.selection {
            Some(sel) => (sel.start, sel.end),
            None => (0, total),
        };
        match field {
            FoleyRangeField::StartSec => self.set_selection_bounds_frames(frame, cur_end),
            FoleyRangeField::EndSec => self.set_selection_bounds_frames(cur_start, frame),
        }
        true
    }

    /// Trims `working_frames` to the active selection range.
    pub fn trim_selection(&mut self) -> Result<(), String> {
        let Some(sel) = self.selection else {
            return Err("選択範囲がありません".to_string());
        };
        let next = trim_to_range(&self.working_frames, sel).map_err(|e| e.to_string())?;
        self.push_undo_snapshot();
        self.working_frames = next;
        self.selection = None;
        self.zoom_fit();
        self.status_message = Some("選択範囲でトリムしました".to_string());
        Ok(())
    }

    /// Cuts the active selection range out of `working_frames`.
    pub fn cut_selection(&mut self) -> Result<(), String> {
        let Some(sel) = self.selection else {
            return Err("選択範囲がありません".to_string());
        };
        let next = cut_range(&self.working_frames, sel).map_err(|e| e.to_string())?;
        self.push_undo_snapshot();
        self.working_frames = next;
        self.selection = None;
        self.clamp_view();
        self.status_message = Some("選択区間をカットしました".to_string());
        Ok(())
    }

    /// Automatically trims leading/trailing silence (`-48 dBFS`, 10 ms pad).
    pub fn auto_trim_silence(&mut self) -> Result<bool, String> {
        let Some(range) = detect_non_silent_range(
            &self.working_frames,
            DEFAULT_SILENCE_THRESHOLD_DB,
            DEFAULT_SILENCE_PAD_FRAMES,
        ) else {
            self.status_message = Some("全区間が無音のため変更しませんでした".to_string());
            return Ok(false);
        };
        let next = trim_to_range(&self.working_frames, range).map_err(|e| e.to_string())?;
        self.push_undo_snapshot();
        self.working_frames = next;
        self.selection = None;
        self.zoom_fit();
        self.status_message = Some("前後の無音区間をトリムしました".to_string());
        Ok(true)
    }

    /// Applies a smooth cosine fade-in or fade-out to the selection (or 100 ms edge).
    pub fn apply_fade(&mut self, fade_in: bool) {
        let len = self.working_frames.len();
        if len == 0 {
            return;
        }
        let range = self.selection.unwrap_or_else(|| {
            if fade_in {
                FrameRange {
                    start: 0,
                    end: FOLEY_DEFAULT_FADE_FRAMES.min(len),
                }
            } else {
                FrameRange {
                    start: len.saturating_sub(FOLEY_DEFAULT_FADE_FRAMES),
                    end: len,
                }
            }
        });
        let next = if fade_in {
            apply_fade_in(&self.working_frames, range, FadeCurve::SmoothCosine)
        } else {
            apply_fade_out(&self.working_frames, range, FadeCurve::SmoothCosine)
        };
        self.push_undo_snapshot();
        self.working_frames = next;
        self.status_message = Some(if fade_in {
            "フェードインを適用しました".to_string()
        } else {
            "フェードアウトを適用しました".to_string()
        });
    }

    /// Applies a built-in [`FoleyEqPreset`] as a committed undoable edit.
    pub fn apply_eq_preset(&mut self, preset: FoleyEqPreset) {
        self.push_undo_snapshot();
        self.eq_config = preset.to_config();
        self.selected_eq_band = 0;
        self.eq_drag_snapshot_pending = false;
    }

    /// Adds a new neutral peaking band if below [`MAX_EQ_BANDS`].
    pub fn add_eq_band(&mut self) -> bool {
        if self.eq_config.bands.len() >= MAX_EQ_BANDS {
            return false;
        }
        self.push_undo_snapshot();
        self.eq_config.bands.push(EqBandConfig::default());
        self.selected_eq_band = self.eq_config.bands.len() - 1;
        true
    }

    /// Removes the currently selected EQ band.
    pub fn remove_eq_band(&mut self, idx: usize) -> bool {
        if idx >= self.eq_config.bands.len() {
            return false;
        }
        self.push_undo_snapshot();
        self.eq_config.bands.remove(idx);
        if self.selected_eq_band >= self.eq_config.bands.len() {
            self.selected_eq_band = self.eq_config.bands.len().saturating_sub(1);
        }
        true
    }

    /// Toggles `enabled` on an EQ band.
    pub fn toggle_eq_band(&mut self, idx: usize) {
        if idx < self.eq_config.bands.len() {
            self.push_undo_snapshot();
            self.eq_config.bands[idx].enabled = !self.eq_config.bands[idx].enabled;
        }
    }

    /// Cycles the filter type on an EQ band.
    pub fn cycle_eq_band_filter_type(&mut self, idx: usize) {
        if idx < self.eq_config.bands.len() {
            self.push_undo_snapshot();
            let all = EqFilterType::all();
            let cur = self.eq_config.bands[idx].filter_type;
            let pos = all.iter().position(|&t| t == cur).unwrap_or(0);
            self.eq_config.bands[idx].filter_type = all[(pos + 1) % all.len()];
        }
    }

    /// Marks the start of a continuous EQ parameter drag so only one undo snapshot is pushed.
    pub fn begin_eq_drag(&mut self) {
        self.eq_drag_snapshot_pending = true;
    }

    /// Ends a continuous EQ parameter drag.
    pub fn end_eq_drag(&mut self) {
        self.eq_drag_snapshot_pending = false;
    }

    /// Updates an EQ band parameter (`freq_hz`, `gain_db`, `q`), committing one undo snapshot.
    pub fn set_eq_band_params(
        &mut self,
        idx: usize,
        freq_hz: f32,
        gain_db: f32,
        q: f32,
        continuous: bool,
    ) {
        if idx >= self.eq_config.bands.len() {
            return;
        }
        if !continuous || self.eq_drag_snapshot_pending {
            self.push_undo_snapshot();
            self.eq_drag_snapshot_pending = false;
        }
        let band = &mut self.eq_config.bands[idx];
        band.freq_hz = freq_hz.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ);
        band.gain_db = gain_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
        band.q = q.clamp(EQ_MIN_Q, EQ_MAX_Q);
        *band = band.clamped();
    }

    /// Builds a temporary [`DecodedAudioClip`] for non-persistent preview playback,
    /// returning `(clip, start_frame_offset)`.
    #[must_use]
    pub fn build_preview_clip(&self) -> Option<(DecodedAudioClip, usize)> {
        if self.working_frames.is_empty() {
            return None;
        }
        let range = self.selection.unwrap_or(FrameRange {
            start: 0,
            end: self.working_frames.len(),
        });
        let slice = trim_to_range(&self.working_frames, range).ok()?;
        let frames = if self.eq_preview_enabled {
            apply_parametric_eq_offline(&slice, &self.eq_config, self.sample_rate_hz)
        } else {
            slice
        };
        Some((
            DecodedAudioClip {
                sample_rate_hz: self.sample_rate_hz,
                frames: Arc::from(frames),
            },
            range.start,
        ))
    }

    /// Sets the target export format for saving (ADR 0126).
    pub fn set_export_format(&mut self, format: AudioExportFormat) {
        self.export_format = format;
        if !format.is_supported_on_current_target() {
            self.status_message = Some(format!(
                "{} の書き出しはこの環境で未対応です。WAV または FLAC を選択してください。",
                format.display_name()
            ));
        } else {
            self.status_message = None;
        }
    }

    /// Encodes the edited buffer (with EQ if enabled) into the selected [`AudioExportFormat`] (ADR 0126).
    pub fn encode_export_audio(&self) -> Result<Vec<u8>, String> {
        let frames = if self.eq_preview_enabled {
            apply_parametric_eq_offline(&self.working_frames, &self.eq_config, self.sample_rate_hz)
        } else {
            self.working_frames.clone()
        };
        encode_export_audio(&frames, self.sample_rate_hz, self.export_format)
            .map_err(|e| e.to_string())
    }

    /// Encodes the edited buffer (with EQ if enabled) into 32-bit IEEE float WAV bytes.
    pub fn encode_export_wav(&self) -> Result<Vec<u8>, String> {
        let frames = if self.eq_preview_enabled {
            apply_parametric_eq_offline(&self.working_frames, &self.eq_config, self.sample_rate_hz)
        } else {
            self.working_frames.clone()
        };
        encode_wav_f32_stereo(&frames, self.sample_rate_hz).map_err(|e| e.to_string())
    }

    /// Requests closing the editor; returns `true` if clean, or arms discard confirmation.
    pub fn request_close(&mut self) -> bool {
        if !self.dirty {
            return true;
        }
        self.confirm_discard_on_close = true;
        false
    }
}

/// Formats a frame count as `MM:SS.mmm` for the given sample rate.
#[must_use]
pub fn format_frames_mm_ss_mmm(frames: usize, sample_rate_hz: u32) -> String {
    let sr = sample_rate_hz.max(1) as u64;
    let total_ms = (frames as u64).saturating_mul(1000) / sr;
    let mins = total_ms / 60_000;
    let secs = (total_ms % 60_000) / 1000;
    let millis = total_ms % 1000;
    format!("{mins:02}:{secs:02}.{millis:03}")
}

pub(crate) fn frame_from_canvas_x(
    x_px: f32,
    bounds: Bounds<Pixels>,
    view_start: usize,
    view_end: usize,
) -> usize {
    let x0: f32 = bounds.origin.x.into();
    let w: f32 = bounds.size.width.into();
    if w <= 1.0 || view_end <= view_start {
        return view_start;
    }
    let ratio = ((x_px - x0) / w).clamp(0.0, 1.0);
    let span = view_end - view_start;
    view_start + ((ratio * span as f32).round() as usize).min(span)
}

pub(crate) fn paint_foley_waveform(
    bounds: Bounds<Pixels>,
    frames: &[StereoFrame],
    view_start: usize,
    view_end: usize,
    highlight_range: Option<FrameRange>,
    playhead_frame: Option<usize>,
    window: &mut Window,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let mid_y = y0 + h * 0.5;
    let lane_h = (h * 0.5 - 2.0).max(1.0);

    // Selection or viewport highlight
    let span = view_end.saturating_sub(view_start);
    if span > 0
        && let Some(range) = highlight_range
    {
        let r = range.normalized(frames.len());
        let vis_start = r.start.max(view_start);
        let vis_end = r.end.min(view_end);
        if vis_end > vis_start {
            let sx = x0 + ((vis_start - view_start) as f32 / span as f32) * w;
            let sw = (((vis_end - vis_start) as f32 / span as f32) * w).max(1.0);
            window.paint_quad(quad(
                Bounds {
                    origin: point(px(sx), px(y0)),
                    size: size(px(sw), px(h)),
                },
                gpui::Corners::default(),
                rgba((ACCENT_BLUE << 8) | 0x38),
                gpui::Edges::default(),
                gpui::transparent_black(),
                gpui::BorderStyle::Solid,
            ));
        }
    }

    // Center separator
    window.paint_quad(quad(
        Bounds {
            origin: point(px(x0), px(mid_y)),
            size: size(px(w), px(1.0)),
        },
        gpui::Corners::default(),
        rgb(BORDER_SUBTLE),
        gpui::Edges::default(),
        gpui::transparent_black(),
        gpui::BorderStyle::Solid,
    ));

    let max_cols = ((w / 2.0).floor() as usize).max(1);
    let cols = compute_waveform_columns(frames, view_start, view_end, max_cols);
    if !cols.is_empty() && span > 0 {
        for col in &cols {
            let cx_left = x0 + ((col.start_frame - view_start) as f32 / span as f32) * w;
            let bar_w = (((col.end_frame - col.start_frame) as f32 / span as f32) * w).max(1.0);
            let peak_l = shape_waveform_sample(col.peak_l) * lane_h;
            let peak_r = shape_waveform_sample(col.peak_r) * lane_h;

            window.paint_quad(quad(
                Bounds {
                    origin: point(px(cx_left), px(mid_y - peak_l)),
                    size: size(px(bar_w), px(peak_l.max(1.0))),
                },
                gpui::Corners::default(),
                rgba((WAVE_PEAK_L << 8) | 0xc8),
                gpui::Edges::default(),
                gpui::transparent_black(),
                gpui::BorderStyle::Solid,
            ));
            window.paint_quad(quad(
                Bounds {
                    origin: point(px(cx_left), px(mid_y + 1.0)),
                    size: size(px(bar_w), px(peak_r.max(1.0))),
                },
                gpui::Corners::default(),
                rgba((WAVE_PEAK_R << 8) | 0xc8),
                gpui::Edges::default(),
                gpui::transparent_black(),
                gpui::BorderStyle::Solid,
            ));
        }
    }

    // Playhead vertical line
    if span > 0
        && let Some(ph) = playhead_frame
        && ph >= view_start
        && ph <= view_end
    {
        let px_x = x0 + ((ph - view_start) as f32 / span as f32) * w;
        window.paint_quad(quad(
            Bounds {
                origin: point(px(px_x), px(y0)),
                size: size(px(2.0), px(h)),
            },
            gpui::Corners::default(),
            rgb(ACCENT_RED),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
    }
}

fn eq_gain_to_norm_y(gain_db: f32) -> f32 {
    let clamped = gain_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
    0.5 - (clamped / (2.0 * EQ_MAX_GAIN_DB))
}

pub(crate) fn paint_foley_eq_curve(
    bounds: Bounds<Pixels>,
    eq: &ParametricEqConfig,
    sample_rate_hz: f32,
    cache: &mut EqCurveCache,
    window: &mut Window,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();

    // 0 dB center line
    let zero_y = y0 + eq_gain_to_norm_y(0.0) * h;
    window.paint_quad(quad(
        Bounds {
            origin: point(px(x0), px(zero_y)),
            size: size(px(w), px(1.0)),
        },
        gpui::Corners::default(),
        rgb(BORDER_SUBTLE),
        gpui::Edges::default(),
        gpui::transparent_black(),
        gpui::BorderStyle::Solid,
    ));

    let samples = cache.get_or_compute(eq, sample_rate_hz, w);
    let count = samples.len();
    let step_w = EQ_CURVE_STEP_PX.max(w / count.max(1) as f32);
    for (i, sample) in samples.iter().enumerate() {
        let sx = x0 + (i as f32 / count.max(1) as f32) * w;
        let sy = y0 + eq_gain_to_norm_y(sample.gain_db) * h;
        window.paint_quad(quad(
            Bounds {
                origin: point(px(sx), px(sy - 1.0)),
                size: size(px(step_w.max(2.0)), px(2.0)),
            },
            gpui::Corners::default(),
            rgb(ACCENT_GREEN),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
    }
}

/// Fixed upper bound of frequency response curve columns painted via `paint_quad` (ADR 0040).
pub const MAX_EQ_CURVE_COLUMNS: usize = 256;

/// Single sampled point along the logarithmic EQ magnitude curve (ADR 0040).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EqCurveSample {
    pub freq_hz: f32,
    pub gain_db: f32,
}

/// Maps a normalized logarithmic X coordinate in `0.0..=1.0` back to a frequency in Hz (ADR 0068).
#[must_use]
pub fn eq_norm_x_to_freq(tx: f32) -> f32 {
    if !tx.is_finite() || tx <= 0.0 {
        return EQ_MIN_FREQ_HZ;
    }
    if tx >= 1.0 {
        return EQ_MAX_FREQ_HZ;
    }
    let min_log = EQ_MIN_FREQ_HZ.ln();
    let max_log = EQ_MAX_FREQ_HZ.ln();
    (min_log + tx * (max_log - min_log))
        .exp()
        .clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EqCurveCacheKey {
    pub bands: Vec<EqBandConfig>,
    pub bypass: bool,
    pub sample_rate_bits: u32,
    pub cols: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct EqCurveCache {
    key: Option<EqCurveCacheKey>,
    samples: [EqCurveSample; MAX_EQ_CURVE_COLUMNS],
    count: usize,
    compute_count: usize,
}

impl EqCurveCache {
    pub(crate) fn new() -> Self {
        Self {
            key: None,
            samples: [EqCurveSample::default(); MAX_EQ_CURVE_COLUMNS],
            count: 0,
            compute_count: 0,
        }
    }

    pub(crate) fn get_or_compute(
        &mut self,
        eq: &ParametricEqConfig,
        sample_rate_hz: f32,
        width_px: f32,
    ) -> &[EqCurveSample] {
        let cols = eq_curve_column_count(width_px);
        let sample_rate_bits = sample_rate_hz.to_bits();
        let matches = self.key.as_ref().is_some_and(|k| {
            k.bypass == eq.bypass
                && k.sample_rate_bits == sample_rate_bits
                && k.cols == cols
                && k.bands == eq.bands
        });
        if !matches {
            self.count = sample_eq_curve_columns(eq, sample_rate_hz, width_px, &mut self.samples);
            self.key = Some(EqCurveCacheKey {
                bands: eq.bands.clone(),
                bypass: eq.bypass,
                sample_rate_bits,
                cols,
            });
            self.compute_count = self.compute_count.saturating_add(1);
        }
        &self.samples[..self.count]
    }

    #[cfg(test)]
    pub(crate) fn compute_count(&self) -> usize {
        self.compute_count
    }
}

fn eq_curve_column_count(width_px: f32) -> usize {
    ((width_px.max(EQ_CURVE_STEP_PX) / EQ_CURVE_STEP_PX).floor() as usize)
        .clamp(1, MAX_EQ_CURVE_COLUMNS)
}

/// Samples the combined EQ magnitude response into a fixed-size stack buffer (ADR 0040).
pub fn sample_eq_curve_columns(
    eq: &ParametricEqConfig,
    sample_rate_hz: f32,
    width_px: f32,
    out: &mut [EqCurveSample; MAX_EQ_CURVE_COLUMNS],
) -> usize {
    let cols = eq_curve_column_count(width_px);
    let denom = (cols.saturating_sub(1)).max(1) as f32;
    for (i, slot) in out.iter_mut().take(cols).enumerate() {
        let t = if cols == 1 { 0.5 } else { i as f32 / denom };
        let freq_hz = eq_norm_x_to_freq(t);
        let gain_db = eq_magnitude_db(&eq.bands, eq.bypass, freq_hz, sample_rate_hz);
        *slot = EqCurveSample { freq_hz, gain_db };
    }
    cols
}

/// Maps waveform amplitude onto a perceptual curve (`sign * |v|^0.55`).
#[must_use]
pub fn shape_waveform_sample(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    let clamped = v.clamp(-1.0, 1.0);
    clamped.signum() * clamped.abs().powf(0.55)
}
