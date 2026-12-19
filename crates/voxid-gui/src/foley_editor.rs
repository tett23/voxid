//! Non-destructive foley waveform editor session, undo/redo, and modal UI (ADR 0063).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    Bounds, Context, InteractiveElement, MouseButton, Pixels, SharedString, Window, canvas, div,
    point, px, quad, rgb, rgba, size,
};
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

use crate::app::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CARD, BG_PANEL, BG_TRACK,
    BORDER_SUBTLE, EQ_CURVE_STEP_PX, EqCurveCache, TEXT_MUTED, TEXT_PRIMARY, VoxidApp, WAVE_PEAK_L,
    WAVE_PEAK_R, shape_waveform_sample, small_toggle,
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
    drag_anchor_frame: Option<usize>,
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

fn frame_from_canvas_x(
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

impl VoxidApp {
    /// Opens the non-destructive foley waveform editor modal for `path` (ADR 0063).
    pub fn open_foley_editor_for_path(&mut self, path: &Path, asset_name: Option<String>) {
        let Some(bridge) = &mut self.bridge else {
            self.recording_status_notice = Some("audio bridge is unavailable".to_string());
            return;
        };
        match bridge.decode_audio_file_for_editor(path) {
            Ok(clip) => {
                let name = asset_name.unwrap_or_else(|| {
                    path.file_name().map_or_else(
                        || path.display().to_string(),
                        |s| s.to_string_lossy().into_owned(),
                    )
                });
                self.foley_editor = Some(WaveformEditorSession::from_clip(
                    path.to_path_buf(),
                    name,
                    clip,
                ));
            }
            Err(err) => {
                self.recording_status_notice = Some(format!("波形エディタを開けません: {err}"));
            }
        }
    }

    /// Closes the foley waveform editor modal and stops any active preview playback.
    pub fn close_foley_editor_force(&mut self) {
        if let Some(bridge) = &mut self.bridge {
            let _ = bridge.stop_foley_preview();
        }
        self.foley_editor = None;
    }

    /// Requests closing the foley editor (shows discard confirmation when `dirty`).
    pub fn request_close_foley_editor(&mut self) {
        let should_close = self
            .foley_editor
            .as_mut()
            .is_some_and(WaveformEditorSession::request_close);
        if should_close {
            self.close_foley_editor_force();
        }
    }

    /// Starts or stops non-persistent preview playback for the active foley editor session.
    pub fn toggle_foley_editor_preview(&mut self) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let Some(session) = &mut self.foley_editor else {
            return;
        };
        if session.preview_playing {
            let _ = bridge.stop_foley_preview();
            session.preview_playing = false;
            return;
        }
        if let Some((clip, offset)) = session.build_preview_clip() {
            match bridge.load_foley_preview_clip(clip, true) {
                Ok(()) => {
                    session.preview_range_offset = offset;
                    session.preview_playing = true;
                }
                Err(err) => {
                    session.status_message = Some(format!("試聴再生エラー: {err}"));
                }
            }
        }
    }

    /// Exports the current foley editor session using `SaveAsNew` or `OverwriteWithBackup`.
    pub fn save_foley_editor(&mut self, overwrite_with_backup: bool) {
        let Some((source_path, export_format, audio_bytes)) =
            self.foley_editor
                .as_ref()
                .and_then(|s| match s.encode_export_audio() {
                    Ok(bytes) => Some((s.source_path.clone(), s.export_format, bytes)),
                    Err(_) => None,
                })
        else {
            if let Some(s) = &mut self.foley_editor
                && let Err(err) = s.encode_export_audio()
            {
                s.status_message = Some(format!("書き出しエラー: {err}"));
            }
            return;
        };

        let Some(bridge) = &mut self.bridge else {
            return;
        };
        match bridge.save_edited_foley_audio(
            &source_path,
            &audio_bytes,
            export_format,
            overwrite_with_backup,
        ) {
            Ok((out_path, backup_path)) => {
                self.asset_catalog = bridge.scan_audio_assets();
                if let Some(s) = &mut self.foley_editor {
                    s.dirty = false;
                    s.confirm_discard_on_close = false;
                    s.status_message = Some(match backup_path {
                        Some(bak) => format!(
                            "上書き保存しました（バックアップ: {}）",
                            bak.file_name().map_or_else(
                                || bak.display().to_string(),
                                |n| n.to_string_lossy().into_owned()
                            )
                        ),
                        None => format!(
                            "新規保存しました: {}",
                            out_path.file_name().map_or_else(
                                || out_path.display().to_string(),
                                |n| n.to_string_lossy().into_owned()
                            )
                        ),
                    });
                }
            }
            Err(err) => {
                if let Some(s) = &mut self.foley_editor {
                    s.status_message = Some(format!("保存失敗: {err}"));
                }
            }
        }
    }

    /// Synchronizes `preview_playing` from lock-free audio thread state.
    pub fn sync_foley_preview_state(&mut self) {
        let (playing, _cursor) = if let Some(bridge) = &self.bridge {
            (
                bridge.is_foley_preview_playing(),
                bridge.foley_preview_cursor_frames(),
            )
        } else {
            (false, 0)
        };
        if let Some(s) = &mut self.foley_editor
            && s.preview_playing
            && !playing
        {
            s.preview_playing = false;
        }
    }

    pub fn render_foley_editor_modal(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_foley_preview_state();
        let preview_cursor = self
            .bridge
            .as_ref()
            .map_or(0, |b| b.foley_preview_cursor_frames() as usize);

        let Some(session) = self.foley_editor.clone() else {
            return div().id("foley-editor-empty").into_any_element();
        };

        let total_frames = session.working_frames.len();
        let sr = session.sample_rate_hz.max(1);
        let duration_str = format_frames_mm_ss_mmm(total_frames, sr);
        let view_span = session.view_end.saturating_sub(session.view_start).max(1);
        let zoom_ratio = if total_frames > 0 {
            total_frames as f32 / view_span as f32
        } else {
            1.0
        };
        let sel_summary = match session.selection {
            Some(sel) => format!(
                "Sel: {} - {} ({})",
                format_frames_mm_ss_mmm(sel.start, sr),
                format_frames_mm_ss_mmm(sel.end, sr),
                format_frames_mm_ss_mmm(sel.len(), sr),
            ),
            None => "Sel: None (drag waveform to select)".to_string(),
        };

        let overview_frames = session.working_frames.clone();
        let main_frames = session.working_frames.clone();
        let main_view_start = session.view_start;
        let main_view_end = session.view_end;
        let main_selection = session.selection;
        let playhead_frame = if session.preview_playing {
            Some(session.preview_range_offset + preview_cursor)
        } else {
            None
        };

        let eq_for_curve = if session.eq_preview_enabled {
            session.eq_config.clone()
        } else {
            ParametricEqConfig {
                bypass: true,
                bands: session.eq_config.bands.clone(),
            }
        };
        let eq_curve_cache = Rc::clone(&session.eq_curve_cache);

        let mut band_rows = div().flex().flex_col().gap_1();
        for (idx, band) in session.eq_config.bands.iter().enumerate() {
            let selected = idx == session.selected_eq_band;
            let b = *band;
            band_rows =
                band_rows.child(
                    div()
                        .id(SharedString::from(format!("foley-eq-band-{idx}")))
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(if selected { ACCENT_BLUE } else { BORDER_SUBTLE }))
                        .bg(rgb(BG_TRACK))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                s.selected_eq_band = idx;
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    small_toggle(
                                        format!("foley-eq-en-{idx}"),
                                        if b.enabled { "ON" } else { "OFF" },
                                        b.enabled,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.toggle_eq_band(idx);
                                            }
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    small_toggle(
                                        format!("foley-eq-type-{idx}"),
                                        b.filter_type.label(),
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.cycle_eq_band_filter_type(idx);
                                            }
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(format!("{:.0} Hz", b.freq_hz))
                                .child(
                                    small_toggle(format!("foley-eq-fdec-{idx}"), "-F", false)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.set_eq_band_params(
                                                    idx,
                                                    (b.freq_hz / 1.25).max(EQ_MIN_FREQ_HZ),
                                                    b.gain_db,
                                                    b.q,
                                                    false,
                                                );
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    small_toggle(format!("foley-eq-finc-{idx}"), "+F", false)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.set_eq_band_params(
                                                    idx,
                                                    (b.freq_hz * 1.25).min(EQ_MAX_FREQ_HZ),
                                                    b.gain_db,
                                                    b.q,
                                                    false,
                                                );
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(format!("{:+.1} dB", b.gain_db))
                                .child(
                                    small_toggle(format!("foley-eq-gdec-{idx}"), "-G", false)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.set_eq_band_params(
                                                    idx,
                                                    b.freq_hz,
                                                    b.gain_db - 1.0,
                                                    b.q,
                                                    false,
                                                );
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    small_toggle(format!("foley-eq-ginc-{idx}"), "+G", false)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.set_eq_band_params(
                                                    idx,
                                                    b.freq_hz,
                                                    b.gain_db + 1.0,
                                                    b.q,
                                                    false,
                                                );
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(format!("Q {:.2}", b.q))
                                .child(
                                    small_toggle(format!("foley-eq-qdec-{idx}"), "-Q", false)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.set_eq_band_params(
                                                    idx,
                                                    b.freq_hz,
                                                    b.gain_db,
                                                    (b.q / 1.2).max(EQ_MIN_Q),
                                                    false,
                                                );
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    small_toggle(format!("foley-eq-qinc-{idx}"), "+Q", false)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.set_eq_band_params(
                                                    idx,
                                                    b.freq_hz,
                                                    b.gain_db,
                                                    (b.q * 1.2).min(EQ_MAX_Q),
                                                    false,
                                                );
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    small_toggle(format!("foley-eq-rm-{idx}"), "×", false)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.remove_eq_band(idx);
                                            }
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
        }

        div()
            .id("foley-editor-overlay")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .bg(rgba(0x000000aa))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("foley-editor-modal")
                    .w(px(920.0))
                    .max_h(px(720.0))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(BG_PANEL))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    // 1. Header
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .child(format!(
                                                "Foley Editor — {}",
                                                session.asset_name
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(format!("{sr} Hz · {duration_str}")),
                                    )
                                    .when(session.dirty, |row| {
                                        row.child(
                                            div()
                                                .px_1()
                                                .rounded_sm()
                                                .bg(rgb(BG_CARD))
                                                .text_xs()
                                                .text_color(rgb(ACCENT_AMBER))
                                                .child("* Modified"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .when(session.confirm_discard_on_close, |row| {
                                        row.child(
                                            small_toggle(
                                                "foley-editor-discard-close",
                                                "Discard & Close",
                                                true,
                                            )
                                            .on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.close_foley_editor_force();
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                        .child(
                                            small_toggle(
                                                "foley-editor-cancel-close",
                                                "Cancel",
                                                false,
                                            )
                                            .on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    if let Some(s) = &mut this.foley_editor {
                                                        s.confirm_discard_on_close = false;
                                                    }
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                    })
                                    .child(
                                        small_toggle("foley-editor-close", "Close", false)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.request_close_foley_editor();
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    // 2. Overview bar
                    .child(
                        div()
                            .id("foley-editor-overview")
                            .h(px(36.0))
                            .w_full()
                            .rounded_sm()
                            .bg(rgb(BG_TRACK))
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .child(
                                canvas(
                                    |bounds, _, _| bounds,
                                    move |bounds, _, window, _| {
                                        paint_foley_waveform(
                                            bounds,
                                            &overview_frames,
                                            0,
                                            overview_frames.len(),
                                            Some(FrameRange {
                                                start: main_view_start,
                                                end: main_view_end,
                                            }),
                                            None,
                                            window,
                                        );
                                    },
                                )
                                .size_full(),
                            ),
                    )
                    // 3. Main waveform canvas
                    .child(
                        div()
                            .id("foley-editor-waveform")
                            .h(px(160.0))
                            .w_full()
                            .rounded_sm()
                            .bg(rgb(BG_TRACK))
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| {
                                if let Some(s) = &mut this.foley_editor {
                                    let dy: f32 = ev.delta.pixel_delta(px(20.0)).y.into();
                                    let dx: f32 = ev.delta.pixel_delta(px(20.0)).x.into();
                                    if dx.abs() > dy.abs() {
                                        s.scroll_by_fraction(-dx * 0.002);
                                    } else if dy > 0.0 {
                                        s.zoom_by(1.15, 0.5);
                                    } else if dy < 0.0 {
                                        s.zoom_by(0.87, 0.5);
                                    }
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        let total = s.working_frames.len();
                                        let view_start = s.view_start;
                                        let view_end = s.view_end;
                                        let click_x: f32 = ev.position.x.into();
                                        // Approximate frame using last known or normalized modal width
                                        let approx_bounds = Bounds {
                                            origin: point(px(0.0), px(0.0)),
                                            size: size(px(888.0), px(160.0)),
                                        };
                                        let frame = frame_from_canvas_x(
                                            click_x.min(888.0),
                                            approx_bounds,
                                            view_start,
                                            view_end,
                                        )
                                        .min(total);
                                        s.drag_anchor_frame = Some(frame);
                                        s.set_selection(None);
                                        cx.notify();
                                    }
                                }),
                            )
                            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                                if let Some(s) = &mut this.foley_editor
                                    && let Some(anchor) = s.drag_anchor_frame
                                {
                                    let click_x: f32 = ev.position.x.into();
                                    let approx_bounds = Bounds {
                                        origin: point(px(0.0), px(0.0)),
                                        size: size(px(888.0), px(160.0)),
                                    };
                                    let cur = frame_from_canvas_x(
                                        click_x.min(888.0),
                                        approx_bounds,
                                        s.view_start,
                                        s.view_end,
                                    );
                                    s.set_selection(Some(FrameRange {
                                        start: anchor,
                                        end: cur,
                                    }));
                                    cx.notify();
                                }
                            }))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _, _, _| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.drag_anchor_frame = None;
                                    }
                                }),
                            )
                            .child(
                                canvas(
                                    |bounds, _, _| bounds,
                                    move |bounds, _, window, _| {
                                        paint_foley_waveform(
                                            bounds,
                                            &main_frames,
                                            main_view_start,
                                            main_view_end,
                                            main_selection,
                                            playhead_frame,
                                            window,
                                        );
                                    },
                                )
                                .size_full(),
                            ),
                    )
                    // 4. Zoom, scroll, selection & preview controls
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        small_toggle(
                                            "foley-play-preview",
                                            if session.preview_playing {
                                                "Stop"
                                            } else {
                                                "Play"
                                            },
                                            session.preview_playing,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.toggle_foley_editor_preview();
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(small_toggle("foley-zoom-in", "Zoom +", false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.zoom_in();
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(
                                        small_toggle("foley-zoom-out", "Zoom -", false).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                if let Some(s) = &mut this.foley_editor {
                                                    s.zoom_out();
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(small_toggle("foley-zoom-fit", "Fit", false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.zoom_fit();
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(small_toggle("foley-scroll-left", "<", false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.scroll_by_fraction(-0.25);
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(small_toggle("foley-scroll-right", ">", false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.scroll_by_fraction(0.25);
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(format!("{zoom_ratio:.1}x")),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child(sel_summary),
                            ),
                    )
                    // 5. Editing toolbar
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_wrap()
                            .child(
                                small_toggle("foley-trim", "Trim", false).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        if let Some(s) = &mut this.foley_editor
                                            && let Err(err) = s.trim_selection()
                                        {
                                            s.status_message = Some(err);
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                small_toggle("foley-cut", "Cut", false).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        if let Some(s) = &mut this.foley_editor
                                            && let Err(err) = s.cut_selection()
                                        {
                                            s.status_message = Some(err);
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                small_toggle("foley-auto-trim", "Auto Trim Silence", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(s) = &mut this.foley_editor
                                            && let Err(err) = s.auto_trim_silence()
                                        {
                                            s.status_message = Some(err);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(small_toggle("foley-fade-in", "Fade In", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.apply_fade(true);
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(small_toggle("foley-fade-out", "Fade Out", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.apply_fade(false);
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(
                                small_toggle(
                                    "foley-undo",
                                    format!("Undo ({})", session.undo_stack.len()),
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        if let Some(s) = &mut this.foley_editor {
                                            s.undo();
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                small_toggle(
                                    "foley-redo",
                                    format!("Redo ({})", session.redo_stack.len()),
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        if let Some(s) = &mut this.foley_editor {
                                            s.redo();
                                        }
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    // 6. EQ preview panel
                    .child(
                        div()
                            .p_2()
                            .rounded_sm()
                            .bg(rgb(BG_CARD))
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(rgb(TEXT_PRIMARY))
                                                    .child("Offline EQ Preview"),
                                            )
                                            .child(
                                                small_toggle(
                                                    "foley-eq-preview-toggle",
                                                    if session.eq_preview_enabled {
                                                        "EQ Preview: ON"
                                                    } else {
                                                        "EQ Preview: BYPASS"
                                                    },
                                                    session.eq_preview_enabled,
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if let Some(s) = &mut this.foley_editor {
                                                        s.eq_preview_enabled =
                                                            !s.eq_preview_enabled;
                                                    }
                                                    cx.notify();
                                                })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                small_toggle("foley-eq-flat", "Flat", false)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(s) = &mut this.foley_editor {
                                                            s.apply_eq_preset(FoleyEqPreset::Flat);
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                small_toggle(
                                                    "foley-eq-rumble",
                                                    "Rumble Cut",
                                                    false,
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if let Some(s) = &mut this.foley_editor {
                                                        s.apply_eq_preset(
                                                            FoleyEqPreset::FoleyRumbleCut,
                                                        );
                                                    }
                                                    cx.notify();
                                                })),
                                            )
                                            .child(
                                                small_toggle(
                                                    "foley-eq-presence",
                                                    "Voice Presence",
                                                    false,
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if let Some(s) = &mut this.foley_editor {
                                                        s.apply_eq_preset(
                                                            FoleyEqPreset::VoicePresence,
                                                        );
                                                    }
                                                    cx.notify();
                                                })),
                                            )
                                            .child(
                                                small_toggle("foley-eq-crisp", "Crisp", false)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(s) = &mut this.foley_editor {
                                                            s.apply_eq_preset(
                                                                FoleyEqPreset::CrispFoley,
                                                            );
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                small_toggle("foley-eq-add-band", "+ Band", false)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(s) = &mut this.foley_editor {
                                                            s.add_eq_band();
                                                        }
                                                        cx.notify();
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .h(px(64.0))
                                    .w_full()
                                    .rounded_sm()
                                    .bg(rgb(BG_TRACK))
                                    .border_1()
                                    .border_color(rgb(BORDER_SUBTLE))
                                    .child(
                                        canvas(
                                            |bounds, _, _| bounds,
                                            move |bounds, _, window, _| {
                                                paint_foley_eq_curve(
                                                    bounds,
                                                    &eq_for_curve,
                                                    sr as f32,
                                                    &mut eq_curve_cache.borrow_mut(),
                                                    window,
                                                );
                                            },
                                        )
                                        .size_full(),
                                    ),
                            )
                            .child(band_rows),
                    )
                    // 7. Export controls
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(ACCENT_GREEN))
                                    .child(session.status_message.unwrap_or_default()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        small_toggle("foley-save-new", "Save New", false).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.save_foley_editor(false);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle(
                                            "foley-save-overwrite",
                                            "Overwrite (Backup)",
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.save_foley_editor(true);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn paint_foley_waveform(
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

fn paint_foley_eq_curve(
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
