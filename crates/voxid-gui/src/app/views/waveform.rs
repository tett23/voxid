//! `views/waveform` submodule of `VoxidApp` (root ADR 0178).

use voxid::telemetry::RECORDING_CHANNEL_ID;

use crate::app::*;
use crate::ui::{BadgeTone, status_badge};

/// Formats the waveform card header `dBTP | LUFS` readout with fixed 6-char width fields (ADR 0143).
pub(crate) fn format_meter_readout(true_peak: f32, lufs: f32) -> String {
    format!("{true_peak:>6.1} dBTP | {lufs:>6.1} LUFS")
}

/// Minimum center-pane width (px) required to fit the waveform toolbar on a single row (ADR 0071).
pub const WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX: f32 = 540.0;

/// Pure layout plan for the waveform toolbar above the 2D waveform view (ADR 0071).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveformToolbarLayoutPlan {
    pub wraps: bool,
    pub wraps_onto_multiple_rows: bool,
    pub button_min_width_px: f32,
    pub button_min_height_px: f32,
    pub buttons_flex_shrink_zero: bool,
    pub clipped_button_count: usize,
}

/// Computes the waveform toolbar layout plan for a given center-pane width (ADR 0071).
#[must_use]
pub fn plan_waveform_toolbar_layout(available_width_px: f32) -> WaveformToolbarLayoutPlan {
    let spec = button_target_spec(InteractiveButtonKind::PillButton);
    let wraps_onto_multiple_rows = !available_width_px.is_finite()
        || available_width_px < WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX;
    WaveformToolbarLayoutPlan {
        wraps: true,
        wraps_onto_multiple_rows,
        button_min_width_px: spec.min_width_px,
        button_min_height_px: spec.min_height_px,
        buttons_flex_shrink_zero: true,
        clipped_button_count: 0,
    }
}

/// Minimum center-pane width (px) to fit the waveform toolbar including buffer presets on one row (ADR 0082).
pub const WAVEFORM_TOOLBAR_WITH_BUFFER_SINGLE_ROW_MIN_WIDTH_PX: f32 = 760.0;

/// Computes the waveform toolbar layout plan with optional buffer preset controls (ADR 0082).
#[must_use]
pub fn plan_waveform_toolbar_layout_with_buffer(
    available_width_px: f32,
    show_buffer_presets: bool,
) -> WaveformToolbarLayoutPlan {
    let spec = button_target_spec(InteractiveButtonKind::PillButton);
    let min_single_row_width = if show_buffer_presets {
        WAVEFORM_TOOLBAR_WITH_BUFFER_SINGLE_ROW_MIN_WIDTH_PX
    } else {
        WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX
    };
    let wraps_onto_multiple_rows =
        !available_width_px.is_finite() || available_width_px < min_single_row_width;
    WaveformToolbarLayoutPlan {
        wraps: true,
        wraps_onto_multiple_rows,
        button_min_width_px: spec.min_width_px,
        button_min_height_px: spec.min_height_px,
        buttons_flex_shrink_zero: true,
        clipped_button_count: 0,
    }
}

/// メーター表示下限 (dBFS) (ADR 0028)。
pub const METER_MIN_DB: f32 = -48.0;

/// メーター表示上限 (dBFS) (ADR 0028)。
pub const METER_MAX_DB: f32 = 0.0;

/// dBFS 目盛り位置 (ADR 0028)。
pub const METER_SCALE_TICKS_DB: [f32; 8] = [0.0, -3.0, -6.0, -12.0, -18.0, -24.0, -36.0, -48.0];

/// 縦型メーターのクリップ赤表示閾値 (dBFS / dBTP) (ADR 0049)。
pub const METER_CLIP_THRESHOLD_DB: f32 = -0.1;

/// dBFS 値を `[0.0, 1.0]` の縦型メーター高さ比率へ写像する (ADR 0028)。
#[must_use]
pub fn meter_db_to_ratio(db: f32) -> f32 {
    if db.is_nan() {
        return 0.0;
    }
    let clamped = db.clamp(METER_MIN_DB, METER_MAX_DB);
    ((clamped - METER_MIN_DB) / (METER_MAX_DB - METER_MIN_DB)).clamp(0.0, 1.0)
}

/// リニア振幅値を dBFS へ変換する (ADR 0028)。
#[must_use]
pub fn linear_to_dbfs(linear: f32) -> f32 {
    if linear.is_nan() {
        return METER_MIN_DB;
    }
    20.0 * linear.max(1e-6).log10()
}

/// 縦型ステレオレベルメーター対 (`In L/R`, `Out L/R`) の表示用データ (ADR 0028)。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackMeterLevels {
    pub in_l_ratio: f32,
    pub in_r_ratio: f32,
    pub in_peak_l_ratio: f32,
    pub in_peak_r_ratio: f32,
    pub out_l_ratio: f32,
    pub out_r_ratio: f32,
    pub out_peak_hold_ratio: f32,
    pub in_clipped: bool,
    pub out_clipped: bool,
}

impl TrackMeterLevels {
    /// チャンネル状態と波形履歴から縦型メーター表示用の比率とクリップ状態を算出する。
    #[must_use]
    pub fn from_channel_and_history(
        ch: &ChannelMixerState,
        history: Option<&TrackWaveformHistory>,
    ) -> Self {
        let latest = history.and_then(|h| h.buckets.back());
        let in_rms_l_db = latest.map_or(METER_MIN_DB, |b| linear_to_dbfs(b.rms_l_linear));
        let in_rms_r_db = latest.map_or(METER_MIN_DB, |b| linear_to_dbfs(b.rms_r_linear));
        let in_peak_l_db = latest.map_or(METER_MIN_DB, |b| linear_to_dbfs(b.peak_l_linear));
        let in_peak_r_db = latest.map_or(METER_MIN_DB, |b| linear_to_dbfs(b.peak_r_linear));
        let latched = history.is_some_and(|h| h.clip_latched);
        let in_true_peak_hold_db = history.map_or(METER_MIN_DB, |h| h.true_peak_hold_dbtp);
        let in_clipped = latched
            || in_peak_l_db >= METER_CLIP_THRESHOLD_DB
            || in_peak_r_db >= METER_CLIP_THRESHOLD_DB
            || in_true_peak_hold_db >= METER_CLIP_THRESHOLD_DB;

        let gain_lin = if ch.enabled {
            10.0_f32.powf(ch.gain_db / 20.0)
        } else {
            0.0
        };
        let pan_l = (1.0 - ch.pan.max(0.0)).clamp(0.0, 1.0);
        let pan_r = (1.0 + ch.pan.min(0.0)).clamp(0.0, 1.0);

        let out_rms_l_db = latest.map_or(METER_MIN_DB, |b| {
            linear_to_dbfs(b.rms_l_linear * gain_lin * pan_l)
        });
        let out_rms_r_db = latest.map_or(METER_MIN_DB, |b| {
            linear_to_dbfs(b.rms_r_linear * gain_lin * pan_r)
        });
        let out_peak_l_db = latest.map_or(METER_MIN_DB, |b| {
            linear_to_dbfs(b.peak_l_linear * gain_lin * pan_l)
        });
        let out_peak_r_db = latest.map_or(METER_MIN_DB, |b| {
            linear_to_dbfs(b.peak_r_linear * gain_lin * pan_r)
        });
        let out_peak_hold_db = if ch.enabled {
            history.map_or(METER_MIN_DB, |h| h.true_peak_hold_dbtp + ch.gain_db)
        } else {
            METER_MIN_DB
        };
        let out_clipped = (ch.enabled && latched)
            || out_peak_l_db >= METER_CLIP_THRESHOLD_DB
            || out_peak_r_db >= METER_CLIP_THRESHOLD_DB
            || out_peak_hold_db >= METER_CLIP_THRESHOLD_DB;

        Self {
            in_l_ratio: meter_db_to_ratio(in_rms_l_db),
            in_r_ratio: meter_db_to_ratio(in_rms_r_db),
            in_peak_l_ratio: meter_db_to_ratio(in_peak_l_db),
            in_peak_r_ratio: meter_db_to_ratio(in_peak_r_db),
            out_l_ratio: meter_db_to_ratio(out_rms_l_db),
            out_r_ratio: meter_db_to_ratio(out_rms_r_db),
            out_peak_hold_ratio: meter_db_to_ratio(out_peak_hold_db),
            in_clipped,
            out_clipped,
        }
    }
}

/// Detail horizontal column step in pixels for HiDPI or zoomed waveforms (ADR 0165).
pub const WAVEFORM_COLUMN_STEP_DETAIL_PX: f32 = 1.0;

/// Default horizontal column step in pixels for waveform decimation (ADR 0165).
pub const WAVEFORM_COLUMN_STEP_DEFAULT_PX: f32 = 2.0;

/// Coarse fallback horizontal column step in pixels under heavy track load (ADR 0165).
pub const WAVEFORM_COLUMN_STEP_COARSE_PX: f32 = 4.0;

/// Default horizontal column step in pixels for waveform decimation (ADR 0035, ADR 0165).
pub const WAVEFORM_COLUMN_STEP_PX: f32 = WAVEFORM_COLUMN_STEP_DEFAULT_PX;

/// Maximum number of rendered columns per track (ADR 0165).
pub const WAVEFORM_MAX_COLUMNS_PER_TRACK: usize = 768;

/// Total per-frame waveform quad budget across all visible tracks (`768 * 6`, ADR 0165).
pub const WAVEFORM_FRAME_QUAD_BUDGET: usize = 4_608;

/// Adaptive waveform rendering plan returned by [`plan_waveform_render_budget`] (ADR 0165).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveformRenderPlan {
    pub step_px: f32,
    pub max_cols: usize,
    pub quads_per_col: usize,
    pub interpolate_envelope: bool,
}

/// Computes `(step_px, max_cols, quads_per_col, interpolate_envelope)` within [`WAVEFORM_FRAME_QUAD_BUDGET`] (ADR 0165).
#[must_use]
pub fn plan_waveform_render_budget(
    width_px: f32,
    display_scale: f32,
    visible_tracks: usize,
    visible_buckets: usize,
    time_zoom: f32,
) -> WaveformRenderPlan {
    if !width_px.is_finite() || width_px <= 1.0 || visible_tracks == 0 {
        return WaveformRenderPlan {
            step_px: WAVEFORM_COLUMN_STEP_DEFAULT_PX,
            max_cols: 0,
            quads_per_col: 2,
            interpolate_envelope: false,
        };
    }
    let scale = if display_scale.is_finite() && display_scale > 0.0 {
        display_scale
    } else {
        1.0
    };
    let zoom = UiLayoutConfig::clamp_waveform_time_zoom(time_zoom);
    let mut step_px = if scale >= 2.0 || zoom >= 2.0 {
        WAVEFORM_COLUMN_STEP_DETAIL_PX
    } else {
        WAVEFORM_COLUMN_STEP_DEFAULT_PX
    };
    let px_per_bucket = width_px / visible_buckets.max(1) as f32;
    let want_detail_quads = px_per_bucket > 2.0;
    let mut quads_per_col = if want_detail_quads { 6 } else { 4 };
    let mut max_cols = waveform_max_columns(width_px, step_px).min(WAVEFORM_MAX_COLUMNS_PER_TRACK);

    let within_budget = |cols: usize, qpc: usize| -> bool {
        visible_tracks.saturating_mul(cols).saturating_mul(qpc) <= WAVEFORM_FRAME_QUAD_BUDGET
    };

    if !within_budget(max_cols, quads_per_col) && quads_per_col > 4 {
        quads_per_col = 4;
    }
    if !within_budget(max_cols, quads_per_col) && step_px < WAVEFORM_COLUMN_STEP_DEFAULT_PX {
        step_px = WAVEFORM_COLUMN_STEP_DEFAULT_PX;
        max_cols = waveform_max_columns(width_px, step_px).min(WAVEFORM_MAX_COLUMNS_PER_TRACK);
    }
    if !within_budget(max_cols, quads_per_col) && quads_per_col > 2 {
        quads_per_col = 2;
    }
    if !within_budget(max_cols, quads_per_col) && step_px < WAVEFORM_COLUMN_STEP_COARSE_PX {
        step_px = WAVEFORM_COLUMN_STEP_COARSE_PX;
        max_cols = waveform_max_columns(width_px, step_px).min(WAVEFORM_MAX_COLUMNS_PER_TRACK);
    }
    if !within_budget(max_cols, quads_per_col) {
        max_cols = (WAVEFORM_FRAME_QUAD_BUDGET / visible_tracks.saturating_mul(2)).max(1);
    }

    WaveformRenderPlan {
        step_px,
        max_cols,
        quads_per_col,
        interpolate_envelope: want_detail_quads && quads_per_col == 6,
    }
}

/// Computes the number of visible 2 ms sub-buckets after applying horizontal `time_zoom` (ADR 0165).
#[must_use]
pub fn effective_waveform_bucket_count(timebase: Timebase, time_zoom: f32) -> usize {
    let base = timebase.visible_bucket_count().max(1) as f32;
    let zoom = UiLayoutConfig::clamp_waveform_time_zoom(time_zoom);
    ((base / zoom).round() as usize).clamp(1, MAX_HISTORY_BUCKETS)
}

/// Formats the effective horizontal waveform time window for `waveform-time-window-readout` (ADR 0165).
#[must_use]
pub fn format_waveform_time_window(timebase: Timebase, time_zoom: f32) -> String {
    let buckets = effective_waveform_bucket_count(timebase, time_zoom);
    let ms = buckets as f32 * 2.0;
    if ms < 1_000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.1} s", ms / 1_000.0)
    }
}

/// Clamps RMS core quad height so `0.0 <= rms_h <= peak_h <= lane_h` (ADR 0165 I4).
#[inline]
pub(crate) fn clamp_waveform_rms_height(rms_h: f32, peak_h: f32, lane_h: f32) -> f32 {
    let safe_lane = if lane_h.is_finite() && lane_h > 0.0 {
        lane_h
    } else {
        0.0
    };
    let safe_peak = if peak_h.is_finite() {
        peak_h.clamp(0.0, safe_lane)
    } else {
        0.0
    };
    let safe_rms = if rms_h.is_finite() {
        rms_h.max(0.0)
    } else {
        0.0
    };
    safe_rms.min(safe_peak)
}

/// Heading of the recording row: the file name of the running recording (root ADR 0237).
#[must_use]
pub fn recording_row_title(output_path: Option<&str>) -> String {
    output_path
        .and_then(|path| std::path::Path::new(path).file_name())
        .map_or_else(
            || "Recording".to_string(),
            |name| format!("Recording: {}", name.to_string_lossy()),
        )
}

/// Aggregated waveform column bin produced by [`decimate_waveform_buckets`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecimatedWaveformColumn {
    pub start_bucket: usize,
    pub end_bucket: usize,
    pub peak_l_linear: f32,
    pub rms_l_linear: f32,
    pub peak_r_linear: f32,
    pub rms_r_linear: f32,
}

/// Computes the maximum number of waveform columns for canvas width `w` and `step_px`.
///
/// Returns `0` when `w <= 1.0` or `step_px <= 0.0`.
#[must_use]
pub fn waveform_max_columns(w: f32, step_px: f32) -> usize {
    if !w.is_finite() || w <= 1.0 || !step_px.is_finite() || step_px <= 0.0 {
        return 0;
    }
    ((w / step_px).ceil() as usize).max(1)
}

/// Appends at most the last `count` buckets from `deque` into `out` via `as_slices()`
/// and returns the appended range within `out` (ADR 0181).
pub(crate) fn append_trailing_waveform_buckets(
    deque: &VecDeque<WaveformBucket>,
    count: usize,
    out: &mut Vec<WaveformBucket>,
) -> std::ops::Range<usize> {
    let start = out.len();
    let len = deque.len();
    let take = count.min(len);
    if take == 0 {
        return start..start;
    }
    let needed = start.saturating_add(take);
    if out.capacity() < needed {
        out.reserve(needed - out.capacity());
    }
    let skip = len - take;
    let (head, tail) = deque.as_slices();
    if skip < head.len() {
        out.extend_from_slice(&head[skip..]);
        out.extend_from_slice(tail);
    } else {
        let tail_skip = skip - head.len();
        out.extend_from_slice(&tail[tail_skip..]);
    }
    start..out.len()
}

/// Aggregates `buckets` into at most `max_cols` column bins, writing into `out` to reuse capacity (ADR 0181).
pub fn decimate_waveform_buckets_into(
    buckets: &[WaveformBucket],
    max_cols: usize,
    out: &mut Vec<DecimatedWaveformColumn>,
) {
    out.clear();
    if buckets.is_empty() || max_cols == 0 {
        return;
    }
    let n = buckets.len();
    let cols = n.min(max_cols);
    if out.capacity() < cols {
        out.reserve(cols - out.capacity());
    }
    for col in 0..cols {
        let lo = col * n / cols;
        let hi = ((col + 1) * n / cols).max(lo + 1);
        let mut peak_l = 0.0_f32;
        let mut rms_l = 0.0_f32;
        let mut peak_r = 0.0_f32;
        let mut rms_r = 0.0_f32;
        for b in &buckets[lo..hi] {
            peak_l = peak_l.max(b.peak_l_linear.max(0.0));
            rms_l = rms_l.max(b.rms_l_linear.max(0.0));
            peak_r = peak_r.max(b.peak_r_linear.max(0.0));
            rms_r = rms_r.max(b.rms_r_linear.max(0.0));
        }
        out.push(DecimatedWaveformColumn {
            start_bucket: lo,
            end_bucket: hi,
            peak_l_linear: peak_l,
            rms_l_linear: rms_l,
            peak_r_linear: peak_r,
            rms_r_linear: rms_r,
        });
    }
}

/// Aggregates `buckets` into at most `max_cols` column bins by taking per-column maxima.
///
/// Returns an empty `Vec` when `buckets` is empty or `max_cols == 0`.
pub fn decimate_waveform_buckets(
    buckets: &[WaveformBucket],
    max_cols: usize,
) -> Vec<DecimatedWaveformColumn> {
    let mut out = Vec::new();
    decimate_waveform_buckets_into(buckets, max_cols, &mut out);
    out
}

pub(crate) fn waveform_amplitude_ratio(linear: f32, waveform_zoom: f32) -> f32 {
    if !linear.is_finite() {
        return 0.0;
    }
    let zoom = UiLayoutConfig::clamp_waveform_zoom(waveform_zoom);
    let scaled = linear.max(0.0) * zoom;
    if !scaled.is_finite() {
        return 1.0;
    }
    shape_waveform_sample(scaled).clamp(0.0, 1.0)
}

pub(crate) fn step_waveform_zoom(current: f32, delta: f32) -> f32 {
    UiLayoutConfig::clamp_waveform_zoom(UiLayoutConfig::clamp_waveform_zoom(current) + delta)
}

pub(crate) fn step_waveform_time_zoom(current: f32, direction: f32) -> f32 {
    let cur = UiLayoutConfig::clamp_waveform_time_zoom(current);
    let step = if cur >= 2.0 { 0.5 } else { 0.25 };
    let delta = if direction >= 0.0 { step } else { -step };
    UiLayoutConfig::clamp_waveform_time_zoom(cur + delta)
}

pub(crate) fn scroll_waveform_time_zoom(current: f32, delta_y: f32) -> Option<f32> {
    if !delta_y.is_finite() || delta_y.abs() < 0.01 {
        return None;
    }
    let factor = if delta_y > 0.0 { 1.1 } else { 1.0 / 1.1 };
    let old_zoom = UiLayoutConfig::clamp_waveform_time_zoom(current);
    let new_zoom = UiLayoutConfig::clamp_waveform_time_zoom(old_zoom * factor);
    ((new_zoom - old_zoom).abs() >= 1e-4).then_some(new_zoom)
}

pub(crate) fn scroll_waveform_zoom(
    current: f32,
    delta_y: f32,
    modifiers_zoom: bool,
) -> Option<f32> {
    if !modifiers_zoom || !delta_y.is_finite() || delta_y.abs() < 0.01 {
        return None;
    }
    let factor = if delta_y > 0.0 { 1.1 } else { 1.0 / 1.1 };
    let old_zoom = UiLayoutConfig::clamp_waveform_zoom(current);
    let new_zoom = UiLayoutConfig::clamp_waveform_zoom(old_zoom * factor);
    ((new_zoom - old_zoom).abs() >= 1e-4).then_some(new_zoom)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum WaveformScrollIntent {
    /// Unmodified wheel/trackpad scroll: do not zoom, do not call stop_propagation().
    VerticalScrollPassThrough,
    /// Cmd/Ctrl + scroll without Shift: update waveform_time_zoom and stop_propagation().
    HorizontalTimeZoom { delta_y: f32 },
    /// Shift + scroll (with or without Cmd/Ctrl): update waveform_zoom using primary axis delta and stop_propagation().
    VerticalAmplitudeZoom { delta: f32 },
}

#[must_use]
pub(crate) fn primary_waveform_scroll_delta(delta: gpui::Point<gpui::Pixels>) -> f32 {
    let dx: f32 = delta.x.into();
    let dy: f32 = delta.y.into();
    if dy.abs() >= dx.abs() { dy } else { dx }
}

#[must_use]
pub(crate) fn classify_waveform_scroll(
    delta: gpui::Point<gpui::Pixels>,
    modifiers: gpui::Modifiers,
) -> WaveformScrollIntent {
    if modifiers.shift {
        WaveformScrollIntent::VerticalAmplitudeZoom {
            delta: primary_waveform_scroll_delta(delta),
        }
    } else if modifiers.platform || modifiers.control {
        WaveformScrollIntent::HorizontalTimeZoom {
            delta_y: delta.y.into(),
        }
    } else {
        WaveformScrollIntent::VerticalScrollPassThrough
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn paint_waveform_canvas(
    bounds: Bounds<Pixels>,
    buckets: &[WaveformBucket],
    timebase: Timebase,
    waveform_zoom: f32,
    waveform_time_zoom: f32,
    visible_tracks: usize,
    scratch_cols: &mut Vec<DecimatedWaveformColumn>,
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
    let lane_h = (h * 0.5 - 3.0).max(1.0);

    // Perceptual dBFS grid lines (0, -6, -12, -24, -48 dBFS)
    for db in [0.0_f32, -6.0, -12.0, -24.0, -48.0] {
        let shaped_norm = shape_waveform_sample(10.0_f32.powf(db / 20.0)).clamp(0.0, 1.0);
        let dy = lane_h * shaped_norm;
        for gy in [mid_y - dy, mid_y + 1.0 + dy] {
            window.paint_quad(quad(
                Bounds {
                    origin: point(px(x0), px(gy)),
                    size: size(px(w), px(1.0)),
                },
                gpui::Corners::default(),
                rgb(0x232834),
                gpui::Edges::default(),
                gpui::transparent_black(),
                gpui::BorderStyle::Solid,
            ));
        }
    }

    // Center L/R separator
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

    if buckets.is_empty() {
        return;
    }

    let total = effective_waveform_bucket_count(timebase, waveform_time_zoom).max(1);
    let display_scale = window.scale_factor();
    let plan = plan_waveform_render_budget(
        w,
        display_scale,
        visible_tracks.max(1),
        total,
        waveform_time_zoom,
    );
    if plan.max_cols == 0 {
        return;
    }

    let step_w = w / total as f32;
    let start_idx = total.saturating_sub(buckets.len());

    let paint_col = |window: &mut Window,
                     bx: f32,
                     bar_w: f32,
                     peak_l_lin: f32,
                     rms_l_lin: f32,
                     peak_r_lin: f32,
                     rms_r_lin: f32| {
        let peak_l =
            (waveform_amplitude_ratio(peak_l_lin, waveform_zoom) * lane_h).clamp(0.0, lane_h);
        let peak_r =
            (waveform_amplitude_ratio(peak_r_lin, waveform_zoom) * lane_h).clamp(0.0, lane_h);
        let draw_peak_l = peak_l.max(1.0);
        let draw_peak_r = peak_r.max(1.0);
        let top_l = mid_y - draw_peak_l;

        // Peak envelope layer (all modes) via paint_quad only (ADR 0034 I3, ADR 0165 I4).
        window.paint_quad(quad(
            Bounds {
                origin: point(px(bx), px(top_l)),
                size: size(px(bar_w), px(draw_peak_l)),
            },
            gpui::Corners::default(),
            rgba((WAVE_PEAK_L << 8) | u32::from(WAVE_PEAK_ALPHA)),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
        window.paint_quad(quad(
            Bounds {
                origin: point(px(bx), px(mid_y + 1.0)),
                size: size(px(bar_w), px(draw_peak_r)),
            },
            gpui::Corners::default(),
            rgba((WAVE_PEAK_R << 8) | u32::from(WAVE_PEAK_ALPHA)),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));

        // RMS core layer (quads_per_col >= 4), strictly clamped to peak height (ADR 0165 I4).
        if plan.quads_per_col >= 4 {
            let rms_l = clamp_waveform_rms_height(
                waveform_amplitude_ratio(rms_l_lin, waveform_zoom) * lane_h,
                peak_l,
                lane_h,
            );
            let rms_r = clamp_waveform_rms_height(
                waveform_amplitude_ratio(rms_r_lin, waveform_zoom) * lane_h,
                peak_r,
                lane_h,
            );
            if rms_l > 0.0 {
                let draw_rms_l = rms_l.max(1.0).min(draw_peak_l);
                window.paint_quad(quad(
                    Bounds {
                        origin: point(px(bx), px(mid_y - draw_rms_l)),
                        size: size(px(bar_w), px(draw_rms_l)),
                    },
                    gpui::Corners::default(),
                    rgba((WAVE_RMS_L << 8) | 0xe0),
                    gpui::Edges::default(),
                    gpui::transparent_black(),
                    gpui::BorderStyle::Solid,
                ));
            }
            if rms_r > 0.0 {
                let draw_rms_r = rms_r.max(1.0).min(draw_peak_r);
                window.paint_quad(quad(
                    Bounds {
                        origin: point(px(bx), px(mid_y + 1.0)),
                        size: size(px(bar_w), px(draw_rms_r)),
                    },
                    gpui::Corners::default(),
                    rgba((WAVE_RMS_R << 8) | 0xe0),
                    gpui::Edges::default(),
                    gpui::transparent_black(),
                    gpui::BorderStyle::Solid,
                ));
            }
        }

        // Peak cap layer in detail zoom mode (quads_per_col == 6).
        if plan.quads_per_col == 6 {
            window.paint_quad(quad(
                Bounds {
                    origin: point(px(bx), px(top_l)),
                    size: size(px(bar_w), px(1.0)),
                },
                gpui::Corners::default(),
                rgba((WAVE_PEAK_L << 8) | 0xf0),
                gpui::Edges::default(),
                gpui::transparent_black(),
                gpui::BorderStyle::Solid,
            ));
            window.paint_quad(quad(
                Bounds {
                    origin: point(px(bx), px(mid_y + 1.0 + (draw_peak_r - 1.0).max(0.0))),
                    size: size(px(bar_w), px(1.0)),
                },
                gpui::Corners::default(),
                rgba((WAVE_PEAK_R << 8) | 0xf0),
                gpui::Edges::default(),
                gpui::transparent_black(),
                gpui::BorderStyle::Solid,
            ));
        }
    };

    if plan.interpolate_envelope && buckets.len() >= 2 && buckets.len() < plan.max_cols {
        let n = buckets.len();
        let x_start = x0 + start_idx as f32 * step_w;
        let span_w = n as f32 * step_w;
        let sub_cols =
            ((span_w / WAVEFORM_COLUMN_STEP_DETAIL_PX).ceil() as usize).clamp(1, plan.max_cols);
        let col_step = span_w / sub_cols as f32;
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        for i in 0..sub_cols {
            let t_pos = if sub_cols <= 1 {
                0.0
            } else {
                i as f32 / (sub_cols - 1) as f32 * (n - 1) as f32
            };
            let idx0 = (t_pos.floor() as usize).min(n - 1);
            let idx1 = (idx0 + 1).min(n - 1);
            let frac = (t_pos - idx0 as f32).clamp(0.0, 1.0);
            let a = &buckets[idx0];
            let b = &buckets[idx1];
            paint_col(
                window,
                x_start + i as f32 * col_step,
                col_step.max(1.0),
                lerp(a.peak_l_linear.max(0.0), b.peak_l_linear.max(0.0), frac),
                lerp(a.rms_l_linear.max(0.0), b.rms_l_linear.max(0.0), frac),
                lerp(a.peak_r_linear.max(0.0), b.peak_r_linear.max(0.0), frac),
                lerp(a.rms_r_linear.max(0.0), b.rms_r_linear.max(0.0), frac),
            );
        }
        return;
    }

    decimate_waveform_buckets_into(buckets, plan.max_cols, scratch_cols);
    for col in scratch_cols.iter() {
        let bx = x0 + (start_idx + col.start_bucket) as f32 * step_w;
        let bar_w = ((col.end_bucket - col.start_bucket) as f32 * step_w).max(1.0);
        paint_col(
            window,
            bx,
            bar_w,
            col.peak_l_linear,
            col.rms_l_linear,
            col.peak_r_linear,
            col.rms_r_linear,
        );
    }
}

pub(in crate::app) fn paint_meter_bar_segments(
    window: &mut Window,
    x: f32,
    bar_bottom: f32,
    bar_w: f32,
    bar_h: f32,
    ratio: f32,
) {
    let clamped = ratio.clamp(0.0, 1.0);
    if clamped <= 0.0 || bar_h <= 0.0 {
        return;
    }

    let amber_start = meter_db_to_ratio(-6.0);
    let red_start = meter_db_to_ratio(-1.5);
    let bands = [
        (0.0_f32, amber_start, ACCENT_GREEN),
        (amber_start, red_start, ACCENT_AMBER),
        (red_start, 1.0_f32, ACCENT_RED),
    ];

    for (band_min, band_max, color) in bands {
        let top = clamped.min(band_max);
        if top > band_min {
            let y_top = bar_bottom - top * bar_h;
            let seg_h = (top - band_min) * bar_h;
            window.paint_quad(quad(
                Bounds {
                    origin: point(px(x), px(y_top)),
                    size: size(px(bar_w), px(seg_h.max(1.0))),
                },
                gpui::Corners::default(),
                rgb(color),
                gpui::Edges::default(),
                gpui::transparent_black(),
                gpui::BorderStyle::Solid,
            ));
        }
    }
}

pub(in crate::app) fn paint_peak_hold_tick(
    window: &mut Window,
    x: f32,
    bar_bottom: f32,
    bar_w: f32,
    bar_h: f32,
    peak_ratio: f32,
) {
    let clamped = peak_ratio.clamp(0.0, 1.0);
    if clamped <= 0.0 || bar_h <= 0.0 {
        return;
    }
    let color = if clamped >= meter_db_to_ratio(-1.5) {
        ACCENT_RED
    } else if clamped >= meter_db_to_ratio(-6.0) {
        ACCENT_AMBER
    } else {
        0xffffff
    };
    let y = (bar_bottom - clamped * bar_h - 1.0).max(bar_bottom - bar_h);
    window.paint_quad(quad(
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(bar_w), px(2.0)),
        },
        gpui::Corners::default(),
        rgb(color),
        gpui::Edges::default(),
        gpui::transparent_black(),
        gpui::BorderStyle::Solid,
    ));
}

/// Number of dB scale labels stacked beside the meter bars (root ADR 0231).
pub const METER_SCALE_LABEL_COUNT: usize = 5;
/// Font size (px at `1.0x`) of the dB scale labels (root ADR 0231).
pub const METER_SCALE_LABEL_FONT_PX: f32 = 10.0;
/// Font size (px at `1.0x`) of the `In` / `Out` labels (root ADR 0231).
pub const METER_IO_LABEL_FONT_PX: f32 = 11.0;
/// Unscaled meter chrome: borders `2` + vertical padding `6` + row gap `2` (root ADR 0231).
pub const METER_FIXED_CHROME_PX: f32 = 10.0;

/// Row height (px) that fits the whole meter content at `text_scale` (root ADR 0231).
///
/// Each text line is rounded up so pixel snapping never leaves the row short.
#[must_use]
pub fn waveform_meter_row_height_px(text_scale: f32) -> f32 {
    let scale = crate::ui::normalize_text_scale(text_scale);
    let line = |font_px: f32| (font_px * crate::ui::tokens::LINE_HEIGHT_MIN_RATIO * scale).ceil();
    METER_FIXED_CHROME_PX
        + METER_SCALE_LABEL_COUNT as f32 * line(METER_SCALE_LABEL_FONT_PX)
        + line(METER_IO_LABEL_FONT_PX)
}

/// Fixed-width column to the right of every waveform canvas; it aligns the time axes of the rows.
fn meter_column() -> gpui::Div {
    div()
        .w(gpui::rems(6.75))
        .min_w(px(108.0))
        .h_full()
        .flex_shrink_0()
}

pub(in crate::app) fn render_vertical_stereo_meters(
    cid: ChannelId,
    levels: TrackMeterLevels,
) -> impl IntoElement {
    meter_column()
        .debug_selector(move || format!("meter-box-{}", cid.0))
        .bg(rgb(BG_WINDOW))
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .rounded_sm()
        .px(px(4.0))
        .py(px(3.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex_1()
                .w_full()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(2.0))
                .child(
                    div().flex_1().h_full().child(
                        canvas(
                            move |_bounds, _window, _cx| levels,
                            move |bounds: Bounds<Pixels>,
                                  levels: TrackMeterLevels,
                                  window: &mut Window,
                                  _cx: &mut App| {
                                let w: f32 = bounds.size.width.into();
                                let h: f32 = bounds.size.height.into();
                                if w <= 12.0 || h <= 10.0 {
                                    return;
                                }
                                let x0: f32 = bounds.origin.x.into();
                                let y0: f32 = bounds.origin.y.into();

                                let led_h = 4.0_f32;
                                let led_gap = 2.0_f32;
                                let bar_top = y0 + led_h + led_gap;
                                let bar_h = (h - led_h - led_gap).max(4.0);
                                let bar_bottom = bar_top + bar_h;

                                let ruler_w = 10.0_f32;
                                let pair_gap = 2.0_f32;
                                let ch_gap = 2.0_f32;
                                let bar_w =
                                    ((w - ruler_w - pair_gap * 2.0 - ch_gap * 2.0) / 4.0).max(4.0);

                                let in_l_x = x0;
                                let in_r_x = in_l_x + bar_w + ch_gap;
                                let ruler_x = in_r_x + bar_w + pair_gap;
                                let out_l_x = ruler_x + ruler_w + pair_gap;
                                let out_r_x = out_l_x + bar_w + ch_gap;

                                // Clip indicator LEDs at the top of In and Out stereo pairs.
                                for (pair_x, clipped) in
                                    [(in_l_x, levels.in_clipped), (out_l_x, levels.out_clipped)]
                                {
                                    window.paint_quad(quad(
                                        Bounds {
                                            origin: point(px(pair_x), px(y0)),
                                            size: size(px(bar_w * 2.0 + ch_gap), px(led_h)),
                                        },
                                        gpui::Corners::default(),
                                        rgb(if clipped { ACCENT_RED } else { 0x262934 }),
                                        gpui::Edges::default(),
                                        gpui::transparent_black(),
                                        gpui::BorderStyle::Solid,
                                    ));
                                }

                                // Meter channel backgrounds.
                                for bx in [in_l_x, in_r_x, out_l_x, out_r_x] {
                                    window.paint_quad(quad(
                                        Bounds {
                                            origin: point(px(bx), px(bar_top)),
                                            size: size(px(bar_w), px(bar_h)),
                                        },
                                        gpui::Corners::default(),
                                        rgb(BG_CARD),
                                        gpui::Edges::default(),
                                        gpui::transparent_black(),
                                        gpui::BorderStyle::Solid,
                                    ));
                                }

                                // dBFS scale ticks (0, -3, -6, -12, -18, -24, -36, -48).
                                for db in METER_SCALE_TICKS_DB {
                                    let tick_y = (bar_bottom - meter_db_to_ratio(db) * bar_h)
                                        .clamp(bar_top, bar_bottom - 1.0);
                                    let tick_color = if db >= -3.0 {
                                        ACCENT_RED
                                    } else if db >= -6.0 {
                                        ACCENT_AMBER
                                    } else {
                                        BORDER_SUBTLE
                                    };
                                    window.paint_quad(quad(
                                        Bounds {
                                            origin: point(px(ruler_x + 1.0), px(tick_y)),
                                            size: size(px(ruler_w - 2.0), px(1.0)),
                                        },
                                        gpui::Corners::default(),
                                        rgb(tick_color),
                                        gpui::Edges::default(),
                                        gpui::transparent_black(),
                                        gpui::BorderStyle::Solid,
                                    ));
                                }

                                // Bar fills + peak-hold ticks for In L/R and Out L/R.
                                paint_meter_bar_segments(
                                    window,
                                    in_l_x,
                                    bar_bottom,
                                    bar_w,
                                    bar_h,
                                    levels.in_l_ratio,
                                );
                                paint_meter_bar_segments(
                                    window,
                                    in_r_x,
                                    bar_bottom,
                                    bar_w,
                                    bar_h,
                                    levels.in_r_ratio,
                                );
                                paint_meter_bar_segments(
                                    window,
                                    out_l_x,
                                    bar_bottom,
                                    bar_w,
                                    bar_h,
                                    levels.out_l_ratio,
                                );
                                paint_meter_bar_segments(
                                    window,
                                    out_r_x,
                                    bar_bottom,
                                    bar_w,
                                    bar_h,
                                    levels.out_r_ratio,
                                );

                                paint_peak_hold_tick(
                                    window,
                                    in_l_x,
                                    bar_bottom,
                                    bar_w,
                                    bar_h,
                                    levels.in_peak_l_ratio,
                                );
                                paint_peak_hold_tick(
                                    window,
                                    in_r_x,
                                    bar_bottom,
                                    bar_w,
                                    bar_h,
                                    levels.in_peak_r_ratio,
                                );
                                paint_peak_hold_tick(
                                    window,
                                    out_l_x,
                                    bar_bottom,
                                    bar_w * 2.0 + ch_gap,
                                    bar_h,
                                    levels.out_peak_hold_ratio,
                                );
                            },
                        )
                        .size_full(),
                    ),
                )
                .child(
                    div()
                        .min_w(gpui::rems(1.75))
                        .h_full()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .items_end()
                        .text_size(crate::ui::rem_from_base_px(METER_SCALE_LABEL_FONT_PX))
                        .line_height(gpui::relative(crate::ui::tokens::LINE_HEIGHT_MIN_RATIO))
                        .text_color(rgb(TEXT_MUTED))
                        .child("0")
                        .child("-6")
                        .child("-12")
                        .child("-24")
                        .child("-48"),
                ),
        )
        .child(
            div()
                .debug_selector(move || format!("meter-io-labels-{}", cid.0))
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .pr(gpui::rems(1.875))
                .text_size(crate::ui::rem_from_base_px(METER_IO_LABEL_FONT_PX))
                .line_height(gpui::relative(crate::ui::tokens::LINE_HEIGHT_MIN_RATIO))
                .text_color(rgb(TEXT_MUTED))
                .child("In")
                .child("Out"),
        )
}

impl VoxidApp {
    pub(in crate::app) fn render_center_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = plan_shell_reflow_layout(
            self.last_viewport_size.get().0,
            self.last_viewport_size.get().1,
        )
        .mode
            == ReflowMode::SinglePane;
        let mode = self.state.center_pane_mode;
        let (wf_active, ne_active, eq_active, split_active) = self.center_toolbar_active_states();

        // While the deck is closed, the toolbar names what is still sounding (root ADR 0232).
        let deck_playing_label = (!narrow && !self.show_bottom_deck)
            .then(|| self.deck_playing_summary().label())
            .flatten();

        let center_toolbar = div()
            .id("center-toolbar")
            .debug_selector(|| "center-toolbar".to_string())
            .w_full()
            .min_h(px(40.0))
            // Wrapped rows must not be cut when the pane is short (root ADR 0232).
            .flex_shrink_0()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_PANEL))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        pill_button("mode-wf", "Waveform", wf_active)
                            .flex_shrink_0()
                            .debug_selector(|| "mode-wf".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let next = this.state.center_pane_mode.toggle_waveform();
                                if next != this.state.center_pane_mode {
                                    if matches!(
                                        next,
                                        CenterPaneMode::NodeEditor | CenterPaneMode::Split
                                    ) {
                                        this.ensure_graph_initialized();
                                    }
                                    this.state.center_pane_mode = next;
                                    this.persist_ui_layout();
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        pill_button("mode-ne", "Node Editor", ne_active)
                            .flex_shrink_0()
                            .debug_selector(|| "mode-ne".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let next = this.state.center_pane_mode.toggle_node_editor();
                                if next != this.state.center_pane_mode {
                                    if matches!(
                                        next,
                                        CenterPaneMode::NodeEditor | CenterPaneMode::Split
                                    ) {
                                        this.ensure_graph_initialized();
                                    }
                                    this.state.center_pane_mode = next;
                                    this.persist_ui_layout();
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        pill_button("toggle-eq-panel", "EQ", eq_active)
                            .flex_shrink_0()
                            .debug_selector(|| "toggle-eq-panel".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_eq_panel = !this.show_eq_panel;
                                this.persist_ui_layout();
                                cx.notify();
                            })),
                    )
                    // The narrow layout reaches the deck through its own tab.
                    .when(!narrow, |row| {
                        row.child(
                            pill_button("toggle-bottom-deck", "BGM / SE", self.show_bottom_deck)
                                .aria_toggled(gpui::Toggled::from(self.show_bottom_deck))
                                .flex_shrink_0()
                                .debug_selector(|| "toggle-bottom-deck".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_bottom_deck_visible(!this.show_bottom_deck);
                                    this.persist_ui_layout();
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        pill_button("mode-split", "Split", split_active)
                            .flex_shrink_0()
                            .debug_selector(|| "mode-split".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.state.center_pane_mode != CenterPaneMode::Split {
                                    this.ensure_graph_initialized();
                                    this.state.center_pane_mode = CenterPaneMode::Split;
                                    this.persist_ui_layout();
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .children(deck_playing_label.map(|label| {
                status_badge("deck-playing-status", label, BadgeTone::Success).max_w_full()
            }));

        let (tracks, waveform_toolbar) = if mode.is_waveform_visible() {
            let scope = self.state.waveform_scope;
            let timebase = self.state.timebase;
            let waveform_zoom = UiLayoutConfig::clamp_waveform_zoom(self.waveform_zoom);
            let waveform_time_zoom =
                UiLayoutConfig::clamp_waveform_time_zoom(self.waveform_time_zoom);
            let frozen = self.state.frozen;

            let is_browser_demo = self.trial_banner.target == RuntimeTarget::BrowserDemo;
            let current_frames = self.active_buffer_preset_frames();
            // Single-row compact waveform toolbar capped at <= 8 controls (root ADR 0201).
            // Channels, Range, and View (Time/Amp Zoom) open exclusive overflow popovers;
            // Buffer size presets moved to Settings -> Audio.
            let channels_open = matches!(
                self.active_context_menu(),
                Some(ContextMenuState::Overflow {
                    menu_id: "waveform-channels-menu",
                    ..
                })
            );
            let range_open = matches!(
                self.active_context_menu(),
                Some(ContextMenuState::Overflow {
                    menu_id: "waveform-range-menu",
                    ..
                })
            );
            let view_open = matches!(
                self.active_context_menu(),
                Some(ContextMenuState::Overflow {
                    menu_id: "waveform-view-menu",
                    ..
                })
            );
            let _ = (
                current_frames,
                is_browser_demo,
                scope,
                timebase,
                waveform_time_zoom,
                waveform_zoom,
            );
            let waveform_toolbar = div()
                .id("waveform-toolbar")
                .debug_selector(|| "waveform-toolbar".to_string())
                .w_full()
                .min_h(px(36.0))
                .flex_shrink_0()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_PANEL))
                .flex()
                .items_center()
                .gap_1()
                .child(
                    overflow_menu_trigger(
                        OverflowMenuSpec {
                            trigger_id: "waveform-channels-trigger",
                            trigger_label: "Channels",
                            menu_id: "waveform-channels-menu",
                        },
                        channels_open,
                    )
                    .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                        let pos = ev.position();
                        let _ = this.toggle_overflow_menu(
                            "waveform-channels-menu",
                            f32::from(pos.x).max(8.0),
                            f32::from(pos.y) + 18.0,
                        );
                        cx.notify();
                    })),
                )
                .child(
                    overflow_menu_trigger(
                        OverflowMenuSpec {
                            trigger_id: "waveform-range-trigger",
                            trigger_label: "Range",
                            menu_id: "waveform-range-menu",
                        },
                        range_open,
                    )
                    .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                        let pos = ev.position();
                        let _ = this.toggle_overflow_menu(
                            "waveform-range-menu",
                            f32::from(pos.x).max(8.0),
                            f32::from(pos.y) + 18.0,
                        );
                        cx.notify();
                    })),
                )
                .child(
                    pill_button(
                        "freeze-toggle",
                        if frozen { "FROZEN" } else { "Freeze" },
                        frozen,
                    )
                    .px(px(6.0))
                    .flex_shrink_0()
                    .debug_selector(|| "freeze-toggle".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.toggle_freeze();
                        cx.notify();
                    })),
                )
                .child(
                    overflow_menu_trigger(
                        OverflowMenuSpec {
                            trigger_id: "waveform-view-trigger",
                            trigger_label: "View",
                            menu_id: "waveform-view-menu",
                        },
                        view_open,
                    )
                    .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                        let pos = ev.position();
                        let _ = this.toggle_overflow_menu(
                            "waveform-view-menu",
                            f32::from(pos.x).max(8.0),
                            f32::from(pos.y) + 18.0,
                        );
                        cx.notify();
                    })),
                );
            let tracks = if narrow || self.regions.is_none() {
                self.render_waveform_scroll(narrow, cx)
            } else {
                self.cached_region(AppRegionKind::WaveformTracks)
            };
            (Some(tracks), Some(waveform_toolbar))
        } else {
            (None, None)
        };

        let body = match mode {
            CenterPaneMode::Waveform2D => {
                let mut wf_col = div()
                    .flex()
                    .flex_col()
                    .children(waveform_toolbar)
                    .children(tracks);
                if narrow {
                    wf_col = wf_col.w_full().min_h(px(160.0)).flex_shrink_0();
                } else {
                    wf_col = wf_col.flex_1().min_h(px(0.0)).overflow_hidden();
                }
                wf_col.into_any_element()
            }
            CenterPaneMode::NodeEditor => {
                let mut ne_col = div()
                    .flex()
                    .flex_col()
                    .child(self.center_node_editor_element(narrow, cx));
                if narrow {
                    ne_col = ne_col.w_full().min_h(px(220.0)).flex_shrink_0();
                } else {
                    ne_col = ne_col.flex_1().min_h(px(0.0)).overflow_hidden();
                }
                ne_col.into_any_element()
            }
            CenterPaneMode::Split => {
                let ratio = clamp_split_ratio(self.split_ratio);
                let avail_h = self
                    .split_body_bounds
                    .borrow()
                    .map(|b| (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0))
                    .filter(|&h| h > 0.0);
                let top_pane = div()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .border_b_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .child(self.center_node_editor_element(narrow, cx));
                let top_pane = match avail_h {
                    Some(h) => top_pane.h(px(h * ratio)).flex_shrink_0(),
                    None => top_pane.flex_1(),
                };
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(bounds_tracker(Rc::clone(&self.split_body_bounds)))
                    .child(top_pane)
                    .child(self.render_pane_height_divider(
                        "split-divider",
                        PaneHeightDragTarget::SplitRatio,
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(0.0))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .children(waveform_toolbar)
                            .children(tracks),
                    )
                    .into_any_element()
            }
        };

        let mut root_col = div()
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .h_full()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .bg(rgb(BG_WINDOW))
            .child(bounds_tracker(Rc::clone(&self.center_pane_bounds)))
            .child(center_toolbar);
        if narrow {
            let mut scroll_col = div()
                .id("center-narrow-scroll")
                .debug_selector(|| "center-narrow-scroll".to_string())
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .w_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .child(body);
            if self.show_eq_panel {
                scroll_col = scroll_col.child(self.render_eq_panel(cx));
            }
            root_col = root_col.w_full().child(scroll_col);
        } else {
            root_col = root_col.child(body);
            if self.show_eq_panel {
                root_col = root_col
                    .child(self.render_pane_height_divider(
                        "eq-height-divider",
                        PaneHeightDragTarget::EqPanelHeight,
                        cx,
                    ))
                    .child(self.render_eq_panel(cx));
            }
        }
        root_col
    }

    /// Renders the `waveform-channels-menu` overflow popover (root ADR 0201).
    pub(in crate::app) fn render_waveform_channels_menu(
        &self,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let scope = self.state.waveform_scope;
        OverflowMenuFrame::new("waveform-channels-menu", x, y)
            .child(
                pill_button(
                    "waveform-enabled-only",
                    "Enabled Only",
                    scope == WaveformScope::EnabledOnly,
                )
                .debug_selector(|| "waveform-enabled-only".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.toggle_waveform_enabled_only();
                    this.persist_ui_layout();
                    this.close_all_context_menus();
                    cx.notify();
                })),
            )
            .child(
                pill_button("scope-all", "All", scope == WaveformScope::All)
                    .debug_selector(|| "scope-all".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.waveform_scope = WaveformScope::All;
                        this.persist_ui_layout();
                        this.close_all_context_menus();
                        cx.notify();
                    })),
            )
            .child(
                pill_button(
                    "scope-selected",
                    "Selected",
                    scope == WaveformScope::SelectedOnly,
                )
                .debug_selector(|| "scope-selected".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.waveform_scope = WaveformScope::SelectedOnly;
                    this.persist_ui_layout();
                    this.close_all_context_menus();
                    cx.notify();
                })),
            )
    }

    /// Renders the `waveform-range-menu` overflow popover (root ADR 0201).
    pub(in crate::app) fn render_waveform_range_menu(
        &self,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let timebase = self.state.timebase;
        let mut frame = OverflowMenuFrame::new("waveform-range-menu", x, y);
        for (id, label, tb) in [
            ("tb-100ms", "100 ms", Timebase::Ms100),
            ("tb-250ms", "250 ms", Timebase::Ms250),
            ("tb-500ms", "500 ms", Timebase::Ms500),
            ("tb-2s", "2 s", Timebase::Sec2),
            ("tb-10s", "10 s", Timebase::Sec10),
        ] {
            frame = frame.child(
                pill_button(id, label, timebase == tb)
                    .debug_selector(move || id.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.timebase = tb;
                        this.persist_ui_layout();
                        this.close_all_context_menus();
                        cx.notify();
                    })),
            );
        }
        frame
    }

    /// Renders the `waveform-view-menu` overflow popover holding Time Zoom and Amp Zoom (root ADR 0201).
    pub(in crate::app) fn render_waveform_view_menu(
        &self,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let timebase = self.state.timebase;
        let waveform_time_zoom = self.waveform_time_zoom;
        let waveform_zoom = self.waveform_zoom;
        OverflowMenuFrame::new("waveform-view-menu", x, y)
            .min_width_px(260.0)
            .child(toolbar_group(
                "Time Zoom:",
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(render_zoom_controls(
                        ZoomControlIds {
                            zoom_out: "waveform-time-zoom-out",
                            label: "waveform-time-zoom-label",
                            zoom_in: "waveform-time-zoom-in",
                            reset: "waveform-time-zoom-reset",
                        },
                        waveform_time_zoom,
                        cx,
                        |this, _, cx| {
                            this.waveform_time_zoom =
                                step_waveform_time_zoom(this.waveform_time_zoom, -1.0);
                            this.persist_ui_layout();
                            cx.notify();
                        },
                        |this, _, cx| {
                            this.waveform_time_zoom =
                                step_waveform_time_zoom(this.waveform_time_zoom, 1.0);
                            this.persist_ui_layout();
                            cx.notify();
                        },
                        |this, _, cx| {
                            this.waveform_time_zoom = WAVEFORM_TIME_ZOOM_DEFAULT;
                            this.persist_ui_layout();
                            cx.notify();
                        },
                    ))
                    .child(
                        div()
                            .id("waveform-time-window-readout")
                            .debug_selector(|| "waveform-time-window-readout".to_string())
                            .flex_shrink_0()
                            .font_family("Menlo")
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(format_waveform_time_window(timebase, waveform_time_zoom)),
                    ),
            ))
            .child(toolbar_group(
                "Amp Zoom:",
                render_zoom_controls(
                    ZoomControlIds {
                        zoom_out: "waveform-zoom-out",
                        label: "waveform-zoom-label",
                        zoom_in: "waveform-zoom-in",
                        reset: "waveform-zoom-reset",
                    },
                    waveform_zoom,
                    cx,
                    |this, _, cx| {
                        this.waveform_zoom = step_waveform_zoom(this.waveform_zoom, -0.25);
                        this.persist_ui_layout();
                        cx.notify();
                    },
                    |this, _, cx| {
                        this.waveform_zoom = step_waveform_zoom(this.waveform_zoom, 0.25);
                        this.persist_ui_layout();
                        cx.notify();
                    },
                    |this, _, cx| {
                        this.waveform_zoom = WAVEFORM_ZOOM_DEFAULT;
                        this.persist_ui_layout();
                        cx.notify();
                    },
                ),
            ))
            .child(self.render_pane_split_menu_section(cx))
    }

    /// Node Editor body: the cached `NodeEditor` region in `ThreePane`, built inline otherwise (root ADR 0222).
    fn center_node_editor_element(&self, narrow: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        if narrow || self.regions.is_none() {
            self.render_node_editor(cx).into_any_element()
        } else {
            self.cached_region(AppRegionKind::NodeEditor)
        }
    }

    /// Number of waveform rows sharing [`WAVEFORM_FRAME_QUAD_BUDGET`], including the recording
    /// row (root ADR 0237).
    #[must_use]
    pub fn waveform_row_count(&self) -> usize {
        self.state.visible_waveform_channels().len()
            + usize::from(self.state.audio_status.recording_active)
    }

    /// Builds the waveform scroll container (`waveform-scroll` or `waveform-scroll-split`) and its
    /// tracks; this is the content of the `WaveformTracks` region (root ADR 0222).
    pub(in crate::app) fn render_waveform_scroll(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mode = self.state.center_pane_mode;
        if !mode.is_waveform_visible() {
            return div().into_any_element();
        }
        let timebase = self.state.timebase;
        let visible_channels = self.state.visible_waveform_channels();
        let row_count = self.waveform_row_count();
        self.waveform_scratch_buckets.borrow_mut().clear();

        let mut tracks = div()
            .id("waveform-tracks")
            .min_h_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| {
                match classify_waveform_scroll(ev.delta.pixel_delta(px(16.0)), ev.modifiers) {
                    WaveformScrollIntent::VerticalScrollPassThrough => {}
                    WaveformScrollIntent::HorizontalTimeZoom { delta_y } => {
                        if let Some(new_time_zoom) =
                            scroll_waveform_time_zoom(this.waveform_time_zoom, delta_y)
                        {
                            this.waveform_time_zoom = new_time_zoom;
                            this.persist_ui_layout();
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }
                    WaveformScrollIntent::VerticalAmplitudeZoom { delta } => {
                        if let Some(new_zoom) =
                            scroll_waveform_zoom(this.waveform_zoom, delta, true)
                        {
                            this.waveform_zoom = new_zoom;
                            this.persist_ui_layout();
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }
                }
            }));
        let audio_status = &self.state.audio_status;
        if audio_status.recording_active {
            // The recording row follows no scope and has no mixer meter (root ADR 0237).
            let title = recording_row_title(audio_status.recording_output_path.as_deref());
            let history = self.state.histories.get(&RECORDING_CHANNEL_ID);
            tracks = tracks.child(self.render_waveform_track(
                RECORDING_CHANNEL_ID,
                title,
                history,
                None,
                timebase,
                row_count,
                cx,
            ));
        }
        match self.state.waveform_empty_state() {
            WaveformEmptyState::None => {
                for ch in visible_channels {
                    let history = self.state.histories.get(&ch.id);
                    tracks = tracks.child(self.render_waveform_track(
                        ch.id,
                        ch.name.clone(),
                        history,
                        Some(TrackMeterLevels::from_channel_and_history(ch, history)),
                        timebase,
                        row_count,
                        cx,
                    ));
                }
            }
            WaveformEmptyState::NoDevicesConfigured => {
                tracks = tracks.child(
                    empty_state_card(
                        "No audio devices configured",
                        "Add an input source or output target to monitor live 2D waveforms.",
                    )
                    .debug_selector(|| "waveform-empty-card".to_string())
                    .child(self.render_io_picker_buttons("wf-empty", cx)),
                );
            }
            WaveformEmptyState::NoEnabledChannels => {
                tracks = tracks.child(
                    empty_state_card(
                        "No enabled channels",
                        "Enable a channel in the sidebar or switch the waveform scope to All.",
                    )
                    .debug_selector(|| "waveform-empty-card".to_string())
                    .child(
                        pill_button("wf-scope-show-all", "Show All Channels", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.state.waveform_scope = WaveformScope::All;
                                this.persist_ui_layout();
                                cx.notify();
                            }),
                        ),
                    ),
                );
            }
            WaveformEmptyState::NoSelectedChannel => {
                tracks = tracks.child(
                    empty_state_card(
                        "No channel selected",
                        "Select a channel in the sidebar or switch the waveform scope to All.",
                    )
                    .debug_selector(|| "waveform-empty-card".to_string())
                    .child(
                        pill_button("wf-selected-show-all", "Show All Channels", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.state.waveform_scope = WaveformScope::All;
                                this.persist_ui_layout();
                                cx.notify();
                            }),
                        ),
                    ),
                );
            }
        }

        if mode == CenterPaneMode::Split {
            div()
                .id("waveform-scroll-split")
                .debug_selector(|| "waveform-scroll-split".to_string())
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .track_scroll(&self.waveform_scroll_handle)
                .child(tracks)
                .into_any_element()
        } else {
            div()
                .id("waveform-scroll")
                .debug_selector(|| "waveform-scroll".to_string())
                .flex_1()
                .when(narrow, |el| el.min_h(px(160.0)))
                .when(!narrow, |el| el.min_h(px(0.0)))
                .overflow_y_scroll()
                .track_scroll(&self.waveform_scroll_handle)
                .child(tracks)
                .into_any_element()
        }
    }

    /// Renders one waveform row; `meter_levels` is `None` for the recording row, which leaves
    /// the meter column empty (root ADR 0237).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_waveform_track(
        &self,
        cid: ChannelId,
        title: String,
        history: Option<&TrackWaveformHistory>,
        meter_levels: Option<TrackMeterLevels>,
        timebase: Timebase,
        visible_tracks: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        #[cfg(test)]
        self.waveform_track_build_count_for_test.set(
            self.waveform_track_build_count_for_test
                .get()
                .saturating_add(1),
        );
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_RENDER_WAVEFORM);
        let waveform_zoom = self.waveform_zoom;
        let waveform_time_zoom = self.waveform_time_zoom;
        let (true_peak, lufs, clip_latched, bucket_range) = match history {
            Some(h) => {
                let count = effective_waveform_bucket_count(timebase, waveform_time_zoom);
                let mut scratch = self.waveform_scratch_buckets.borrow_mut();
                let range = append_trailing_waveform_buckets(&h.buckets, count, &mut scratch);
                (h.true_peak_hold_dbtp, h.lufs_display, h.clip_latched, range)
            }
            None => (-60.0, -60.0, false, 0..0),
        };
        let scratch_buckets = Rc::clone(&self.waveform_scratch_buckets);
        let scratch_cols = Rc::clone(&self.waveform_scratch_cols);

        div()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_TRACK))
            .p_2()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_xs().text_color(rgb(TEXT_PRIMARY)).child(title))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .debug_selector(move || format!("meter-readout-{}", cid.0))
                                    .font_family("Menlo")
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child(format_meter_readout(true_peak, lufs)),
                            )
                            .child(
                                apply_control_height(div(), 1.0)
                                    .id(SharedString::from(format!("clip-{}", cid.0)))
                                    .debug_selector(move || format!("clip-{}", cid.0))
                                    .min_w(px(WCAG_TARGET_MIN_PX))
                                    .px_2()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(rgb(if clip_latched {
                                        ACCENT_RED
                                    } else {
                                        BORDER_SUBTLE
                                    }))
                                    .bg(rgb(if clip_latched { BG_DANGER } else { BG_CARD }))
                                    .text_xs()
                                    .text_color(rgb(if clip_latched {
                                        TEXT_ON_ACCENT
                                    } else {
                                        TEXT_MUTED
                                    }))
                                    .child(if clip_latched { "CLIP!" } else { "CLIP" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.state.reset_clip(cid);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(waveform_meter_row_height_px(self.ui_text_scale)))
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .debug_selector(move || format!("waveform-canvas-{}", cid.0))
                            .child(
                                canvas(
                                    |_bounds, _window, _cx| (),
                                    move |bounds: Bounds<Pixels>,
                                          (),
                                          window: &mut Window,
                                          _cx: &mut App| {
                                        let all_buckets = scratch_buckets.borrow();
                                        let slice =
                                            all_buckets.get(bucket_range.clone()).unwrap_or(&[]);
                                        let mut cols_buf = scratch_cols.borrow_mut();
                                        paint_waveform_canvas(
                                            bounds,
                                            slice,
                                            timebase,
                                            waveform_zoom,
                                            waveform_time_zoom,
                                            visible_tracks,
                                            &mut cols_buf,
                                            window,
                                        );
                                    },
                                )
                                .size_full(),
                            ),
                    )
                    .child(match meter_levels {
                        Some(levels) => {
                            render_vertical_stereo_meters(cid, levels).into_any_element()
                        }
                        None => meter_column().into_any_element(),
                    }),
            )
    }

    /// Returns a snapshot of the current [`VoxidConfig`] (ADR 0040, ADR 0158).
    #[must_use]
    pub fn config_snapshot(&self) -> VoxidConfig {
        self.bridge
            .as_ref()
            .map_or_else(|| self.desired_config.clone(), |b| b.config().clone())
    }

    /// Flushes any pending debounced configuration save immediately (ADR 0041, ADR 0072).
    pub fn flush_pending_save(&mut self) -> Result<(), voxid::engine::EngineError> {
        if let Some(ref mut bridge) = self.bridge {
            bridge.flush_pending_save()?;
        }
        Ok(())
    }

    /// Returns the number of times `config.toml` has been persisted by the active bridge (ADR 0072).
    #[must_use]
    pub fn config_save_count(&self) -> u64 {
        self.bridge.as_ref().map_or(0, |b| b.config_save_count())
    }

    /// Returns whether the active bridge has unsaved configuration edits (ADR 0072).
    #[must_use]
    pub fn has_pending_save(&self) -> bool {
        self.bridge.as_ref().is_some_and(|b| b.pending_save())
    }

    /// Backdates the bridge dirty timestamp for tests (ADR 0072).
    #[cfg(not(target_family = "wasm"))]
    pub fn backdate_dirty_for_test(&mut self, elapsed: Duration) {
        if let Some(ref mut bridge) = self.bridge {
            bridge.backdate_dirty_for_test(elapsed);
        }
    }

    /// Returns the [`ParametricEqConfig`] for the Master EQ panel (ADR 0040, ADR 0073).
    #[must_use]
    pub fn active_eq_config(&self) -> ParametricEqConfig {
        self.config_snapshot().master_eq
    }

    pub fn has_active_legacy_eq(eq: &ParametricEqConfig) -> bool {
        !eq.bypass
            && eq.bands.iter().any(|b| {
                b.enabled
                    && (b.gain_db.abs() > 0.01
                        || matches!(
                            b.filter_type,
                            EqFilterType::HighPass | EqFilterType::LowPass
                        ))
            })
    }

    pub fn channel_has_active_legacy_eq(&self, cid: ChannelId) -> bool {
        if cid.0 >= crate::bridge::OUTPUT_CHANNEL_ID_OFFSET {
            let idx = (cid.0 - crate::bridge::OUTPUT_CHANNEL_ID_OFFSET) as usize;
            self.desired_config
                .outputs
                .get(idx)
                .is_some_and(|o| Self::has_active_legacy_eq(&o.eq))
        } else {
            self.desired_config
                .inputs
                .get(cid.0 as usize)
                .is_some_and(|i| Self::has_active_legacy_eq(&i.eq))
        }
    }

    pub fn active_legacy_device_eq_count(&self) -> usize {
        self.desired_config
            .inputs
            .iter()
            .filter(|i| Self::has_active_legacy_eq(&i.eq))
            .count()
            + self
                .desired_config
                .outputs
                .iter()
                .filter(|o| Self::has_active_legacy_eq(&o.eq))
                .count()
    }

    pub fn clear_channel_legacy_eq_with_undo(&mut self, cid: ChannelId) -> bool {
        let action = if cid.0 >= crate::bridge::OUTPUT_CHANNEL_ID_OFFSET {
            let idx = (cid.0 - crate::bridge::OUTPUT_CHANNEL_ID_OFFSET) as usize;
            let Some(out) = self.desired_config.outputs.get(idx) else {
                return false;
            };
            crate::state_actions::StateAction::SetBusEq {
                id: out.id.clone(),
                eq: ParametricEqConfig::default(),
            }
        } else {
            let Some(inp) = self.desired_config.inputs.get(cid.0 as usize) else {
                return false;
            };
            crate::state_actions::StateAction::SetInputEq {
                id: inp.id.clone(),
                eq: ParametricEqConfig::default(),
            }
        };
        self.dispatch_with_undo(action)
    }

    pub fn clear_all_legacy_device_eq_with_undo(&mut self) -> bool {
        let mut next = self.desired_config.clone();
        let mut changed = false;
        for inp in &mut next.inputs {
            if Self::has_active_legacy_eq(&inp.eq) {
                inp.eq = ParametricEqConfig::default();
                changed = true;
            }
        }
        for out in &mut next.outputs {
            if Self::has_active_legacy_eq(&out.eq) {
                out.eq = ParametricEqConfig::default();
                changed = true;
            }
        }
        if !changed {
            return false;
        }
        self.commit_config_snapshot(next, true).is_ok()
    }
}
