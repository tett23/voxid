//! GPUI 3-pane application shell and vertical stacked 2D waveform view
//! (docs/adr/0004-gpui-shell-and-2d-waveform-view.md).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use crate::icons::{ICON_SIZE_MD_PX, ICON_SIZE_SM_PX, ICON_SIZE_XS_PX, IconKind, render_svg_icon};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled,
    Window, canvas, div, point, px, quad, rgb, rgba, size,
};
use voxid::asset_catalog::{
    AssetBrowserEmptyState, AssetBrowserFilter, AssetScanOptions, AudioAssetCatalog,
    AudioAssetEntry,
};
use voxid::catalog::CatalogSnapshot;
use voxid::config::{
    AppAudioSelector, AudioAssetCategory, AudioAssetLibraryConfig, AudioGraphConfig,
    BUILT_IN_VOICE_PRESETS, DECK_HEIGHT_MIN_PX, DUCKING_ATTACK_MS_MAX, DUCKING_ATTACK_MS_MIN,
    DUCKING_HOLD_MS_MAX, DUCKING_HOLD_MS_MIN, DUCKING_RANGE_DB_MAX, DUCKING_RANGE_DB_MIN,
    DUCKING_RATIO_MAX, DUCKING_RATIO_MIN, DUCKING_RELEASE_MS_MAX, DUCKING_RELEASE_MS_MIN,
    DUCKING_THRESHOLD_DB_MAX, DUCKING_THRESHOLD_DB_MIN, EQ_MAX_FREQ_HZ, EQ_MAX_GAIN_DB, EQ_MAX_Q,
    EQ_MIN_FREQ_HZ, EQ_MIN_GAIN_DB, EQ_MIN_Q, EQ_PANEL_HEIGHT_MIN_PX, EqBandConfig, EqFilterType,
    GraphNodeKind, GraphPortRef, INSPECTOR_HEIGHT_MIN_PX, InputChannelMode, InputSourceKind,
    MAX_EQ_BANDS, OutputTargetKind, ParametricEqConfig, RecordingTarget, SidechainDuckingConfig,
    UiLayoutConfig, VoxidConfig, WAVEFORM_TIME_ZOOM_DEFAULT, WAVEFORM_ZOOM_DEFAULT,
    eligible_recording_targets, is_recording_target_active, normalize_eq_slope,
    resolve_effective_recording_target,
};
use voxid::driver::{
    Compatibility, DriverInstallState, DriverStatus, GuiDriverInstallOutcome,
    GuiDriverUninstallOutcome, MicrophonePermission, Platform, PreflightReport, PreflightWarning,
    SystemAudioPermission, format_preflight_warning_for_gui,
};
use voxid::edit::DuckingRuleUpdate;
use voxid::engine::compiled_graph::eq_magnitude_db;
use voxid::io::{OsOutputMuteBackend, OsOutputMuteGuard, default_os_output_mute_backend};
use voxid::ui_state::{
    AudioEngineStatus, BusId, BusSend, CenterPaneMode, ChannelId, ChannelMixerState, ConsentAction,
    ConsentPromptState, GraphSelectionTarget, GroupId, InspectorEmptyState, IoDirection, IoGroup,
    MAX_GAIN_DB, MAX_HISTORY_BUCKETS, MIN_GAIN_DB, OperationId, PickerCategoryState, PrePostMode,
    ReorderPlacement, SelectionTarget, ShellInputPlacement, SidebarEmptyState, SnapshotId,
    Timebase, TrackWaveformHistory, UiBlockingReason, VoxidShellState, WAVEFORM_RING_CAPACITY,
    WaveformBucket, WaveformConsumer, WaveformEmptyState, WaveformProducer, WaveformRing,
    WaveformScope, picker_category_state,
};
use voxid::web_trial::{
    BrowserTrialBannerState, DEFAULT_BUNDLED_PRESET_ID, DemoAudioSource, RuntimeTarget,
};

use crate::bridge::{ConfigReloadOutcome, GuiEngineBridge};
pub use crate::degraded::{
    DegradedAction, DegradedDiagnosis, DegradedDiagnosisInput, DegradedReason, DiagnosisSeverity,
    SAFE_BUFFER_FRAMES, diagnose_degraded_status, redact_diagnostic_text,
};
pub use crate::foley_editor::{FOLEY_EDIT_UNDO_LIMIT, WaveformEditSnapshot, WaveformEditorSession};
pub use crate::quit_guard::{
    DEFAULT_QUIT_GUARD_PREDICATES, QuitConfirmationChoice, QuitConfirmationPlan,
    QuitConfirmationState, QuitExecutionAction, QuitGuardContext, QuitGuardPredicate,
    QuitGuardReason, QuitRequestOutcome, QuitRequestSource, QuitTargetMode,
    build_quit_confirmation_plan, evaluate_quit_guards, is_quit_shortcut,
    resolve_quit_execution_action, resolve_quit_target_mode,
};

/// Interval between lightweight `IpcRequest::Status` probes while the GUI window is hidden (ADR 0185).
pub const TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS: u64 = 1_000;

/// Hides the GUI window for tray-resident mode, switching macOS to `ActivationPolicy::Accessory` (ADR 0185).
pub fn apply_tray_resident_hide(cx: &mut gpui::App) {
    #[cfg(target_os = "macos")]
    cx.set_activation_policy(gpui::ActivationPolicy::Accessory);
    cx.hide();
}

/// Restores the GUI window from tray-resident mode, switching macOS back to `ActivationPolicy::Regular` (ADR 0185).
pub fn apply_tray_resident_show(cx: &mut gpui::App) {
    #[cfg(target_os = "macos")]
    cx.set_activation_policy(gpui::ActivationPolicy::Regular);
    cx.activate(true);
}
pub use voxid::ui_state::SidebarTab;

/// Maximum number of graph edit snapshots retained in the Undo/Redo stacks (ADR 0045).
pub const GRAPH_UNDO_LIMIT: usize = 64;
/// Maximum number of recently recorded WAV paths kept for async scan reconciliation (ADR 0070).
pub const PENDING_RECORDED_PATHS_LIMIT: usize = 32;

/// Minimum height reserved for the center main pane body + toolbar (ADR 0060).
pub const MAIN_PANE_MIN_HEIGHT_PX: f32 = 120.0;
/// Minimum height reserved for the left sidebar scrollable list above the inspector (ADR 0084).
pub const SIDEBAR_LIST_MIN_HEIGHT_PX: f32 = 120.0;
/// Thickness of horizontal pane height splitters in logical pixels (ADR 0060).
pub const PANE_DIVIDER_HEIGHT_PX: f32 = 6.0;

/// Active splitter target during a vertical pane-height drag (ADR 0060, ADR 0084).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneHeightDragTarget {
    SplitRatio,
    EqPanelHeight,
    BottomDeckHeight,
    InspectorHeight,
}

/// Snapshot of pointer and container state at the start of a splitter drag (ADR 0060).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneHeightDragState {
    pub target: PaneHeightDragTarget,
    pub start_mouse_y: f32,
    pub start_value: f32,
    pub container_height_px: f32,
}

/// Active drag state for a DSP parameter row slider (ADR 0066).
#[derive(Debug, Clone, PartialEq)]
pub struct DspParamDragState {
    pub slider_id: String,
    pub node_id: String,
    pub kind: GraphNodeKind,
    pub key: &'static str,
    pub drag_step: f64,
    pub left_x: f32,
    pub width: f32,
}

/// Clamps `split_ratio` into `[0.2, 0.8]` (ADR 0060).
#[must_use]
pub fn clamp_split_ratio(ratio: f32) -> f32 {
    UiLayoutConfig::clamp_split_ratio(ratio)
}

/// Clamps `eq_panel_height_px` into `[160.0, 420.0]` (ADR 0060).
#[must_use]
pub fn clamp_eq_panel_height(height_px: f32) -> f32 {
    UiLayoutConfig::clamp_eq_panel_height_px(height_px)
}

/// Clamps `deck_height_px` into `[96.0, 320.0]` (ADR 0060).
#[must_use]
pub fn clamp_deck_height(height_px: f32) -> f32 {
    UiLayoutConfig::clamp_deck_height_px(height_px)
}

/// Clamps `inspector_height_px` into `[280.0, 720.0]` (ADR 0084).
#[must_use]
pub fn clamp_inspector_height(height_px: f32) -> f32 {
    UiLayoutConfig::clamp_inspector_height_px(height_px)
}

/// Computes the next clamped splitter value from a drag state and pointer Y coordinate (ADR 0060).
#[must_use]
pub fn apply_pane_height_drag(drag: PaneHeightDragState, current_mouse_y: f32) -> f32 {
    if !current_mouse_y.is_finite()
        || !drag.start_mouse_y.is_finite()
        || !drag.start_value.is_finite()
    {
        return match drag.target {
            PaneHeightDragTarget::SplitRatio => clamp_split_ratio(drag.start_value),
            PaneHeightDragTarget::EqPanelHeight => clamp_eq_panel_height(drag.start_value),
            PaneHeightDragTarget::BottomDeckHeight => clamp_deck_height(drag.start_value),
            PaneHeightDragTarget::InspectorHeight => clamp_inspector_height(drag.start_value),
        };
    }
    let dy = current_mouse_y - drag.start_mouse_y;
    match drag.target {
        PaneHeightDragTarget::SplitRatio => {
            if !drag.container_height_px.is_finite() || drag.container_height_px <= 0.0 {
                return clamp_split_ratio(drag.start_value);
            }
            clamp_split_ratio(drag.start_value + dy / drag.container_height_px)
        }
        PaneHeightDragTarget::EqPanelHeight => clamp_eq_panel_height(drag.start_value - dy),
        PaneHeightDragTarget::BottomDeckHeight => clamp_deck_height(drag.start_value - dy),
        PaneHeightDragTarget::InspectorHeight => {
            let raw = clamp_inspector_height(drag.start_value - dy);
            if drag.container_height_px.is_finite() && drag.container_height_px > 0.0 {
                let container_cap = (drag.container_height_px - SIDEBAR_LIST_MIN_HEIGHT_PX)
                    .max(INSPECTOR_HEIGHT_MIN_PX);
                raw.min(container_cap)
            } else {
                raw
            }
        }
    }
}

/// Constrains a collapsible/resizable panel's effective height so the main region retains at least
/// `min_main_px` within `available_px` (ADR 0060).
#[must_use]
pub fn effective_panel_height(
    desired_px: f32,
    min_px: f32,
    available_px: f32,
    min_main_px: f32,
) -> f32 {
    if !desired_px.is_finite() || !available_px.is_finite() || available_px <= 0.0 {
        return 0.0;
    }
    let safe_min_main = if min_main_px.is_finite() {
        min_main_px.max(0.0)
    } else {
        0.0
    };
    let safe_min = if min_px.is_finite() {
        min_px.max(0.0)
    } else {
        0.0
    };
    let max_allowed = (available_px - safe_min_main).max(0.0);
    desired_px.max(safe_min).min(max_allowed)
}

/// Formats the waveform card header `dBTP | LUFS` readout with fixed 6-char width fields (ADR 0143).
pub(crate) fn format_meter_readout(true_peak: f32, lufs: f32) -> String {
    format!("{true_peak:>6.1} dBTP | {lufs:>6.1} LUFS")
}

fn bounds_tracker(bounds_cell: Rc<RefCell<Option<Bounds<Pixels>>>>) -> impl IntoElement {
    div().absolute().inset_0().child(
        canvas(
            |_, _, _| (),
            move |bounds, (), _, _| {
                *bounds_cell.borrow_mut() = Some(bounds);
            },
        )
        .size_full(),
    )
}

fn measure_text_width_px(window: &Window, text: &str, font_size_px: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let font = window.text_style().font();
    let run = gpui::TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .layout_line(text, px(font_size_px), &[run], None);
    let measured: f32 = line.width.into();
    if measured.is_finite() && measured > 0.0 {
        measured
    } else {
        crate::tooltip::estimate_text_width_px(text, font_size_px)
    }
}

pub(crate) fn with_abbreviated_tooltip(
    el: gpui::Stateful<gpui::Div>,
    target_id: impl Into<SharedString>,
    label: impl Into<String>,
    cx: &mut Context<VoxidApp>,
) -> gpui::Stateful<gpui::Div> {
    let target_id: SharedString = target_id.into();
    let label: String = label.into();
    el.on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
        let changed = if *hovered {
            let pos = window.mouse_position();
            let content = crate::tooltip::context_abbreviated_tooltip(target_id.as_ref(), &label);
            this.begin_tooltip_hover(target_id.as_ref(), content, pos.x.into(), pos.y.into())
        } else {
            this.end_tooltip_hover(target_id.as_ref())
        };
        if changed {
            cx.notify();
        }
    }))
}

pub(crate) fn with_truncated_tooltip(
    el: gpui::Stateful<gpui::Div>,
    target_id: impl Into<SharedString>,
    full_text: impl Into<String>,
    font_size_px: f32,
    bounds_map: Rc<RefCell<HashMap<String, f32>>>,
    cx: &mut Context<VoxidApp>,
) -> gpui::Stateful<gpui::Div> {
    let target_id: SharedString = target_id.into();
    let full_text: String = full_text.into();
    let map_for_canvas = Rc::clone(&bounds_map);
    let id_for_canvas = target_id.to_string();
    el.relative()
        .child(
            div().absolute().inset_0().child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), _, _| {
                        let w: f32 = bounds.size.width.into();
                        map_for_canvas.borrow_mut().insert(id_for_canvas.clone(), w);
                    },
                )
                .size_full(),
            ),
        )
        .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
            let changed = if *hovered {
                let pos = window.mouse_position();
                let available_w = bounds_map
                    .borrow()
                    .get(target_id.as_ref())
                    .copied()
                    .unwrap_or(0.0);
                let text_w = measure_text_width_px(window, &full_text, font_size_px);
                let content =
                    crate::tooltip::truncated_text_tooltip(&full_text, text_w, available_w);
                this.begin_tooltip_hover(target_id.as_ref(), content, pos.x.into(), pos.y.into())
            } else {
                this.end_tooltip_hover(target_id.as_ref())
            };
            if changed {
                cx.notify();
            }
        }))
}

/// Fixed upper bound of frequency response curve columns painted via `paint_quad` (ADR 0040).
pub const MAX_EQ_CURVE_COLUMNS: usize = 256;
/// Horizontal pixel step between adjacent EQ curve columns (ADR 0040).
pub const EQ_CURVE_STEP_PX: f32 = 4.0;

/// Single sampled point along the logarithmic EQ magnitude curve (ADR 0040).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EqCurveSample {
    pub freq_hz: f32,
    pub gain_db: f32,
}

/// Minimum height of the EQ curve canvas container when paired with the frequency axis strip (ADR 0068).
pub const EQ_CURVE_MIN_HEIGHT_PX: f32 = 48.0;
/// Fixed height of the logarithmic frequency axis label strip below `eq-curve-box` (ADR 0068).
pub const EQ_FREQ_AXIS_HEIGHT_PX: f32 = 16.0;
/// Estimated character advance in CSS px for `text_xs()` EQ axis labels (ADR 0068).
pub const EQ_AXIS_CHAR_WIDTH_PX: f32 = 7.0;
/// Minimum horizontal gap in CSS px between adjacent visible EQ axis labels (ADR 0068).
pub const EQ_AXIS_LABEL_MIN_GAP_PX: f32 = 8.0;

/// Horizontal anchor alignment for an EQ frequency axis label (ADR 0068).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqAxisLabelAlign {
    Left,
    Center,
    Right,
}

/// Static specification of a logarithmic EQ frequency tick (ADR 0068).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqFreqTickSpec {
    pub freq_hz: f32,
    pub label: &'static str,
    pub is_major: bool,
    pub priority: u8,
    pub align: EqAxisLabelAlign,
}

/// Visible EQ frequency axis label placement for a given axis pixel width (ADR 0068).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqAxisTickPlacement {
    pub freq_hz: f32,
    pub label: &'static str,
    pub norm_x: f32,
    pub align: EqAxisLabelAlign,
    pub left_px: f32,
    pub right_px: f32,
    pub is_major: bool,
}

/// Canonical 1-2-5 logarithmic frequency ticks across `20 Hz..=20 kHz` (ADR 0068).
pub const EQ_FREQ_AXIS_TICKS: [EqFreqTickSpec; 10] = [
    EqFreqTickSpec {
        freq_hz: 20.0,
        label: "20",
        is_major: true,
        priority: 0,
        align: EqAxisLabelAlign::Left,
    },
    EqFreqTickSpec {
        freq_hz: 50.0,
        label: "50",
        is_major: false,
        priority: 2,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 100.0,
        label: "100",
        is_major: true,
        priority: 1,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 200.0,
        label: "200",
        is_major: false,
        priority: 3,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 500.0,
        label: "500",
        is_major: false,
        priority: 2,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 1000.0,
        label: "1k",
        is_major: true,
        priority: 1,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 2000.0,
        label: "2k",
        is_major: false,
        priority: 3,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 5000.0,
        label: "5k",
        is_major: false,
        priority: 2,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 10_000.0,
        label: "10k",
        is_major: true,
        priority: 1,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 20_000.0,
        label: "20k",
        is_major: true,
        priority: 0,
        align: EqAxisLabelAlign::Right,
    },
];

/// Maps a frequency in Hz to a normalized logarithmic X coordinate in `0.0..=1.0` (ADR 0068).
#[must_use]
pub fn eq_freq_to_norm_x(freq_hz: f32) -> f32 {
    if !freq_hz.is_finite() {
        return 0.0;
    }
    let clamped = freq_hz.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ);
    let min_log = EQ_MIN_FREQ_HZ.ln();
    let max_log = EQ_MAX_FREQ_HZ.ln();
    ((clamped.ln() - min_log) / (max_log - min_log)).clamp(0.0, 1.0)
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

/// Plans visible logarithmic frequency axis labels for `axis_width_px`, thinning by priority (ADR 0068).
#[must_use]
pub fn plan_eq_freq_axis_labels(axis_width_px: f32) -> Vec<EqAxisTickPlacement> {
    if !axis_width_px.is_finite() || axis_width_px <= 0.0 {
        return Vec::new();
    }

    let left_spec = EQ_FREQ_AXIS_TICKS[0];
    let w_left = left_spec.label.len() as f32 * EQ_AXIS_CHAR_WIDTH_PX;
    if w_left > axis_width_px {
        return Vec::new();
    }

    let mut placed = vec![EqAxisTickPlacement {
        freq_hz: left_spec.freq_hz,
        label: left_spec.label,
        norm_x: eq_freq_to_norm_x(left_spec.freq_hz),
        align: left_spec.align,
        left_px: 0.0,
        right_px: w_left,
        is_major: left_spec.is_major,
    }];

    let right_spec = EQ_FREQ_AXIS_TICKS[EQ_FREQ_AXIS_TICKS.len() - 1];
    let w_right = right_spec.label.len() as f32 * EQ_AXIS_CHAR_WIDTH_PX;
    let right_left_px = axis_width_px - w_right;
    if w_left + EQ_AXIS_LABEL_MIN_GAP_PX > right_left_px {
        return placed;
    }
    placed.push(EqAxisTickPlacement {
        freq_hz: right_spec.freq_hz,
        label: right_spec.label,
        norm_x: eq_freq_to_norm_x(right_spec.freq_hz),
        align: right_spec.align,
        left_px: right_left_px,
        right_px: axis_width_px,
        is_major: right_spec.is_major,
    });

    for priority in 1..=3_u8 {
        for tick in EQ_FREQ_AXIS_TICKS
            .iter()
            .filter(|t| t.priority == priority && t.align == EqAxisLabelAlign::Center)
        {
            let norm_x = eq_freq_to_norm_x(tick.freq_hz);
            let cx = norm_x * axis_width_px;
            let lw = tick.label.len() as f32 * EQ_AXIS_CHAR_WIDTH_PX;
            let left_px = cx - lw * 0.5;
            let right_px = cx + lw * 0.5;
            if left_px < 0.0 || right_px > axis_width_px {
                continue;
            }
            let fits = placed.iter().all(|other| {
                other.right_px + EQ_AXIS_LABEL_MIN_GAP_PX <= left_px
                    || right_px + EQ_AXIS_LABEL_MIN_GAP_PX <= other.left_px
            });
            if fits {
                placed.push(EqAxisTickPlacement {
                    freq_hz: tick.freq_hz,
                    label: tick.label,
                    norm_x,
                    align: tick.align,
                    left_px,
                    right_px,
                    is_major: tick.is_major,
                });
            }
        }
    }

    placed.sort_by(|a, b| a.freq_hz.total_cmp(&b.freq_hz));
    placed
}

/// Polling interval for cached SE queue status snapshots in `tick_ui` (ADR 0181).
pub const SE_QUEUE_POLL_INTERVAL_MS: u64 = 250;

/// Converts optional CPU percentage into tenths of a percent (`0..=1000`) without heap allocation (ADR 0181).
pub(crate) fn cpu_pct_tenths(pct: Option<f32>) -> Option<u32> {
    pct.filter(|v| v.is_finite())
        .map(|v| (v.clamp(0.0, 100.0) * 10.0).round() as u32)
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

    #[allow(dead_code)]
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

/// Threshold of SE buttons above which the SE pad switches to compact list / paged mode (ADR 0041).
pub const SE_COMPACT_LIST_THRESHOLD: usize = 32;
/// Maximum number of SE buttons rendered per page in compact/paged mode (ADR 0041).
pub const SE_PAGE_SIZE: usize = 24;

pub const BG_WINDOW: u32 = 0x111318;
pub const BG_PANEL: u32 = 0x181b22;
pub const BG_CARD: u32 = 0x20242e;
pub(crate) const BG_TRACK: u32 = 0x14171d;
pub(crate) const BORDER_SUBTLE: u32 = 0x2c3240;
pub(crate) const TEXT_PRIMARY: u32 = 0xe6eaf2;
pub const TEXT_MUTED: u32 = 0xa0a8bc;
pub const TEXT_ON_ACCENT: u32 = 0xffffff;

pub const BG_CONTROL_HOVER: u32 = 0x2a303d;
pub const BG_CONTROL_ACTIVE: u32 = 0x1a1e27;
pub const BG_SELECTED: u32 = 0x1d4ed8;
pub const BG_SELECTED_HOVER: u32 = 0x2563eb;
pub const BG_SELECTED_ACTIVE: u32 = 0x1e40af;
pub const BG_DANGER: u32 = 0x991b1b;
pub const BG_DANGER_HOVER: u32 = 0xb91c1c;
pub const BG_DANGER_ACTIVE: u32 = 0x7f1d1d;
pub const BG_GHOST_HOVER: u32 = 0x262c38;
pub const BG_GHOST_ACTIVE: u32 = 0x1e232d;
pub const BG_TOGGLE_OFF: u32 = 0x262c38;
pub const BG_TOGGLE_OFF_HOVER: u32 = 0x2d3544;
pub const BG_TOGGLE_OFF_ACTIVE: u32 = 0x1f2530;
pub const BG_REC_IDLE_ACTIVE: u32 = 0x2a1016;
pub const BORDER_HOVER: u32 = 0x4b5563;
pub const BORDER_SELECTED_HOVER: u32 = 0x60a5fa;
pub const BORDER_DANGER_HOVER: u32 = 0xf87171;

/// Visual category for interactive UI controls (ADR 0179).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlVisualKind {
    Secondary,
    Selected,
    Danger,
    SmallIconToggle { active: bool },
    SmallToggle { active: bool },
    MenuItem,
    Disabled,
}

/// Colors for a single interactive state (`default`, `hover`, or `active`) (ADR 0179).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlVisualStyle {
    pub bg_color: u32,
    pub border_color: Option<u32>,
    pub text_color: u32,
}

/// Full state palette applied by [`apply_interactive_feedback`] (ADR 0179).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlVisualPalette {
    pub default: ControlVisualStyle,
    pub hover: ControlVisualStyle,
    pub active: ControlVisualStyle,
    pub is_disabled: bool,
}

/// Returns the standardized state palette for `kind` (ADR 0179).
#[must_use]
pub const fn control_visual_palette(kind: ControlVisualKind) -> ControlVisualPalette {
    match kind {
        ControlVisualKind::Secondary => ControlVisualPalette {
            default: ControlVisualStyle {
                bg_color: BG_CARD,
                border_color: Some(BORDER_SUBTLE),
                text_color: TEXT_PRIMARY,
            },
            hover: ControlVisualStyle {
                bg_color: BG_CONTROL_HOVER,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_PRIMARY,
            },
            active: ControlVisualStyle {
                bg_color: BG_CONTROL_ACTIVE,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_PRIMARY,
            },
            is_disabled: false,
        },
        ControlVisualKind::Selected => ControlVisualPalette {
            default: ControlVisualStyle {
                bg_color: BG_SELECTED,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_ON_ACCENT,
            },
            hover: ControlVisualStyle {
                bg_color: BG_SELECTED_HOVER,
                border_color: Some(BORDER_SELECTED_HOVER),
                text_color: TEXT_ON_ACCENT,
            },
            active: ControlVisualStyle {
                bg_color: BG_SELECTED_ACTIVE,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_ON_ACCENT,
            },
            is_disabled: false,
        },
        ControlVisualKind::Danger => ControlVisualPalette {
            default: ControlVisualStyle {
                bg_color: BG_DANGER,
                border_color: Some(ACCENT_RED),
                text_color: TEXT_ON_ACCENT,
            },
            hover: ControlVisualStyle {
                bg_color: BG_DANGER_HOVER,
                border_color: Some(BORDER_DANGER_HOVER),
                text_color: TEXT_ON_ACCENT,
            },
            active: ControlVisualStyle {
                bg_color: BG_DANGER_ACTIVE,
                border_color: Some(ACCENT_RED),
                text_color: TEXT_ON_ACCENT,
            },
            is_disabled: false,
        },
        ControlVisualKind::SmallIconToggle { active: false } => ControlVisualPalette {
            default: ControlVisualStyle {
                bg_color: BG_CARD,
                border_color: Some(BORDER_SUBTLE),
                text_color: TEXT_PRIMARY,
            },
            hover: ControlVisualStyle {
                bg_color: BG_CONTROL_HOVER,
                border_color: Some(BORDER_HOVER),
                text_color: TEXT_PRIMARY,
            },
            active: ControlVisualStyle {
                bg_color: BG_CONTROL_ACTIVE,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_PRIMARY,
            },
            is_disabled: false,
        },
        ControlVisualKind::SmallIconToggle { active: true } => ControlVisualPalette {
            default: ControlVisualStyle {
                bg_color: BG_SELECTED,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_ON_ACCENT,
            },
            hover: ControlVisualStyle {
                bg_color: BG_SELECTED_HOVER,
                border_color: Some(BORDER_SELECTED_HOVER),
                text_color: TEXT_ON_ACCENT,
            },
            active: ControlVisualStyle {
                bg_color: BG_SELECTED_ACTIVE,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_ON_ACCENT,
            },
            is_disabled: false,
        },
        ControlVisualKind::SmallToggle { active: false } => ControlVisualPalette {
            default: ControlVisualStyle {
                bg_color: BG_TOGGLE_OFF,
                border_color: Some(BORDER_SUBTLE),
                text_color: TEXT_PRIMARY,
            },
            hover: ControlVisualStyle {
                bg_color: BG_TOGGLE_OFF_HOVER,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_PRIMARY,
            },
            active: ControlVisualStyle {
                bg_color: BG_TOGGLE_OFF_ACTIVE,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_PRIMARY,
            },
            is_disabled: false,
        },
        ControlVisualKind::SmallToggle { active: true } => ControlVisualPalette {
            default: ControlVisualStyle {
                bg_color: ACCENT_BLUE,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_ON_ACCENT,
            },
            hover: ControlVisualStyle {
                bg_color: ACCENT_BLUE,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_ON_ACCENT,
            },
            active: ControlVisualStyle {
                bg_color: BG_SELECTED_HOVER,
                border_color: Some(BORDER_SELECTED_HOVER),
                text_color: TEXT_ON_ACCENT,
            },
            is_disabled: false,
        },
        ControlVisualKind::MenuItem => ControlVisualPalette {
            default: ControlVisualStyle {
                bg_color: BG_TRACK,
                border_color: Some(BORDER_SUBTLE),
                text_color: TEXT_PRIMARY,
            },
            hover: ControlVisualStyle {
                bg_color: BG_GHOST_HOVER,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_PRIMARY,
            },
            active: ControlVisualStyle {
                bg_color: BG_GHOST_ACTIVE,
                border_color: Some(ACCENT_BLUE),
                text_color: TEXT_PRIMARY,
            },
            is_disabled: false,
        },
        ControlVisualKind::Disabled => ControlVisualPalette {
            default: ControlVisualStyle {
                bg_color: BG_CARD,
                border_color: Some(BORDER_SUBTLE),
                text_color: TEXT_MUTED,
            },
            hover: ControlVisualStyle {
                bg_color: BG_CARD,
                border_color: Some(BORDER_SUBTLE),
                text_color: TEXT_MUTED,
            },
            active: ControlVisualStyle {
                bg_color: BG_CARD,
                border_color: Some(BORDER_SUBTLE),
                text_color: TEXT_MUTED,
            },
            is_disabled: true,
        },
    }
}

/// WCAG 2.2 SC 2.5.8 minimum pointer target dimension in CSS px (ADR 0056).
pub const WCAG_TARGET_MIN_PX: f32 = 24.0;
/// Minimum height for primary action buttons (`pill_button`) in CSS px (ADR 0056).
pub const PRIMARY_ACTION_MIN_HEIGHT_PX: f32 = 28.0;
/// Minimum contrast ratio for normal text under WCAG 2.2 Level AA (ADR 0056).
pub const WCAG_AA_MIN_CONTRAST_RATIO: f64 = 4.5;
/// Minimum width for `se-search-box` in CSS px (ADR 0056).
pub const SE_SEARCH_BOX_MIN_WIDTH_PX: f32 = 160.0;

/// Categories of interactive button primitives audited under ADR 0056.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractiveButtonKind {
    SmallToggle,
    SmallIconToggle,
    PillButton,
    SePadButton,
    NodeCardToggle,
}

/// Minimum target geometry and layout flags for an interactive button (ADR 0056).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ButtonTargetSpec {
    pub min_width_px: f32,
    pub min_height_px: f32,
    pub flex_shrink_zero: bool,
}

/// Returns the enforced minimum target specification for each button kind (ADR 0056).
pub const fn button_target_spec(kind: InteractiveButtonKind) -> ButtonTargetSpec {
    match kind {
        InteractiveButtonKind::SmallToggle
        | InteractiveButtonKind::SePadButton
        | InteractiveButtonKind::NodeCardToggle => ButtonTargetSpec {
            min_width_px: WCAG_TARGET_MIN_PX,
            min_height_px: WCAG_TARGET_MIN_PX,
            flex_shrink_zero: false,
        },
        InteractiveButtonKind::SmallIconToggle => ButtonTargetSpec {
            min_width_px: WCAG_TARGET_MIN_PX,
            min_height_px: WCAG_TARGET_MIN_PX,
            flex_shrink_zero: true,
        },
        InteractiveButtonKind::PillButton => ButtonTargetSpec {
            min_width_px: WCAG_TARGET_MIN_PX,
            min_height_px: PRIMARY_ACTION_MIN_HEIGHT_PX,
            flex_shrink_zero: false,
        },
    }
}

/// Zoom-scaled dimensions for an interactive button (ADR 0116).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScaledButtonMetrics {
    pub scale: f32,
    pub min_width_px: f32,
    pub min_height_px: f32,
    pub pad_x_px: f32,
    pub pad_y_px: f32,
    pub gap_px: f32,
    pub font_size_px: f32,
}

pub(crate) fn normalize_layout_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(0.1, 1.0)
    } else {
        1.0
    }
}

pub(crate) fn scaled_button_metrics(
    kind: InteractiveButtonKind,
    scale: f32,
) -> ScaledButtonMetrics {
    let s = normalize_layout_scale(scale);
    let spec = button_target_spec(kind);
    let (base_px, base_py) = match kind {
        InteractiveButtonKind::PillButton => (12.0, 4.0),
        InteractiveButtonKind::SmallToggle
        | InteractiveButtonKind::SmallIconToggle
        | InteractiveButtonKind::SePadButton
        | InteractiveButtonKind::NodeCardToggle => (8.0, 3.0),
    };
    ScaledButtonMetrics {
        scale: s,
        min_width_px: spec.min_width_px * s,
        min_height_px: spec.min_height_px * s,
        pad_x_px: base_px * s,
        pad_y_px: base_py * s,
        gap_px: 4.0 * s,
        font_size_px: 14.0 * s,
    }
}

/// Computes WCAG 2.2 relative luminance for a 24-bit `0xRRGGBB` color (ADR 0056).
pub fn wcag_relative_luminance(rgb: u32) -> f64 {
    fn channel(c: u8) -> f64 {
        let s = f64::from(c) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    let r = channel(((rgb >> 16) & 0xff) as u8);
    let g = channel(((rgb >> 8) & 0xff) as u8);
    let b = channel((rgb & 0xff) as u8);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Computes WCAG 2.2 contrast ratio between two `0xRRGGBB` colors (ADR 0056).
pub fn wcag_contrast_ratio(fg_rgb: u32, bg_rgb: u32) -> f64 {
    let l1 = wcag_relative_luminance(fg_rgb);
    let l2 = wcag_relative_luminance(bg_rgb);
    let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (lighter + 0.05) / (darker + 0.05)
}

/// Pure layout plan for the bottom SE deck header (ADR 0056).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeHeaderLayoutPlan {
    pub left_region_wraps: bool,
    pub right_region_flex_shrink_zero: bool,
    pub se_search_box_min_width_px: f32,
    pub se_search_box_flex_shrink_zero: bool,
    pub splits_into_two_rows: bool,
    pub search_box_rendered_width_px: f32,
}

/// Minimum viewport width (px) required to render `bottom-bgm-se-deck` in 2 columns (ADR 0086).
pub const DECK_TWO_COLUMN_MIN_WIDTH_PX: f32 = 920.0;
pub const DECK_OUTER_PADDING_X_PX: f32 = 12.0;
pub const DECK_OUTER_PADDING_Y_PX: f32 = 8.0;
pub const DECK_COLUMN_GAP_PX: f32 = 12.0;
pub const DECK_LEFT_COLUMN_WEIGHT: f32 = 1.05;
pub const DECK_RIGHT_COLUMN_WEIGHT: f32 = 1.65;

/// Pure layout plan for the two-column / single-column bottom BGM & SE deck (ADR 0086).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BottomDeckLayoutPlan {
    pub two_columns: bool,
    pub left_card_width_px: f32,
    pub right_card_width_px: f32,
    pub scrolls_outer_cards: bool,
}

/// Pure presentation model for the Stream Deck Bridge status badge in `se-queues-header` (ADR 0086).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamDeckBridgePresentation {
    pub is_active: bool,
    pub badge_label: String,
    pub endpoint_label: Option<String>,
}

/// Computes the two-column vs. single-column layout plan for `bottom-bgm-se-deck` (ADR 0086).
#[must_use]
pub fn plan_bottom_deck_layout(available_width_px: f32) -> BottomDeckLayoutPlan {
    if available_width_px.is_finite() && available_width_px >= DECK_TWO_COLUMN_MIN_WIDTH_PX {
        let content_w =
            (available_width_px - 2.0 * DECK_OUTER_PADDING_X_PX - DECK_COLUMN_GAP_PX).max(0.0);
        let total_weight = DECK_LEFT_COLUMN_WEIGHT + DECK_RIGHT_COLUMN_WEIGHT;
        let left_card_width_px = content_w * (DECK_LEFT_COLUMN_WEIGHT / total_weight);
        let right_card_width_px = content_w * (DECK_RIGHT_COLUMN_WEIGHT / total_weight);
        BottomDeckLayoutPlan {
            two_columns: true,
            left_card_width_px,
            right_card_width_px,
            scrolls_outer_cards: false,
        }
    } else {
        BottomDeckLayoutPlan {
            two_columns: false,
            left_card_width_px: 0.0,
            right_card_width_px: 0.0,
            scrolls_outer_cards: true,
        }
    }
}

/// Builds the display model for the Stream Deck Bridge status badge in `se-queues-header` (ADR 0086).
#[must_use]
pub fn stream_deck_bridge_presentation(
    enabled: bool,
    port: u16,
    bound_addr: Option<std::net::SocketAddr>,
) -> StreamDeckBridgePresentation {
    if let Some(addr) = bound_addr {
        StreamDeckBridgePresentation {
            is_active: true,
            badge_label: "Stream Deck Bridge: ON".to_string(),
            endpoint_label: Some(addr.to_string()),
        }
    } else if enabled {
        StreamDeckBridgePresentation {
            is_active: false,
            badge_label: "Stream Deck Bridge: Inactive".to_string(),
            endpoint_label: Some(format!("127.0.0.1:{port}")),
        }
    } else {
        StreamDeckBridgePresentation {
            is_active: false,
            badge_label: "Stream Deck Bridge: OFF".to_string(),
            endpoint_label: None,
        }
    }
}

/// Computes the SE header layout plan for a given viewport width, queue count, and compact mode (ADR 0056, ADR 0086).
pub fn plan_se_header_layout(
    viewport_width_px: f32,
    queue_count: usize,
    compact_mode: bool,
) -> SeHeaderLayoutPlan {
    let deck_plan = plan_bottom_deck_layout(viewport_width_px);
    let available_toolbar_width_px = if deck_plan.two_columns {
        (deck_plan.right_card_width_px - 20.0).max(0.0)
    } else {
        (viewport_width_px - 2.0 * DECK_OUTER_PADDING_X_PX - 20.0).max(0.0)
    };
    let left_estimated_px = 180.0 + (queue_count as f32) * 145.0;
    let right_estimated_px = if compact_mode {
        SE_SEARCH_BOX_MIN_WIDTH_PX + 190.0
    } else {
        SE_SEARCH_BOX_MIN_WIDTH_PX
    };
    let splits_into_two_rows = viewport_width_px < 800.0
        || (left_estimated_px + right_estimated_px > available_toolbar_width_px);
    SeHeaderLayoutPlan {
        left_region_wraps: true,
        right_region_flex_shrink_zero: true,
        se_search_box_min_width_px: SE_SEARCH_BOX_MIN_WIDTH_PX,
        se_search_box_flex_shrink_zero: true,
        splits_into_two_rows,
        search_box_rendered_width_px: SE_SEARCH_BOX_MIN_WIDTH_PX,
    }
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

/// Pure layout plan for the top bar (ADR 0082, ADR 0096).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopBarLayoutPlan {
    pub wraps: bool,
    pub controls_justify_between: bool,
    pub status_row_justify_start: bool,
    pub toggle_right_pane_in_left_controls: bool,
    pub buffer_presets_in_top_bar: bool,
    pub button_min_width_px: f32,
    pub button_min_height_px: f32,
    pub buttons_flex_shrink_zero: bool,
    pub clipped_button_count: usize,
}

/// Computes the top bar layout plan for a given window width (ADR 0082, ADR 0096).
#[must_use]
pub fn plan_top_bar_layout(_available_width_px: f32) -> TopBarLayoutPlan {
    let spec = button_target_spec(InteractiveButtonKind::PillButton);
    TopBarLayoutPlan {
        wraps: true,
        controls_justify_between: true,
        status_row_justify_start: true,
        toggle_right_pane_in_left_controls: true,
        buffer_presets_in_top_bar: false,
        button_min_width_px: spec.min_width_px,
        button_min_height_px: spec.min_height_px,
        buttons_flex_shrink_zero: true,
        clipped_button_count: 0,
    }
}
pub(crate) const ACCENT_BLUE: u32 = 0x3b82f6;
pub(crate) const ACCENT_GREEN: u32 = 0x22c55e;
pub(crate) const ACCENT_AMBER: u32 = 0xf59e0b;
pub const ACCENT_RED: u32 = 0xef4444;

/// Visual state classification for the top-bar recording button (ADR 0047).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingToggleStyle {
    IdleOutlined,
    RecordingFilled,
    BrowserDemoDisabled,
}

/// Pure presentation model for the top-bar recording toggle button (ADR 0047, ADR 0075, ADR 0179).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingTogglePresentation {
    pub icon: Option<IconKind>,
    pub label: String,
    pub style: RecordingToggleStyle,
    pub bg_color: u32,
    pub border_color: u32,
    pub text_color: u32,
    pub hover_bg_color: u32,
    pub hover_border_color: u32,
    pub active_bg_color: u32,
    pub active_border_color: u32,
}

/// Computes icon, label, and colors for `recording-toggle` from runtime mode and recording state (ADR 0047, ADR 0075, ADR 0179).
#[must_use]
pub fn recording_toggle_presentation(
    is_browser_demo: bool,
    recording_active: bool,
    elapsed_ms: u64,
) -> RecordingTogglePresentation {
    if is_browser_demo {
        return RecordingTogglePresentation {
            icon: None,
            label: "REC (Desktop Only)".to_string(),
            style: RecordingToggleStyle::BrowserDemoDisabled,
            bg_color: BG_CARD,
            border_color: 0x9f1239,
            text_color: 0xfda4af,
            hover_bg_color: BG_CARD,
            hover_border_color: 0x9f1239,
            active_bg_color: BG_CARD,
            active_border_color: 0x9f1239,
        };
    }
    if recording_active {
        return RecordingTogglePresentation {
            icon: Some(IconKind::StopSquare),
            label: format!("Stop ({})", VoxidApp::format_recording_elapsed(elapsed_ms)),
            style: RecordingToggleStyle::RecordingFilled,
            bg_color: ACCENT_RED,
            border_color: 0xf87171,
            text_color: TEXT_ON_ACCENT,
            hover_bg_color: 0xdc2626,
            hover_border_color: 0xfca5a5,
            active_bg_color: BG_DANGER_HOVER,
            active_border_color: ACCENT_RED,
        };
    }
    RecordingTogglePresentation {
        icon: Some(IconKind::RecordDot),
        label: "REC".to_string(),
        style: RecordingToggleStyle::IdleOutlined,
        bg_color: BG_CARD,
        border_color: ACCENT_RED,
        text_color: 0xfca5a5,
        hover_bg_color: 0x3b1820,
        hover_border_color: 0xf87171,
        active_bg_color: BG_REC_IDLE_ACTIVE,
        active_border_color: ACCENT_RED,
    }
}

/// Computes icon and label for the right-pane toggle button in the top bar (ADR 0048, ADR 0075).
#[must_use]
pub const fn right_pane_toggle_presentation(collapsed: bool) -> (IconKind, &'static str) {
    if collapsed {
        (IconKind::ChevronRight, "Show Voice")
    } else {
        (IconKind::ChevronLeft, "Hide Voice")
    }
}

/// Formats a compact top-bar summary label for the active `RecordingTarget` (ADR 0047).
#[must_use]
pub fn recording_target_summary(target: &RecordingTarget) -> String {
    match target {
        RecordingTarget::MonitorOutput => "Target: Monitor".to_string(),
        RecordingTarget::Input { id } => format!("Target: In {id}"),
        RecordingTarget::OutputBus { id } => format!("Target: Bus {id}"),
    }
}
pub(crate) const WAVE_PEAK_L: u32 = 0x38bdf8;
pub(crate) const WAVE_PEAK_R: u32 = 0x34d399;
pub(crate) const WAVE_RMS_L: u32 = 0x0284c7;
pub(crate) const WAVE_RMS_R: u32 = 0x059669;

/// アセット一覧からドラッグ＆ドロップで受け渡すアセット情報 (ADR 0019)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraggedAsset {
    pub asset_id: String,
    pub name: String,
    pub path: String,
    pub category: AudioAssetCategory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Recording,
    Assets,
    Obs,
    Driver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetTextField {
    SearchQuery,
    ManualName,
    ManualPath,
    RecordingOutputDir,
    AssetLoadDir,
    ObsUrl,
    ObsPasswordEnv,
    ObsPassword,
    ObsCrossfadeMs,
    ObsFallbackSnapshot,
    ObsBindingScene,
    ObsBindingSnapshot,
    ObsBindingProfile,
}

struct DragAssetGhost {
    label: String,
    category: AudioAssetCategory,
}

impl Render for DragAssetGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(0x1e3a2f))
            .border_1()
            .border_color(rgb(ACCENT_GREEN))
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(rgb(TEXT_PRIMARY))
            .child(self.category.display_name())
            .child(self.label.clone())
    }
}

/// サイドバーのドラッグ＆ドロップで受け渡すチャンネル識別子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraggedChannel {
    pub channel_id: ChannelId,
}

/// サイドバーのドロップ先種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarDropTarget {
    Group(GroupId),
    Unassigned,
}

/// インスペクタでのインライン名前編集状態。
#[derive(Debug, Clone)]
pub struct InlineRenameState {
    pub target: SelectionTarget,
    pub buffer: String,
    pub focus_handle: gpui::FocusHandle,
}

impl InlineRenameState {
    /// Returns the trimmed buffer when non-empty, or `None` if empty/whitespace.
    pub fn trimmed_name(&self) -> Option<&str> {
        let trimmed = self.buffer.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }

    pub fn push_str(&mut self, text: &str) {
        self.buffer.push_str(text);
    }

    pub fn pop_char(&mut self) {
        self.buffer.pop();
    }
}

/// Inline rename state for a Conversion Pipeline stage card (ADR 0045).
#[derive(Debug, Clone)]
pub struct StageRenameState {
    pub node_id: String,
    pub buffer: String,
    pub focus_handle: gpui::FocusHandle,
}

struct DragChannelGhost {
    label: String,
}

impl Render for DragChannelGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(0x263248))
            .border_1()
            .border_color(rgb(ACCENT_BLUE))
            .text_xs()
            .text_color(rgb(TEXT_PRIMARY))
            .child(self.label.clone())
    }
}

/// Background UI timer interval in milliseconds (~30 fps, ADR 0033).
pub const UI_TICK_INTERVAL_MS: u64 = 33;

/// サイドバーで開くソース・出力・モニター選択ピッカー種別 (ADR 0013)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    InputSource,
    OutputTarget,
    MonitorDevice,
}

/// Content state of the bottom SE deck pad area (ADR 0076).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeDeckContentState {
    NoQueues,
    NoSeButtons,
    NoFilterMatches,
    ButtonsVisible,
}

/// バックグラウンドスレッドで実行した声質キャリブレーションの結果。
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceCalibrationOutcome {
    pub node_id: String,
    pub result: Result<voxid::config::SpeakerBaseline, String>,
}

/// ハードウェアミュート非対応時に `OS Mute` から有効化した `Mute OS Direct` の復元ガード。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OsMuteTapFallbackGuard {
    pub active: bool,
    pub previous_states: Vec<(ChannelId, bool)>,
}

/// Inline feedback banner rendered inside the degraded status diagnosis modal (ADR 0192).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DegradedRecoveryFeedback {
    InProgress { message: String },
    Succeeded { message: String },
    Failed { message: String },
}

/// UI state for the top-bar audio status diagnosis and recovery modal (ADR 0192).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DegradedDiagnosisModalState {
    pub open: bool,
    pub active_action: Option<DegradedAction>,
    pub feedback: Option<DegradedRecoveryFeedback>,
}

/// Returns the ADR 0179 / ADR 0192 interactive palette for the top-bar `audio-status-label` pill.
#[must_use]
pub const fn audio_status_pill_palette(running: bool, is_degraded: bool) -> ControlVisualPalette {
    if running && !is_degraded {
        ControlVisualPalette {
            default: ControlVisualStyle {
                bg_color: BG_TRACK,
                border_color: Some(BORDER_SUBTLE),
                text_color: ACCENT_GREEN,
            },
            hover: ControlVisualStyle {
                bg_color: BG_GHOST_HOVER,
                border_color: Some(ACCENT_BLUE),
                text_color: ACCENT_GREEN,
            },
            active: ControlVisualStyle {
                bg_color: BG_GHOST_ACTIVE,
                border_color: Some(ACCENT_BLUE),
                text_color: ACCENT_GREEN,
            },
            is_disabled: false,
        }
    } else {
        ControlVisualPalette {
            default: ControlVisualStyle {
                bg_color: BG_TRACK,
                border_color: Some(ACCENT_AMBER),
                text_color: ACCENT_AMBER,
            },
            hover: ControlVisualStyle {
                bg_color: BG_CONTROL_HOVER,
                border_color: Some(ACCENT_AMBER),
                text_color: ACCENT_AMBER,
            },
            active: ControlVisualStyle {
                bg_color: BG_CONTROL_ACTIVE,
                border_color: Some(ACCENT_AMBER),
                text_color: ACCENT_AMBER,
            },
            is_disabled: false,
        }
    }
}

#[cfg_attr(not(feature = "native-window"), allow(dead_code))]
pub struct VoxidApp {
    pub state: VoxidShellState,
    pub trial_banner: BrowserTrialBannerState,
    pub monitor_devices: Vec<String>,
    pub selected_monitor_device_idx: usize,
    pub output_monitor_enabled: HashMap<ChannelId, bool>,
    next_channel_id: u32,
    next_group_id: u32,
    sim_seq: u64,
    producer: WaveformProducer,
    consumer: WaveformConsumer,
    pub(crate) bridge: Option<GuiEngineBridge>,
    daemon_log_opener_override: Option<Box<dyn crate::bridge::DaemonLogOpener>>,
    pub last_error: Option<String>,
    pub graph_pan: (f32, f32),
    pub graph_zoom: f32,
    pub waveform_zoom: f32,
    pub waveform_time_zoom: f32,
    pub(crate) graph_canvas_origin: Rc<Cell<(f32, f32)>>,
    pub(crate) canvas_bounds: Rc<Cell<(f32, f32)>>,
    pub(crate) dragging_endpoint: Option<(crate::node_editor::EndpointDragTarget, f32, f32)>,
    pub(crate) dragging_endpoint_raw: Option<voxid::config::NodePosition>,
    pub(crate) panning_canvas: Option<(f32, f32)>,
    pub(crate) pan_start_pos: Option<(f32, f32)>,
    pub(crate) active_snap_guides: (Option<f32>, Option<f32>),
    pub(crate) node_context_menu: Option<(String, f32, f32)>,
    pub(crate) edge_context_menu: Option<(GraphPortRef, GraphPortRef, f32, f32)>,
    pub(crate) group_context_menu: Option<(String, f32, f32)>,
    pub channel_context_menu: Option<(ChannelId, f32, f32)>,
    pub pending_wire_from: Option<GraphPortRef>,
    pub(crate) next_node_seq: u32,
    pub inline_rename: Option<InlineRenameState>,
    pub active_picker: Option<PickerKind>,
    pub picker_search_query: String,
    pub picker_focus: gpui::FocusHandle,
    pub root_focus: gpui::FocusHandle,
    pub sidebar_scroll_handle: gpui::ScrollHandle,
    pub waveform_scroll_handle: gpui::ScrollHandle,
    pub picker_scroll_handle: gpui::ScrollHandle,
    pub catalog_snapshot: CatalogSnapshot,
    pub platform: Platform,
    pub driver_status: DriverStatus,
    pub preflight_report: PreflightReport,
    pub preflight_status_message: Option<String>,
    pub driver_install_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    pub driver_install_rx: Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>>,
    pub driver_uninstall_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    pub driver_uninstall_rx: Option<std::sync::mpsc::Receiver<GuiDriverUninstallOutcome>>,
    pub voice_calibration_op_id: Option<OperationId>,
    pub voice_calibration_node_id: Option<String>,
    #[cfg(not(target_family = "wasm"))]
    pub voice_calibration_rx: Option<std::sync::mpsc::Receiver<VoiceCalibrationOutcome>>,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    sync_voice_calibration: bool,
    pub buffer_switch_op_id: Option<OperationId>,
    pub buffer_switch_target_frames: Option<u32>,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    sync_buffer_switch: bool,
    now_ms_override: Option<u64>,
    pub file_loop_playing: HashMap<String, bool>,
    pub sidebar_tab: SidebarTab,
    pub asset_catalog: AudioAssetCatalog,
    pub asset_filter: AssetBrowserFilter,
    pub asset_scan_op_id: Option<OperationId>,
    pub asset_scan_generation: u64,
    pub pending_recorded_paths: Vec<PathBuf>,
    #[cfg(not(target_family = "wasm"))]
    pub asset_scan_rx: Option<std::sync::mpsc::Receiver<(u64, AudioAssetCatalog)>>,
    pub asset_import_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    pub asset_import_rx: Option<
        std::sync::mpsc::Receiver<(
            Result<voxid::fs::AssetImportReport, String>,
            AudioAssetCatalog,
        )>,
    >,
    pub asset_import_status: Option<String>,
    pub show_manual_asset_form: bool,
    pub manual_asset_name: String,
    pub manual_asset_path: String,
    pub manual_asset_category: AudioAssetCategory,
    pub active_asset_text_field: Option<AssetTextField>,
    pub asset_text_focus: gpui::FocusHandle,
    pub previewing_asset_input: Option<(String, String)>,
    pub show_settings_panel: bool,
    pub active_settings_tab: SettingsTab,
    pub settings_asset_category: AudioAssetCategory,
    pub asset_dir_input: String,
    pub asset_settings_error: Option<String>,
    pub asset_folder_picker_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    pub asset_folder_picker_rx: Option<std::sync::mpsc::Receiver<Option<String>>>,
    pub foley_editor: Option<WaveformEditorSession>,
    pub recording_dir_input: String,
    pub recording_target_draft: RecordingTarget,
    pub recording_settings_error: Option<String>,
    pub recording_status_notice: Option<String>,
    pub monitor_device_switch_op_id: Option<OperationId>,
    pub recording_folder_picker_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    pub recording_folder_picker_rx: Option<std::sync::mpsc::Receiver<Option<String>>>,
    pub obs_url_input: String,
    pub obs_password_env_input: String,
    pub obs_password_input: String,
    pub obs_crossfade_ms_input: String,
    pub obs_fallback_snapshot_input: String,
    pub obs_binding_scene_input: String,
    pub obs_binding_snapshot_input: String,
    pub obs_binding_profile_input: String,
    pub obs_settings_error: Option<String>,
    pub config_profile_menu_open: bool,
    pub config_profile_manage_open: bool,
    pub config_profile_id_input: String,
    pub config_profile_name_input: String,
    pub config_profile_rename_target: Option<String>,
    pub config_profile_include_audio: bool,
    pub config_profile_fallback_inline: bool,
    pub config_profile_error: Option<String>,
    pub chain_export: crate::chain_ui::ChainExportDialogState,
    pub chain_import: crate::chain_ui::ChainImportDialogState,
    pub chain_toast: Option<crate::chain_ui::ChainToastState>,
    pub dragging_fader: Option<(ChannelId, f32, f32)>,
    fader_bounds_map: Rc<RefCell<HashMap<String, (f32, f32)>>>,
    pub dragging_dsp_param: Option<DspParamDragState>,
    pub(crate) dsp_slider_bounds_map: Rc<RefCell<HashMap<String, (f32, f32)>>>,
    pub eq_selected_band: usize,
    pub eq_dragging_band: Option<usize>,
    pub eq_freq_input: Option<(usize, String, gpui::FocusHandle)>,
    eq_curve_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    pub(crate) binaural_pad_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    pub(crate) inline_binaural_pad_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    pub(crate) binaural_dragging_node: Option<(String, bool)>,
    pub(crate) binaural_elev_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    pub(crate) inline_binaural_elev_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    pub(crate) binaural_elev_dragging_node: Option<(String, bool)>,
    pub show_eq_panel: bool,
    pub pipeline_add_kind: GraphNodeKind,
    pub profile_rename: Option<(String, String, gpui::FocusHandle)>,
    pub bgm_playing: bool,
    pub bgm_selected_track_id: Option<String>,
    pub bgm_transition_mode: voxid::config::BgmTransitionMode,
    pub bgm_fade_seconds: f32,
    pub se_selected_queue_id: Option<String>,
    pub se_search_query: String,
    pub se_search_focused: bool,
    pub se_page_index: usize,
    pub se_panel_collapsed: bool,
    pub stage_rename: Option<StageRenameState>,
    pub drag_start_graph_snapshot: Option<AudioGraphConfig>,
    pub desired_config: VoxidConfig,
    pub undo_stack: VecDeque<VoxidConfig>,
    pub redo_stack: VecDeque<VoxidConfig>,
    pub drag_start_config_snapshot: Option<VoxidConfig>,
    pub selected_graph_nodes: std::collections::BTreeSet<String>,
    pub selected_graph_group: Option<String>,
    pub(crate) marquee_select: Option<((f32, f32), (f32, f32))>,
    pub(crate) group_rename_input: Option<(String, String, gpui::FocusHandle)>,
    window_activation_observed: bool,
    last_recording_elapsed_sec: Option<u64>,
    pub split_ratio: f32,
    pub eq_panel_height_px: f32,
    pub deck_height_px: f32,
    pub inspector_height_px: f32,
    pub pane_height_drag: Option<PaneHeightDragState>,
    split_body_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    center_pane_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    window_root_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    sidebar_body_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    pub channel_row_bounds: Rc<RefCell<HashMap<ChannelId, Bounds<Pixels>>>>,
    pub tooltip_state: crate::tooltip::TooltipState,
    pub(crate) tooltip_text_bounds_map: Rc<RefCell<HashMap<String, f32>>>,
    #[cfg(not(target_family = "wasm"))]
    started_at: std::time::Instant,
    #[cfg(target_family = "wasm")]
    loading_tick_ms: u64,
    pub os_output_muted: bool,
    pub os_output_mute_guard: OsOutputMuteGuard,
    pub os_mute_tap_fallback: OsMuteTapFallbackGuard,
    pub os_output_mute_supported: bool,
    os_output_mute_backend: Box<dyn OsOutputMuteBackend>,
    pub window_visible: bool,
    pub tray_resident: bool,
    pub tray_active: bool,
    last_hidden_status_poll_ms: Option<u64>,
    pub restart_confirmation: Option<crate::tray::RestartConfirmationState>,
    pub quit_confirmation: Option<QuitConfirmationState>,
    pub degraded_diagnosis_modal: DegradedDiagnosisModalState,
    degraded_diagnosis_focus: gpui::FocusHandle,
    last_io_diagnostics_poll_ms: Option<u64>,
    pub stop_engine_on_exit: bool,
    quit_committed: bool,
    cpu_sampler: crate::cpu_usage::ProcessCpuSampler,
    cached_se_queue_statuses: Vec<voxid::engine::SeQueueStatusEntry>,
    last_se_queue_poll_ms: Option<u64>,
    eq_curve_cache: Rc<RefCell<EqCurveCache>>,
    graph_revision: u64,
    graph_render_cache: RefCell<
        Option<(
            crate::node_editor::NodeGraphCacheKey,
            Rc<crate::node_editor::GraphRenderCache>,
        )>,
    >,
    waveform_scratch_buckets: Rc<RefCell<Vec<WaveformBucket>>>,
    waveform_scratch_cols: Rc<RefCell<Vec<DecimatedWaveformColumn>>>,
    #[allow(dead_code)]
    se_queue_poll_count_for_test: usize,
    #[allow(dead_code)]
    waveform_track_build_count_for_test: Cell<usize>,
    #[allow(dead_code)]
    channel_row_build_count_for_test: Cell<usize>,
    #[allow(dead_code)]
    graph_cache_rebuild_count_for_test: Cell<usize>,
}

#[cfg_attr(not(feature = "native-window"), allow(dead_code))]
impl VoxidApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let env_val = std::env::var("VOXID_CONFIG").ok();
        let config_path = crate::bridge::resolve_config_path(None, env_val.as_deref());
        Self::new_with_config(cx, config_path)
    }

    pub fn new_with_config(cx: &mut Context<Self>, config_path: PathBuf) -> Self {
        #[cfg(all(unix, not(target_family = "wasm")))]
        let runtime_dir = voxid::engine::default_runtime_dir();
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        let runtime_dir = PathBuf::new();
        Self::new_with_config_and_runtime_dir(cx, config_path, runtime_dir)
    }

    pub fn new_with_config_and_policy(
        cx: &mut Context<Self>,
        config_path: PathBuf,
        policy: crate::bridge::DaemonAttachPolicy,
    ) -> Self {
        let _ = policy;
        #[cfg(all(unix, not(target_family = "wasm")))]
        let runtime_dir = voxid::engine::default_runtime_dir();
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        let runtime_dir = PathBuf::new();
        Self::new_with_config_and_runtime_dir_inner(
            cx,
            config_path,
            runtime_dir,
            false,
            #[cfg(all(unix, not(target_family = "wasm")))]
            Some(policy),
        )
    }

    pub fn new_with_config_and_runtime_dir(
        cx: &mut Context<Self>,
        config_path: PathBuf,
        runtime_dir: PathBuf,
    ) -> Self {
        Self::new_with_config_and_runtime_dir_inner(
            cx,
            config_path,
            runtime_dir,
            false,
            #[cfg(all(unix, not(target_family = "wasm")))]
            None,
        )
    }

    /// Test-friendly constructor that isolates file-backed SHM under `runtime_dir/voxid-shm-v1`
    /// even when `voxid-gui` is compiled without `cfg(test)` (ADR 0145).
    pub fn new_with_config_and_runtime_dir_for_test(
        cx: &mut Context<Self>,
        config_path: PathBuf,
        runtime_dir: PathBuf,
    ) -> Self {
        Self::new_with_config_and_runtime_dir_inner(
            cx,
            config_path,
            runtime_dir,
            true,
            #[cfg(all(unix, not(target_family = "wasm")))]
            None,
        )
    }

    fn new_with_config_and_runtime_dir_inner(
        cx: &mut Context<Self>,
        config_path: PathBuf,
        runtime_dir: PathBuf,
        explicit_isolated_shm: bool,
        #[cfg(all(unix, not(target_family = "wasm")))] attach_policy: Option<
            crate::bridge::DaemonAttachPolicy,
        >,
    ) -> Self {
        voxid::profiler::alloc::set_thread_kind(voxid::profiler::ThreadKind::Ui);
        let mut state = VoxidShellState::new(
            SnapshotId("default".to_string()),
            vec![SnapshotId("default".to_string())],
            AudioEngineStatus {
                running: true,
                sample_rate_hz: 48_000,
                block_size_frames: 256,
                estimated_latency_ms: 5.33,
                latency_metrics: voxid::ui_state::DeviceLatencyMetrics {
                    actual_buffer_frames: 256,
                    ..Default::default()
                },
                clock_mode: voxid::ui_state::IoClockMode::default(),
                howling_mode: voxid::config::HowlingProtectionMode::default(),
                howling_tripped: false,
                current_attenuation_db: 0.0,
                recording_active: false,
                recording_elapsed_ms: 0,
                recording_dropped_frames: 0,
                recording_output_path: None,
                config_revision: 0,
            },
        );

        let mut output_monitor_enabled = HashMap::new();
        let (producer, consumer) = WaveformRing::new(WAVEFORM_RING_CAPACITY);

        // Periodic 33 ms (~30 fps) frame tick to feed demo telemetry, poll IPC/saves,
        // and drain the SPSC ring. Only notifies GPUI when UI-visible state changed.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(UI_TICK_INTERVAL_MS))
                    .await;
                let updated = this.update(cx, |app, cx| {
                    if app.tick_ui() {
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        let target = if cfg!(target_family = "wasm") {
            RuntimeTarget::BrowserDemo
        } else {
            RuntimeTarget::Native
        };
        let trial_banner = BrowserTrialBannerState::new(target);

        let mut last_error = None;
        #[cfg(not(target_family = "wasm"))]
        let mut bridge = match if explicit_isolated_shm {
            GuiEngineBridge::startup_for_test(config_path, runtime_dir)
        } else {
            #[cfg(all(unix, not(target_family = "wasm")))]
            if let Some(policy) = attach_policy {
                GuiEngineBridge::startup_with_policy(config_path, runtime_dir, policy)
            } else {
                GuiEngineBridge::startup(config_path, runtime_dir)
            }
            #[cfg(not(all(unix, not(target_family = "wasm"))))]
            GuiEngineBridge::startup(config_path, runtime_dir)
        } {
            Ok(mut b) => {
                b.sync_into_shell_state(&mut state, &mut output_monitor_enabled);
                let warnings = b.take_warnings();
                if !warnings.is_empty() {
                    last_error = Some(warnings.join(" | "));
                }
                Some(b)
            }
            Err(err) => {
                last_error = Some(err.to_string());
                None
            }
        };
        #[cfg(target_family = "wasm")]
        let mut bridge = {
            let _ = (config_path, runtime_dir, explicit_isolated_shm);
            match GuiEngineBridge::new_wasm(VoxidConfig::default()) {
                Ok(b) => {
                    b.sync_into_shell_state(&mut state, &mut output_monitor_enabled);
                    Some(b)
                }
                Err(err) => {
                    last_error = Some(err.to_string());
                    None
                }
            }
        };

        let catalog_snapshot = bridge
            .as_mut()
            .and_then(|b| b.refresh_catalog().ok())
            .unwrap_or_else(|| {
                if cfg!(target_family = "wasm") {
                    CatalogSnapshot::wasm_browser_demo()
                } else {
                    CatalogSnapshot::default()
                }
            });

        let driver_status = bridge
            .as_ref()
            .map(GuiEngineBridge::driver_status)
            .unwrap_or_else(|| DriverStatus {
                platform: Platform::current(),
                install: DriverInstallState::NotApplicable,
                engine_version: voxid::VERSION.to_string(),
                engine_protocol_version: voxid::driver::SHM_PROTOCOL_VERSION,
                compatibility: Compatibility::NotApplicable,
                microphone: MicrophonePermission::NotApplicable,
                system_audio: SystemAudioPermission::NotApplicable,
                pipewire: None,
            });
        let platform = driver_status.platform;

        let preflight_report = bridge
            .as_ref()
            .map(GuiEngineBridge::refresh_preflight)
            .unwrap_or_else(|| PreflightReport {
                compatibility: Compatibility::NotApplicable,
                microphone: MicrophonePermission::NotApplicable,
                system_audio: SystemAudioPermission::NotApplicable,
                warnings: Vec::new(),
                virtual_routing_ready: true,
            });

        let mut monitor_devices = vec!["System Default".to_string(), "None".to_string()];
        for dev in &catalog_snapshot.physical_outputs {
            if !monitor_devices.contains(&dev.uid) {
                monitor_devices.push(dev.uid.clone());
            }
        }
        if let Some(b) = &bridge
            && let Some(mon) = &b.config().monitor_device
            && !monitor_devices.contains(mon)
        {
            monitor_devices.insert(0, mon.clone());
        }

        let next_channel_id = bridge
            .as_ref()
            .map_or(1, |b| b.config().inputs.len() as u32 + 1);
        let next_group_id = bridge
            .as_ref()
            .map_or(1, |b| b.config().groups.len() as u32 + 1);

        let asset_catalog = bridge
            .as_ref()
            .map(GuiEngineBridge::scan_audio_assets)
            .unwrap_or_default();
        let recording_dir_input = bridge
            .as_ref()
            .and_then(|b| b.config().recording.output_dir.clone())
            .unwrap_or_default();
        let recording_target_draft = bridge.as_ref().map_or_else(RecordingTarget::default, |b| {
            resolve_effective_recording_target(b.config()).0
        });

        let last_recording_elapsed_sec = if state.audio_status.recording_active {
            Some(state.audio_status.recording_elapsed_ms / 1000)
        } else {
            None
        };

        let bgm_selected_track_id = bridge.as_ref().and_then(|b| {
            b.config().bgm_deck.active_track_id.clone().or_else(|| {
                b.config()
                    .inputs
                    .iter()
                    .find(|d| d.source_kind == InputSourceKind::LoopAudio)
                    .map(|d| d.id.clone())
            })
        });
        let bgm_transition_mode = bridge
            .as_ref()
            .map_or(voxid::config::BgmTransitionMode::Fade, |b| {
                b.config().bgm_deck.transition_mode
            });
        let bgm_fade_seconds = bridge
            .as_ref()
            .map_or(voxid::config::DEFAULT_BGM_FADE_SECONDS, |b| {
                b.config().bgm_deck.fade_seconds
            });
        let ui_layout = bridge
            .as_ref()
            .map(|b| b.config().ui_layout.clamped())
            .unwrap_or_default();
        let se_queues_for_layout = bridge
            .as_ref()
            .map(|b| b.config().se_queues.clone())
            .unwrap_or_default();

        cx.on_app_quit(|this, _cx| {
            if this.should_restore_os_mute_on_exit() {
                this.restore_os_output_mute_on_exit();
            }
            if let Some(bridge) = &mut this.bridge {
                let _ = bridge.shutdown();
            }
            async {}
        })
        .detach();

        let os_output_mute_backend = default_os_output_mute_backend();
        let (os_output_muted, os_output_mute_supported) =
            Self::probe_os_output_mute_state(os_output_mute_backend.as_ref());

        let desired_config = bridge
            .as_ref()
            .map_or_else(VoxidConfig::default, |b| b.committed_config().clone());

        let mut app = Self {
            state,
            trial_banner,
            monitor_devices,
            selected_monitor_device_idx: 0,
            output_monitor_enabled,
            next_channel_id,
            next_group_id,
            sim_seq: 0,
            producer,
            consumer,
            bridge,
            daemon_log_opener_override: None,
            last_error,
            graph_pan: (ui_layout.graph_pan_x, ui_layout.graph_pan_y),
            graph_zoom: ui_layout.graph_zoom,
            waveform_zoom: ui_layout.waveform_zoom,
            waveform_time_zoom: ui_layout.waveform_time_zoom,
            graph_canvas_origin: Rc::new(Cell::new((0.0, 0.0))),
            canvas_bounds: Rc::new(Cell::new((0.0, 0.0))),
            dragging_endpoint: None,
            dragging_endpoint_raw: None,
            panning_canvas: None,
            pan_start_pos: None,
            active_snap_guides: (None, None),
            node_context_menu: None,
            edge_context_menu: None,
            group_context_menu: None,
            channel_context_menu: None,
            pending_wire_from: None,
            next_node_seq: 1,
            inline_rename: None,
            active_picker: None,
            picker_search_query: String::new(),
            picker_focus: cx.focus_handle(),
            root_focus: cx.focus_handle(),
            sidebar_scroll_handle: gpui::ScrollHandle::new(),
            waveform_scroll_handle: gpui::ScrollHandle::new(),
            picker_scroll_handle: gpui::ScrollHandle::new(),
            catalog_snapshot,
            platform,
            driver_status,
            preflight_report,
            preflight_status_message: None,
            driver_install_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            driver_install_rx: None,
            driver_uninstall_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            driver_uninstall_rx: None,
            voice_calibration_op_id: None,
            voice_calibration_node_id: None,
            #[cfg(not(target_family = "wasm"))]
            voice_calibration_rx: None,
            sync_voice_calibration: false,
            buffer_switch_op_id: None,
            buffer_switch_target_frames: None,
            sync_buffer_switch: false,
            now_ms_override: None,
            file_loop_playing: HashMap::new(),
            sidebar_tab: ui_layout.sidebar_tab,
            asset_catalog,
            asset_filter: AssetBrowserFilter::default(),
            asset_scan_op_id: None,
            asset_scan_generation: 0,
            pending_recorded_paths: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            asset_scan_rx: None,
            asset_import_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            asset_import_rx: None,
            asset_import_status: None,
            show_manual_asset_form: false,
            manual_asset_name: String::new(),
            manual_asset_path: String::new(),
            manual_asset_category: AudioAssetCategory::Bgm,
            active_asset_text_field: None,
            asset_text_focus: cx.focus_handle(),
            previewing_asset_input: None,
            show_settings_panel: false,
            active_settings_tab: SettingsTab::default(),
            settings_asset_category: AudioAssetCategory::Bgm,
            asset_dir_input: String::new(),
            asset_settings_error: None,
            asset_folder_picker_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            asset_folder_picker_rx: None,
            foley_editor: None,
            recording_dir_input,
            recording_target_draft,
            recording_settings_error: None,
            recording_status_notice: None,
            monitor_device_switch_op_id: None,
            recording_folder_picker_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            recording_folder_picker_rx: None,
            obs_url_input: voxid::config::DEFAULT_OBS_WS_URL.to_string(),
            obs_password_env_input: String::new(),
            obs_password_input: String::new(),
            obs_crossfade_ms_input: format!("{:.1}", voxid::config::DEFAULT_OBS_CROSSFADE_MS),
            obs_fallback_snapshot_input: String::new(),
            obs_binding_scene_input: String::new(),
            obs_binding_snapshot_input: String::new(),
            obs_binding_profile_input: String::new(),
            obs_settings_error: None,
            config_profile_menu_open: false,
            config_profile_manage_open: false,
            config_profile_id_input: String::new(),
            config_profile_name_input: String::new(),
            config_profile_rename_target: None,
            config_profile_include_audio: false,
            config_profile_fallback_inline: false,
            config_profile_error: None,
            chain_export: crate::chain_ui::ChainExportDialogState::default(),
            chain_import: crate::chain_ui::ChainImportDialogState::default(),
            chain_toast: None,
            dragging_fader: None,
            fader_bounds_map: Rc::new(RefCell::new(HashMap::new())),
            dragging_dsp_param: None,
            dsp_slider_bounds_map: Rc::new(RefCell::new(HashMap::new())),
            eq_selected_band: 0,
            eq_dragging_band: None,
            eq_freq_input: None,
            eq_curve_bounds: Rc::new(RefCell::new(None)),
            binaural_pad_bounds: Rc::new(RefCell::new(None)),
            inline_binaural_pad_bounds: Rc::new(RefCell::new(None)),
            binaural_dragging_node: None,
            binaural_elev_bounds: Rc::new(RefCell::new(None)),
            inline_binaural_elev_bounds: Rc::new(RefCell::new(None)),
            binaural_elev_dragging_node: None,
            show_eq_panel: ui_layout.show_eq_panel,
            pipeline_add_kind: GraphNodeKind::NoiseSuppressor,
            profile_rename: None,
            bgm_playing: false,
            bgm_selected_track_id,
            bgm_transition_mode,
            bgm_fade_seconds,
            se_selected_queue_id: None,
            se_search_query: String::new(),
            se_search_focused: false,
            se_page_index: 0,
            se_panel_collapsed: ui_layout.se_panel_collapsed,
            stage_rename: None,
            drag_start_graph_snapshot: None,
            desired_config,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            drag_start_config_snapshot: None,
            selected_graph_nodes: std::collections::BTreeSet::new(),
            selected_graph_group: None,
            marquee_select: None,
            group_rename_input: None,
            window_activation_observed: false,
            last_recording_elapsed_sec,
            split_ratio: ui_layout.split_ratio,
            eq_panel_height_px: ui_layout.eq_panel_height_px,
            deck_height_px: ui_layout.deck_height_px,
            inspector_height_px: ui_layout.inspector_height_px,
            pane_height_drag: None,
            split_body_bounds: Rc::new(RefCell::new(None)),
            center_pane_bounds: Rc::new(RefCell::new(None)),
            window_root_bounds: Rc::new(RefCell::new(None)),
            sidebar_body_bounds: Rc::new(RefCell::new(None)),
            channel_row_bounds: Rc::new(RefCell::new(HashMap::new())),
            tooltip_state: crate::tooltip::TooltipState::default(),
            tooltip_text_bounds_map: Rc::new(RefCell::new(HashMap::new())),
            #[cfg(not(target_family = "wasm"))]
            started_at: std::time::Instant::now(),
            #[cfg(target_family = "wasm")]
            loading_tick_ms: 0,
            os_output_muted,
            os_output_mute_guard: OsOutputMuteGuard::default(),
            os_mute_tap_fallback: OsMuteTapFallbackGuard::default(),
            os_output_mute_supported,
            os_output_mute_backend,
            window_visible: true,
            tray_resident: false,
            tray_active: false,
            last_hidden_status_poll_ms: None,
            restart_confirmation: None,
            quit_confirmation: None,
            degraded_diagnosis_modal: DegradedDiagnosisModalState::default(),
            degraded_diagnosis_focus: cx.focus_handle(),
            last_io_diagnostics_poll_ms: None,
            stop_engine_on_exit: false,
            quit_committed: false,
            cpu_sampler: crate::cpu_usage::ProcessCpuSampler::new(),
            cached_se_queue_statuses: Vec::new(),
            last_se_queue_poll_ms: None,
            eq_curve_cache: Rc::new(RefCell::new(EqCurveCache::new())),
            graph_revision: 0,
            graph_render_cache: RefCell::new(None),
            waveform_scratch_buckets: Rc::new(RefCell::new(Vec::new())),
            waveform_scratch_cols: Rc::new(RefCell::new(Vec::new())),
            se_queue_poll_count_for_test: 0,
            waveform_track_build_count_for_test: Cell::new(0),
            channel_row_build_count_for_test: Cell::new(0),
            graph_cache_rebuild_count_for_test: Cell::new(0),
        };
        app.apply_ui_layout_config(&ui_layout, &se_queues_for_layout);
        app.project_selected_monitor_device_idx();
        let _ = app.refresh_se_queue_statuses();
        app
    }

    /// Applies [`UiLayoutConfig`] values to `VoxidApp` and `VoxidShellState`
    /// during startup initialization and external `config.toml` reload (ADR 0094, ADR 0097).
    pub(crate) fn apply_ui_layout_config(
        &mut self,
        layout: &UiLayoutConfig,
        se_queues: &[voxid::config::SeQueueConfig],
    ) {
        let clamped = layout.clamped();
        self.state.center_pane_mode = clamped.center_pane_mode;
        self.state.right_pane_collapsed = clamped.right_pane_collapsed;
        self.state.waveform_scope = clamped.waveform_scope;
        self.state.timebase = clamped.timebase;
        self.sidebar_tab = clamped.sidebar_tab;
        self.show_eq_panel = clamped.show_eq_panel;
        self.se_panel_collapsed = clamped.se_panel_collapsed;
        self.se_selected_queue_id = clamped
            .se_selected_queue_id
            .as_ref()
            .filter(|id| !id.trim().is_empty() && se_queues.iter().any(|q| q.id == **id))
            .cloned();
        self.split_ratio = clamped.split_ratio;
        self.eq_panel_height_px = clamped.eq_panel_height_px;
        self.deck_height_px = clamped.deck_height_px;
        self.inspector_height_px = clamped.inspector_height_px;
        self.graph_zoom = clamped.graph_zoom;
        self.graph_pan = (clamped.graph_pan_x, clamped.graph_pan_y);
        self.waveform_zoom = clamped.waveform_zoom;
        self.waveform_time_zoom = clamped.waveform_time_zoom;
    }

    /// Polls `GuiEngineBridge::poll_config_watch()` and applies any external reload outcome.
    pub(crate) fn poll_config_watch(&mut self) -> bool {
        let Some(bridge) = &mut self.bridge else {
            return false;
        };
        let Some(outcome) = bridge.poll_config_watch() else {
            return false;
        };
        self.apply_config_reload_outcome(outcome)
    }

    pub(crate) fn apply_config_reload_outcome(&mut self, outcome: ConfigReloadOutcome) -> bool {
        match outcome {
            ConfigReloadOutcome::Ignored => false,
            ConfigReloadOutcome::Applied { ui_layout_changed } => {
                self.sync_desired_from_bridge();
                let _ = self.refresh_se_queue_statuses();
                if let Some(bridge) = &self.bridge
                    && ui_layout_changed
                {
                    let layout = bridge.config().ui_layout.clamped();
                    let se_queues = bridge.config().se_queues.clone();
                    self.apply_ui_layout_config(&layout, &se_queues);
                }
                self.last_error = None;
                self.drain_bridge_warnings();
                true
            }
            ConfigReloadOutcome::Rejected(err) => {
                self.last_error = Some(err);
                true
            }
        }
    }

    /// Returns a shared reference to the engine bridge for integration tests.
    pub fn bridge_for_test(&self) -> Option<&GuiEngineBridge> {
        self.bridge.as_ref()
    }

    /// Returns a mutable reference to the engine bridge for integration tests.
    pub fn bridge_mut_for_test(&mut self) -> Option<&mut GuiEngineBridge> {
        self.bridge.as_mut()
    }

    /// Applies an external `config.toml` string directly through the bridge and updates UI state.
    pub fn apply_external_config_str_for_test(&mut self, raw_text: &str) -> ConfigReloadOutcome {
        let Some(bridge) = &mut self.bridge else {
            return ConfigReloadOutcome::Ignored;
        };
        let outcome = bridge.apply_external_config_str(raw_text);
        let _ = self.apply_config_reload_outcome(outcome.clone());
        outcome
    }

    pub fn set_now_ms_override_for_test(&mut self, now_ms: Option<u64>) {
        self.now_ms_override = now_ms;
    }

    pub(crate) fn now_ms(&self) -> u64 {
        if let Some(ms) = self.now_ms_override {
            return ms;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            self.started_at.elapsed().as_millis() as u64
        }
        #[cfg(target_family = "wasm")]
        {
            self.loading_tick_ms
        }
    }

    pub fn tick_loading(&mut self) -> bool {
        let mut dirty = self.poll_buffer_switch();
        dirty |= self.poll_config_watch();
        dirty |= self.poll_asset_scan();
        dirty |= self.poll_external_asset_import();
        dirty |= self.poll_driver_install();
        dirty |= self.poll_driver_uninstall();
        dirty |= self.poll_voice_calibration();
        dirty |= self.poll_recording_folder_picker();
        dirty |= self.poll_asset_folder_picker();
        dirty |= self.poll_monitor_device_switch();
        dirty |= self.drain_bridge_warnings();
        #[cfg(target_family = "wasm")]
        {
            self.loading_tick_ms = self.loading_tick_ms.saturating_add(UI_TICK_INTERVAL_MS);
        }
        let now_ms = self.now_ms();
        if self.state.loading_tracker.is_spinner_visible(now_ms) {
            self.state.loading_tracker.advance_frame();
            dirty = true;
        }
        dirty
    }

    /// Runs one periodic UI tick (waveform, loading, and recording clock checks)
    /// and returns `true` when the view should be redrawn (`cx.notify()`).
    pub fn tick_ui(&mut self) -> bool {
        if !self.window_visible {
            let _ = self.poll_daemon_restart();
            let _ = self.poll_config_watch();
            if let Some(bridge) = &mut self.bridge {
                let _ = bridge.flush_debounced_save();
            }
            return false;
        }
        let mut dirty = self.tick_waveform();
        dirty |= self.tick_loading();
        dirty |= self.poll_daemon_restart();
        if let Some(bridge) = &mut self.bridge {
            if let Some(status) = bridge.take_ipc_recording_update() {
                if status.recording_active {
                    self.state.audio_status = status;
                    self.recording_status_notice = None;
                } else {
                    self.handle_recording_stopped(status);
                }
                dirty = true;
            } else if bridge.is_runtime_recording_active() {
                self.state.audio_status = bridge.status();
            }
        }
        let current_rec = if self.state.audio_status.recording_active {
            Some(self.state.audio_status.recording_elapsed_ms / 1000)
        } else {
            None
        };
        if current_rec != self.last_recording_elapsed_sec {
            self.last_recording_elapsed_sec = current_rec;
            dirty = true;
        }
        let now_ms = self.now_ms();
        dirty |= self.poll_se_queue_statuses(now_ms);
        dirty |= self.poll_attached_io_diagnostics(now_ms);
        if let Some(pct) = self.cpu_sampler.sample(now_ms) {
            let prev_tenths = cpu_pct_tenths(self.state.cpu_usage_pct);
            let next_tenths = cpu_pct_tenths(Some(pct));
            self.state.cpu_usage_pct = Some(pct);
            if prev_tenths != next_tenths {
                dirty = true;
            }
        }
        if self.state.blocking_reason() == Some(UiBlockingReason::UserConsentRequired) {
            dirty |= self.tooltip_state.dismiss();
        } else {
            dirty |= self.tooltip_state.tick(now_ms);
        }
        dirty
    }

    /// Starts or updates delayed hover tooltip tracking for `target_id`.
    pub fn begin_tooltip_hover(
        &mut self,
        target_id: impl Into<String>,
        content: Option<crate::tooltip::TooltipContent>,
        anchor_x: f32,
        anchor_y: f32,
    ) -> bool {
        if self.state.blocking_reason() == Some(UiBlockingReason::UserConsentRequired) {
            return self.tooltip_state.dismiss();
        }
        let now_ms = self.now_ms();
        self.tooltip_state
            .begin_hover(target_id, content, anchor_x, anchor_y, now_ms)
    }

    /// Ends delayed hover tooltip tracking when leaving `target_id`.
    pub fn end_tooltip_hover(&mut self, target_id: &str) -> bool {
        self.tooltip_state.end_hover(target_id)
    }

    /// Immediately dismisses any active or pending tooltip.
    pub fn dismiss_tooltip(&mut self) -> bool {
        self.tooltip_state.dismiss()
    }

    /// Returns the currently visible tooltip content and anchor coordinates, if any.
    #[must_use]
    pub fn visible_tooltip(&self) -> Option<(&crate::tooltip::TooltipContent, f32, f32)> {
        self.tooltip_state.visible_tooltip()
    }

    fn render_tooltip_overlay(&self, window: &Window) -> Option<impl IntoElement> {
        if self.state.blocking_reason() == Some(UiBlockingReason::UserConsentRequired) {
            return None;
        }
        let (content, anchor_x, anchor_y) = self.tooltip_state.visible_tooltip()?;
        let vp = window.viewport_size();
        let vw: f32 = vp.width.into();
        let vh: f32 = vp.height.into();
        let title_w = measure_text_width_px(window, &content.title, 12.0);
        let desc_w = if content.description.is_empty() {
            0.0
        } else {
            measure_text_width_px(window, &content.description, 12.0)
        };
        let tooltip_w =
            (title_w.max(desc_w) + 16.0).clamp(64.0, crate::tooltip::TOOLTIP_MAX_WIDTH_PX);
        let desc_lines = if content.description.is_empty() {
            0.0
        } else {
            (desc_w / (tooltip_w - 16.0).max(1.0)).ceil().max(1.0)
        };
        let tooltip_h = 12.0
            + 18.0
            + if desc_lines > 0.0 {
                4.0 + desc_lines * 16.0
            } else {
                0.0
            };
        let (x, y) = crate::tooltip::clamp_tooltip_position(
            anchor_x, anchor_y, tooltip_w, tooltip_h, vw, vh,
        );

        let mut card = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .max_w(px(crate::tooltip::TOOLTIP_MAX_WIDTH_PX))
            .px(px(8.0))
            .py(px(6.0))
            .rounded_md()
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(ACCENT_BLUE))
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(content.title.clone()),
            );
        if !content.description.is_empty() {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(content.description.clone()),
            );
        }
        Some(card)
    }

    pub fn refresh_preflight(&mut self) {
        if let Some(bridge) = &self.bridge {
            self.driver_status = bridge.driver_status();
            self.platform = self.driver_status.platform;
            self.preflight_report = bridge.refresh_preflight();
        }
    }

    /// ドライバ導入または更新の非同期処理が進行中であるとき `true` を返す。
    #[must_use]
    pub fn is_driver_install_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.driver_install_op_id.is_some() || self.driver_install_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.driver_install_op_id.is_some()
        }
    }

    /// ドライバアンインストールの非同期処理が進行中であるとき `true` を返す (ADR 0189)。
    #[must_use]
    pub fn is_driver_uninstall_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.driver_uninstall_op_id.is_some() || self.driver_uninstall_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.driver_uninstall_op_id.is_some()
        }
    }

    /// ドライバの導入・更新・アンインストールのいずれかが進行中であるとき `true` を返す (ADR 0189)。
    #[must_use]
    pub fn is_driver_operation_in_progress(&self) -> bool {
        self.is_driver_install_in_progress() || self.is_driver_uninstall_in_progress()
    }

    /// 完了した非同期ドライバ導入の結果を回収し、UI 更新が必要なら `true` を返す。
    pub(crate) fn poll_driver_install(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.driver_install_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(outcome) => {
                    self.driver_install_rx = None;
                    if let Some(op_id) = self.driver_install_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    self.apply_driver_install_outcome(outcome);
                    if matches!(
                        self.degraded_diagnosis_modal.active_action,
                        Some(DegradedAction::InstallDriver | DegradedAction::UpdateDriver)
                    ) {
                        self.degraded_diagnosis_modal.active_action = None;
                        self.degraded_diagnosis_modal.feedback =
                            Some(match &self.preflight_status_message {
                                Some(msg) => DegradedRecoveryFeedback::Failed {
                                    message: msg.clone(),
                                },
                                None => DegradedRecoveryFeedback::Succeeded {
                                    message: "Driver operation completed.".to_string(),
                                },
                            });
                    }
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.driver_install_rx = None;
                    if let Some(op_id) = self.driver_install_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    self.preflight_status_message =
                        Some("Driver install failed: background worker disconnected.".to_string());
                    self.refresh_preflight();
                    true
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// 完了した非同期ドライバアンインストールの結果を回収し、UI 更新が必要なら `true` を返す (ADR 0189)。
    pub(crate) fn poll_driver_uninstall(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.driver_uninstall_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(outcome) => {
                    self.driver_uninstall_rx = None;
                    if let Some(op_id) = self.driver_uninstall_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    self.apply_driver_uninstall_outcome(outcome);
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.driver_uninstall_rx = None;
                    if let Some(op_id) = self.driver_uninstall_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    self.preflight_status_message = Some(
                        "Driver uninstall failed: background worker disconnected.".to_string(),
                    );
                    self.refresh_preflight();
                    true
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// `GuiDriverInstallOutcome` に応じて `preflight_status_message`、`last_error`、
    /// および `preflight_report` を更新する。
    fn apply_driver_install_outcome(&mut self, outcome: GuiDriverInstallOutcome) {
        match outcome {
            GuiDriverInstallOutcome::Installed(_) => {
                self.preflight_status_message = None;
                self.last_error = None;
                if let Some(bridge) = &mut self.bridge {
                    bridge.restart_io_driver_async();
                }
            }
            GuiDriverInstallOutcome::Cancelled => {
                self.preflight_status_message = Some("Driver installation cancelled.".to_string());
            }
            GuiDriverInstallOutcome::BundleMissing { searched_paths } => {
                let first = searched_paths
                    .first()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Voxid.driver".to_string());
                self.preflight_status_message = Some(format!(
                    "Voxid.driver bundle not found (checked {first} and {} other locations).",
                    searched_paths.len().saturating_sub(1)
                ));
            }
            GuiDriverInstallOutcome::Failed(err) => {
                self.preflight_status_message = Some(format!("Driver install failed: {err}"));
            }
        }
        self.refresh_preflight();
    }

    /// `GuiDriverUninstallOutcome` に応じて状態メッセージとプリフライトを更新する (ADR 0189)。
    fn apply_driver_uninstall_outcome(&mut self, outcome: GuiDriverUninstallOutcome) {
        match outcome {
            GuiDriverUninstallOutcome::Uninstalled => {
                self.preflight_status_message = Some("Voxid.driver uninstalled.".to_string());
                self.last_error = None;
                if let Some(bridge) = &mut self.bridge {
                    bridge.restart_io_driver_async();
                }
            }
            GuiDriverUninstallOutcome::NotInstalled => {
                self.preflight_status_message = Some("Voxid.driver is not installed.".to_string());
            }
            GuiDriverUninstallOutcome::BundleMissing { searched_paths } => {
                let first = searched_paths
                    .first()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Voxid.driver".to_string());
                self.preflight_status_message = Some(format!(
                    "Voxid.driver bundle not found (checked {first} and {} other locations).",
                    searched_paths.len().saturating_sub(1)
                ));
            }
            GuiDriverUninstallOutcome::Cancelled => {
                self.preflight_status_message =
                    Some("Driver uninstallation cancelled.".to_string());
            }
            GuiDriverUninstallOutcome::Failed(err) => {
                self.preflight_status_message = Some(format!("Driver uninstall failed: {err}"));
            }
        }
        self.refresh_preflight();
    }

    /// Opens the in-app confirmation modal before uninstalling the native driver (ADR 0189).
    pub fn request_uninstall_driver_consent(&mut self) {
        if self.is_driver_operation_in_progress() {
            return;
        }
        self.state.consent_prompt = Some(ConsentPromptState::uninstall_driver_for(self.platform));
    }

    pub fn handle_install_or_update_driver(&mut self) {
        if self.is_driver_operation_in_progress() || self.bridge.is_none() {
            return;
        }
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Installing driver", now_ms, false);

        #[cfg(not(target_family = "wasm"))]
        {
            let spawned = self
                .bridge
                .as_mut()
                .and_then(GuiEngineBridge::spawn_install_or_update_driver);
            if let Some(rx) = spawned {
                self.driver_install_op_id = Some(op_id);
                self.driver_install_rx = Some(rx);
                return;
            }
        }

        if let Some(bridge) = &mut self.bridge {
            let outcome = bridge.install_or_update_driver();
            self.state.loading_tracker.finish(op_id);
            self.apply_driver_install_outcome(outcome);
        } else {
            self.state.loading_tracker.finish(op_id);
        }
    }

    /// Executes driver uninstallation asynchronously when supported (ADR 0189).
    pub fn handle_uninstall_driver(&mut self) {
        if self.is_driver_operation_in_progress() || self.bridge.is_none() {
            return;
        }
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Uninstalling driver", now_ms, false);

        #[cfg(not(target_family = "wasm"))]
        {
            let spawned = self
                .bridge
                .as_mut()
                .and_then(GuiEngineBridge::spawn_uninstall_driver);
            if let Some(rx) = spawned {
                self.driver_uninstall_op_id = Some(op_id);
                self.driver_uninstall_rx = Some(rx);
                return;
            }
        }

        if let Some(bridge) = &mut self.bridge {
            let outcome = bridge.uninstall_driver();
            self.state.loading_tracker.finish(op_id);
            self.apply_driver_uninstall_outcome(outcome);
        } else {
            self.state.loading_tracker.finish(op_id);
        }
    }

    /// 声質キャリブレーションが進行中であるとき `true` を返す。
    #[must_use]
    pub fn is_voice_calibration_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.voice_calibration_op_id.is_some() || self.voice_calibration_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.voice_calibration_op_id.is_some()
        }
    }

    /// `node_id` を対象に声質キャリブレーションを開始する（非同期、またはフォールバック時は同期）。
    pub fn start_voice_calibration(&mut self, node_id: String) {
        if self.is_voice_calibration_in_progress() || self.bridge.is_none() {
            return;
        }
        let sr = self
            .bridge
            .as_ref()
            .map_or(48_000, |b| b.config().audio.sample_rate.max(8_000));
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Calibrating voice baseline", now_ms, false);
        self.voice_calibration_op_id = Some(op_id);
        self.voice_calibration_node_id = Some(node_id.clone());

        #[cfg(not(target_family = "wasm"))]
        if !self.sync_voice_calibration {
            let (tx, rx) = std::sync::mpsc::channel::<VoiceCalibrationOutcome>();
            self.voice_calibration_rx = Some(rx);
            std::thread::spawn(move || {
                let sample = Self::synthesize_calibration_sample(sr);
                let result = voxid::engine::calibrate_speaker_baseline(&sample, sr)
                    .ok_or_else(|| "failed to extract voiced F0 baseline".to_string());
                let _ = tx.send(VoiceCalibrationOutcome { node_id, result });
            });
            return;
        }

        let sample = Self::synthesize_calibration_sample(sr);
        if let Some(bridge) = &mut self.bridge {
            match bridge.calibrate_voice_conversion_node(&node_id, &sample, sr) {
                Ok(_) => self.last_error = None,
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
        self.voice_calibration_node_id = None;
        if let Some(op_id) = self.voice_calibration_op_id.take() {
            self.state.loading_tracker.finish(op_id);
        }
    }

    /// 完了した非同期声質キャリブレーションの結果を回収し、UI 更新が必要なら `true` を返す。
    pub(crate) fn poll_voice_calibration(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.voice_calibration_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(outcome) => {
                    self.voice_calibration_rx = None;
                    self.voice_calibration_node_id = None;
                    if let Some(op_id) = self.voice_calibration_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    match outcome.result {
                        Ok(baseline) => {
                            if let Some(bridge) = &mut self.bridge {
                                match bridge
                                    .apply_voice_conversion_calibration(&outcome.node_id, baseline)
                                {
                                    Ok(_) => self.last_error = None,
                                    Err(err) => self.last_error = Some(err.to_string()),
                                }
                            } else {
                                self.last_error = Some("Engine bridge is unavailable.".to_string());
                            }
                        }
                        Err(msg) => {
                            self.last_error = Some(msg);
                        }
                    }
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.voice_calibration_rx = None;
                    self.voice_calibration_node_id = None;
                    if let Some(op_id) = self.voice_calibration_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    self.last_error = Some(
                        "Voice calibration failed: background worker disconnected.".to_string(),
                    );
                    true
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// 3 秒分のキャリブレーション用正弦波サンプルを生成する。
    pub(crate) fn synthesize_calibration_sample(sample_rate_hz: u32) -> Vec<f32> {
        let n = (sample_rate_hz as usize) * 3;
        (0..n)
            .map(|i| {
                let t = i as f32 / sample_rate_hz as f32;
                0.4 * (std::f32::consts::TAU * 165.0 * t).sin()
            })
            .collect()
    }

    pub fn handle_request_microphone_access(&mut self) {
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Requesting microphone access", now_ms, false);
        if let Some(bridge) = &mut self.bridge {
            let perm = bridge.request_microphone_access();
            if perm == MicrophonePermission::Authorized {
                self.preflight_status_message = None;
            }
        }
        self.state.loading_tracker.finish(op_id);
        self.refresh_preflight();
    }

    pub fn handle_request_system_audio_access(&mut self) {
        let now_ms = self.now_ms();
        let op_id =
            self.state
                .loading_tracker
                .start("Requesting system audio access", now_ms, false);
        if let Some(bridge) = &mut self.bridge {
            let perm = bridge.request_system_audio_access();
            if perm == SystemAudioPermission::Authorized {
                self.preflight_status_message = None;
            }
        }
        self.state.loading_tracker.finish(op_id);
        self.refresh_preflight();
    }

    pub fn handle_open_microphone_settings(&mut self) {
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.open_microphone_settings()
        {
            self.preflight_status_message = Some(err);
        }
    }

    pub fn handle_open_system_audio_settings(&mut self) {
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.open_system_audio_settings()
        {
            self.preflight_status_message = Some(err);
        }
    }

    fn render_preflight_banner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut warn_box = div()
            .p_2()
            .rounded_sm()
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(ACCENT_AMBER))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(ACCENT_AMBER))
                            .child("Preflight Warnings"),
                    )
                    .child(
                        pill_button("preflight-refresh", "Refresh", false)
                            .debug_selector(|| "preflight-refresh".to_string())
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.preflight_status_message = None;
                                this.refresh_preflight();
                                cx.notify();
                            })),
                    ),
            );

        let op_in_progress = self.is_driver_operation_in_progress();
        for (idx, warning) in self.preflight_report.warnings.iter().enumerate() {
            let action_btn =
                match warning {
                    PreflightWarning::DriverNotInstalled => Some(if op_in_progress {
                        pill_button_disabled(format!("preflight-action-{idx}"), "Install Driver")
                    } else {
                        pill_button(format!("preflight-action-{idx}"), "Install Driver", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_install_or_update_driver();
                                cx.notify();
                            }))
                    }),
                    PreflightWarning::DriverProtocolMismatch { .. } => Some(if op_in_progress {
                        pill_button_disabled(format!("preflight-action-{idx}"), "Update Driver")
                    } else {
                        pill_button(format!("preflight-action-{idx}"), "Update Driver", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_install_or_update_driver();
                                cx.notify();
                            }))
                    }),
                    PreflightWarning::MicrophonePermissionNotAuthorized(
                        MicrophonePermission::NotDetermined,
                    ) => Some(
                        pill_button(format!("preflight-action-{idx}"), "Request Access", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_request_microphone_access();
                                cx.notify();
                            })),
                    ),
                    PreflightWarning::MicrophonePermissionNotAuthorized(_) => Some(
                        pill_button(
                            format!("preflight-action-{idx}"),
                            "Open System Settings",
                            false,
                        )
                        .on_click(cx.listener(
                            |this, _ev: &ClickEvent, _window, cx| {
                                this.handle_open_microphone_settings();
                                cx.notify();
                            },
                        )),
                    ),
                    PreflightWarning::SystemAudioPermissionNotAuthorized(
                        SystemAudioPermission::NotDetermined,
                    ) => Some(
                        pill_button(format!("preflight-action-{idx}"), "Request Access", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_request_system_audio_access();
                                cx.notify();
                            })),
                    ),
                    PreflightWarning::SystemAudioPermissionNotAuthorized(_) => Some(
                        pill_button(
                            format!("preflight-action-{idx}"),
                            "Open System Settings",
                            false,
                        )
                        .on_click(cx.listener(
                            |this, _ev: &ClickEvent, _window, cx| {
                                this.handle_open_system_audio_settings();
                                cx.notify();
                            },
                        )),
                    ),
                    PreflightWarning::PipeWireUnavailable { .. } => None,
                };

            let mut item = div().flex().flex_col().gap_1().child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(format_preflight_warning_for_gui(self.platform, warning)),
            );
            if let Some(btn) = action_btn {
                item = item.child(div().flex().flex_row().child(btn));
            }
            warn_box = warn_box.child(item);
        }

        if let Some(status) = &self.preflight_status_message {
            warn_box = warn_box.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(status.clone()),
            );
        }

        warn_box
    }

    /// Returns the label for the right-pane toggle button in the top bar (ADR 0048, ADR 0075).
    #[must_use]
    pub fn right_pane_toggle_label(&self) -> &'static str {
        right_pane_toggle_presentation(self.state.right_pane_collapsed).1
    }

    /// Returns a reference to the engine bridge, if initialized.
    #[must_use]
    pub fn bridge(&self) -> Option<&GuiEngineBridge> {
        self.bridge.as_ref()
    }

    /// Returns a mutable reference to the engine bridge, if initialized.
    pub fn bridge_mut(&mut self) -> Option<&mut GuiEngineBridge> {
        self.bridge.as_mut()
    }

    pub fn push_waveform_bucket_for_test(&mut self, bucket: WaveformBucket) -> bool {
        self.producer.push(bucket)
    }

    #[doc(hidden)]
    pub fn detach_bridge_for_test(&mut self) {
        self.bridge = None;
    }

    #[doc(hidden)]
    pub fn set_bridge_for_test(&mut self, bridge: GuiEngineBridge) {
        self.bridge = Some(bridge);
    }

    /// テスト向けに同期フォールバック実行を切り替える。
    pub fn set_sync_voice_calibration_for_test(&mut self, enabled: bool) {
        self.sync_voice_calibration = enabled;
    }

    /// テスト向けに非同期キャリブレーションの開始状態と受信チャネルを注入する。
    #[cfg(not(target_family = "wasm"))]
    pub fn inject_voice_calibration_rx_for_test(
        &mut self,
        node_id: String,
        rx: std::sync::mpsc::Receiver<VoiceCalibrationOutcome>,
    ) {
        let now_ms = self.now_ms();
        if let Some(old_op_id) = self.voice_calibration_op_id.take() {
            self.state.loading_tracker.finish(old_op_id);
        }
        let op_id = self
            .state
            .loading_tracker
            .start("Calibrating voice baseline", now_ms, false);
        self.voice_calibration_op_id = Some(op_id);
        self.voice_calibration_node_id = Some(node_id);
        self.voice_calibration_rx = Some(rx);
    }

    /// テスト向けに非同期録音フォルダ選択の開始状態と受信チャネルを注入する。
    #[cfg(not(target_family = "wasm"))]
    pub fn inject_recording_folder_picker_rx_for_test(
        &mut self,
        rx: std::sync::mpsc::Receiver<Option<String>>,
    ) {
        let now_ms = self.now_ms();
        if let Some(old_op_id) = self.recording_folder_picker_op_id.take() {
            self.state.loading_tracker.finish(old_op_id);
        }
        let op_id = self
            .state
            .loading_tracker
            .start("Choosing recording folder", now_ms, false);
        self.recording_folder_picker_op_id = Some(op_id);
        self.recording_folder_picker_rx = Some(rx);
    }

    /// テスト向けに非同期アセットフォルダ選択の開始状態と受信チャネルを注入する (ADR 0128)。
    #[cfg(not(target_family = "wasm"))]
    pub fn inject_asset_folder_picker_rx_for_test(
        &mut self,
        rx: std::sync::mpsc::Receiver<Option<String>>,
    ) {
        let now_ms = self.now_ms();
        if let Some(old_op_id) = self.asset_folder_picker_op_id.take() {
            self.state.loading_tracker.finish(old_op_id);
        }
        let op_id = self
            .state
            .loading_tracker
            .start("Choosing asset folder", now_ms, false);
        self.asset_folder_picker_op_id = Some(op_id);
        self.asset_folder_picker_rx = Some(rx);
    }

    pub fn graph_node_param_for_test(&self, node_id: &str, key: &str) -> Option<f64> {
        self.bridge
            .as_ref()?
            .config()
            .graph
            .as_ref()?
            .nodes
            .iter()
            .find(|n| n.id == node_id)?
            .params
            .get(key)
            .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
    }

    pub fn tick_waveform(&mut self) -> bool {
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_TICK_WAVEFORM);
        let waveforms_visible = self.state.center_pane_mode.is_waveform_visible();
        let mut got_real = false;
        if let Some(bridge) = &mut self.bridge {
            #[cfg(all(unix, not(target_family = "wasm")))]
            bridge.poll_ipc();
            if let Err(err) = bridge.flush_debounced_save() {
                self.last_error = Some(err.to_string());
            }
            bridge.drain_waveform_buckets(|bucket| {
                got_real = true;
                let _ = self.producer.push(bucket);
            });
        }

        let mut drained_any = got_real;
        let frozen = self.state.frozen;
        while let Some(bucket) = self.consumer.pop() {
            drained_any = true;
            if !frozen {
                self.state
                    .histories
                    .entry(bucket.channel_id)
                    .or_insert_with(|| TrackWaveformHistory::new(bucket.channel_id))
                    .push_bucket(bucket);
            }
        }
        if drained_any {
            return !frozen && waveforms_visible;
        }

        if self.trial_banner.target != RuntimeTarget::BrowserDemo {
            return false;
        }

        self.sim_seq = self.sim_seq.wrapping_add(1);
        let t = self.sim_seq as f32 * 0.12;
        let mut pushed_sim = false;
        for ch in &self.state.channels {
            if !ch.enabled {
                continue;
            }
            pushed_sim = true;
            let phase = t + ch.id.0 as f32 * 0.7;
            let amp = (phase.sin() * 0.5 + 0.5) * 0.55 + 0.05;
            let amp_r = ((phase + 0.4).cos() * 0.5 + 0.5) * 0.5 + 0.05;
            let db_approx = 20.0 * amp.max(1e-4).log10();
            let _ = self.producer.push(WaveformBucket {
                channel_id: ch.id,
                seq: self.sim_seq,
                peak_l_linear: amp,
                peak_r_linear: amp_r,
                rms_l_linear: amp * 0.65,
                rms_r_linear: amp_r * 0.65,
                true_peak_dbtp: db_approx,
                lufs_momentary: db_approx - 3.0,
                clipped: false,
            });
        }
        self.state.drain_waveform_ring(&mut self.consumer);
        !self.state.frozen && pushed_sim && waveforms_visible
    }

    fn cycle_snapshot(&mut self) {
        if self.state.snapshots.is_empty() {
            return;
        }
        let cur = self
            .state
            .snapshots
            .iter()
            .position(|s| s == &self.state.active_snapshot)
            .unwrap_or(0);
        let next = (cur + 1) % self.state.snapshots.len();
        let target = self.state.snapshots[next].clone();
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.switch_snapshot(&target.0)
        {
            self.last_error = Some(err.to_string());
            return;
        }
        self.state.switch_snapshot(target);
    }

    fn cycle_profile(&mut self) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        bridge.refresh_profiles();
        let profiles = bridge.profiles().to_vec();
        if profiles.is_empty() {
            return;
        }
        let active = bridge.active_profile_id();
        let cur = active
            .and_then(|id| profiles.iter().position(|p| p.id == id))
            .map_or(0, |idx| (idx + 1) % profiles.len());
        let target_id = profiles[cur].id.clone();
        match bridge.switch_profile(&target_id) {
            Ok(_) => {
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    pub fn open_picker(&mut self, kind: PickerKind) {
        if let Some(bridge) = &mut self.bridge
            && let Ok(snap) = bridge.refresh_catalog()
        {
            self.catalog_snapshot = snap;
        }
        self.picker_search_query.clear();
        self.picker_scroll_handle
            .set_offset(point(px(0.0), px(0.0)));
        self.active_picker = Some(kind);
    }

    pub(crate) fn handle_picker_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.active_picker.is_none() {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => {
                self.active_picker = None;
                self.picker_search_query.clear();
                cx.stop_propagation();
                cx.notify();
            }
            "backspace" => {
                self.picker_search_query.pop();
                cx.notify();
            }
            "space" => {
                self.picker_search_query.push(' ');
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.chars().any(char::is_control)
                {
                    self.picker_search_query.push_str(ch);
                    cx.notify();
                }
            }
        }
    }

    fn toggle_picker(&mut self, kind: PickerKind) {
        if self.active_picker == Some(kind) {
            self.active_picker = None;
            self.picker_search_query.clear();
            return;
        }
        self.open_picker(kind);
    }

    pub(crate) fn render_io_picker_buttons(
        &self,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                pill_button_with_icon(
                    format!("{id_prefix}-add-in"),
                    render_svg_icon(
                        IconKind::Plus,
                        ICON_SIZE_SM_PX,
                        if self.active_picker == Some(PickerKind::InputSource) {
                            TEXT_ON_ACCENT
                        } else {
                            TEXT_PRIMARY
                        },
                    ),
                    "Input",
                    self.active_picker == Some(PickerKind::InputSource),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_picker(PickerKind::InputSource);
                    window.focus(&this.picker_focus, cx);
                    cx.notify();
                })),
            )
            .child(
                pill_button_with_icon(
                    format!("{id_prefix}-add-out"),
                    render_svg_icon(
                        IconKind::Plus,
                        ICON_SIZE_SM_PX,
                        if self.active_picker == Some(PickerKind::OutputTarget) {
                            TEXT_ON_ACCENT
                        } else {
                            TEXT_PRIMARY
                        },
                    ),
                    "Output",
                    self.active_picker == Some(PickerKind::OutputTarget),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_picker(PickerKind::OutputTarget);
                    window.focus(&this.picker_focus, cx);
                    cx.notify();
                })),
            )
    }

    pub fn add_picked_input(
        &mut self,
        name: &str,
        source_kind: InputSourceKind,
        driver_device: Option<String>,
        app_selector: Option<AppAudioSelector>,
    ) {
        if let Some(bridge) = &mut self.bridge {
            let (str_id, _) = bridge.next_unique_input_id();
            if let Err(err) = bridge.add_input_from_source(
                &str_id,
                name,
                source_kind,
                driver_device,
                app_selector,
            ) {
                self.last_error = Some(err.to_string());
                return;
            }
            self.desired_config = bridge.committed_config().clone();
            bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
            if let Some(cid) = bridge
                .config()
                .inputs
                .iter()
                .position(|d| d.id == str_id)
                .map(|idx| ChannelId(idx as u32))
            {
                self.state.selected_target = Some(SelectionTarget::Channel(cid));
            }
            self.last_error = None;
            self.drain_bridge_warnings();
            self.active_picker = None;
            return;
        }
        self.add_new_channel(IoDirection::Input);
        self.active_picker = None;
    }

    pub fn add_picked_file_input(
        &mut self,
        name: &str,
        source_kind: InputSourceKind,
        default_path: &str,
        auto_play: bool,
    ) {
        if let Some(bridge) = &mut self.bridge {
            let (str_id, _) = bridge.next_unique_input_id();
            if let Err(err) =
                bridge.add_file_audio_input(&str_id, name, source_kind, default_path, auto_play)
            {
                self.last_error = Some(err.to_string());
                return;
            }
            if source_kind == InputSourceKind::LoopAudio {
                self.file_loop_playing.insert(str_id.clone(), auto_play);
            }
            self.desired_config = bridge.committed_config().clone();
            bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
            if let Some(cid) = bridge
                .config()
                .inputs
                .iter()
                .position(|d| d.id == str_id)
                .map(|idx| ChannelId(idx as u32))
            {
                self.state.selected_target = Some(SelectionTarget::Channel(cid));
            }
            self.last_error = None;
            self.drain_bridge_warnings();
            self.active_picker = None;
            return;
        }
        self.add_new_channel(IoDirection::Input);
        self.active_picker = None;
    }

    fn add_se_queue_input_inner(
        &mut self,
        queue_id: Option<&str>,
        name: Option<&str>,
        close_picker: bool,
    ) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        match bridge.add_se_queue_input(queue_id, name) {
            Ok(new_id) => {
                self.desired_config = bridge.committed_config().clone();
                bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
                if let Some(pos) = bridge.config().inputs.iter().position(|d| d.id == new_id) {
                    self.state.selected_target =
                        Some(SelectionTarget::Channel(ChannelId(pos as u32)));
                }
                self.last_error = None;
                if close_picker {
                    self.active_picker = None;
                } else {
                    self.se_panel_collapsed = false;
                    self.persist_ui_layout();
                }
                let _ = self.refresh_se_queue_statuses();
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    /// Adds or links an `SeQueue` input from the input source picker and closes the picker (ADR 0076).
    pub fn add_se_queue_from_picker(&mut self, queue_id: Option<&str>, name: Option<&str>) {
        self.add_se_queue_input_inner(queue_id, name, true);
    }

    /// Creates and links a default `SeQueue` input from the bottom SE deck (ADR 0076).
    pub fn add_se_queue_from_deck(&mut self) {
        self.add_se_queue_input_inner(None, None, false);
    }

    /// Returns visible option labels in `PickerKind::InputSource` for the current search query (ADR 0076).
    #[must_use]
    pub fn input_picker_visible_labels(&self) -> Vec<String> {
        let query = self.picker_search_query.trim().to_ascii_lowercase();
        let matches_query = |label: &str| -> bool {
            query.is_empty() || label.to_ascii_lowercase().contains(&query)
        };
        let mut labels = Vec::new();
        if matches_query("Virtual Input") {
            labels.push("Virtual Input".to_string());
        }
        let caps = self.catalog_snapshot.capabilities;
        let is_browser = self.trial_banner.is_native_only_disabled();
        if !is_browser && caps.supports_physical_inputs {
            for dev in &self.catalog_snapshot.physical_inputs {
                let label = format!("{} ({} Hz)", dev.name, dev.sample_rate_hz);
                if matches_query(&label) {
                    labels.push(label);
                }
            }
        }
        if !is_browser && caps.supports_application_audio {
            for app in &self.catalog_snapshot.applications {
                let label = format!("{} (PID {})", app.name, app.pid);
                if matches_query(&label) {
                    labels.push(label);
                }
            }
        }
        if !is_browser
            && caps.supports_system_audio
            && self.catalog_snapshot.system_audio_available
            && matches_query("System Audio (Loopback)")
        {
            labels.push("System Audio (Loopback)".to_string());
        }
        if matches_query("Loop Audio (BGM)") {
            labels.push("Loop Audio (BGM)".to_string());
        }
        if matches_query("Foley / One-Shot Audio (SFX)") {
            labels.push("Foley / One-Shot Audio (SFX)".to_string());
        }
        if matches_query("SE Queue (SFX / Foley)") || matches_query("+ New SE Queue (SFX / Foley)")
        {
            labels.push("+ New SE Queue (SFX / Foley)".to_string());
        }
        if let Some(bridge) = self.bridge.as_ref() {
            for q in bridge.unlinked_se_queues() {
                let label = format!("Connect SE Queue: {}", q.name);
                if matches_query("SE Queue (SFX / Foley)") || matches_query(&label) {
                    labels.push(label);
                }
            }
        }
        labels
    }

    fn input_source_info(
        &self,
        cid: ChannelId,
    ) -> Option<(String, InputSourceKind, Option<String>)> {
        let bridge = self.bridge.as_ref()?;
        let dev = bridge.config().inputs.get(cid.0 as usize)?;
        Some((
            dev.id.clone(),
            dev.source_kind,
            dev.audio_file.as_ref().map(|f| f.path.clone()),
        ))
    }

    fn probe_os_output_mute_state(backend: &dyn OsOutputMuteBackend) -> (bool, bool) {
        let Some(uid) = backend.default_output_uid() else {
            return (false, false);
        };
        if !backend.is_mute_settable(&uid) {
            return (false, false);
        }
        match backend.get_mute(&uid) {
            Ok(muted) => (muted, true),
            Err(_) => (false, false),
        }
    }

    /// Replaces the OS output mute backend (for unit/GUI tests) and refreshes state.
    pub fn set_os_output_mute_backend_for_test(&mut self, backend: Box<dyn OsOutputMuteBackend>) {
        let (muted, supported) = Self::probe_os_output_mute_state(backend.as_ref());
        self.os_output_mute_backend = backend;
        self.os_output_muted = muted;
        self.os_output_mute_supported = supported;
        self.os_output_mute_guard.clear();
    }

    /// Returns the label and active state for the top-bar `OS Mute` toggle (ADR 0132, ADR 0135).
    pub fn os_output_mute_presentation(&self) -> (&'static str, bool) {
        if self.os_mute_tap_fallback.active {
            ("OS Mute (Tap)", true)
        } else if self.os_output_muted {
            ("OS Mute: ON", true)
        } else {
            ("OS Mute", false)
        }
    }

    /// Returns whether the top-bar status indicator is in the `DEGRADED` state.
    pub fn is_top_bar_degraded(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_audio_degraded)
            || (self.state.audio_status.running && self.last_error.is_some())
    }

    fn restore_os_mute_tap_fallback(&mut self) {
        if !self.os_mute_tap_fallback.active {
            return;
        }
        let previous_states = std::mem::take(&mut self.os_mute_tap_fallback.previous_states);
        self.os_mute_tap_fallback.active = false;
        let mut first_err = None;
        if let Some(bridge) = &mut self.bridge {
            for (cid, prev_muted) in previous_states {
                if let Err(err) = bridge.set_system_audio_mute_direct(cid, prev_muted)
                    && first_err.is_none()
                {
                    first_err = Some(err.to_string());
                }
            }
            self.sync_desired_from_bridge();
        }
        self.last_error = first_err;
    }

    fn has_active_system_audio_input(&self) -> bool {
        self.bridge.as_ref().is_some_and(|b| {
            b.config()
                .inputs
                .iter()
                .any(|dev| dev.source_kind == InputSourceKind::SystemAudio && dev.enabled)
        })
    }

    fn try_enable_os_mute_tap_fallback(&mut self, unsupported_msg: String) {
        let sys_channels: Vec<(ChannelId, bool)> = self
            .bridge
            .as_ref()
            .map(|b| {
                b.config()
                    .inputs
                    .iter()
                    .enumerate()
                    .filter(|(_, dev)| {
                        dev.source_kind == InputSourceKind::SystemAudio && dev.enabled
                    })
                    .map(|(idx, dev)| (ChannelId(idx as u32), dev.mute_system_output))
                    .collect()
            })
            .unwrap_or_default();
        if sys_channels.is_empty() {
            self.last_error = Some(unsupported_msg);
            return;
        }
        let Some(bridge) = &mut self.bridge else {
            self.last_error = Some(unsupported_msg);
            return;
        };
        let mut applied: Vec<(ChannelId, bool)> = Vec::with_capacity(sys_channels.len());
        for &(cid, prev_muted) in &sys_channels {
            if let Err(err) = bridge.set_system_audio_mute_direct(cid, true) {
                for &(rev_cid, rev_prev) in applied.iter().rev() {
                    let _ = bridge.set_system_audio_mute_direct(rev_cid, rev_prev);
                }
                self.sync_desired_from_bridge();
                self.last_error = Some(err.to_string());
                return;
            }
            applied.push((cid, prev_muted));
        }
        self.sync_desired_from_bridge();
        self.os_mute_tap_fallback = OsMuteTapFallbackGuard {
            active: true,
            previous_states: sys_channels,
        };
        self.last_error = None;
    }

    /// Toggles OS output muting: prefers `Mute OS Direct` (`CATapMuted`) on enabled `SystemAudio`
    /// inputs when any enabled `SystemAudio` input is present and hardware mute is not already active,
    /// and otherwise toggles the OS default output device (`kAudioDevicePropertyMute`) with
    /// automatic fallback to `Mute OS Direct` on unsupported devices (ADR 0132, ADR 0135, ADR 0150, ADR 0154).
    pub fn toggle_os_output_mute(&mut self) {
        if self.os_mute_tap_fallback.active {
            self.restore_os_mute_tap_fallback();
            return;
        }
        let has_system_audio = self.has_active_system_audio_input();
        if !self.os_output_muted && has_system_audio {
            self.try_enable_os_mute_tap_fallback(
                "No System Audio input available for Mute OS Direct".to_string(),
            );
            return;
        }
        let Some(uid) = self.os_output_mute_backend.default_output_uid() else {
            self.os_output_mute_supported = false;
            self.try_enable_os_mute_tap_fallback(
                "No OS default output device available".to_string(),
            );
            return;
        };
        if !self.os_output_mute_backend.is_mute_settable(&uid) {
            self.os_output_mute_supported = false;
            self.try_enable_os_mute_tap_fallback(format!(
                "OS default output device `{uid}` does not support mute control (use Mute OS Direct on System Audio instead)"
            ));
            return;
        }
        let current_muted = match self.os_output_mute_backend.get_mute(&uid) {
            Ok(m) => m,
            Err(err) => {
                self.last_error = Some(err);
                return;
            }
        };
        let target_muted = !current_muted;
        if let Err(err) = self.os_output_mute_backend.set_mute(&uid, target_muted) {
            self.last_error = Some(err);
            return;
        }
        self.os_output_muted = target_muted;
        self.os_output_mute_supported = true;
        self.last_error = None;
        if target_muted {
            if !self.os_output_mute_guard.voxid_applied_mute {
                self.os_output_mute_guard
                    .record_applied_mute(uid, current_muted);
            }
        } else {
            self.os_output_mute_guard.clear();
        }
    }

    /// Restores the OS default output mute state (and any active tap fallback) on clean exit.
    pub fn restore_os_output_mute_on_exit(&mut self) {
        self.os_output_mute_guard
            .restore(self.os_output_mute_backend.as_ref());
        self.restore_os_mute_tap_fallback();
    }

    /// Returns whether `mute_system_output` (`CATapMuted`) is enabled for the given input channel.
    pub fn is_system_audio_mute_direct(&self, cid: ChannelId) -> bool {
        self.bridge
            .as_ref()
            .and_then(|b| b.config().inputs.get(cid.0 as usize))
            .is_some_and(|dev| dev.mute_system_output)
    }

    /// Toggles `mute_system_output` (`CATapMuted`) for a `SystemAudio` input channel.
    pub fn toggle_system_audio_mute_direct(&mut self, cid: ChannelId) {
        let next = !self.is_system_audio_mute_direct(cid);
        if let Some(bridge) = &mut self.bridge {
            match bridge.set_system_audio_mute_direct(cid, next) {
                Ok(()) => {
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => {
                    self.last_error = Some(err.to_string());
                }
            }
        }
    }

    fn trigger_one_shot_channel(&mut self, cid: ChannelId) {
        let Some((id, _, _)) = self.input_source_info(cid) else {
            return;
        };
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.trigger_one_shot(&id) {
                self.last_error = Some(err.to_string());
            } else {
                self.last_error = None;
            }
        }
    }

    fn stop_file_channel(&mut self, cid: ChannelId) {
        let Some((id, _, _)) = self.input_source_info(cid) else {
            return;
        };
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.stop_file_source(&id) {
                self.last_error = Some(err.to_string());
            } else {
                self.file_loop_playing.insert(id, false);
                self.last_error = None;
            }
        }
    }

    fn toggle_loop_channel(&mut self, cid: ChannelId) {
        let Some((id, _, _)) = self.input_source_info(cid) else {
            return;
        };
        let next_playing = !self.file_loop_playing.get(&id).copied().unwrap_or(false);
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.set_loop_playing(&id, next_playing) {
                self.last_error = Some(err.to_string());
            } else {
                self.file_loop_playing.insert(id, next_playing);
                self.last_error = None;
            }
        }
    }

    pub(crate) fn toggle_file_loop_mode(&mut self, cid: ChannelId, loop_enabled: bool) {
        let Some((id, _, _)) = self.input_source_info(cid) else {
            return;
        };
        if let Some(bridge) = &mut self.bridge {
            match bridge.set_file_playback_loop_enabled(&id, loop_enabled) {
                Ok(()) => {
                    self.file_loop_playing.insert(id, loop_enabled);
                    self.desired_config = bridge.committed_config().clone();
                    bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    pub fn start_asset_scan(&mut self) {
        let now_ms = self.now_ms();
        if let Some(prev_op) = self.asset_scan_op_id.take() {
            self.state.loading_tracker.finish(prev_op);
        }
        let op_id = self
            .state
            .loading_tracker
            .start("Scanning audio assets...", now_ms, false);
        self.asset_scan_op_id = Some(op_id);

        let generation = self.asset_scan_generation;
        let (base_dir, library, options) = self
            .bridge
            .as_ref()
            .map(GuiEngineBridge::asset_scan_spec)
            .unwrap_or_else(|| {
                (
                    None,
                    AudioAssetLibraryConfig::default(),
                    AssetScanOptions::default(),
                )
            });

        #[cfg(not(target_family = "wasm"))]
        {
            let (tx, rx) = std::sync::mpsc::channel();
            self.asset_scan_rx = Some(rx);
            std::thread::spawn(move || {
                let catalog = AudioAssetCatalog::scan_from_config_dir(
                    base_dir.as_deref(),
                    &library,
                    &options,
                );
                let _ = tx.send((generation, catalog));
            });
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = generation;
            self.asset_catalog =
                AudioAssetCatalog::scan_from_config_dir(base_dir.as_deref(), &library, &options);
            self.state.loading_tracker.finish(op_id);
            self.asset_scan_op_id = None;
        }
    }

    pub fn poll_asset_scan(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        if let Some(rx) = &self.asset_scan_rx
            && let Ok((generation, mut catalog)) = rx.try_recv()
        {
            if let Some(op_id) = self.asset_scan_op_id.take() {
                self.state.loading_tracker.finish(op_id);
            }
            self.asset_scan_rx = None;
            if generation != self.asset_scan_generation {
                return false;
            }
            Self::apply_pending_recorded_paths(&self.pending_recorded_paths, &mut catalog);
            self.asset_catalog = catalog;
            return true;
        }
        false
    }

    pub fn start_external_asset_import(
        &mut self,
        explicit_category: Option<AudioAssetCategory>,
        paths: Vec<PathBuf>,
    ) {
        if paths.is_empty() {
            return;
        }
        let category = crate::bridge::resolve_external_drop_category(
            explicit_category,
            self.asset_filter.category,
        );
        let now_ms = self.now_ms();
        if let Some(prev_op) = self.asset_import_op_id.take() {
            self.state.loading_tracker.finish(prev_op);
        }
        let op_id =
            self.state
                .loading_tracker
                .start("Importing dropped audio assets...", now_ms, false);
        self.asset_import_op_id = Some(op_id);
        self.asset_import_status = None;

        #[cfg(not(target_family = "wasm"))]
        {
            let Some(bridge) = &self.bridge else {
                self.state.loading_tracker.finish(op_id);
                self.asset_import_op_id = None;
                return;
            };
            let config_path = bridge.config_path().to_path_buf();
            let (base_dir, library, options) = bridge.asset_scan_spec();
            let (tx, rx) = std::sync::mpsc::channel();
            self.asset_import_rx = Some(rx);
            std::thread::spawn(move || {
                let result = voxid::fs::import_external_assets(
                    &config_path,
                    &library.asset_dirs,
                    category,
                    &paths,
                )
                .map_err(|e| e.to_string());
                let catalog = AudioAssetCatalog::scan_from_config_dir(
                    base_dir.as_deref(),
                    &library,
                    &options,
                );
                let _ = tx.send((result, catalog));
            });
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = category;
            self.state.loading_tracker.finish(op_id);
            self.asset_import_op_id = None;
            self.asset_import_status =
                Some("External file drop import is not supported in browser demo.".to_string());
        }
    }

    pub fn poll_external_asset_import(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        if let Some(rx) = &self.asset_import_rx
            && let Ok((result, mut catalog)) = rx.try_recv()
        {
            Self::apply_pending_recorded_paths(&self.pending_recorded_paths, &mut catalog);
            self.asset_catalog = catalog;
            if let Some(op_id) = self.asset_import_op_id.take() {
                self.state.loading_tracker.finish(op_id);
            }
            self.asset_import_rx = None;
            match result {
                Ok(report) => {
                    self.asset_import_status = format_import_skip_summary(&report);
                    self.last_error = None;
                }
                Err(err) => {
                    self.asset_import_status = Some(format!("Asset import failed: {err}"));
                }
            }
            return true;
        }
        false
    }

    pub(crate) fn register_manual_asset_from_form(&mut self) {
        let name = self.manual_asset_name.clone();
        let path = self.manual_asset_path.clone();
        let category = self.manual_asset_category;
        if let Some(bridge) = &mut self.bridge {
            match bridge.register_manual_asset(&name, &path, category) {
                Ok(()) => {
                    self.manual_asset_name.clear();
                    self.manual_asset_path.clear();
                    self.show_manual_asset_form = false;
                    self.active_asset_text_field = None;
                    self.last_error = None;
                    self.start_asset_scan();
                }
                Err(err) => {
                    self.last_error = Some(err.to_string());
                }
            }
        }
    }

    pub fn add_asset_to_input(&mut self, entry: &AudioAssetEntry, gid: Option<GroupId>) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let group_str_id = gid.and_then(|g| {
            bridge
                .config()
                .groups
                .get(g.0 as usize)
                .map(|gr| gr.id.clone())
        });
        match bridge.add_file_audio_input_from_asset(entry, group_str_id.as_deref(), None) {
            Ok(new_id) => {
                if entry.category == AudioAssetCategory::Bgm {
                    self.file_loop_playing.insert(new_id, true);
                }
                self.desired_config = bridge.committed_config().clone();
                bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
                if let Some(cid) = bridge
                    .config()
                    .inputs
                    .len()
                    .checked_sub(1)
                    .map(|idx| ChannelId(idx as u32))
                {
                    self.state.selected_target = Some(SelectionTarget::Channel(cid));
                }
                self.last_error = None;
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    /// Registers an `SFX` or `Recorded` audio asset as a bottom SE pad button (ADR 0076).
    pub fn add_asset_as_se_button(&mut self, entry: &AudioAssetEntry) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let preferred = self.se_selected_queue_id.clone();
        match bridge.add_se_button_from_asset(entry, preferred.as_deref()) {
            Ok(_) => {
                self.desired_config = bridge.committed_config().clone();
                bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
                self.se_panel_collapsed = false;
                self.persist_ui_layout();
                self.last_error = None;
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    /// Registers a `OneShotAudio` input's WAV source as a bottom SE pad button (ADR 0076).
    pub fn add_oneshot_input_as_se_button(&mut self, input_id: &str) {
        let Some(entry) = self.bridge.as_ref().and_then(|b| {
            b.config()
                .inputs
                .iter()
                .find(|d| d.id == input_id && d.source_kind == InputSourceKind::OneShotAudio)
                .map(|d| {
                    (
                        d.name.clone(),
                        d.audio_file.as_ref().map(|f| f.path.clone()),
                    )
                })
        }) else {
            self.last_error = Some(format!("OneShotAudio input `{input_id}` not found"));
            return;
        };
        let Some(path) = entry.1.filter(|p| !p.trim().is_empty()) else {
            self.last_error = Some(format!(
                "OneShotAudio input `{input_id}` has no audio file configured"
            ));
            return;
        };
        let asset = AudioAssetEntry {
            id: input_id.to_string(),
            name: entry.0,
            path,
            category: AudioAssetCategory::Sfx,
            is_manual: false,
        };
        self.add_asset_as_se_button(&asset);
    }

    /// Triggers a `OneShotAudio` input by its string ID (ADR 0076).
    pub fn trigger_one_shot_by_id(&mut self, input_id: &str) {
        if let Some(ref mut bridge) = self.bridge {
            match bridge.trigger_one_shot(input_id) {
                Ok(()) => self.last_error = None,
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    pub fn toggle_asset_preview(&mut self, entry: &AudioAssetEntry) {
        if let Some((prev_asset_id, prev_input_id)) = self.previewing_asset_input.take() {
            if let Some(bridge) = &mut self.bridge {
                let _ = bridge.stop_file_source(&prev_input_id);
            }
            if prev_asset_id == entry.id {
                return;
            }
        }
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        if let Some(existing) = bridge
            .config()
            .inputs
            .iter()
            .find(|inp| {
                inp.audio_file
                    .as_ref()
                    .is_some_and(|f| f.path == entry.path)
            })
            .map(|inp| inp.id.clone())
        {
            if let Err(err) = bridge.trigger_one_shot(&existing) {
                self.last_error = Some(err.to_string());
            } else {
                self.previewing_asset_input = Some((entry.id.clone(), existing));
                self.last_error = None;
            }
            return;
        }
        match bridge.add_file_audio_input_from_asset(entry, None, Some(false)) {
            Ok(new_id) => {
                self.desired_config = bridge.committed_config().clone();
                bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
                if let Err(err) = bridge.trigger_one_shot(&new_id) {
                    self.last_error = Some(err.to_string());
                } else {
                    self.previewing_asset_input = Some((entry.id.clone(), new_id));
                    self.last_error = None;
                }
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub(crate) fn handle_asset_text_key_down(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self.active_asset_text_field else {
            return;
        };
        let target = match field {
            AssetTextField::SearchQuery => &mut self.asset_filter.query,
            AssetTextField::ManualName => &mut self.manual_asset_name,
            AssetTextField::ManualPath => &mut self.manual_asset_path,
            AssetTextField::RecordingOutputDir => &mut self.recording_dir_input,
            AssetTextField::AssetLoadDir => &mut self.asset_dir_input,
            AssetTextField::ObsUrl => &mut self.obs_url_input,
            AssetTextField::ObsPasswordEnv => &mut self.obs_password_env_input,
            AssetTextField::ObsPassword => &mut self.obs_password_input,
            AssetTextField::ObsCrossfadeMs => &mut self.obs_crossfade_ms_input,
            AssetTextField::ObsFallbackSnapshot => &mut self.obs_fallback_snapshot_input,
            AssetTextField::ObsBindingScene => &mut self.obs_binding_scene_input,
            AssetTextField::ObsBindingSnapshot => &mut self.obs_binding_snapshot_input,
            AssetTextField::ObsBindingProfile => &mut self.obs_binding_profile_input,
        };
        let key = event.keystroke.key.as_str();
        match key {
            "escape" => {
                self.active_asset_text_field = None;
                cx.notify();
            }
            "enter" => {
                if field == AssetTextField::ManualPath || field == AssetTextField::ManualName {
                    self.register_manual_asset_from_form();
                } else if field == AssetTextField::RecordingOutputDir {
                    self.save_recording_settings();
                } else if field == AssetTextField::AssetLoadDir {
                    let raw = self.asset_dir_input.clone();
                    if !raw.trim().is_empty() {
                        self.add_asset_load_dir(&raw);
                    }
                } else if matches!(
                    field,
                    AssetTextField::ObsUrl
                        | AssetTextField::ObsPasswordEnv
                        | AssetTextField::ObsPassword
                        | AssetTextField::ObsCrossfadeMs
                        | AssetTextField::ObsFallbackSnapshot
                ) {
                    let _ = self.save_obs_settings();
                } else if matches!(
                    field,
                    AssetTextField::ObsBindingScene
                        | AssetTextField::ObsBindingSnapshot
                        | AssetTextField::ObsBindingProfile
                ) {
                    let scene = self.obs_binding_scene_input.clone();
                    let snap = self.obs_binding_snapshot_input.clone();
                    let prof = self.obs_binding_profile_input.clone();
                    let _ = self.add_obs_scene_binding(
                        &scene,
                        (!snap.trim().is_empty()).then_some(snap.trim()),
                        (!prof.trim().is_empty()).then_some(prof.trim()),
                    );
                } else {
                    self.active_asset_text_field = None;
                }
                cx.notify();
            }
            "backspace" => {
                target.pop();
                cx.notify();
            }
            "space" => {
                target.push(' ');
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.chars().any(char::is_control)
                {
                    target.push_str(ch);
                    cx.notify();
                }
            }
        }
    }

    fn add_picked_output(
        &mut self,
        name: &str,
        target_kind: OutputTargetKind,
        driver_device: Option<String>,
    ) {
        if let Some(bridge) = &mut self.bridge {
            let (str_id, _) = bridge.next_unique_output_id();
            if let Err(err) =
                bridge.add_output_from_target(&str_id, name, target_kind, driver_device)
            {
                self.last_error = Some(err.to_string());
                return;
            }
            self.desired_config = bridge.committed_config().clone();
            bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
            if let Some(cid) = bridge
                .config()
                .outputs
                .len()
                .checked_sub(1)
                .map(|idx| ChannelId(crate::bridge::OUTPUT_CHANNEL_ID_OFFSET + idx as u32))
            {
                self.state.selected_target = Some(SelectionTarget::Channel(cid));
            }
            self.last_error = None;
            self.active_picker = None;
            return;
        }
        self.add_new_channel(IoDirection::Output);
        self.active_picker = None;
    }

    fn select_monitor_device(&mut self, _label: String, device: Option<String>) {
        let now_ms = self.now_ms();
        let mut switch_started = false;
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.set_monitor_device(device) {
                self.last_error = Some(err.to_string());
                return;
            }
            switch_started = bridge.is_monitor_device_switch_in_progress();
        } else {
            self.desired_config.monitor_device = device;
        }
        if switch_started && self.monitor_device_switch_op_id.is_none() {
            let op_id = self
                .state
                .loading_tracker
                .start("Switching monitor device", now_ms, false);
            self.monitor_device_switch_op_id = Some(op_id);
        }
        self.sync_desired_from_bridge();
        self.last_error = None;
        self.active_picker = None;
    }

    pub(crate) fn drain_bridge_warnings(&mut self) -> bool {
        let Some(bridge) = &mut self.bridge else {
            return false;
        };
        let warnings = bridge.take_warnings();
        if warnings.is_empty() {
            return false;
        }
        self.last_error = Some(warnings.join(" | "));
        true
    }

    fn poll_monitor_device_switch(&mut self) -> bool {
        let dirty = {
            let Some(bridge) = &mut self.bridge else {
                return false;
            };
            let completed = bridge.poll_monitor_device_switch();
            let still_running = bridge.is_monitor_device_switch_in_progress();
            let mut finished_op = false;
            if (completed || !still_running)
                && let Some(op_id) = self.monitor_device_switch_op_id.take()
            {
                self.state.loading_tracker.finish(op_id);
                finished_op = true;
            }
            (completed, completed || finished_op)
        };
        let (completed, mut dirty) = dirty;
        if completed {
            self.sync_desired_from_bridge();
        }
        dirty |= self.drain_bridge_warnings();
        if (completed || dirty)
            && self.degraded_diagnosis_modal.active_action == Some(DegradedAction::RetryAudioIo)
        {
            let still_running = self
                .bridge
                .as_ref()
                .is_some_and(GuiEngineBridge::is_monitor_device_switch_in_progress);
            if !still_running {
                self.finalize_degraded_recovery_action(
                    "Audio I/O restart completed.",
                    "Audio I/O restart did not fully recover",
                );
                dirty = true;
            }
        }
        dirty
    }

    fn add_new_channel(&mut self, direction: IoDirection) {
        if let Some(bridge) = &mut self.bridge {
            let (str_id, label) = match direction {
                IoDirection::Input => bridge.next_unique_input_id(),
                IoDirection::Output => bridge.next_unique_output_id(),
            };
            let res = match direction {
                IoDirection::Input => bridge.add_input_device(&str_id, &label),
                IoDirection::Output => bridge.add_output_device(&str_id, &label),
            };
            if let Err(err) = res {
                self.last_error = Some(err.to_string());
                return;
            }
            self.desired_config = bridge.committed_config().clone();
            bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
            let new_cid = match direction {
                IoDirection::Input => bridge
                    .config()
                    .inputs
                    .len()
                    .checked_sub(1)
                    .map(|idx| ChannelId(idx as u32)),
                IoDirection::Output => bridge
                    .config()
                    .outputs
                    .len()
                    .checked_sub(1)
                    .map(|idx| ChannelId(crate::bridge::OUTPUT_CHANNEL_ID_OFFSET + idx as u32)),
            };
            if let Some(cid) = new_cid {
                self.state.selected_target = Some(SelectionTarget::Channel(cid));
            }
            self.last_error = None;
            return;
        }

        let id = ChannelId(self.next_channel_id);
        self.next_channel_id += 1;
        let label = match direction {
            IoDirection::Input => format!("Input {:02}", id.0),
            IoDirection::Output => format!("Virtual Out {:02}", id.0),
        };
        if direction == IoDirection::Output {
            self.output_monitor_enabled.insert(id, false);
        }
        self.state.add_channel(ChannelMixerState {
            id,
            name: label,
            direction,
            group_id: None,
            enabled: true,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            delay_ms: 0.0,
            phase_inverted: false,
            conversion_bypass: false,
            channel_mode: InputChannelMode::Stereo,
            bus_sends: Vec::new(),
        });
        self.state.selected_target = Some(SelectionTarget::Channel(id));
    }

    fn request_delete_channel_consent(&mut self, cid: ChannelId) {
        if let Some(ch) = self.state.channel(cid) {
            let name = ch.name.clone();
            self.state.request_delete_channel_consent(cid, name);
        }
    }

    fn request_delete_group_consent(&mut self, gid: GroupId) {
        if let Some(grp) = self.state.group(gid) {
            let name = grp.name.clone();
            self.state.request_delete_group_consent(gid, name);
        }
    }

    fn confirm_consent_prompt(&mut self) {
        let Some(action) = self.state.confirm_consent() else {
            return;
        };
        match action {
            ConsentAction::DeleteChannel { channel_id, .. } => self.remove_channel(channel_id),
            ConsentAction::DeleteGroup { group_id, .. } => self.remove_group(group_id),
            ConsentAction::UninstallDriver => self.handle_uninstall_driver(),
            ConsentAction::OverwritePreset { .. }
            | ConsentAction::PrivilegedDriverInstall
            | ConsentAction::RequestPermission { .. } => {}
        }
    }

    fn cancel_consent_prompt(&mut self) {
        self.state.cancel_consent();
    }

    fn remove_channel(&mut self, cid: ChannelId) {
        if let Some(bridge) = &mut self.bridge {
            let Some(str_id) = bridge.channel_config_id(cid) else {
                return;
            };
            if let Err(err) = bridge.remove_device(&str_id) {
                self.last_error = Some(err.to_string());
                return;
            }
            self.desired_config = bridge.committed_config().clone();
            bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
            self.last_error = None;
            return;
        }
        self.state.channels.retain(|c| c.id != cid);
        self.output_monitor_enabled.remove(&cid);
        self.state.selected_target = self
            .state
            .channels
            .first()
            .map(|c| SelectionTarget::Channel(c.id));
    }

    fn add_new_group(&mut self) {
        if let Some(bridge) = &mut self.bridge {
            let (str_id, name) = bridge.next_unique_group_id();
            if let Err(err) = bridge.add_group(&str_id, &name) {
                self.last_error = Some(err.to_string());
                return;
            }
            self.desired_config = bridge.committed_config().clone();
            bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
            if let Some(idx) = bridge.config().groups.len().checked_sub(1) {
                self.state.selected_target = Some(SelectionTarget::Group(GroupId(idx as u32)));
            }
            self.last_error = None;
            return;
        }

        let gid = GroupId(self.next_group_id);
        self.next_group_id += 1;
        let name = format!("Group {}", gid.0);
        self.state.add_group(IoGroup {
            id: gid,
            name,
            direction: IoDirection::Input,
            collapsed: false,
            enabled: true,
            mute: false,
            solo: false,
            monitor: false,
            gain_db: 0.0,
            member_ids: Vec::new(),
        });
        self.state.selected_target = Some(SelectionTarget::Group(gid));
    }

    pub fn add_new_output_group(&mut self) {
        if let Some(bridge) = &mut self.bridge {
            let (str_id, name) =
                bridge.next_unique_group_id_for_kind(voxid::config::GroupKind::Output);
            if let Err(err) =
                bridge.add_group_with_kind(&str_id, &name, voxid::config::GroupKind::Output)
            {
                self.last_error = Some(err.to_string());
                return;
            }
            self.desired_config = bridge.committed_config().clone();
            bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
            if let Some(idx) = bridge.config().groups.iter().position(|g| g.id == str_id) {
                self.state.selected_target = Some(SelectionTarget::Group(GroupId(idx as u32)));
            }
            self.last_error = None;
            return;
        }

        let gid = GroupId(self.next_group_id);
        self.next_group_id += 1;
        let name = format!("Out Group {}", gid.0);
        self.state.add_group(IoGroup {
            id: gid,
            name,
            direction: IoDirection::Output,
            collapsed: false,
            enabled: true,
            mute: false,
            solo: false,
            monitor: false,
            gain_db: 0.0,
            member_ids: Vec::new(),
        });
        self.state.selected_target = Some(SelectionTarget::Group(gid));
    }

    fn remove_group(&mut self, gid: GroupId) {
        if let Some(bridge) = &mut self.bridge {
            let Some(str_id) = bridge.group_config_id(gid) else {
                return;
            };
            if let Err(err) = bridge.remove_group(&str_id) {
                self.last_error = Some(err.to_string());
                return;
            }
            self.desired_config = bridge.committed_config().clone();
            bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
            self.last_error = None;
            return;
        }
        self.state.groups.retain(|g| g.id != gid);
        for ch in &mut self.state.channels {
            if ch.group_id == Some(gid) {
                ch.group_id = None;
            }
        }
        self.state.selected_target = self
            .state
            .channels
            .first()
            .map(|c| SelectionTarget::Channel(c.id));
    }

    pub fn select_target(&mut self, target: SelectionTarget) {
        if self
            .inline_rename
            .as_ref()
            .is_some_and(|rename| rename.target != target)
        {
            self.inline_rename = None;
        }
        self.state.selected_target = Some(target);
    }

    pub fn open_channel_context_menu(&mut self, cid: ChannelId, x: f32, y: f32) {
        self.select_target(SelectionTarget::Channel(cid));
        self.channel_context_menu = Some((cid, x, y));
    }

    pub fn close_channel_context_menu(&mut self) {
        self.channel_context_menu = None;
    }

    pub fn assign_channel_group(&mut self, cid: ChannelId, gid: Option<GroupId>) {
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.assign_device_group(cid, gid) {
                self.last_error = Some(err.to_string());
                return;
            }
            self.desired_config = bridge.committed_config().clone();
            bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
            self.last_error = None;
            return;
        }
        if self.state.assign_channel_group(cid, gid) {
            self.last_error = None;
        } else {
            self.last_error = Some("channel direction does not match target group".to_string());
        }
    }

    pub fn reorder_channel(
        &mut self,
        cid: ChannelId,
        placement: ReorderPlacement,
        target_group: Option<Option<GroupId>>,
    ) {
        let Some(src_dir) = self.state.channel(cid).map(|c| c.direction) else {
            return;
        };
        if let Some(Some(gid)) = target_group
            && self.state.group(gid).is_none_or(|g| g.direction != src_dir)
        {
            self.last_error = Some("channel direction does not match target group".to_string());
            return;
        }
        if let ReorderPlacement::Before(anchor) | ReorderPlacement::After(anchor) = placement
            && self
                .state
                .channel(anchor)
                .is_none_or(|c| c.direction != src_dir)
        {
            self.last_error = Some("cannot reorder channel across opposite directions".to_string());
            return;
        }
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.reorder_channel(cid, placement, target_group) {
                self.last_error = Some(err.to_string());
                return;
            }
            self.desired_config = bridge.committed_config().clone();
            bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
            self.last_error = None;
            return;
        }
        self.state.reorder_channel(cid, placement, target_group);
        self.last_error = None;
    }

    pub fn reorder_input_channel(
        &mut self,
        cid: ChannelId,
        placement: ShellInputPlacement,
        target_group: Option<Option<GroupId>>,
    ) {
        if self
            .state
            .channel(cid)
            .is_none_or(|c| c.direction != IoDirection::Input)
        {
            return;
        }
        self.reorder_channel(cid, placement, target_group);
    }

    pub fn begin_inline_rename(
        &mut self,
        target: SelectionTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current_name = match target {
            SelectionTarget::Channel(cid) => self.state.channel(cid).map(|c| c.name.clone()),
            SelectionTarget::Group(gid) => self.state.group(gid).map(|g| g.name.clone()),
        };
        let Some(name) = current_name else {
            return;
        };
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        self.inline_rename = Some(InlineRenameState {
            target,
            buffer: name,
            focus_handle,
        });
    }

    pub fn commit_inline_rename(&mut self) {
        let Some(rename) = self.inline_rename.as_ref() else {
            return;
        };
        let target = rename.target;
        let Some(trimmed) = rename.trimmed_name().map(str::to_string) else {
            self.last_error = Some("Name must not be empty.".to_string());
            return;
        };

        if let Some(bridge) = &mut self.bridge {
            let res = match target {
                SelectionTarget::Channel(cid) => bridge.rename_device(cid, &trimmed),
                SelectionTarget::Group(gid) => bridge.rename_group(gid, &trimmed),
            };
            if let Err(err) = res {
                self.last_error = Some(err.to_string());
                return;
            }
            self.desired_config = bridge.committed_config().clone();
            bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
        } else {
            match target {
                SelectionTarget::Channel(cid) => {
                    if let Some(ch) = self.state.channel_mut(cid) {
                        ch.name = trimmed;
                    }
                }
                SelectionTarget::Group(gid) => {
                    if let Some(grp) = self.state.group_mut(gid) {
                        grp.name = trimmed;
                    }
                }
            }
        }
        self.inline_rename = None;
        self.last_error = None;
    }

    pub fn cancel_inline_rename(&mut self) {
        self.inline_rename = None;
    }

    pub fn begin_group_rename(
        &mut self,
        group_id: &str,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current_name) = self
            .current_graph_snapshot()
            .and_then(|g| g.node_groups.into_iter().find(|grp| grp.id == group_id))
            .map(|grp| grp.name)
        else {
            return;
        };
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        self.group_rename_input = Some((group_id.to_string(), current_name, focus_handle));
    }

    pub fn commit_group_rename(&mut self) {
        let Some((gid, buf, _)) = self.group_rename_input.as_ref() else {
            return;
        };
        let gid = gid.clone();
        let trimmed = buf.trim().to_string();
        if trimmed.is_empty() {
            self.last_error = Some("Group name must not be empty.".to_string());
            return;
        }
        let current_name = self
            .current_graph_snapshot()
            .and_then(|g| g.node_groups.into_iter().find(|grp| grp.id == gid))
            .map(|grp| grp.name);
        if current_name.as_deref() == Some(trimmed.as_str()) {
            self.group_rename_input = None;
            self.last_error = None;
            return;
        }
        if self.rename_node_group_with_undo(&gid, &trimmed) {
            if let Some(bridge) = &mut self.bridge {
                let _ = bridge.save_config_now();
            }
            self.group_rename_input = None;
            self.last_error = None;
        }
    }

    pub fn cancel_group_rename(&mut self) {
        self.group_rename_input = None;
    }

    pub(crate) fn handle_group_rename_key_down(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some((_, ref mut buf, _)) = self.group_rename_input else {
            return;
        };
        match event.keystroke.key.as_str() {
            "enter" => {
                self.commit_group_rename();
                cx.stop_propagation();
                cx.notify();
            }
            "escape" => {
                self.cancel_group_rename();
                cx.stop_propagation();
                cx.notify();
            }
            "backspace" => {
                buf.pop();
                cx.stop_propagation();
                cx.notify();
            }
            "space" => {
                buf.push(' ');
                cx.stop_propagation();
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.chars().any(char::is_control)
                {
                    buf.push_str(ch);
                    cx.stop_propagation();
                    cx.notify();
                }
            }
        }
    }

    fn handle_inline_rename_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(rename) = self.inline_rename.as_mut() else {
            return;
        };
        let key = event.keystroke.key.as_str();
        match key {
            "enter" => {
                self.commit_inline_rename();
                cx.notify();
            }
            "escape" => {
                self.cancel_inline_rename();
                cx.notify();
            }
            "backspace" => {
                rename.pop_char();
                cx.notify();
            }
            "space" => {
                rename.push_str(" ");
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.chars().any(char::is_control)
                {
                    rename.push_str(ch);
                    cx.notify();
                }
            }
        }
    }

    pub fn eq_curve_norm_from_pos(
        bounds: Bounds<Pixels>,
        pos: gpui::Point<Pixels>,
    ) -> Option<(f32, f32)> {
        let w: f32 = bounds.size.width.into();
        let h: f32 = bounds.size.height.into();
        if w <= 2.0 || h <= 2.0 {
            return None;
        }
        let x0: f32 = bounds.origin.x.into();
        let y0: f32 = bounds.origin.y.into();
        let mx: f32 = pos.x.into();
        let my: f32 = pos.y.into();
        let tx = ((mx - x0) / w).clamp(0.0, 1.0);
        let ty = ((my - y0) / h).clamp(0.0, 1.0);
        Some((tx, ty))
    }

    pub fn set_active_eq_band_type(&mut self, band_idx: usize, filter_type: EqFilterType) {
        self.update_active_eq_band(band_idx, |b| {
            b.filter_type = filter_type;
        });
    }

    pub fn set_active_eq_band_slope(&mut self, band_idx: usize, slope_db_oct: u8) {
        let normalized = normalize_eq_slope(slope_db_oct);
        self.update_active_eq_band(band_idx, |b| {
            b.slope_db_oct = normalized;
        });
    }

    pub fn set_active_eq_band_freq(&mut self, band_idx: usize, freq_hz: f32) {
        let clamped = if freq_hz.is_finite() {
            freq_hz.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ)
        } else {
            1000.0
        };
        self.update_active_eq_band(band_idx, |b| {
            b.freq_hz = clamped;
        });
    }

    pub fn begin_eq_freq_input(
        &mut self,
        band_idx: usize,
        current_freq_hz: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.eq_freq_input = Some((band_idx, format!("{:.0}", current_freq_hz), focus));
    }

    pub fn commit_eq_freq_input(&mut self) {
        if let Some((band_idx, buf, _)) = self.eq_freq_input.take()
            && let Some(freq) = parse_eq_freq_input(&buf)
        {
            self.set_active_eq_band_freq(band_idx, freq);
        }
    }

    pub fn cancel_eq_freq_input(&mut self) {
        self.eq_freq_input = None;
    }

    fn handle_eq_freq_input_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some((_, buf, _)) = self.eq_freq_input.as_mut() else {
            return;
        };
        match event.keystroke.key.as_str() {
            "enter" => {
                self.commit_eq_freq_input();
                cx.notify();
            }
            "escape" => {
                self.cancel_eq_freq_input();
                cx.notify();
            }
            "backspace" => {
                buf.pop();
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && ch.chars().all(|c| c.is_ascii_digit() || c == '.')
                {
                    buf.push_str(ch);
                    cx.notify();
                }
            }
        }
    }

    fn create_next_voice_profile(&mut self) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let existing: std::collections::HashSet<String> =
            bridge.profiles().iter().map(|p| p.id.clone()).collect();
        let mut idx = 1usize;
        let id = loop {
            let cand = format!("profile-{idx}");
            if !existing.contains(&cand) {
                break cand;
            }
            idx += 1;
        };
        let name = format!("Profile {idx}");
        if bridge
            .create_profile(&id, Some(&name), voxid::config::VoiceTuningMode::Manual)
            .is_ok()
        {
            let _ = bridge.switch_profile(&id);
            self.sync_desired_from_bridge();
        }
    }

    pub fn begin_profile_rename(
        &mut self,
        id: String,
        current_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        self.profile_rename = Some((id, current_name, focus_handle));
    }

    pub fn commit_profile_rename(&mut self) {
        let Some((id, buf, _)) = self.profile_rename.take() else {
            return;
        };
        let trimmed = buf.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        if let Some(bridge) = &mut self.bridge {
            let _ = bridge.rename_profile(&id, &trimmed);
            self.sync_desired_from_bridge();
        }
    }

    fn handle_profile_rename_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some((_, ref mut buf, _)) = self.profile_rename else {
            return;
        };
        match event.keystroke.key.as_str() {
            "enter" => {
                self.commit_profile_rename();
                cx.notify();
            }
            "escape" => {
                self.profile_rename = None;
                cx.notify();
            }
            "backspace" => {
                buf.pop();
                cx.notify();
            }
            "space" => {
                buf.push(' ');
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.chars().any(char::is_control)
                {
                    buf.push_str(ch);
                    cx.notify();
                }
            }
        }
    }

    /// Projects `self.desired_config.monitor_device` into `self.selected_monitor_device_idx`.
    pub(crate) fn project_selected_monitor_device_idx(&mut self) {
        let target_label = match self.desired_config.monitor_device.as_deref() {
            None => "None",
            Some(dev) => dev,
        };
        if let Some(idx) = self.monitor_devices.iter().position(|d| d == target_label) {
            self.selected_monitor_device_idx = idx;
        } else {
            self.monitor_devices.push(target_label.to_string());
            self.selected_monitor_device_idx = self.monitor_devices.len() - 1;
        }
    }

    /// Projects `self.desired_config` into `self.state` and UI selection fields (ADR 0158).
    pub(crate) fn project_desired_config_into_state(&mut self) {
        crate::bridge::sync_config_into_shell_state(
            &self.desired_config,
            &mut self.state,
            &mut self.output_monitor_enabled,
        );
        if let Some(bridge) = &self.bridge {
            self.state.audio_status = bridge.status();
        }
        self.project_selected_monitor_device_idx();
    }

    /// Increments the cached node graph revision so [`GraphRenderCache`] invalidates on the next render (ADR 0181).
    pub(crate) fn bump_graph_revision(&mut self) {
        self.graph_revision = self.graph_revision.wrapping_add(1);
    }

    /// Returns a shared [`GraphRenderCache`] for `(graph_revision, zoom, pan)`, rebuilding only on key change (ADR 0181).
    pub(crate) fn get_or_build_graph_render_cache(
        &self,
        graph: &AudioGraphConfig,
        pan: (f32, f32),
        zoom: f32,
    ) -> Rc<crate::node_editor::GraphRenderCache> {
        let key = crate::node_editor::NodeGraphCacheKey::new(self.graph_revision, zoom, pan);
        let mut slot = self.graph_render_cache.borrow_mut();
        if let Some((cached_key, cached)) = slot.as_ref()
            && *cached_key == key
        {
            return Rc::clone(cached);
        }
        let built = Rc::new(crate::node_editor::GraphRenderCache::build(
            graph, pan, zoom,
        ));
        *slot = Some((key, Rc::clone(&built)));
        self.graph_cache_rebuild_count_for_test.set(
            self.graph_cache_rebuild_count_for_test
                .get()
                .saturating_add(1),
        );
        built
    }

    /// Synchronizes `self.desired_config` from `bridge.committed_config()` and re-projects `self.state`.
    pub fn sync_desired_from_bridge(&mut self) {
        let prev_graph = self.desired_config.graph.clone();
        let prev_se_queues = self.desired_config.se_queues.clone();
        if let Some(bridge) = &self.bridge {
            self.desired_config = bridge.committed_config().clone();
        }
        if self.desired_config.graph != prev_graph {
            self.bump_graph_revision();
        }
        if self.desired_config.se_queues != prev_se_queues {
            let _ = self.refresh_se_queue_statuses();
        }
        self.project_desired_config_into_state();
    }

    pub(crate) fn push_config_undo(&mut self, prev: VoxidConfig) {
        self.redo_stack.clear();
        while self.undo_stack.len() >= GRAPH_UNDO_LIMIT {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(prev);
    }

    /// Reduces `action` against `self.desired_config`, commits via `bridge.commit()`,
    /// projects `self.state`, and optionally records an undo snapshot (ADR 0158).
    pub fn commit_config_with_action(
        &mut self,
        action: crate::state_actions::StateAction,
        record_undo: bool,
    ) -> bool {
        let prev = self.desired_config.clone();
        if let crate::state_actions::StateAction::SetMasterBypass { bypass } = action {
            if let Err(err) = crate::state_actions::reduce(&prev, action) {
                self.last_error = Some(err.to_string());
                return false;
            }
            let prev_bypass = self.state.master_bypass;
            self.state.master_bypass = bypass;
            if let Some(bridge) = &mut self.bridge
                && let Err(err) = bridge.set_master_bypass(bypass)
            {
                self.state.master_bypass = prev_bypass;
                self.last_error = Some(err.to_string());
                return false;
            }
            self.last_error = None;
            return true;
        }
        let next = match crate::state_actions::reduce(&prev, action) {
            Ok(cfg) => cfg,
            Err(err) => {
                self.last_error = Some(err.to_string());
                return false;
            }
        };
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.commit(next.clone()) {
                self.desired_config = prev;
                self.last_error = Some(err.to_string());
                return false;
            }
            self.desired_config = bridge.committed_config().clone();
        } else {
            self.desired_config = next;
        }
        if record_undo && prev != self.desired_config {
            self.push_config_undo(prev.clone());
        }
        if self.desired_config.graph != prev.graph {
            self.bump_graph_revision();
        }
        if self.desired_config.se_queues != prev.se_queues {
            let _ = self.refresh_se_queue_statuses();
        }
        self.project_desired_config_into_state();
        self.last_error = None;
        self.drain_bridge_warnings();
        true
    }

    /// Dispatches `action` and records a single undo entry if `desired_config` changed (ADR 0158).
    pub fn dispatch_with_undo(&mut self, action: crate::state_actions::StateAction) -> bool {
        self.commit_config_with_action(action, true)
    }

    /// Dispatches `action` live without recording an undo entry (ADR 0158).
    pub fn commit_config_live(&mut self, action: crate::state_actions::StateAction) -> bool {
        self.commit_config_with_action(action, false)
    }

    /// Finalizes an active config drag (fader or DSP param), pushing one undo entry if changed (ADR 0158).
    pub fn finish_config_drag(&mut self) -> bool {
        let Some(prev) = self.drag_start_config_snapshot.take() else {
            return false;
        };
        if prev != self.desired_config {
            self.push_config_undo(prev);
        }
        true
    }

    /// Undoes the most recent `VoxidConfig` transition via `bridge.commit()` (ADR 0158).
    pub fn undo_config(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop_back() else {
            return false;
        };
        let current = self.desired_config.clone();
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.commit(prev.clone()) {
                self.undo_stack.push_back(prev);
                self.last_error = Some(err.to_string());
                return false;
            }
            self.desired_config = bridge.committed_config().clone();
        } else {
            self.desired_config = prev;
        }
        while self.redo_stack.len() >= GRAPH_UNDO_LIMIT {
            self.redo_stack.pop_front();
        }
        if self.desired_config.graph != current.graph {
            self.bump_graph_revision();
        }
        if self.desired_config.se_queues != current.se_queues {
            let _ = self.refresh_se_queue_statuses();
        }
        self.redo_stack.push_back(current);
        self.project_desired_config_into_state();
        self.last_error = None;
        self.drain_bridge_warnings();
        true
    }

    /// Redoes the most recently undone `VoxidConfig` transition via `bridge.commit()` (ADR 0158).
    pub fn redo_config(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop_back() else {
            return false;
        };
        let current = self.desired_config.clone();
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.commit(next.clone()) {
                self.redo_stack.push_back(next);
                self.last_error = Some(err.to_string());
                return false;
            }
            self.desired_config = bridge.committed_config().clone();
        } else {
            self.desired_config = next;
        }
        while self.undo_stack.len() >= GRAPH_UNDO_LIMIT {
            self.undo_stack.pop_front();
        }
        if self.desired_config.graph != current.graph {
            self.bump_graph_revision();
        }
        if self.desired_config.se_queues != current.se_queues {
            let _ = self.refresh_se_queue_statuses();
        }
        self.undo_stack.push_back(current);
        self.project_desired_config_into_state();
        self.last_error = None;
        self.drain_bridge_warnings();
        true
    }

    pub(crate) fn input_id_for_channel(&self, cid: ChannelId) -> Option<String> {
        self.desired_config
            .inputs
            .get(cid.0 as usize)
            .map(|d| d.id.clone())
    }

    pub(crate) fn output_id_for_channel(&self, cid: ChannelId) -> Option<String> {
        let bus_idx = cid.0.checked_sub(crate::bridge::OUTPUT_CHANNEL_ID_OFFSET)?;
        self.desired_config
            .outputs
            .get(bus_idx as usize)
            .map(|d| d.id.clone())
    }

    pub(crate) fn group_id_for_ui(&self, gid: GroupId) -> Option<String> {
        self.desired_config
            .groups
            .get(gid.0 as usize)
            .map(|g| g.id.clone())
    }

    pub fn current_graph_snapshot(&self) -> Option<AudioGraphConfig> {
        self.bridge.as_ref().map_or_else(
            || self.desired_config.graph.clone(),
            |b| b.config().graph.clone(),
        )
    }

    pub fn undo_graph(&mut self) -> bool {
        self.undo_config()
    }

    pub fn redo_graph(&mut self) -> bool {
        self.redo_config()
    }

    pub fn set_graph_node_enabled_with_undo(&mut self, node_id: &str, enabled: bool) -> bool {
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraphNodeEnabled {
            node_id: node_id.to_string(),
            enabled,
        })
    }

    pub fn set_graph_node_bypass_with_undo(&mut self, node_id: &str, bypass: bool) -> bool {
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraphNodeBypass {
            node_id: node_id.to_string(),
            bypass,
        })
    }

    /// Updates a graph node parameter on the live bridge without pushing an Undo entry (ADR 0066).
    pub fn set_graph_node_param_live(
        &mut self,
        node_id: &str,
        key: &str,
        value: toml::Value,
    ) -> bool {
        self.commit_config_live(crate::state_actions::StateAction::SetGraphNodeParam {
            node_id: node_id.to_string(),
            key: key.to_string(),
            value,
        })
    }

    /// Finalizes an active DSP parameter slider drag, pushing a single Undo entry if changed (ADR 0066).
    pub fn finish_dsp_param_drag(&mut self) -> bool {
        let Some(_drag) = self.dragging_dsp_param.take() else {
            return false;
        };
        let _ = self.drag_start_graph_snapshot.take();
        let _ = self.finish_config_drag();
        true
    }

    pub fn set_graph_node_param_with_undo(
        &mut self,
        node_id: &str,
        key: &str,
        value: toml::Value,
    ) -> bool {
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraphNodeParam {
            node_id: node_id.to_string(),
            key: key.to_string(),
            value,
        })
    }

    /// Applies `profile` to a `VoiceProfile` node via live `SetGraphNodeParam`
    /// updates and records a single Undo step (ADR 0122).
    pub fn set_voice_profile_node_with_undo(
        &mut self,
        node_id: &str,
        profile: &voxid::config::VoiceProfileConfig,
    ) -> bool {
        if self.bridge.is_none() {
            return false;
        }
        let next = match voxid::edit::apply_voice_profile_to_node(
            &self.desired_config,
            node_id,
            profile,
        ) {
            Ok(cfg) => cfg,
            Err(err) => {
                self.last_error = Some(err.to_string());
                return false;
            }
        };
        let Some(graph) = next.graph else {
            return false;
        };
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph { graph })
    }

    pub fn auto_align_graph(&mut self) -> bool {
        if self.bridge.is_none() {
            return false;
        }
        let Some(prev) = self.current_graph_snapshot() else {
            return false;
        };
        let mut next = prev.clone();
        if !crate::node_editor::apply_auto_align_layout(&mut next) {
            return false;
        }
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph { graph: next })
    }

    pub fn begin_stage_rename(
        &mut self,
        node_id: String,
        current_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        self.stage_rename = Some(StageRenameState {
            node_id,
            buffer: current_name,
            focus_handle,
        });
    }

    pub fn commit_stage_rename(&mut self) {
        let Some(rename) = self.stage_rename.take() else {
            return;
        };
        let trimmed = rename.buffer.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let node_id = rename.node_id;
        let _ = self.apply_graph_mutation_with_undo(move |graph| {
            let Some(node) = graph.nodes.iter_mut().find(|n| n.id == node_id) else {
                return Err(format!("graph node `{node_id}` not found"));
            };
            node.label = Some(trimmed);
            Ok(())
        });
    }

    pub fn cancel_stage_rename(&mut self) {
        self.stage_rename = None;
    }

    #[allow(dead_code)]
    fn handle_stage_rename_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(rename) = self.stage_rename.as_mut() else {
            return;
        };
        match event.keystroke.key.as_str() {
            "enter" => {
                self.commit_stage_rename();
                cx.notify();
            }
            "escape" => {
                self.cancel_stage_rename();
                cx.notify();
            }
            "backspace" => {
                rename.buffer.pop();
                cx.notify();
            }
            "space" => {
                rename.buffer.push(' ');
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.chars().any(char::is_control)
                {
                    rename.buffer.push_str(ch);
                    cx.notify();
                }
            }
        }
    }

    pub fn is_text_input_focused(&self) -> bool {
        self.inline_rename.is_some()
            || self.profile_rename.is_some()
            || self.stage_rename.is_some()
            || self.group_rename_input.is_some()
            || self.active_asset_text_field.is_some()
            || self.active_picker.is_some()
    }

    pub fn is_panning_canvas(&self) -> bool {
        self.panning_canvas.is_some()
    }

    pub fn profiles_snapshot(&self) -> Vec<voxid::config::VoiceProfileConfig> {
        self.bridge
            .as_ref()
            .map(|b| b.profiles().to_vec())
            .unwrap_or_default()
    }

    fn apply_send_update(
        &mut self,
        input_cid: ChannelId,
        bus_id: BusId,
        level_db: f32,
        mode: PrePostMode,
        enabled: bool,
    ) {
        let Some(input_id) = self.input_id_for_channel(input_cid) else {
            return;
        };
        let Some(output_id) = self
            .desired_config
            .outputs
            .get(bus_id.0 as usize)
            .map(|o| o.id.clone())
        else {
            return;
        };
        let tap = match mode {
            PrePostMode::PreFader => voxid::config::SendTap::PreFader,
            PrePostMode::PostFader => voxid::config::SendTap::PostFader,
        };
        self.commit_config_live(crate::state_actions::StateAction::SetSend {
            input_id,
            output_id,
            level_db,
            tap,
            enabled,
        });
    }

    pub fn apply_master_bypass(&mut self) {
        let next_bypass = !self.state.master_bypass;
        let _ = self.commit_config_live(crate::state_actions::StateAction::SetMasterBypass {
            bypass: next_bypass,
        });
    }

    /// Restores window visibility from hidden or tray-resident mode, discarding
    /// stale waveform buckets accumulated while hidden and refreshing preflight (ADR 0185).
    pub fn restore_window_from_hidden(&mut self) {
        let was_hidden = !self.window_visible || self.tray_resident;
        self.window_visible = true;
        self.tray_resident = false;
        self.last_hidden_status_poll_ms = None;
        if was_hidden {
            if let Some(bridge) = &mut self.bridge {
                bridge.drain_waveform_buckets(|_| {});
            }
            self.refresh_preflight();
        }
    }

    /// Builds [`crate::tray::TrayStatusInputs`] from the current `VoxidApp` state (ADR 0164, ADR 0174, ADR 0185).
    #[must_use]
    pub fn tray_status_inputs(&self) -> crate::tray::TrayStatusInputs<'_> {
        let (daemon_connected, runtime_mode, daemon_lifecycle) = match &self.bridge {
            Some(bridge) => (
                bridge.is_connected(),
                bridge.mode(),
                bridge.daemon_lifecycle_state(),
            ),
            None => (
                false,
                voxid::engine::RuntimeMode::EmbeddedInGui,
                &crate::tray::DaemonLifecycleState::Disconnected,
            ),
        };
        let (_, os_muted) = self.os_output_mute_presentation();
        crate::tray::TrayStatusInputs {
            daemon_connected,
            daemon_lifecycle,
            degraded: self.is_top_bar_degraded(),
            master_bypass: self.state.master_bypass,
            os_muted,
            window_visible: self.window_visible,
            tray_resident: self.tray_resident,
            runtime_mode,
            status: Some(&self.state.audio_status),
            cpu_usage_pct: self.state.cpu_usage_pct,
        }
    }

    /// Projects the current `VoxidApp` state into a [`crate::tray::TrayMenuSnapshot`] (ADR 0164, ADR 0174).
    #[must_use]
    pub fn tray_menu_snapshot(&self) -> crate::tray::TrayMenuSnapshot {
        crate::tray::build_tray_menu_snapshot(self.tray_status_inputs())
    }

    /// Polls for completion of an in-flight non-blocking daemon restart and synchronizes
    /// shell state when finished (ADR 0174).
    pub fn poll_daemon_restart(&mut self) -> bool {
        let Some(bridge) = &mut self.bridge else {
            return false;
        };
        let Some((outcome, status_opt)) = bridge.poll_daemon_restart() else {
            return false;
        };
        if let Some(status) = status_opt {
            self.state.audio_status = status;
        }
        if matches!(outcome, crate::bridge::DaemonRestartOutcome::Restarted(_)) {
            self.sync_desired_from_bridge();
        }
        if self.degraded_diagnosis_modal.active_action == Some(DegradedAction::RestartDaemon)
            || self.degraded_diagnosis_modal.open
        {
            match &outcome {
                crate::bridge::DaemonRestartOutcome::Restarted(_) => {
                    self.finalize_degraded_recovery_action(
                        "Background daemon restarted successfully.",
                        "Background daemon restarted with issues",
                    );
                }
                crate::bridge::DaemonRestartOutcome::ProtocolMismatch { message, .. }
                | crate::bridge::DaemonRestartOutcome::Failed { message } => {
                    self.degraded_diagnosis_modal.active_action = None;
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed {
                            message: message.clone(),
                        });
                }
            }
        }
        true
    }

    fn start_daemon_restart_now(&mut self) -> bool {
        let Some(bridge) = &mut self.bridge else {
            return false;
        };
        match bridge.begin_daemon_restart() {
            Ok(started) => started,
            Err(err) => {
                bridge.set_daemon_lifecycle_state_for_test(
                    crate::tray::DaemonLifecycleState::Error {
                        message: err.to_string(),
                    },
                );
                false
            }
        }
    }

    /// Confirms restarting the resident daemon while recording is active (ADR 0174).
    pub fn confirm_restart_daemon(&mut self) -> bool {
        self.restart_confirmation = None;
        self.start_daemon_restart_now()
    }

    /// Dismisses the restart-while-recording confirmation prompt without restarting (ADR 0174).
    pub fn cancel_restart_daemon(&mut self) {
        self.restart_confirmation = None;
    }

    /// Returns the [`voxid::engine::RuntimeMode`] of the connected bridge, if any (ADR 0175).
    #[must_use]
    pub fn bridge_mode(&self) -> Option<voxid::engine::RuntimeMode> {
        self.bridge.as_ref().map(GuiEngineBridge::mode)
    }

    /// Returns whether OS output mute should be restored on exit (ADR 0175).
    ///
    /// In `AttachedClient` mode without an explicit `StopEngine` quit, the resident daemon
    /// remains active, so the GUI must not alter the OS mute state.
    #[must_use]
    pub fn should_restore_os_mute_on_exit(&self) -> bool {
        self.stop_engine_on_exit
            || self.bridge_mode() == Some(voxid::engine::RuntimeMode::EmbeddedInGui)
    }

    /// Captures the live guard context evaluated before quitting (ADR 0175).
    #[must_use]
    pub fn quit_guard_context(&self) -> QuitGuardContext {
        let (recording_active, recording_elapsed_ms) = self.bridge.as_ref().map_or_else(
            || {
                (
                    self.state.audio_status.recording_active,
                    self.state.audio_status.recording_elapsed_ms,
                )
            },
            |bridge| bridge.is_recording_active_for_quit(&self.state.audio_status),
        );
        QuitGuardContext {
            recording_active,
            recording_elapsed_ms,
        }
    }

    /// Dismisses any open quit confirmation dialog without stopping active tasks (ADR 0175).
    pub fn cancel_quit_confirmation(&mut self) -> bool {
        self.quit_confirmation.take().is_some()
    }

    /// Stops all active quit guards before finalizing shutdown (ADR 0175).
    ///
    /// rc3 network transmission stops (ADRs 0169 / 0172) plug in here.
    fn stop_active_guards(&mut self, reasons: &[QuitGuardReason]) -> Result<(), String> {
        for reason in reasons {
            if let QuitGuardReason::RecordingActive { .. } = reason
                && let Some(bridge) = &mut self.bridge
            {
                bridge.stop_recording().map_err(|err| err.to_string())?;
            }
        }
        Ok(())
    }

    /// Executes an approved quit sequence: optionally stops active guards, flushes pending
    /// `config.toml` changes, conditionally restores OS mute, and shuts down the bridge (ADR 0175).
    pub fn execute_quit(
        &mut self,
        mode: QuitTargetMode,
        stop_guards_first: bool,
    ) -> Result<(), String> {
        if stop_guards_first {
            let reasons = self
                .quit_confirmation
                .as_ref()
                .map(|state| state.plan.reasons.clone())
                .unwrap_or_else(|| {
                    evaluate_quit_guards(DEFAULT_QUIT_GUARD_PREDICATES, &self.quit_guard_context())
                });
            if let Err(err) = self.stop_active_guards(&reasons) {
                self.quit_confirmation = None;
                self.last_error = Some(err.clone());
                return Err(err);
            }
        }
        if let Some(bridge) = &mut self.bridge {
            let _ = bridge.flush_pending_save();
        }
        match resolve_quit_execution_action(mode, self.tray_active) {
            QuitExecutionAction::EnterTrayResident => {
                self.window_visible = false;
                self.tray_resident = true;
                self.last_hidden_status_poll_ms = None;
                self.quit_confirmation = None;
                return Ok(());
            }
            QuitExecutionAction::StopEngineAndExitProcess => {
                self.stop_engine_on_exit = true;
                self.restore_os_output_mute_on_exit();
                if let Some(bridge) = &mut self.bridge {
                    let _ = bridge.stop_engine_and_shutdown();
                }
            }
            QuitExecutionAction::DetachAndExitProcess => {
                self.stop_engine_on_exit = false;
                if let Some(bridge) = &mut self.bridge {
                    let _ = bridge.shutdown();
                }
            }
        }
        self.quit_confirmation = None;
        self.quit_committed = true;
        Ok(())
    }

    /// Evaluates a quit request from any entry point against [`DEFAULT_QUIT_GUARD_PREDICATES`] (ADR 0175).
    pub fn request_quit(&mut self, source: QuitRequestSource) -> QuitRequestOutcome {
        self.request_quit_with_predicates(source, DEFAULT_QUIT_GUARD_PREDICATES)
    }

    /// Evaluates a quit request against the supplied guard predicates (ADR 0175).
    pub fn request_quit_with_predicates(
        &mut self,
        source: QuitRequestSource,
        predicates: &[QuitGuardPredicate],
    ) -> QuitRequestOutcome {
        if self.quit_committed {
            let mode = if self.stop_engine_on_exit {
                QuitTargetMode::StopEngine
            } else {
                QuitTargetMode::DetachKeepDaemon
            };
            return QuitRequestOutcome::ProceedQuit(mode);
        }
        if let Some(existing) = &self.quit_confirmation {
            let mode = existing.plan.target_mode;
            self.restore_window_from_hidden();
            return QuitRequestOutcome::ShowConfirmation(mode);
        }
        let runtime_mode = self
            .bridge_mode()
            .unwrap_or(voxid::engine::RuntimeMode::EmbeddedInGui);
        let daemon_connected = self
            .bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_connected);
        let Some(target_mode) = resolve_quit_target_mode(source, runtime_mode, daemon_connected)
        else {
            return QuitRequestOutcome::Ignored;
        };
        let reasons = evaluate_quit_guards(predicates, &self.quit_guard_context());
        if let Some(plan) = build_quit_confirmation_plan(target_mode, reasons) {
            self.close_degraded_diagnosis_modal();
            self.quit_confirmation = Some(QuitConfirmationState { source, plan });
            self.restore_window_from_hidden();
            return QuitRequestOutcome::ShowConfirmation(target_mode);
        }
        if self.execute_quit(target_mode, false).is_ok() {
            QuitRequestOutcome::ProceedQuit(target_mode)
        } else {
            QuitRequestOutcome::Ignored
        }
    }

    /// Applies the user's choice from the open quit confirmation dialog (ADR 0175).
    pub fn resolve_quit_confirmation(
        &mut self,
        choice: QuitConfirmationChoice,
    ) -> QuitRequestOutcome {
        let Some(state) = self.quit_confirmation.clone() else {
            return QuitRequestOutcome::Ignored;
        };
        let target_mode = state.plan.target_mode;
        match choice {
            QuitConfirmationChoice::Cancel => {
                self.quit_confirmation = None;
                QuitRequestOutcome::Ignored
            }
            QuitConfirmationChoice::QuitKeepDaemonRunning => {
                if target_mode != QuitTargetMode::DetachKeepDaemon {
                    return QuitRequestOutcome::Ignored;
                }
                if self.execute_quit(target_mode, false).is_ok() {
                    QuitRequestOutcome::ProceedQuit(target_mode)
                } else {
                    QuitRequestOutcome::Ignored
                }
            }
            QuitConfirmationChoice::StopActiveAndQuit => {
                if self.execute_quit(target_mode, true).is_ok() {
                    QuitRequestOutcome::ProceedQuit(target_mode)
                } else {
                    QuitRequestOutcome::Ignored
                }
            }
        }
    }

    /// Replaces the fallback daemon log opener used when `self.bridge` is `None` (ADR 0182).
    pub fn set_daemon_log_opener_for_test(
        &mut self,
        opener: Box<dyn crate::bridge::DaemonLogOpener>,
    ) {
        self.daemon_log_opener_override = Some(opener);
    }

    /// Opens the daemon diagnostic log file (or its parent directory) via the OS opener (ADR 0182).
    pub fn open_daemon_logs(&mut self) -> Result<(), String> {
        if let Some(bridge) = &mut self.bridge {
            return bridge.open_daemon_logs();
        }
        let paths = voxid::diagnostics::default_daemon_log_paths(None).ok_or_else(|| {
            "could not resolve daemon log directory (VOXID_LOG_DIR / HOME / XDG_STATE_HOME / LOCALAPPDATA unset)".to_string()
        })?;
        if let Some(opener) = &mut self.daemon_log_opener_override {
            return opener.open_logs(&paths);
        }
        let mut os_opener = crate::bridge::OsDaemonLogOpener;
        crate::bridge::DaemonLogOpener::open_logs(&mut os_opener, &paths)
    }

    /// Dispatches a [`crate::tray::TrayAction`] through the same state update paths as the GUI top bar (ADR 0164, ADR 0174, ADR 0175).
    pub fn dispatch_tray_action(
        &mut self,
        action: crate::tray::TrayAction,
    ) -> crate::tray::TrayDispatchOutcome {
        match action {
            crate::tray::TrayAction::ToggleMasterBypass => {
                self.apply_master_bypass();
                crate::tray::TrayDispatchOutcome::None
            }
            crate::tray::TrayAction::ToggleOsMute => {
                self.toggle_os_output_mute();
                crate::tray::TrayDispatchOutcome::None
            }
            crate::tray::TrayAction::ToggleWindowVisibility => {
                if self.window_visible {
                    self.window_visible = false;
                    self.tray_resident = false;
                    self.last_hidden_status_poll_ms = None;
                    crate::tray::TrayDispatchOutcome::SetWindowVisible(false)
                } else {
                    let was_tray_resident = self.tray_resident;
                    self.restore_window_from_hidden();
                    if was_tray_resident {
                        crate::tray::TrayDispatchOutcome::ShowWindowFromTray
                    } else {
                        crate::tray::TrayDispatchOutcome::SetWindowVisible(true)
                    }
                }
            }
            crate::tray::TrayAction::RestartDaemon => self.request_daemon_restart(),
            crate::tray::TrayAction::OpenLogs => {
                if let Err(err) = self.open_daemon_logs() {
                    self.last_error = Some(err);
                }
                crate::tray::TrayDispatchOutcome::None
            }
            crate::tray::TrayAction::QuitGuiKeepDaemon => {
                match self.request_quit(QuitRequestSource::TrayQuitGui) {
                    QuitRequestOutcome::Ignored => crate::tray::TrayDispatchOutcome::None,
                    QuitRequestOutcome::ShowConfirmation(_) => {
                        crate::tray::TrayDispatchOutcome::ShowQuitConfirmation
                    }
                    QuitRequestOutcome::ProceedQuit(mode) => {
                        match resolve_quit_execution_action(mode, self.tray_active) {
                            QuitExecutionAction::EnterTrayResident => {
                                crate::tray::TrayDispatchOutcome::EnterTrayResident
                            }
                            QuitExecutionAction::DetachAndExitProcess => {
                                crate::tray::TrayDispatchOutcome::QuitGuiKeepDaemon
                            }
                            QuitExecutionAction::StopEngineAndExitProcess => {
                                crate::tray::TrayDispatchOutcome::StopEngineAndQuit
                            }
                        }
                    }
                }
            }
            crate::tray::TrayAction::StopEngineAndQuit => {
                match self.request_quit(QuitRequestSource::TrayStopEngineAndQuit) {
                    QuitRequestOutcome::Ignored => crate::tray::TrayDispatchOutcome::None,
                    QuitRequestOutcome::ShowConfirmation(_) => {
                        crate::tray::TrayDispatchOutcome::ShowQuitConfirmation
                    }
                    QuitRequestOutcome::ProceedQuit(_) => {
                        crate::tray::TrayDispatchOutcome::StopEngineAndQuit
                    }
                }
            }
        }
    }

    /// Drains pending actions from `backend`, applies them to `VoxidApp`, and pushes the updated snapshot (ADR 0164, ADR 0174, ADR 0185).
    pub fn poll_tray_backend<B: crate::tray::TrayBackend + ?Sized>(
        &mut self,
        backend: &mut B,
    ) -> Vec<crate::tray::TrayDispatchOutcome> {
        let mut outcomes = Vec::new();
        while let Some(action) = backend.try_recv_action() {
            outcomes.push(self.dispatch_tray_action(action));
        }
        let _ = self.poll_daemon_restart();
        if !self.window_visible {
            let now_ms = self.now_ms();
            let should_poll = self.last_hidden_status_poll_ms.is_none_or(|last| {
                now_ms.saturating_sub(last) >= TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS
            });
            if should_poll {
                self.last_hidden_status_poll_ms = Some(now_ms);
                if let Some(bridge) = &mut self.bridge
                    && let Some(status) = bridge.refresh_tray_status_lightweight()
                {
                    self.state.audio_status = status;
                }
            }
        }
        backend.apply_snapshot(&self.tray_menu_snapshot());
        outcomes
    }

    /// Pushes the current [`crate::tray::TrayMenuSnapshot`] to `backend` without draining actions (ADR 0164).
    pub fn sync_tray_backend<B: crate::tray::TrayBackend + ?Sized>(&self, backend: &mut B) {
        backend.apply_snapshot(&self.tray_menu_snapshot());
    }

    fn apply_howling_protection_mode(&mut self) {
        let next = self.desired_config.howling_guard.mode.next();
        self.commit_config_live(
            crate::state_actions::StateAction::SetHowlingProtectionMode { mode: next },
        );
    }

    fn apply_reset_howling_guard(&mut self) {
        self.state.audio_status.howling_tripped = false;
        self.state.audio_status.current_attenuation_db = 0.0;
        if let Some(bridge) = &mut self.bridge {
            let _ = bridge.reset_howling_guard();
        }
    }

    pub fn apply_channel_enabled(&mut self, cid: ChannelId, enabled: bool) {
        if cid.0 >= crate::bridge::OUTPUT_CHANNEL_ID_OFFSET {
            if let Some(id) = self.output_id_for_channel(cid) {
                self.commit_config_live(crate::state_actions::StateAction::SetBusEnabled {
                    id,
                    enabled,
                });
            }
        } else if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputEnabled {
                id,
                enabled,
            });
        }
    }

    fn apply_channel_solo(&mut self, cid: ChannelId, solo: bool) {
        if let Some(id) = self.input_id_for_channel(cid) {
            let solo_mode = if solo {
                voxid::config::InputSoloMode::Afl
            } else {
                voxid::config::InputSoloMode::Off
            };
            self.commit_config_live(crate::state_actions::StateAction::SetInputSolo {
                id,
                solo: solo_mode,
            });
        }
    }

    pub fn apply_channel_gain_db(&mut self, cid: ChannelId, gain_db: f32) {
        self.apply_channel_gain_db_internal(cid, gain_db, false);
    }

    pub fn apply_channel_gain_db_with_undo(&mut self, cid: ChannelId, gain_db: f32) {
        self.apply_channel_gain_db_internal(cid, gain_db, true);
    }

    fn apply_channel_gain_db_internal(&mut self, cid: ChannelId, gain_db: f32, record_undo: bool) {
        if cid.0 >= crate::bridge::OUTPUT_CHANNEL_ID_OFFSET {
            if let Some(id) = self.output_id_for_channel(cid) {
                self.commit_config_with_action(
                    crate::state_actions::StateAction::SetBusGainDb { id, gain_db },
                    record_undo,
                );
            }
        } else if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_with_action(
                crate::state_actions::StateAction::SetInputGainDb { id, gain_db },
                record_undo,
            );
        }
    }

    fn apply_channel_pan(&mut self, cid: ChannelId, pan: f32) {
        if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputPan { id, pan });
        }
    }

    fn apply_channel_delay_ms(&mut self, cid: ChannelId, delay_ms: f32) {
        if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputDelayMs {
                id,
                delay_ms,
            });
        }
    }

    fn apply_channel_phase_inverted(&mut self, cid: ChannelId, phase_inverted: bool) {
        if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputPhaseInvert {
                id,
                phase_invert: phase_inverted,
            });
        }
    }

    fn apply_channel_conversion_bypass(&mut self, cid: ChannelId, bypass: bool) {
        if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputBypass {
                id,
                bypass,
            });
        }
    }

    pub(crate) fn apply_channel_mode(&mut self, cid: ChannelId, mode: InputChannelMode) {
        if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputChannelMode {
                id,
                channel_mode: mode,
            });
        }
    }

    pub(crate) fn render_input_channel_mode_row(
        &self,
        cid: ChannelId,
        current_mode: InputChannelMode,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let buttons = [
            (InputChannelMode::Stereo, "Stereo", "stereo"),
            (InputChannelMode::MonoL, "Mono L", "monol"),
            (InputChannelMode::MonoR, "Mono R", "monor"),
            (InputChannelMode::MonoSum, "Mono Sum", "monosum"),
        ]
        .into_iter()
        .map(|(mode, label, suffix)| {
            let btn_id = format!("{id_prefix}{suffix}");
            let dbg_id = btn_id.clone();
            pill_button(btn_id, label, current_mode == mode)
                .debug_selector(move || dbg_id.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.apply_channel_mode(cid, mode);
                    cx.notify();
                }))
        });

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("Input Mode"),
            )
            .child(div().flex().flex_wrap().gap_1().children(buttons))
    }

    fn apply_output_monitor(&mut self, cid: ChannelId, monitor: bool) {
        if let Some(id) = self.output_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetBusMonitor {
                id,
                monitor,
            });
        }
    }

    pub fn channel_ducking_rules(&self, cid: ChannelId) -> Vec<SidechainDuckingConfig> {
        self.bridge
            .as_ref()
            .map_or_else(Vec::new, |b| b.ducking_rules_for_channel(cid))
    }

    pub fn add_ducking_rule_for_channel(&mut self, cid: ChannelId) {
        let res = {
            let Some(bridge) = &mut self.bridge else {
                return;
            };
            let Some(target_id) = bridge.channel_ducking_target(cid) else {
                return;
            };
            let triggers = bridge.eligible_ducking_triggers(cid);
            let Some((trigger_id, _)) = triggers.first() else {
                return;
            };
            let rule_id = bridge.next_unique_ducking_id("duck");
            let rule = SidechainDuckingConfig::new(rule_id, trigger_id.clone(), target_id);
            bridge.add_ducking_rule(rule)
        };
        match res {
            Ok(()) => {
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub fn toggle_ducking_rule_enabled(&mut self, rule_id: &str, enabled: bool) {
        let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.set_ducking_rule_enabled(rule_id, enabled))
        else {
            return;
        };
        match res {
            Ok(()) => {
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub fn cycle_ducking_trigger(&mut self, cid: ChannelId, rule_id: &str) {
        let res = {
            let Some(bridge) = &mut self.bridge else {
                return;
            };
            let triggers = bridge.eligible_ducking_triggers(cid);
            if triggers.is_empty() {
                return;
            }
            let current = bridge
                .ducking_rules()
                .iter()
                .find(|r| r.id == rule_id)
                .map(|r| r.trigger_source_id.as_str());
            let next_idx = current
                .and_then(|cur| triggers.iter().position(|(id, _)| id == cur))
                .map_or(0, |i| (i + 1) % triggers.len());
            let next_trigger = triggers[next_idx].0.clone();
            bridge.update_ducking_rule(
                rule_id,
                DuckingRuleUpdate {
                    trigger_source_id: Some(next_trigger),
                    ..Default::default()
                },
            )
        };
        match res {
            Ok(()) => {
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub fn update_ducking_rule_param(&mut self, rule_id: &str, update: DuckingRuleUpdate) {
        let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.update_ducking_rule(rule_id, update))
        else {
            return;
        };
        match res {
            Ok(()) => {
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub fn remove_ducking_rule(&mut self, rule_id: &str) {
        let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.remove_ducking_rule(rule_id))
        else {
            return;
        };
        match res {
            Ok(()) => {
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub fn toggle_channel_ducking_strip(&mut self, cid: ChannelId) {
        let rules = self.channel_ducking_rules(cid);
        if rules.is_empty() {
            self.add_ducking_rule_for_channel(cid);
        } else {
            let any_enabled = rules.iter().any(|r| r.enabled);
            for rule in rules {
                self.toggle_ducking_rule_enabled(&rule.id, !any_enabled);
            }
        }
    }

    pub fn apply_group_enabled(&mut self, gid: GroupId, enabled: bool) {
        if let Some(id) = self.group_id_for_ui(gid) {
            self.commit_config_live(crate::state_actions::StateAction::SetGroupEnabled {
                id,
                enabled,
            });
        }
    }

    pub fn apply_group_solo(&mut self, gid: GroupId, solo: bool) {
        if let Some(id) = self.group_id_for_ui(gid) {
            self.commit_config_live(crate::state_actions::StateAction::SetGroupSolo { id, solo });
        }
    }

    pub fn apply_group_monitor(&mut self, gid: GroupId, monitor: bool) {
        if let Some(id) = self.group_id_for_ui(gid) {
            self.commit_config_live(crate::state_actions::StateAction::SetGroupMonitor {
                id,
                monitor,
            });
        }
    }

    pub fn apply_group_gain_db(&mut self, gid: GroupId, gain_db: f32) {
        if let Some(id) = self.group_id_for_ui(gid) {
            self.commit_config_live(crate::state_actions::StateAction::SetGroupGainDb {
                id,
                gain_db,
            });
        }
    }

    /// Returns `true` when an asynchronous buffer size switch is in progress (ADR 0087).
    #[must_use]
    pub fn is_buffer_switch_in_progress(&self) -> bool {
        self.buffer_switch_op_id.is_some()
            || self
                .bridge
                .as_ref()
                .is_some_and(GuiEngineBridge::has_pending_buffer_switch)
    }

    /// Returns the buffer frame count that should appear active in `waveform_toolbar` (ADR 0119).
    pub(crate) fn active_buffer_preset_frames(&self) -> u32 {
        self.buffer_switch_target_frames
            .or_else(|| self.bridge.as_ref().map(|b| b.config().audio.buffer_frames))
            .unwrap_or(self.state.audio_status.block_size_frames)
    }

    /// Switches `audio.buffer_frames` asynchronously via [`GuiEngineBridge::begin_buffer_frames_switch`]
    /// (or synchronously when `sync_buffer_switch` is enabled) (ADR 0087).
    pub fn apply_buffer_frames(&mut self, buffer_frames: u32) {
        if self.is_buffer_switch_in_progress() || self.bridge.is_none() {
            return;
        }
        if !voxid::config::AudioSettings::is_valid_buffer_frames(buffer_frames) {
            self.last_error = Some(format!(
                "invalid audio.buffer_frames {buffer_frames} (expected power of two in {}..={})",
                voxid::config::MIN_BUFFER_FRAMES,
                voxid::config::MAX_BUFFER_FRAMES
            ));
            return;
        }
        if let Some(bridge) = self.bridge.as_ref() {
            let mut candidate = bridge.config().clone();
            candidate.audio.buffer_frames = buffer_frames;
            if let Err(err) = candidate.validate() {
                self.last_error = Some(err.to_string());
                return;
            }
            if bridge.config().audio.buffer_frames == buffer_frames
                && self.state.audio_status.block_size_frames == buffer_frames
            {
                return;
            }
        }

        if self.sync_buffer_switch {
            if let Some(res) = self
                .bridge
                .as_mut()
                .map(|bridge| bridge.set_buffer_frames(buffer_frames))
            {
                match res {
                    Ok(status) => {
                        self.state.audio_status = status;
                        self.sync_desired_from_bridge();
                        self.last_error = None;
                    }
                    Err(err) => {
                        self.sync_desired_from_bridge();
                        self.last_error = Some(err.to_string());
                    }
                }
            }
            return;
        }

        let now_ms = self.now_ms();
        let begin_res = self
            .bridge
            .as_mut()
            .expect("bridge checked above")
            .begin_buffer_frames_switch(buffer_frames);
        match begin_res {
            Ok(true) => {
                let op_id = self.state.loading_tracker.start(
                    format!("Switching buffer to {buffer_frames}"),
                    now_ms,
                    false,
                );
                self.buffer_switch_op_id = Some(op_id);
                self.buffer_switch_target_frames = Some(buffer_frames);
            }
            Ok(false) => {
                if let Some(bridge) = &self.bridge {
                    self.state.audio_status = bridge.status();
                }
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    /// Polls an in-flight asynchronous buffer size switch and applies its outcome (ADR 0087).
    pub(crate) fn poll_buffer_switch(&mut self) -> bool {
        let Some(bridge) = &mut self.bridge else {
            if let Some(op_id) = self.buffer_switch_op_id.take() {
                self.state.loading_tracker.finish(op_id);
                self.buffer_switch_target_frames = None;
                return true;
            }
            return false;
        };

        match bridge.poll_buffer_frames_switch() {
            None => {
                if let Some(op_id) = self.buffer_switch_op_id.take() {
                    self.state.loading_tracker.finish(op_id);
                    self.buffer_switch_target_frames = None;
                    if matches!(
                        self.degraded_diagnosis_modal.active_action,
                        Some(DegradedAction::SwitchToSafeBuffer { .. })
                    ) {
                        self.degraded_diagnosis_modal.active_action = None;
                    }
                    return true;
                }
                false
            }
            Some(crate::bridge::BufferSwitchPoll::Pending) => false,
            Some(crate::bridge::BufferSwitchPoll::Completed(status)) => {
                if let Some(op_id) = self.buffer_switch_op_id.take() {
                    self.state.loading_tracker.finish(op_id);
                }
                self.buffer_switch_target_frames = None;
                self.state.audio_status = status;
                self.sync_desired_from_bridge();
                self.last_error = None;
                self.drain_bridge_warnings();
                if matches!(
                    self.degraded_diagnosis_modal.active_action,
                    Some(DegradedAction::SwitchToSafeBuffer { .. })
                ) {
                    self.finalize_degraded_recovery_action(
                        "Switched buffer size to 512 frames.",
                        "Switched buffer size, but audio status is still degraded",
                    );
                }
                true
            }
            Some(crate::bridge::BufferSwitchPoll::FailedRecovered { status, error }) => {
                if let Some(op_id) = self.buffer_switch_op_id.take() {
                    self.state.loading_tracker.finish(op_id);
                }
                self.buffer_switch_target_frames = None;
                self.state.audio_status = status;
                self.sync_desired_from_bridge();
                self.last_error = Some(error.clone());
                if matches!(
                    self.degraded_diagnosis_modal.active_action,
                    Some(DegradedAction::SwitchToSafeBuffer { .. })
                ) {
                    self.degraded_diagnosis_modal.active_action = None;
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed { message: error });
                }
                true
            }
            Some(crate::bridge::BufferSwitchPoll::Disconnected(error)) => {
                if let Some(op_id) = self.buffer_switch_op_id.take() {
                    self.state.loading_tracker.finish(op_id);
                }
                self.buffer_switch_target_frames = None;
                self.state.audio_status = bridge.status();
                self.last_error = Some(error.clone());
                if matches!(
                    self.degraded_diagnosis_modal.active_action,
                    Some(DegradedAction::SwitchToSafeBuffer { .. })
                ) {
                    self.degraded_diagnosis_modal.active_action = None;
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed { message: error });
                }
                true
            }
        }
    }

    /// Enables or disables synchronous buffer switch fallback for tests (ADR 0087).
    pub fn set_sync_buffer_switch_for_test(&mut self, enabled: bool) {
        self.sync_buffer_switch = enabled;
    }

    /// Injects a test receiver for an in-flight asynchronous buffer size switch (ADR 0087).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn inject_buffer_switch_rx_for_test(
        &mut self,
        target_frames: u32,
        rx: std::sync::mpsc::Receiver<crate::bridge::BufferSwitchOutcome>,
    ) {
        let now_ms = self.now_ms();
        if let Some(op_id) = self.buffer_switch_op_id.take() {
            self.state.loading_tracker.finish(op_id);
        }
        let op_id = self.state.loading_tracker.start(
            format!("Switching buffer to {target_frames}"),
            now_ms,
            false,
        );
        self.buffer_switch_op_id = Some(op_id);
        self.buffer_switch_target_frames = Some(target_frames);
        #[cfg(unix)]
        if let Some(bridge) = &mut self.bridge {
            bridge.inject_buffer_switch_rx_for_test(target_frames, rx);
        }
        #[cfg(not(unix))]
        let _ = rx;
    }

    #[must_use]
    pub fn format_recording_elapsed(elapsed_ms: u64) -> String {
        let total_secs = elapsed_ms / 1000;
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{mins:02}:{secs:02}")
    }

    fn push_pending_recorded_path(&mut self, path: PathBuf) {
        if self.pending_recorded_paths.iter().any(|p| p == &path) {
            return;
        }
        if self.pending_recorded_paths.len() >= PENDING_RECORDED_PATHS_LIMIT {
            self.pending_recorded_paths.remove(0);
        }
        self.pending_recorded_paths.push(path);
    }

    fn apply_pending_recorded_paths(pending: &[PathBuf], catalog: &mut AudioAssetCatalog) {
        for path in pending {
            let _ = catalog.upsert_recorded_path(path);
        }
    }

    fn handle_recording_stopped(&mut self, status: AudioEngineStatus) {
        self.state.audio_status = status;
        self.recording_status_notice = None;
        if let Some(path_str) = self.state.audio_status.recording_output_path.as_deref() {
            let path = PathBuf::from(path_str);
            if self.asset_catalog.upsert_recorded_path(&path).is_some() {
                self.push_pending_recorded_path(path);
            }
        }
        self.asset_scan_generation = self.asset_scan_generation.wrapping_add(1);
        #[cfg(not(target_family = "wasm"))]
        {
            self.asset_scan_rx = None;
        }
        if let Some(prev_op) = self.asset_scan_op_id.take() {
            self.state.loading_tracker.finish(prev_op);
        }
        self.start_asset_scan();
        self.sidebar_tab = SidebarTab::Assets;
        self.asset_filter.category = Some(AudioAssetCategory::Recorded);
        self.asset_filter.query.clear();
        self.persist_ui_layout();
    }

    pub fn toggle_recording(&mut self) {
        if cfg!(target_family = "wasm") || self.trial_banner.target == RuntimeTarget::BrowserDemo {
            self.recording_status_notice =
                Some("ローカル WAV 録音はブラウザ試用モードでは利用できません".to_string());
            return;
        }
        let Some(bridge) = &mut self.bridge else {
            self.recording_status_notice = Some("audio bridge is unavailable".to_string());
            return;
        };
        if self.state.audio_status.recording_active {
            match bridge.stop_recording() {
                Ok(status) => {
                    self.handle_recording_stopped(status);
                }
                Err(err) => {
                    self.recording_status_notice = Some(err.to_string());
                }
            }
        } else {
            match bridge.start_recording() {
                Ok(status) => {
                    self.state.audio_status = status;
                    self.recording_status_notice = None;
                }
                Err(err) => {
                    self.recording_status_notice = Some(err.to_string());
                }
            }
        }
    }

    pub fn open_settings_panel(&mut self) {
        if !self.show_settings_panel {
            self.toggle_settings_panel();
        }
    }

    fn current_recording_target(&self) -> RecordingTarget {
        self.bridge
            .as_ref()
            .map(|b| resolve_effective_recording_target(b.config()).0)
            .unwrap_or_else(|| self.recording_target_draft.clone())
    }

    pub fn toggle_settings_panel(&mut self) {
        self.show_settings_panel = !self.show_settings_panel;
        if self.show_settings_panel {
            if let Some(bridge) = &self.bridge {
                self.recording_dir_input = bridge
                    .config()
                    .recording
                    .output_dir
                    .clone()
                    .unwrap_or_default();
                self.recording_target_draft = resolve_effective_recording_target(bridge.config()).0;
                self.sync_obs_drafts_from_bridge();
            }
            self.recording_settings_error = None;
            self.asset_dir_input.clear();
            self.asset_settings_error = None;
            self.obs_settings_error = None;
        } else if matches!(
            self.active_asset_text_field,
            Some(
                AssetTextField::RecordingOutputDir
                    | AssetTextField::AssetLoadDir
                    | AssetTextField::ObsUrl
                    | AssetTextField::ObsPasswordEnv
                    | AssetTextField::ObsPassword
                    | AssetTextField::ObsCrossfadeMs
                    | AssetTextField::ObsFallbackSnapshot
                    | AssetTextField::ObsBindingScene
                    | AssetTextField::ObsBindingSnapshot
                    | AssetTextField::ObsBindingProfile
            )
        ) {
            self.active_asset_text_field = None;
        }
    }

    pub fn set_settings_tab(&mut self, tab: SettingsTab) {
        if self.active_settings_tab != tab
            && matches!(
                self.active_asset_text_field,
                Some(
                    AssetTextField::RecordingOutputDir
                        | AssetTextField::AssetLoadDir
                        | AssetTextField::ObsUrl
                        | AssetTextField::ObsPasswordEnv
                        | AssetTextField::ObsPassword
                        | AssetTextField::ObsCrossfadeMs
                        | AssetTextField::ObsFallbackSnapshot
                        | AssetTextField::ObsBindingScene
                        | AssetTextField::ObsBindingSnapshot
                        | AssetTextField::ObsBindingProfile
                )
            )
        {
            self.active_asset_text_field = None;
        }
        if tab == SettingsTab::Obs {
            self.sync_obs_drafts_from_bridge();
        } else if tab == SettingsTab::Driver {
            self.refresh_preflight();
        }
        self.active_settings_tab = tab;
    }

    pub fn sync_obs_drafts_from_bridge(&mut self) {
        if let Some(bridge) = &self.bridge {
            let obs = &bridge.config().obs_websocket;
            self.obs_url_input = obs.url.clone();
            self.obs_password_env_input = obs.password_env.clone().unwrap_or_default();
            self.obs_password_input = obs.password.clone().unwrap_or_default();
            self.obs_crossfade_ms_input = format!("{:.1}", obs.crossfade_ms);
            self.obs_fallback_snapshot_input = obs.fallback_snapshot.clone().unwrap_or_default();
        }
    }

    /// Returns bullets masking the inline password draft so plaintext never renders in GUI.
    #[must_use]
    pub fn obs_password_display_masked(&self) -> String {
        if self.obs_password_input.is_empty() {
            String::new()
        } else {
            "•".repeat(self.obs_password_input.chars().count().min(32))
        }
    }

    /// Returns `true` when the drafted OBS WebSocket URL targets a non-loopback host.
    #[must_use]
    pub fn obs_url_is_non_loopback(&self) -> bool {
        voxid::config::parse_obs_ws_url(&self.obs_url_input).is_ok_and(|p| !p.is_loopback)
    }

    /// Returns the OBS WebSocket connection lifecycle label reported by the bridge.
    #[must_use]
    pub fn obs_connection_state_label(&self) -> &'static str {
        self.bridge
            .as_ref()
            .map_or("Disabled", |b| b.obs_connection_state_label())
    }

    /// Returns `"set"` / `"unset"` status for `obs_password_env_input` without reading its value into UI.
    #[must_use]
    pub fn obs_password_env_status(&self) -> &'static str {
        let var_name = self.obs_password_env_input.trim();
        if var_name.is_empty() {
            return "not configured";
        }
        match std::env::var_os(var_name) {
            Some(v) if !v.is_empty() => "set",
            _ => "unset",
        }
    }

    pub fn save_obs_settings(&mut self) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        let mut next = bridge.config().obs_websocket.clone();
        next.url = self.obs_url_input.trim().to_string();
        let env_trimmed = self.obs_password_env_input.trim();
        next.password_env = (!env_trimmed.is_empty()).then(|| env_trimmed.to_string());
        next.password =
            (!self.obs_password_input.is_empty()).then(|| self.obs_password_input.clone());
        let crossfade = self
            .obs_crossfade_ms_input
            .trim()
            .parse::<f32>()
            .map_err(|_| "crossfade_ms must be a valid number".to_string())?;
        next.crossfade_ms = crossfade;
        let fb_trimmed = self.obs_fallback_snapshot_input.trim();
        next.fallback_snapshot = (!fb_trimmed.is_empty()).then(|| fb_trimmed.to_string());
        match bridge.update_obs_websocket_config(next) {
            Ok(()) => {
                self.obs_settings_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.obs_settings_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn set_obs_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        let mut next = bridge.config().obs_websocket.clone();
        next.enabled = enabled;
        match bridge.update_obs_websocket_config(next) {
            Ok(()) => {
                self.obs_settings_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.obs_settings_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn set_obs_on_disconnect(
        &mut self,
        policy: voxid::config::ObsDisconnectPolicy,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        let mut next = bridge.config().obs_websocket.clone();
        next.on_disconnect = policy;
        let fb_trimmed = self.obs_fallback_snapshot_input.trim();
        if !fb_trimmed.is_empty() {
            next.fallback_snapshot = Some(fb_trimmed.to_string());
        }
        match bridge.update_obs_websocket_config(next) {
            Ok(()) => {
                self.obs_settings_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.obs_settings_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn add_obs_scene_binding(
        &mut self,
        scene_name: &str,
        snapshot_id: Option<&str>,
        profile_id: Option<&str>,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        let mut next = bridge.config().obs_websocket.clone();
        let binding = voxid::config::ObsSceneBinding {
            scene_name: scene_name.trim().to_string(),
            config_profile_id: None,
            snapshot_id: snapshot_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            profile_id: profile_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
        };
        next.scene_bindings.push(binding);
        match bridge.update_obs_websocket_config(next) {
            Ok(()) => {
                self.obs_binding_scene_input.clear();
                self.obs_binding_snapshot_input.clear();
                self.obs_binding_profile_input.clear();
                self.obs_settings_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.obs_settings_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn remove_obs_scene_binding(&mut self, scene_name: &str) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        let mut next = bridge.config().obs_websocket.clone();
        next.scene_bindings.retain(|b| b.scene_name != scene_name);
        match bridge.update_obs_websocket_config(next) {
            Ok(()) => {
                self.obs_settings_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.obs_settings_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn set_settings_asset_category(&mut self, category: AudioAssetCategory) {
        self.settings_asset_category = category;
        self.asset_settings_error = None;
    }

    pub fn add_asset_load_dir(&mut self, raw_dir: &str) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let next = match voxid::edit::add_asset_dir(
            bridge.config(),
            self.settings_asset_category,
            raw_dir,
        ) {
            Ok(cfg) => cfg,
            Err(err) => {
                self.asset_settings_error = Some(err.to_string());
                return;
            }
        };
        match bridge.save_asset_dirs(next.assets.asset_dirs) {
            Ok(()) => {
                self.asset_dir_input.clear();
                self.asset_settings_error = None;
                if self.active_asset_text_field == Some(AssetTextField::AssetLoadDir) {
                    self.active_asset_text_field = None;
                }
                self.asset_catalog = bridge.scan_audio_assets();
            }
            Err(err) => {
                self.asset_settings_error = Some(err.to_string());
            }
        }
    }

    pub fn remove_asset_load_dir(&mut self, dir: &str) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let next =
            match voxid::edit::remove_asset_dir(bridge.config(), self.settings_asset_category, dir)
            {
                Ok(cfg) => cfg,
                Err(err) => {
                    self.asset_settings_error = Some(err.to_string());
                    return;
                }
            };
        match bridge.save_asset_dirs(next.assets.asset_dirs) {
            Ok(()) => {
                self.asset_settings_error = None;
                self.asset_catalog = bridge.scan_audio_assets();
            }
            Err(err) => {
                self.asset_settings_error = Some(err.to_string());
            }
        }
    }

    /// アセット読み込みフォルダ選択ダイアログが進行中であるとき `true` を返す (ADR 0128)。
    #[must_use]
    pub fn is_asset_folder_picker_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.asset_folder_picker_op_id.is_some() || self.asset_folder_picker_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.asset_folder_picker_op_id.is_some()
        }
    }

    pub fn choose_asset_folder(&mut self) {
        if self.is_asset_folder_picker_in_progress() {
            return;
        }
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Choosing asset folder", now_ms, false);
        self.asset_folder_picker_op_id = Some(op_id);

        #[cfg(not(target_family = "wasm"))]
        {
            let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
            self.asset_folder_picker_rx = Some(rx);
            std::thread::spawn(move || {
                let chosen = pick_directory_via_system_dialog("Select Asset Directory");
                let _ = tx.send(chosen);
            });
        }

        #[cfg(target_family = "wasm")]
        if let Some(op_id) = self.asset_folder_picker_op_id.take() {
            self.state.loading_tracker.finish(op_id);
        }
    }

    pub(crate) fn poll_asset_folder_picker(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.asset_folder_picker_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(chosen) => {
                    self.asset_folder_picker_rx = None;
                    if let Some(op_id) = self.asset_folder_picker_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    if let Some(dir) = chosen {
                        self.add_asset_load_dir(&dir);
                    }
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.asset_folder_picker_rx = None;
                    if let Some(op_id) = self.asset_folder_picker_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    true
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// 録音出力フォルダ選択ダイアログが進行中であるとき `true` を返す。
    #[must_use]
    pub fn is_recording_folder_picker_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.recording_folder_picker_op_id.is_some()
                || self.recording_folder_picker_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.recording_folder_picker_op_id.is_some()
        }
    }

    pub fn choose_recording_folder(&mut self) {
        if self.is_recording_folder_picker_in_progress() {
            return;
        }
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Choosing recording folder", now_ms, false);
        self.recording_folder_picker_op_id = Some(op_id);

        #[cfg(not(target_family = "wasm"))]
        {
            let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
            self.recording_folder_picker_rx = Some(rx);
            std::thread::spawn(move || {
                let chosen = pick_directory_via_system_dialog("Select Recording Output Directory");
                let _ = tx.send(chosen);
            });
        }

        #[cfg(target_family = "wasm")]
        if let Some(op_id) = self.recording_folder_picker_op_id.take() {
            self.state.loading_tracker.finish(op_id);
        }
    }

    pub(crate) fn poll_recording_folder_picker(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.recording_folder_picker_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(chosen) => {
                    self.recording_folder_picker_rx = None;
                    if let Some(op_id) = self.recording_folder_picker_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    if let Some(dir) = chosen {
                        self.recording_dir_input = dir;
                        self.recording_settings_error = None;
                    }
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.recording_folder_picker_rx = None;
                    if let Some(op_id) = self.recording_folder_picker_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    true
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    fn persist_recording_settings(&mut self, output_dir: Option<String>, clear_input: bool) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let effective_target =
            if is_recording_target_active(bridge.config(), &self.recording_target_draft) {
                self.recording_target_draft.clone()
            } else {
                RecordingTarget::MonitorOutput
            };
        self.recording_target_draft = effective_target.clone();
        match bridge.save_recording_settings(output_dir, effective_target) {
            Ok(()) => {
                if clear_input {
                    self.recording_dir_input.clear();
                } else {
                    self.active_asset_text_field = None;
                }
                self.recording_settings_error = None;
                self.asset_catalog = bridge.scan_audio_assets();
            }
            Err(err) => {
                self.recording_settings_error = Some(err.to_string());
            }
        }
    }

    pub fn reset_recording_dir_default(&mut self) {
        self.persist_recording_settings(None, true);
    }

    pub fn save_recording_settings(&mut self) {
        let output_dir = if self.recording_dir_input.is_empty() {
            None
        } else {
            Some(self.recording_dir_input.clone())
        };
        self.persist_recording_settings(output_dir, false);
    }

    fn render_top_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot_label = format!("Snapshot: {}", self.state.active_snapshot.0);
        let profile_label = format!(
            "Profile: {}",
            self.bridge
                .as_ref()
                .and_then(|b| b.active_profile_id())
                .unwrap_or("(none)")
        );
        let config_profile_label = format!("Config: {}", self.config_profile_label());
        let bypass_active = self.state.master_bypass;
        let status = &self.state.audio_status;
        let lm = status.latency_metrics;
        let is_degraded = self.is_top_bar_degraded();
        let (os_mute_label, os_mute_active) = self.os_output_mute_presentation();
        let status_state_label = if !status.running {
            "STOPPED"
        } else if is_degraded {
            "DEGRADED"
        } else {
            "ACTIVE"
        };
        let status_label = crate::cpu_usage::format_audio_status_label(
            status_state_label,
            status,
            self.state.cpu_usage_pct,
        );
        let high_latency_warning = if lm.is_high_output_device_latency(status.sample_rate_hz) {
            let dev_ms = f64::from(lm.device_latency_frames) * 1000.0
                / f64::from(status.sample_rate_hz.max(1));
            Some(format!(
                "High monitor latency: {} frames ({:.1} ms). Switch to a wired output device and match input/output devices to enable FullDuplexCallback.",
                lm.device_latency_frames, dev_ms
            ))
        } else {
            None
        };
        let (right_icon, right_label) =
            right_pane_toggle_presentation(self.state.right_pane_collapsed);

        let is_browser_demo = self.trial_banner.target == RuntimeTarget::BrowserDemo;
        let source_label = match &self.trial_banner.active_source {
            DemoAudioSource::Microphone => "Source: Mic",
            DemoAudioSource::BundledSample { .. } => "Source: Sample",
        };
        let audio_ctx_running = self.trial_banner.audio_context_running;
        let banner_notice = self.trial_banner.banner_notice();

        let guard_label = self.state.howling_mode_label();
        let guard_tripped = self.state.audio_status.howling_tripped;
        let guard_badge = self.state.howling_tripped_badge_label();

        let mut left_controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(render_vox_monogram_icon(24.0))
                    .child(div().text_sm().text_color(rgb(TEXT_PRIMARY)).child("voxid")),
            )
            .child(
                pill_button("snapshot-cycle", snapshot_label, false)
                    .px(px(6.0))
                    .flex_shrink_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_snapshot();
                        cx.notify();
                    })),
            )
            .child(
                pill_button("profile-cycle", profile_label, false)
                    .px(px(6.0))
                    .flex_shrink_0()
                    .debug_selector(|| "profile-cycle".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_profile();
                        cx.notify();
                    })),
            )
            .child(
                pill_button(
                    "config-profile-selector",
                    config_profile_label,
                    self.config_profile_menu_open,
                )
                .px(px(6.0))
                .flex_shrink_0()
                .debug_selector(|| "config-profile-selector".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_config_profile_menu();
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "master-bypass",
                    if bypass_active {
                        "Bypass: ON"
                    } else {
                        "Bypass: OFF"
                    },
                    bypass_active,
                )
                .px(px(6.0))
                .flex_shrink_0()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.apply_master_bypass();
                    cx.notify();
                })),
            )
            .child(
                pill_button("os-output-mute-toggle", os_mute_label, os_mute_active)
                    .px(px(6.0))
                    .flex_shrink_0()
                    .debug_selector(|| "os-output-mute-toggle".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_os_output_mute();
                        cx.notify();
                    })),
            )
            .child(
                pill_button("howling-guard-mode", guard_label, guard_tripped)
                    .px(px(6.0))
                    .flex_shrink_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.apply_howling_protection_mode();
                        cx.notify();
                    })),
            )
            .when_some(guard_badge, |row, badge| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(rgb(BG_CARD))
                        .border_1()
                        .border_color(rgb(ACCENT_RED))
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child(badge),
                )
                .child(
                    pill_button("howling-guard-reset", "Reset", true)
                        .flex_shrink_0()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.apply_reset_howling_guard();
                            cx.notify();
                        })),
                )
            })
            .child(
                pill_button_with_icon(
                    "settings-toggle",
                    render_svg_icon(
                        IconKind::Settings,
                        ICON_SIZE_SM_PX,
                        if self.show_settings_panel {
                            TEXT_ON_ACCENT
                        } else {
                            TEXT_PRIMARY
                        },
                    ),
                    "Settings",
                    self.show_settings_panel,
                )
                .px(px(6.0))
                .flex_shrink_0()
                .debug_selector(|| "settings-toggle".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_settings_panel();
                    cx.notify();
                })),
            )
            .child(
                pill_button_with_icon(
                    "toggle-right-pane",
                    render_svg_icon(right_icon, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                    right_label,
                    false,
                )
                .px(px(6.0))
                .flex_shrink_0()
                .debug_selector(|| "toggle-right-pane".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.toggle_right_pane();
                    this.persist_ui_layout();
                    cx.notify();
                })),
            );

        if is_browser_demo {
            left_controls = left_controls
                .child(
                    div()
                        .flex_shrink_0()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(rgb(BG_CARD))
                        .border_1()
                        .border_color(rgb(ACCENT_AMBER))
                        .text_xs()
                        .text_color(rgb(ACCENT_AMBER))
                        .child("ブラウザ試用モード"),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(banner_notice),
                )
                .child(
                    pill_button("demo-source-toggle", source_label, false)
                        .flex_shrink_0()
                        .on_click(cx.listener(|this, _, _, cx| {
                            let next = match this.trial_banner.active_source {
                                DemoAudioSource::Microphone => DemoAudioSource::BundledSample {
                                    preset_id: DEFAULT_BUNDLED_PRESET_ID.to_string(),
                                },
                                DemoAudioSource::BundledSample { .. } => {
                                    DemoAudioSource::Microphone
                                }
                            };
                            this.trial_banner.set_active_source(next);
                            cx.notify();
                        })),
                )
                .child(
                    pill_button(
                        "demo-audio-toggle",
                        if audio_ctx_running {
                            "Audio Running"
                        } else {
                            "Start Audio"
                        },
                        audio_ctx_running,
                    )
                    .flex_shrink_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        let next = !this.trial_banner.audio_context_running;
                        this.trial_banner.set_audio_context_running(next);
                        cx.notify();
                    })),
                );
        }

        let rec_presentation = recording_toggle_presentation(
            is_browser_demo,
            status.recording_active,
            status.recording_elapsed_ms,
        );
        let target_summary = recording_target_summary(&self.current_recording_target());
        let recording_transport = div()
            .id("recording-transport")
            .debug_selector(|| "recording-transport".to_string())
            .flex_shrink_0()
            .px_2()
            .py(px(3.0))
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_TRACK))
            .flex()
            .items_center()
            .gap_2()
            .child(with_abbreviated_tooltip(
                {
                    let rec_btn = div()
                        .id("recording-toggle")
                        .debug_selector(|| "recording-toggle".to_string())
                        .flex_shrink_0()
                        .min_w(px(WCAG_TARGET_MIN_PX))
                        .min_h(px(PRIMARY_ACTION_MIN_HEIGHT_PX))
                        .px_3()
                        .py(px(5.0))
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(rec_presentation.border_color))
                        .bg(rgb(rec_presentation.bg_color))
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(rec_presentation.text_color))
                        .when_some(rec_presentation.icon, |btn, icon| {
                            btn.child(render_svg_icon(
                                icon,
                                ICON_SIZE_SM_PX,
                                rec_presentation.text_color,
                            ))
                        })
                        .child(rec_presentation.label.clone())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_recording();
                            cx.notify();
                        }));
                    if rec_presentation.style == RecordingToggleStyle::BrowserDemoDisabled {
                        apply_disabled_feedback(rec_btn)
                    } else {
                        let rec_palette = ControlVisualPalette {
                            default: ControlVisualStyle {
                                bg_color: rec_presentation.bg_color,
                                border_color: Some(rec_presentation.border_color),
                                text_color: rec_presentation.text_color,
                            },
                            hover: ControlVisualStyle {
                                bg_color: rec_presentation.hover_bg_color,
                                border_color: Some(rec_presentation.hover_border_color),
                                text_color: rec_presentation.text_color,
                            },
                            active: ControlVisualStyle {
                                bg_color: rec_presentation.active_bg_color,
                                border_color: Some(rec_presentation.active_border_color),
                                text_color: rec_presentation.text_color,
                            },
                            is_disabled: false,
                        };
                        apply_interactive_feedback(rec_btn, rec_palette)
                    }
                },
                "recording-toggle",
                rec_presentation.label,
                cx,
            ))
            .child({
                let link_palette = control_visual_palette(ControlVisualKind::MenuItem);
                apply_interactive_feedback(
                    div()
                        .id("recording-target-link")
                        .debug_selector(|| "recording-target-link".to_string())
                        .px_2()
                        .py(px(4.0))
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(link_palette
                            .default
                            .border_color
                            .unwrap_or(BORDER_SUBTLE)))
                        .bg(rgb(link_palette.default.bg_color))
                        .text_xs()
                        .text_color(rgb(link_palette.default.text_color))
                        .child(target_summary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_settings_panel();
                            cx.notify();
                        })),
                    link_palette,
                )
            })
            .when_some(self.recording_status_notice.clone(), |row, notice| {
                row.child(div().text_xs().text_color(rgb(ACCENT_AMBER)).child(notice))
            })
            .when_some(
                (!self.state.audio_status.recording_active)
                    .then(|| self.state.audio_status.recording_output_path.clone())
                    .flatten(),
                |row, latest_path| {
                    row.child(
                        small_toggle("rec-edit-latest", "Edit Latest", false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.open_foley_editor_for_path(
                                    std::path::Path::new(&latest_path),
                                    None,
                                );
                                cx.notify();
                            }),
                        ),
                    )
                },
            );

        div()
            .id("top-bar")
            .debug_selector(|| "top-bar".to_string())
            .min_h(px(44.0))
            .w_full()
            .px_3()
            .py_1()
            .flex()
            .flex_col()
            .gap_1()
            .bg(rgb(BG_PANEL))
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE))
            .child(
                div()
                    .id("top-bar-controls")
                    .debug_selector(|| "top-bar-controls".to_string())
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(left_controls)
                    .child(recording_transport),
            )
            .child(
                div()
                    .id("top-bar-status-row")
                    .debug_selector(|| "top-bar-status-row".to_string())
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_start()
                    .gap_2()
                    .when_some(self.render_loading_indicator(cx), |row, indicator| {
                        row.child(indicator)
                    })
                    .child({
                        let is_healthy_pill = status.running && !is_degraded;
                        let pill_palette = audio_status_pill_palette(status.running, is_degraded);
                        let (tooltip_title, tooltip_body) = if !status.running {
                            (
                                "Audio Status: Stopped",
                                "Click to inspect status and restart audio I/O.",
                            )
                        } else if is_degraded {
                            (
                                "Audio Status: Degraded",
                                "Click to inspect why audio I/O is degraded and run recovery actions.",
                            )
                        } else {
                            (
                                "Audio Status: Active",
                                "Click to inspect audio I/O mode, driver status, and diagnostic summary.",
                            )
                        };
                        let pill = div()
                            .id("audio-status-label")
                            .debug_selector(|| "audio-status-label".to_string())
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(pill_palette
                                .default
                                .border_color
                                .unwrap_or(if is_healthy_pill {
                                    BORDER_SUBTLE
                                } else {
                                    ACCENT_AMBER
                                })))
                            .bg(rgb(pill_palette.default.bg_color))
                            .text_xs()
                            .text_color(rgb(pill_palette.default.text_color))
                            .child(status_label)
                            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                                let changed = if *hovered {
                                    let pos = window.mouse_position();
                                    let content = Some(crate::tooltip::TooltipContent {
                                        title: tooltip_title.to_string(),
                                        description: tooltip_body.to_string(),
                                    });
                                    this.begin_tooltip_hover(
                                        "audio-status-label",
                                        content,
                                        pos.x.into(),
                                        pos.y.into(),
                                    )
                                } else {
                                    this.end_tooltip_hover("audio-status-label")
                                };
                                if changed {
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(|this, _ev: &ClickEvent, window, cx| {
                                this.open_degraded_diagnosis_modal();
                                window.focus(&this.degraded_diagnosis_focus, cx);
                                cx.notify();
                            }));
                        apply_interactive_feedback(pill, pill_palette)
                    })
                    .when_some(high_latency_warning, |row, warn_msg| {
                        row.child(
                            div()
                                .id("top-bar-high-latency-warning")
                                .debug_selector(|| "top-bar-high-latency-warning".to_string())
                                .text_xs()
                                .text_color(rgb(ACCENT_AMBER))
                                .child(warn_msg),
                        )
                    })
                    .when_some(self.last_error.clone(), |row, err_msg| {
                        row.child(
                            div()
                                .id("top-bar-error-banner")
                                .debug_selector(|| "top-bar-error-banner".to_string())
                                .text_xs()
                                .text_color(rgb(ACCENT_RED))
                                .child(err_msg),
                        )
                    }),
            )
    }

    fn render_sidebar_group_box(
        &self,
        group: &IoGroup,
        channels: &[ChannelMixerState],
        filtered_ids: &[ChannelId],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let gid = group.id;
        let group_dir = group.direction;
        let is_selected = self.state.selected_target == Some(SelectionTarget::Group(gid));
        let mut group_box = div()
            .id(SharedString::from(format!("group-drop-{}", gid.0)))
            .debug_selector(move || format!("group-drop-{}", gid.0))
            .flex()
            .flex_col()
            .gap_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(BG_PANEL))
            .drag_over::<DraggedChannel>(|style, _, _, _| {
                style.border_color(rgb(ACCENT_BLUE)).bg(rgb(0x1e293b))
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedChannel, _, cx| {
                if this
                    .state
                    .channel(dragged.channel_id)
                    .is_some_and(|c| c.direction == group_dir)
                {
                    this.assign_channel_group(dragged.channel_id, Some(gid));
                } else {
                    this.last_error =
                        Some("channel direction does not match target group".to_string());
                }
                cx.notify();
            }));
        if group_dir == IoDirection::Input {
            group_box = group_box
                .drag_over::<DraggedAsset>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_GREEN)).bg(rgb(0x1e3a2f))
                })
                .on_drop(cx.listener(move |this, dragged: &DraggedAsset, _, cx| {
                    let entry = AudioAssetEntry {
                        id: dragged.asset_id.clone(),
                        name: dragged.name.clone(),
                        path: dragged.path.clone(),
                        category: dragged.category,
                        is_manual: false,
                    };
                    this.add_asset_to_input(&entry, Some(gid));
                    cx.notify();
                }));
        }
        group_box = group_box.child(
            div()
                .id(SharedString::from(format!("group-row-{}", gid.0)))
                .flex()
                .items_center()
                .justify_between()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(rgb(if is_selected { 0x263248 } else { BG_CARD }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_target(SelectionTarget::Group(gid));
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            small_icon_toggle(
                                format!("grp-collapse-{}", gid.0),
                                render_chevron_icon(
                                    group.collapsed,
                                    if !group.collapsed {
                                        0xffffff
                                    } else {
                                        TEXT_MUTED
                                    },
                                ),
                                !group.collapsed,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.state.toggle_group_collapsed(gid);
                                    if let Some(collapsed) = this
                                        .state
                                        .groups
                                        .iter()
                                        .find(|g| g.id == gid)
                                        .map(|g| g.collapsed)
                                        && let Some(bridge) = &mut this.bridge
                                    {
                                        let _ = bridge.set_group_collapsed(gid, collapsed);
                                        this.sync_desired_from_bridge();
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            if let Some(rename) = self
                                .inline_rename
                                .as_ref()
                                .filter(|r| r.target == SelectionTarget::Group(gid))
                            {
                                self.render_inline_rename_row_with_prefix("sb", rename, cx)
                                    .into_any_element()
                            } else {
                                let grp_name_id = format!("grp-name-{}", gid.0);
                                with_truncated_tooltip(
                                    div()
                                        .id(SharedString::from(grp_name_id.clone()))
                                        .debug_selector(move || format!("grp-name-{}", gid.0))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_xs()
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, window, cx| {
                                                if event.click_count() >= 2 {
                                                    this.begin_inline_rename(
                                                        SelectionTarget::Group(gid),
                                                        window,
                                                        cx,
                                                    );
                                                } else {
                                                    this.select_target(SelectionTarget::Group(gid));
                                                }
                                                cx.notify();
                                            },
                                        ))
                                        .child(div().truncate().child(group.name.clone())),
                                    grp_name_id,
                                    group.name.clone(),
                                    12.0,
                                    Rc::clone(&self.tooltip_text_bounds_map),
                                    cx,
                                )
                                .into_any_element()
                            },
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(with_abbreviated_tooltip(
                            on_off_toggle(format!("grp-en-{}", gid.0), group.enabled).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let cur = this.state.group(gid).is_some_and(|g| g.enabled);
                                    this.apply_group_enabled(gid, !cur);
                                    cx.notify();
                                }),
                            ),
                            format!("grp-en-{}", gid.0),
                            on_off_toggle_label(group.enabled),
                            cx,
                        ))
                        .child(match group_dir {
                            IoDirection::Input => with_abbreviated_tooltip(
                                small_toggle(format!("grp-solo-{}", gid.0), "S", group.solo)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let cur = this.state.group(gid).is_some_and(|g| g.solo);
                                        this.apply_group_solo(gid, !cur);
                                        cx.notify();
                                    })),
                                format!("grp-solo-{}", gid.0),
                                "S",
                                cx,
                            ),
                            IoDirection::Output => with_abbreviated_tooltip(
                                small_toggle(format!("grp-mon-{}", gid.0), "MON", group.monitor)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let cur = this.state.group(gid).is_some_and(|g| g.monitor);
                                        this.apply_group_monitor(gid, !cur);
                                        cx.notify();
                                    })),
                                format!("grp-mon-{}", gid.0),
                                "MON",
                                cx,
                            ),
                        })
                        .child(with_abbreviated_tooltip(
                            small_icon_toggle(
                                format!("grp-del-{}", gid.0),
                                render_close_icon(TEXT_MUTED),
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.request_delete_group_consent(gid);
                                    cx.notify();
                                },
                            )),
                            format!("grp-del-{}", gid.0),
                            "Del",
                            cx,
                        )),
                ),
        );

        if !group.collapsed {
            for ch in channels
                .iter()
                .filter(|c| c.group_id == Some(gid) && filtered_ids.contains(&c.id))
            {
                group_box = group_box.child(self.render_channel_row(ch, true, cx));
            }
        }
        group_box.into_any_element()
    }

    fn render_sidebar_channel_section(
        &self,
        direction: IoDirection,
        groups: &[IoGroup],
        channels: &[ChannelMixerState],
        filtered_ids: &[ChannelId],
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let (top_zone_id, unassigned_zone_id, mismatch_err, unassigned_placeholder) =
            match direction {
                IoDirection::Input => (
                    "input-top-drop-zone",
                    "unassigned-drop-zone",
                    "cannot drop output channel into input drop zone",
                    "Drop input here to unassign",
                ),
                IoDirection::Output => (
                    "output-top-drop-zone",
                    "output-unassigned-drop-zone",
                    "cannot drop input channel into output drop zone",
                    "Drop output here to unassign",
                ),
            };

        let mut elements: Vec<gpui::AnyElement> = Vec::new();

        // Dedicated top drop zone for moving any channel in this direction to display index 0 (and unassigning).
        elements.push(
            div()
                .id(top_zone_id)
                .debug_selector(move || top_zone_id.to_string())
                .h(px(20.0))
                .min_h(px(20.0))
                .px_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(BG_PANEL))
                .flex()
                .items_center()
                .drag_over::<DraggedChannel>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_BLUE)).bg(rgb(0x1e293b))
                })
                .on_drop(cx.listener(move |this, dragged: &DraggedChannel, _, cx| {
                    if this
                        .state
                        .channel(dragged.channel_id)
                        .is_some_and(|c| c.direction == direction)
                    {
                        this.reorder_channel(dragged.channel_id, ReorderPlacement::Top, Some(None));
                    } else {
                        this.last_error = Some(mismatch_err.to_string());
                    }
                    cx.notify();
                }))
                .into_any_element(),
        );

        // Render channels in `channels` (`effective_input_order` / `effective_output_order`) order:
        // ungrouped channels appearing before the last grouped channel are placed inline above
        // the groups; each group box is rendered once when its first member appears;
        // remaining/empty groups are rendered before the unassigned drop zone.
        let dir_groups: Vec<&IoGroup> =
            groups.iter().filter(|g| g.direction == direction).collect();
        let dir_channels: Vec<&ChannelMixerState> = channels
            .iter()
            .filter(|c| c.direction == direction)
            .collect();
        let last_grouped_pos = dir_channels.iter().rposition(|c| {
            c.group_id
                .is_some_and(|gid| dir_groups.iter().any(|g| g.id == gid))
        });
        let mut rendered_groups: std::collections::HashSet<GroupId> =
            std::collections::HashSet::with_capacity(dir_groups.len());
        let mut bottom_ungrouped: Vec<&ChannelMixerState> = Vec::new();

        for (pos, ch) in dir_channels.iter().enumerate() {
            if let Some(gid) = ch.group_id {
                if !rendered_groups.contains(&gid)
                    && let Some(group) = dir_groups.iter().find(|g| g.id == gid)
                {
                    rendered_groups.insert(gid);
                    elements.push(self.render_sidebar_group_box(group, channels, filtered_ids, cx));
                }
            } else if filtered_ids.contains(&ch.id) {
                if last_grouped_pos.is_some_and(|last| pos < last) {
                    elements.push(self.render_channel_row(ch, false, cx).into_any_element());
                } else {
                    bottom_ungrouped.push(ch);
                }
            }
        }

        for group in &dir_groups {
            if !rendered_groups.contains(&group.id) {
                rendered_groups.insert(group.id);
                elements.push(self.render_sidebar_group_box(group, channels, filtered_ids, cx));
            }
        }

        // Bottom ungrouped drop zone (unassigns from group and moves to bottom).
        let mut unassigned_zone = div()
            .id(unassigned_zone_id)
            .debug_selector(move || unassigned_zone_id.to_string())
            .flex()
            .flex_col()
            .gap_1()
            .min_h(px(26.0))
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(BG_PANEL))
            .drag_over::<DraggedChannel>(|style, _, _, _| {
                style.border_color(rgb(ACCENT_BLUE)).bg(rgb(0x1e293b))
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedChannel, _, cx| {
                if this
                    .state
                    .channel(dragged.channel_id)
                    .is_some_and(|c| c.direction == direction)
                {
                    this.reorder_channel(dragged.channel_id, ReorderPlacement::Bottom, Some(None));
                } else {
                    this.last_error = Some(mismatch_err.to_string());
                }
                cx.notify();
            }));
        if direction == IoDirection::Input {
            unassigned_zone = unassigned_zone
                .drag_over::<DraggedAsset>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_GREEN)).bg(rgb(0x1e3a2f))
                })
                .on_drop(cx.listener(|this, dragged: &DraggedAsset, _, cx| {
                    let entry = AudioAssetEntry {
                        id: dragged.asset_id.clone(),
                        name: dragged.name.clone(),
                        path: dragged.path.clone(),
                        category: dragged.category,
                        is_manual: false,
                    };
                    this.add_asset_to_input(&entry, None);
                    cx.notify();
                }));
        }
        if bottom_ungrouped.is_empty() && !dir_groups.is_empty() {
            unassigned_zone = unassigned_zone.child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(unassigned_placeholder),
            );
        } else {
            for ch in bottom_ungrouped {
                unassigned_zone = unassigned_zone.child(self.render_channel_row(ch, false, cx));
            }
        }
        elements.push(unassigned_zone.into_any_element());
        elements
    }

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_devices_tab = self.sidebar_tab == SidebarTab::Devices;
        let enabled_only = self.state.sidebar_filter.enabled_only;
        let query = if is_devices_tab {
            self.state.sidebar_filter.query.clone()
        } else {
            String::new()
        };

        let tab_bar = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                pill_button(
                    "sidebar-tab-devices",
                    "Devices",
                    self.sidebar_tab == SidebarTab::Devices,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar_tab = SidebarTab::Devices;
                    this.persist_ui_layout();
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "sidebar-tab-assets",
                    "Assets",
                    self.sidebar_tab == SidebarTab::Assets,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar_tab = SidebarTab::Assets;
                    this.start_asset_scan();
                    this.persist_ui_layout();
                    cx.notify();
                })),
            );

        let (header, scroll_content) = if is_devices_tab {
            let filtered_ids: Vec<ChannelId> = self
                .state
                .filtered_channels()
                .iter()
                .map(|c| c.id)
                .collect();
            let groups = self.state.groups.clone();
            let channels = self.state.channels.clone();
            let monitor_name = self
                .monitor_devices
                .get(self.selected_monitor_device_idx)
                .cloned()
                .unwrap_or_else(|| "None".to_string());

            self.channel_row_bounds.borrow_mut().clear();
            let mut list = div().flex().flex_col().gap_1().p_2();
            if !self.preflight_report.warnings.is_empty() || self.preflight_status_message.is_some()
            {
                list = list.child(self.render_preflight_banner(cx));
            }
            if let Some(picker) = self.active_picker {
                list = list.child(self.render_picker_panel(picker, cx));
            }
            let sidebar_empty = self.state.sidebar_empty_state();
            match sidebar_empty {
                SidebarEmptyState::NoDevicesConfigured => {
                    list = list.child(
                        empty_state_card(
                            "No devices configured",
                            "Add an input source or output target to start routing audio.",
                        )
                        .child(self.render_io_picker_buttons("sidebar-empty", cx)),
                    );
                }
                SidebarEmptyState::NoFilterMatches {
                    has_query,
                    enabled_only,
                } => {
                    let desc = match (has_query, enabled_only) {
                        (true, true) => "No enabled devices match the current search query.",
                        (true, false) => "No devices match the current search query.",
                        (false, true) => {
                            "No enabled devices found. Disable 'Enabled Only' or enable a device."
                        }
                        (false, false) => "No devices match the current filter.",
                    };
                    list = list.child(empty_state_card("No matching devices", desc).child(
                        pill_button("sidebar-clear-filter", "Clear Filter", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.state.clear_sidebar_filter();
                                cx.notify();
                            }),
                        ),
                    ));
                }
                SidebarEmptyState::None => {
                    list = list.children(self.render_sidebar_channel_section(
                        IoDirection::Input,
                        &groups,
                        &channels,
                        &filtered_ids,
                        cx,
                    ));
                }
            }

            // Output monitor device selector & output channels
            let native_only_disabled = self.trial_banner.is_native_only_disabled();
            let monitor_control = if native_only_disabled {
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(self.trial_banner.native_only_label())
                    .into_any_element()
            } else {
                pill_button(
                    "monitor-dev",
                    monitor_name,
                    self.active_picker == Some(PickerKind::MonitorDevice),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_picker(PickerKind::MonitorDevice);
                    if this.active_picker.is_some() {
                        window.focus(&this.picker_focus, cx);
                    }
                    cx.notify();
                }))
                .into_any_element()
            };

            list = list.child(
                div()
                    .id("virtual-outputs-header")
                    .debug_selector(|| "virtual-outputs-header".to_string())
                    .mt_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Virtual Outputs"),
                    )
                    .child(
                        pill_button_with_icon(
                            "add-out-grp",
                            render_svg_icon(IconKind::Plus, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            "Out Group",
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.add_new_output_group();
                            cx.notify();
                        })),
                    ),
            );

            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Monitor Out:"),
                    )
                    .child(monitor_control),
            );

            list = list.children(self.render_sidebar_channel_section(
                IoDirection::Output,
                &groups,
                &channels,
                &filtered_ids,
                cx,
            ));

            let mut header_col = div()
                .p_2()
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap_2()
                .child(tab_bar);
            if !query.is_empty() || enabled_only {
                let filter_label = match (query.is_empty(), enabled_only) {
                    (false, true) => format!("Filter: {query} (enabled only)"),
                    (false, false) => format!("Filter: {query}"),
                    (true, true) => "Filter: (enabled only)".to_string(),
                    (true, false) => unreachable!(),
                };
                header_col = header_col.child(
                    div().flex().items_center().justify_between().gap_1().child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(filter_label),
                    ),
                );
            }
            let header = header_col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        pill_button_with_icon(
                            "add-in",
                            render_svg_icon(
                                IconKind::Plus,
                                ICON_SIZE_SM_PX,
                                if self.active_picker == Some(PickerKind::InputSource) {
                                    TEXT_ON_ACCENT
                                } else {
                                    TEXT_PRIMARY
                                },
                            ),
                            "Input",
                            self.active_picker == Some(PickerKind::InputSource),
                        )
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_picker(PickerKind::InputSource);
                            if this.active_picker.is_some() {
                                window.focus(&this.picker_focus, cx);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        pill_button_with_icon(
                            "add-out",
                            render_svg_icon(
                                IconKind::Plus,
                                ICON_SIZE_SM_PX,
                                if self.active_picker == Some(PickerKind::OutputTarget) {
                                    TEXT_ON_ACCENT
                                } else {
                                    TEXT_PRIMARY
                                },
                            ),
                            "Output",
                            self.active_picker == Some(PickerKind::OutputTarget),
                        )
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_picker(PickerKind::OutputTarget);
                            if this.active_picker.is_some() {
                                window.focus(&this.picker_focus, cx);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        pill_button_with_icon(
                            "add-grp",
                            render_svg_icon(IconKind::Plus, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            "Group",
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.add_new_group();
                            cx.notify();
                        })),
                    ),
            );
            (header, list.into_any_element())
        } else {
            let header = div()
                .p_2()
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap_2()
                .child(tab_bar);
            (
                header,
                self.render_assets_sidebar_tab(cx).into_any_element(),
            )
        };

        div()
            .w(px(330.0))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(BG_PANEL))
            .border_r_1()
            .border_color(rgb(BORDER_SUBTLE))
            .child(header)
            .child(
                div()
                    .id("sidebar-body")
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(bounds_tracker(Rc::clone(&self.sidebar_body_bounds)))
                    .child(
                        div()
                            .id("sidebar-scroll")
                            .debug_selector(|| "sidebar-scroll".to_string())
                            .track_scroll(&self.sidebar_scroll_handle)
                            .flex_1()
                            .min_h(px(0.0))
                            .overflow_y_scroll()
                            .child(scroll_content),
                    )
                    .child(self.render_pane_height_divider(
                        "inspector-height-divider",
                        PaneHeightDragTarget::InspectorHeight,
                        cx,
                    ))
                    .child(self.render_inspector(cx)),
            )
    }

    fn render_assets_sidebar_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .id("assets-panel-drop-target")
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(BG_PANEL))
            .track_focus(&self.asset_text_focus)
            .on_scroll(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if this.dismiss_tooltip() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.handle_asset_text_key_down(event, cx);
            }))
            .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                style.border_color(rgb(ACCENT_GREEN)).bg(rgb(0x1e3a2f))
            })
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                this.start_external_asset_import(None, paths.paths().to_vec());
                cx.notify();
            }));

        // Category filter pills (also act as category-specific external drop targets)
        let cat_bar = div()
            .flex()
            .items_center()
            .gap_1()
            .flex_wrap()
            .child(
                pill_button("asset-cat-all", "All", self.asset_filter.category.is_none()).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.asset_filter.category = None;
                        cx.notify();
                    }),
                ),
            )
            .child(
                pill_button(
                    "asset-cat-bgm",
                    "BGM",
                    self.asset_filter.category == Some(AudioAssetCategory::Bgm),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.asset_filter.category = Some(AudioAssetCategory::Bgm);
                    cx.notify();
                }))
                .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_GREEN)).bg(rgb(0x1e3a2f))
                })
                .on_drop(cx.listener(
                    |this, paths: &gpui::ExternalPaths, _, cx| {
                        this.start_external_asset_import(
                            Some(AudioAssetCategory::Bgm),
                            paths.paths().to_vec(),
                        );
                        cx.notify();
                    },
                )),
            )
            .child(
                pill_button(
                    "asset-cat-sfx",
                    "SFX",
                    self.asset_filter.category == Some(AudioAssetCategory::Sfx),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.asset_filter.category = Some(AudioAssetCategory::Sfx);
                    cx.notify();
                }))
                .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_GREEN)).bg(rgb(0x1e3a2f))
                })
                .on_drop(cx.listener(
                    |this, paths: &gpui::ExternalPaths, _, cx| {
                        this.start_external_asset_import(
                            Some(AudioAssetCategory::Sfx),
                            paths.paths().to_vec(),
                        );
                        cx.notify();
                    },
                )),
            )
            .child(
                pill_button(
                    "asset-cat-rec",
                    "Recorded",
                    self.asset_filter.category == Some(AudioAssetCategory::Recorded),
                )
                .debug_selector(|| "asset-cat-rec".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.asset_filter.category = Some(AudioAssetCategory::Recorded);
                    cx.notify();
                }))
                .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_GREEN)).bg(rgb(0x1e3a2f))
                })
                .on_drop(cx.listener(
                    |this, paths: &gpui::ExternalPaths, _, cx| {
                        this.start_external_asset_import(
                            Some(AudioAssetCategory::Recorded),
                            paths.paths().to_vec(),
                        );
                        cx.notify();
                    },
                )),
            );
        panel = panel.child(cat_bar);

        // Search box & action buttons
        let is_search_focused = self.active_asset_text_field == Some(AssetTextField::SearchQuery);
        let search_display = if self.asset_filter.query.is_empty() {
            "Search assets...".to_string()
        } else {
            self.asset_filter.query.clone()
        };
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .id("asset-search-input")
                        .flex_1()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(rgb(BG_TRACK))
                        .border_1()
                        .border_color(rgb(if is_search_focused {
                            ACCENT_BLUE
                        } else {
                            BORDER_SUBTLE
                        }))
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(rgb(if self.asset_filter.query.is_empty() {
                            TEXT_MUTED
                        } else {
                            TEXT_PRIMARY
                        }))
                        .child(render_svg_icon(
                            IconKind::Search,
                            ICON_SIZE_SM_PX,
                            TEXT_MUTED,
                        ))
                        .child(search_display)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.active_asset_text_field = Some(AssetTextField::SearchQuery);
                            this.asset_text_focus.focus(window, cx);
                            cx.notify();
                        })),
                )
                .child(
                    pill_button("asset-rescan", "Rescan", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.start_asset_scan();
                            cx.notify();
                        },
                    )),
                )
                .child(
                    pill_button_with_icon(
                        "asset-toggle-manual",
                        render_svg_icon(
                            IconKind::Plus,
                            ICON_SIZE_SM_PX,
                            if self.show_manual_asset_form {
                                TEXT_ON_ACCENT
                            } else {
                                TEXT_PRIMARY
                            },
                        ),
                        "Register",
                        self.show_manual_asset_form,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_manual_asset_form = !this.show_manual_asset_form;
                        cx.notify();
                    })),
                ),
        );

        // Non-blocking loading indicator when scan or import >= 500ms
        let now_ms = self.now_ms();
        let scan_loading = self.asset_scan_op_id.is_some()
            && self.state.loading_tracker.is_spinner_visible(now_ms);
        let import_loading = self.asset_import_op_id.is_some()
            && self.state.loading_tracker.is_spinner_visible(now_ms);
        if scan_loading || import_loading {
            let msg = if import_loading {
                "Importing dropped audio assets..."
            } else {
                "Scanning audio assets..."
            };
            panel = panel.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(0x1e293b))
                    .border_1()
                    .border_color(rgb(ACCENT_BLUE))
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(msg),
            );
        }

        // Non-blocking status notification for skipped/failed external drop items (ADR 0020)
        if let Some(status) = &self.asset_import_status {
            panel = panel.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(0x2a1f1d))
                    .border_1()
                    .border_color(rgb(ACCENT_AMBER))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(status.clone()),
                    )
                    .child(
                        div()
                            .id("asset-import-status-dismiss")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .bg(rgb(BG_CARD))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(render_close_icon(TEXT_PRIMARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.asset_import_status = None;
                                cx.notify();
                            })),
                    ),
            );
        }

        // Manual asset registration form
        if self.show_manual_asset_form {
            let name_focused = self.active_asset_text_field == Some(AssetTextField::ManualName);
            let path_focused = self.active_asset_text_field == Some(AssetTextField::ManualPath);
            panel = panel.child(
                div()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Register Manual Audio Asset"),
                    )
                    .child(
                        div()
                            .id("manual-asset-name")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_TRACK))
                            .border_1()
                            .border_color(rgb(if name_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.manual_asset_name.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.manual_asset_name.is_empty() {
                                "Display name (optional)".to_string()
                            } else {
                                self.manual_asset_name.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field = Some(AssetTextField::ManualName);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("manual-asset-path")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_TRACK))
                            .border_1()
                            .border_color(rgb(if path_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.manual_asset_path.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.manual_asset_path.is_empty() {
                                "Path to audio file (.wav, .flac, .mp3, .ogg, .m4a)...".to_string()
                            } else {
                                self.manual_asset_path.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field = Some(AssetTextField::ManualPath);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        small_toggle(
                                            "manual-cat-bgm",
                                            "BGM",
                                            self.manual_asset_category == AudioAssetCategory::Bgm,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.manual_asset_category =
                                                    AudioAssetCategory::Bgm;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle(
                                            "manual-cat-sfx",
                                            "SFX",
                                            self.manual_asset_category == AudioAssetCategory::Sfx,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.manual_asset_category =
                                                    AudioAssetCategory::Sfx;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle(
                                            "manual-cat-rec",
                                            "Recorded",
                                            self.manual_asset_category
                                                == AudioAssetCategory::Recorded,
                                        )
                                        .debug_selector(|| "manual-cat-rec".to_string())
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.manual_asset_category =
                                                    AudioAssetCategory::Recorded;
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
                            .child(pill_button("manual-asset-save", "Save", true).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.register_manual_asset_from_form();
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }

        // Empty state or asset rows
        match self.asset_catalog.empty_state(&self.asset_filter) {
            AssetBrowserEmptyState::NoAssetsInLibrary => {
                panel = panel.child(
                    empty_state_card(
                        "No audio assets found",
                        "Place audio files (.wav, .flac, .mp3, .ogg, .m4a, .aac) in assets/bgm, assets/sfx, or recordings, or register a file manually.",
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                pill_button_with_icon(
                                    "empty-reg-asset",
                                    render_svg_icon(IconKind::Plus, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                                    "Register Asset",
                                    false,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_manual_asset_form = true;
                                    cx.notify();
                                })),
                            )
                            .child(
                                pill_button("empty-rescan-asset", "Rescan", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.start_asset_scan();
                                        cx.notify();
                                    }),
                                ),
                            ),
                    ),
                );
            }
            AssetBrowserEmptyState::NoAssetsInCategory(cat) => {
                panel = panel.child(
                    empty_state_card(
                        &format!("No {} assets", cat.display_name()),
                        "No supported audio assets were found in this category.",
                    )
                    .child(
                        pill_button("empty-cat-all", "Show All", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.asset_filter.category = None;
                                cx.notify();
                            },
                        )),
                    ),
                );
            }
            AssetBrowserEmptyState::NoFilterMatches { .. } => {
                panel = panel.child(
                    empty_state_card(
                        "No matching assets",
                        "No assets match the current category and search filter.",
                    )
                    .child(
                        pill_button("empty-clear-asset-filter", "Clear Filter", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.asset_filter = AssetBrowserFilter::default();
                                cx.notify();
                            }),
                        ),
                    ),
                );
            }
            AssetBrowserEmptyState::None => {
                for entry in self.asset_catalog.filtered(&self.asset_filter) {
                    let entry_add = entry.clone();
                    let entry_preview = entry.clone();
                    let entry_edit = entry.clone();
                    let is_previewing = self
                        .previewing_asset_input
                        .as_ref()
                        .is_some_and(|(aid, _)| aid == &entry.id);
                    let drag_payload = DraggedAsset {
                        asset_id: entry.id.clone(),
                        name: entry.name.clone(),
                        path: entry.path.clone(),
                        category: entry.category,
                    };
                    let ghost_label = entry.name.clone();
                    let ghost_cat = entry.category;
                    panel = panel.child(
                        div()
                            .id(SharedString::from(format!("asset-row-{}", entry.id)))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_TRACK))
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .on_drag(drag_payload, move |_, _, _, cx| {
                                cx.new(|_| DragAssetGhost {
                                    label: ghost_label.clone(),
                                    category: ghost_cat,
                                })
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .px_1()
                                            .rounded_sm()
                                            .bg(rgb(BG_CARD))
                                            .text_xs()
                                            .text_color(rgb(ACCENT_GREEN))
                                            .child(entry.category.display_name()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .child(entry.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        small_toggle(
                                            format!("asset-prev-{}", entry.id),
                                            if is_previewing { "Stop" } else { "Play" },
                                            is_previewing,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.toggle_asset_preview(&entry_preview);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle(
                                            format!("asset-edit-{}", entry.id),
                                            "Edit",
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.open_foley_editor_for_path(
                                                    std::path::Path::new(&entry_edit.path),
                                                    Some(entry_edit.name.clone()),
                                                );
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .when(
                                        matches!(
                                            entry.category,
                                            AudioAssetCategory::Sfx | AudioAssetCategory::Recorded
                                        ),
                                        |actions| {
                                            let entry_se = entry.clone();
                                            actions.child(
                                                small_toggle(
                                                    format!("asset-add-se-{}", entry.id),
                                                    "+ SE",
                                                    false,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.add_asset_as_se_button(&entry_se);
                                                    cx.notify();
                                                })),
                                            )
                                        },
                                    )
                                    .child(
                                        small_icon_toggle(
                                            format!("asset-add-{}", entry.id),
                                            render_svg_icon(
                                                IconKind::Plus,
                                                ICON_SIZE_XS_PX,
                                                TEXT_PRIMARY,
                                            ),
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.add_asset_to_input(&entry_add, None);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    );
                }
            }
        }

        // Dedicated input drop zone while on the Assets tab (ADR 0019)
        panel = panel.child(
            div()
                .id("assets-input-drop-zone")
                .mt_2()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_TRACK))
                .drag_over::<DraggedAsset>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_GREEN)).bg(rgb(0x1e3a2f))
                })
                .on_drop(cx.listener(|this, dragged: &DraggedAsset, _, cx| {
                    let entry = AudioAssetEntry {
                        id: dragged.asset_id.clone(),
                        name: dragged.name.clone(),
                        path: dragged.path.clone(),
                        category: dragged.category,
                        is_manual: false,
                    };
                    this.add_asset_to_input(&entry, None);
                    cx.notify();
                }))
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child("Drop asset here to add as Input"),
        );

        panel
    }

    fn render_picker_panel(&self, kind: PickerKind, cx: &mut Context<Self>) -> impl IntoElement {
        let caps = self.catalog_snapshot.capabilities;
        let is_browser = self.trial_banner.is_native_only_disabled();
        let query = self.picker_search_query.trim().to_ascii_lowercase();
        let matches_query = |label: &str| -> bool {
            query.is_empty() || label.to_ascii_lowercase().contains(&query)
        };

        let search_bar = div()
            .id("picker-search-bar")
            .debug_selector(|| "picker-search-bar".to_string())
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(BG_WINDOW))
            .border_1()
            .border_color(rgb(ACCENT_BLUE))
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.picker_focus, cx);
                }),
            )
            .child(render_svg_icon(
                IconKind::Search,
                ICON_SIZE_SM_PX,
                TEXT_MUTED,
            ))
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(rgb(if self.picker_search_query.is_empty() {
                        TEXT_MUTED
                    } else {
                        TEXT_PRIMARY
                    }))
                    .child(if self.picker_search_query.is_empty() {
                        "Search...".to_string()
                    } else {
                        format!("{}|", self.picker_search_query)
                    }),
            )
            .when(!self.picker_search_query.is_empty(), |d| {
                d.child(
                    small_icon_toggle("picker-search-clear", render_close_icon(TEXT_MUTED), false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.picker_search_query.clear();
                            cx.notify();
                        })),
                )
            });

        let mut list_body = div()
            .id("picker-scroll-list")
            .debug_selector(|| "picker-scroll-list".to_string())
            .track_scroll(&self.picker_scroll_handle)
            .max_h(px(260.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1();

        match kind {
            PickerKind::InputSource => {
                if matches_query("Virtual Input") {
                    list_body = list_body.child(
                        pill_button("pick-in-virtual", "Virtual Input", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.add_picked_input(
                                    "Virtual In",
                                    InputSourceKind::Virtual,
                                    None,
                                    None,
                                );
                                cx.notify();
                            }),
                        ),
                    );
                }

                list_body = list_body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("Physical Input"),
                );
                match picker_category_state(
                    !is_browser && caps.supports_physical_inputs,
                    self.catalog_snapshot.physical_inputs.len(),
                ) {
                    PickerCategoryState::Unsupported => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Native only (unavailable in browser)"),
                        );
                    }
                    PickerCategoryState::Empty => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("No physical input devices found"),
                        );
                    }
                    PickerCategoryState::Available(_) => {
                        for (idx, dev) in self.catalog_snapshot.physical_inputs.iter().enumerate() {
                            let label = format!("{} ({} Hz)", dev.name, dev.sample_rate_hz);
                            if !matches_query(&label) {
                                continue;
                            }
                            let uid = dev.uid.clone();
                            let name = dev.name.clone();
                            list_body = list_body.child(
                                pill_button(format!("pick-phys-in-{idx}"), label, false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.add_picked_input(
                                            &name,
                                            InputSourceKind::PhysicalDevice,
                                            Some(uid.clone()),
                                            None,
                                        );
                                        cx.notify();
                                    }),
                                ),
                            );
                        }
                    }
                }

                list_body = list_body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("Application Audio"),
                );
                match picker_category_state(
                    !is_browser && caps.supports_application_audio,
                    self.catalog_snapshot.applications.len(),
                ) {
                    PickerCategoryState::Unsupported => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Native only (unavailable in browser)"),
                        );
                    }
                    PickerCategoryState::Empty => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("No playing or enumerable applications found"),
                        );
                    }
                    PickerCategoryState::Available(_) => {
                        for (idx, app) in self.catalog_snapshot.applications.iter().enumerate() {
                            let label = format!("{} (PID {})", app.name, app.pid);
                            if !matches_query(&label) {
                                continue;
                            }
                            let name = app.name.clone();
                            let selector = AppAudioSelector {
                                bundle_id: app.bundle_id.clone(),
                                process_name: Some(app.name.clone()),
                                pid: Some(app.pid),
                            };
                            list_body = list_body.child(
                                pill_button(format!("pick-app-{idx}"), label, false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.add_picked_input(
                                            &name,
                                            InputSourceKind::Application,
                                            None,
                                            Some(selector.clone()),
                                        );
                                        cx.notify();
                                    }),
                                ),
                            );
                        }
                    }
                }

                list_body = list_body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("System Audio"),
                );
                match picker_category_state(
                    !is_browser && caps.supports_system_audio,
                    usize::from(self.catalog_snapshot.system_audio_available),
                ) {
                    PickerCategoryState::Unsupported => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Native only (unavailable in browser)"),
                        );
                    }
                    PickerCategoryState::Empty => {
                        list_body = list_body
                            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                            "System audio capture unavailable (check permissions or OS version)",
                        ));
                    }
                    PickerCategoryState::Available(_) => {
                        if matches_query("System Audio (Loopback)") {
                            list_body = list_body.child(
                                pill_button("pick-sys-audio", "System Audio (Loopback)", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.add_picked_input(
                                            "System Audio",
                                            InputSourceKind::SystemAudio,
                                            None,
                                            None,
                                        );
                                        cx.notify();
                                    })),
                            );
                        }
                    }
                }

                if matches_query("Loop Audio (BGM)") {
                    list_body = list_body
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Loop Audio (BGM)"),
                        )
                        .child(
                            pill_button("pick-loop-audio", "Loop Audio (BGM)", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.add_picked_file_input(
                                        "BGM Loop",
                                        InputSourceKind::LoopAudio,
                                        "assets/bgm_loop.wav",
                                        true,
                                    );
                                    cx.notify();
                                }),
                            ),
                        );
                }

                if matches_query("Foley / One-Shot Audio (SFX)") {
                    list_body = list_body
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Foley / One-Shot Audio"),
                        )
                        .child(
                            pill_button(
                                "pick-oneshot-audio",
                                "Foley / One-Shot Audio (SFX)",
                                false,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_picked_file_input(
                                    "SFX One-Shot",
                                    InputSourceKind::OneShotAudio,
                                    "assets/sfx.wav",
                                    false,
                                );
                                cx.notify();
                            })),
                        );
                }

                let unlinked_queues = self
                    .bridge
                    .as_ref()
                    .map(|b| b.unlinked_se_queues())
                    .unwrap_or_default();
                let show_new_se_queue = matches_query("SE Queue (SFX / Foley)")
                    || matches_query("+ New SE Queue (SFX / Foley)");
                let visible_unlinked: Vec<_> = unlinked_queues
                    .into_iter()
                    .filter(|q| {
                        let label = format!("Connect SE Queue: {}", q.name);
                        matches_query("SE Queue (SFX / Foley)") || matches_query(&label)
                    })
                    .collect();

                if show_new_se_queue || !visible_unlinked.is_empty() {
                    list_body = list_body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("SE Queue (SFX / Foley)"),
                    );
                    if show_new_se_queue {
                        list_body = list_body.child(
                            pill_button("pick-se-queue-new", "+ New SE Queue (SFX / Foley)", false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.add_se_queue_from_picker(None, None);
                                    cx.notify();
                                })),
                        );
                    }
                    for q in visible_unlinked {
                        let label = format!("Connect SE Queue: {}", q.name);
                        let qid = q.id.clone();
                        let qname = q.name.clone();
                        list_body = list_body.child(
                            pill_button(format!("pick-se-queue-link-{}", q.id), label, false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.add_se_queue_from_picker(Some(&qid), Some(&qname));
                                    cx.notify();
                                })),
                        );
                    }
                }
            }
            PickerKind::OutputTarget => {
                if matches_query("Virtual Output") {
                    list_body = list_body.child(
                        pill_button("pick-out-virtual", "Virtual Output", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.add_picked_output(
                                    "Virtual Out",
                                    OutputTargetKind::Virtual,
                                    None,
                                );
                                cx.notify();
                            }),
                        ),
                    );
                }
                list_body = list_body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("Physical Output"),
                );
                match picker_category_state(
                    !is_browser && caps.supports_physical_outputs,
                    self.catalog_snapshot.physical_outputs.len(),
                ) {
                    PickerCategoryState::Unsupported => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Native only (unavailable in browser)"),
                        );
                    }
                    PickerCategoryState::Empty => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("No physical output devices found"),
                        );
                    }
                    PickerCategoryState::Available(_) => {
                        for (idx, dev) in self.catalog_snapshot.physical_outputs.iter().enumerate()
                        {
                            let label = format!("{} ({} Hz)", dev.name, dev.sample_rate_hz);
                            if !matches_query(&label) {
                                continue;
                            }
                            let uid = dev.uid.clone();
                            let name = dev.name.clone();
                            list_body = list_body.child(
                                pill_button(format!("pick-phys-out-{idx}"), label, false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.add_picked_output(
                                            &name,
                                            OutputTargetKind::PhysicalDevice,
                                            Some(uid.clone()),
                                        );
                                        cx.notify();
                                    }),
                                ),
                            );
                        }
                    }
                }
            }
            PickerKind::MonitorDevice => {
                if matches_query("System Default") {
                    list_body = list_body.child(
                        pill_button("pick-mon-default", "System Default", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.select_monitor_device(
                                    "System Default".to_string(),
                                    Some("System Default".to_string()),
                                );
                                cx.notify();
                            }),
                        ),
                    );
                }
                if matches_query("None") {
                    list_body =
                        list_body.child(pill_button("pick-mon-none", "None", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.select_monitor_device("None".to_string(), None);
                                cx.notify();
                            }),
                        ));
                }
                match picker_category_state(
                    !is_browser && caps.supports_physical_outputs,
                    self.catalog_snapshot.physical_outputs.len(),
                ) {
                    PickerCategoryState::Unsupported => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Native only (unavailable in browser)"),
                        );
                    }
                    PickerCategoryState::Empty => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("No physical output devices found"),
                        );
                    }
                    PickerCategoryState::Available(_) => {
                        for (idx, dev) in self.catalog_snapshot.physical_outputs.iter().enumerate()
                        {
                            let label = dev.name.clone();
                            if !matches_query(&label) {
                                continue;
                            }
                            let uid = dev.uid.clone();
                            list_body = list_body.child(
                                pill_button(format!("pick-mon-{idx}"), label.clone(), false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_monitor_device(
                                            label.clone(),
                                            Some(uid.clone()),
                                        );
                                        cx.notify();
                                    })),
                            );
                        }
                    }
                }
            }
        }

        div()
            .id("picker-panel-container")
            .p_2()
            .rounded_sm()
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(ACCENT_BLUE))
            .flex()
            .flex_col()
            .gap_1()
            .track_focus(&self.picker_focus)
            .on_scroll(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if this.dismiss_tooltip() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.handle_picker_key_down(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.picker_focus, cx);
                }),
            )
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.active_picker.is_some() {
                    this.active_picker = None;
                    this.picker_search_query.clear();
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(match kind {
                                PickerKind::InputSource => "Select Input Source",
                                PickerKind::OutputTarget => "Select Output Target",
                                PickerKind::MonitorDevice => "Select Monitor Output",
                            }),
                    )
                    .child(
                        small_icon_toggle("picker-close", render_close_icon(TEXT_MUTED), false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_picker = None;
                                this.picker_search_query.clear();
                                cx.notify();
                            })),
                    ),
            )
            .child(search_bar)
            .child(list_body)
    }

    fn render_channel_row(
        &self,
        ch: &ChannelMixerState,
        indented: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.channel_row_build_count_for_test.set(
            self.channel_row_build_count_for_test
                .get()
                .saturating_add(1),
        );
        let cid = ch.id;
        let is_selected = self.state.selected_target == Some(SelectionTarget::Channel(cid));
        let is_mon = self
            .output_monitor_enabled
            .get(&cid)
            .copied()
            .unwrap_or(false);
        let source_info = if ch.direction == IoDirection::Input {
            self.input_source_info(cid)
        } else {
            None
        };
        let drag_label = ch.name.clone();

        let row_border = if is_selected { 0x263248 } else { BG_TRACK };
        let mut row = div()
            .id(SharedString::from(format!("ch-row-{}", cid.0)))
            .debug_selector(move || format!("ch-row-{}", cid.0))
            .relative()
            .ml(px(if indented { 12.0 } else { 0.0 }))
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(row_border))
            .bg(rgb(if is_selected { 0x263248 } else { BG_TRACK }))
            .flex()
            .flex_col()
            .gap_1()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_target(SelectionTarget::Channel(cid));
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.root_focus.focus(window, cx);
                    let x: f32 = event.position.x.into();
                    let y: f32 = event.position.y.into();
                    this.open_channel_context_menu(cid, x, y);
                    cx.notify();
                }),
            )
            .on_drag(DraggedChannel { channel_id: cid }, move |_, _, _, cx| {
                cx.new(|_| DragChannelGhost {
                    label: drag_label.clone(),
                })
            });

        let row_dir = ch.direction;
        let bounds_map = Rc::clone(&self.channel_row_bounds);
        row = row
            .child(
                div().absolute().inset_0().child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), _, _| {
                            bounds_map.borrow_mut().insert(cid, bounds);
                        },
                    )
                    .size_full(),
                ),
            )
            .drag_over::<DraggedChannel>(|style, _, _, _| {
                style.border_color(rgb(ACCENT_BLUE)).bg(rgb(0x1e293b))
            })
            .on_drop(
                cx.listener(move |this, dragged: &DraggedChannel, window, cx| {
                    cx.stop_propagation();
                    if dragged.channel_id == cid {
                        return;
                    }
                    if this
                        .state
                        .channel(dragged.channel_id)
                        .is_none_or(|c| c.direction != row_dir)
                    {
                        this.last_error =
                            Some("cannot drop channel across opposite directions".to_string());
                        cx.notify();
                        return;
                    }
                    let placement =
                        if let Some(bounds) = this.channel_row_bounds.borrow().get(&cid).copied() {
                            let mouse_y: f32 = window.mouse_position().y.into();
                            let origin_y: f32 = bounds.origin.y.into();
                            let height: f32 = bounds.size.height.into();
                            if mouse_y < origin_y + height * 0.5 {
                                ReorderPlacement::Before(cid)
                            } else {
                                ReorderPlacement::After(cid)
                            }
                        } else {
                            let src_idx = this
                                .state
                                .channels
                                .iter()
                                .position(|c| c.id == dragged.channel_id);
                            let dst_idx = this.state.channels.iter().position(|c| c.id == cid);
                            if src_idx.is_some_and(|s| dst_idx.is_some_and(|d| s > d)) {
                                ReorderPlacement::Before(cid)
                            } else {
                                ReorderPlacement::After(cid)
                            }
                        };
                    let target_group = this.state.channel(cid).map(|c| c.group_id);
                    this.reorder_channel(dragged.channel_id, placement, target_group);
                    cx.notify();
                }),
            );

        row.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(with_abbreviated_tooltip(
                            on_off_toggle(format!("ch-en-{}", cid.0), ch.enabled).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let cur = this.state.channel(cid).is_some_and(|c| c.enabled);
                                    this.apply_channel_enabled(cid, !cur);
                                    cx.notify();
                                }),
                            ),
                            format!("ch-en-{}", cid.0),
                            on_off_toggle_label(ch.enabled),
                            cx,
                        ))
                        .child(
                            if let Some(rename) = self
                                .inline_rename
                                .as_ref()
                                .filter(|r| r.target == SelectionTarget::Channel(cid))
                            {
                                self.render_inline_rename_row_with_prefix("sb", rename, cx)
                                    .into_any_element()
                            } else {
                                let ch_name_id = format!("ch-name-{}", cid.0);
                                with_truncated_tooltip(
                                    div()
                                        .id(SharedString::from(ch_name_id.clone()))
                                        .debug_selector(move || format!("ch-name-{}", cid.0))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_xs()
                                        .text_color(rgb(if ch.enabled {
                                            TEXT_PRIMARY
                                        } else {
                                            TEXT_MUTED
                                        }))
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, window, cx| {
                                                if event.click_count() >= 2 {
                                                    this.begin_inline_rename(
                                                        SelectionTarget::Channel(cid),
                                                        window,
                                                        cx,
                                                    );
                                                } else {
                                                    this.select_target(SelectionTarget::Channel(
                                                        cid,
                                                    ));
                                                }
                                                cx.notify();
                                            },
                                        ))
                                        .child(div().truncate().child(ch.name.clone())),
                                    ch_name_id,
                                    ch.name.clone(),
                                    12.0,
                                    Rc::clone(&self.tooltip_text_bounds_map),
                                    cx,
                                )
                                .into_any_element()
                            },
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .when_some(source_info, |row, (str_id, kind, _)| match kind {
                            InputSourceKind::LoopAudio => {
                                let playing = self
                                    .file_loop_playing
                                    .get(&str_id)
                                    .copied()
                                    .unwrap_or(false);
                                row.child(
                                    small_toggle(
                                        format!("ch-play-{}", cid.0),
                                        if playing { "Stop" } else { "Play" },
                                        playing,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.toggle_loop_channel(cid);
                                            cx.notify();
                                        },
                                    )),
                                )
                            }
                            InputSourceKind::OneShotAudio => row.child(
                                small_toggle(format!("ch-trig-{}", cid.0), "Trigger", false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_one_shot_channel(cid);
                                        cx.notify();
                                    })),
                            ),
                            InputSourceKind::SeQueue => {
                                let status = self
                                    .cached_se_queue_statuses
                                    .iter()
                                    .find(|q| q.queue_id == str_id);
                                let badge = status.as_ref().map_or_else(
                                    || "[0+0]".to_string(),
                                    |q| format!("[{}+{}]", q.active, q.queued),
                                );
                                let qid = str_id.clone();
                                row.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(badge))
                                    .child(
                                        small_toggle(
                                            format!("ch-se-clr-{}", cid.0),
                                            "Clear",
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.clear_se_queue(&qid);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                            }
                            _ => row,
                        })
                        .child(match ch.direction {
                            IoDirection::Input => with_abbreviated_tooltip(
                                small_toggle(format!("ch-solo-{}", cid.0), "S", ch.solo).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let cur = this.state.channel(cid).is_some_and(|c| c.solo);
                                        this.apply_channel_solo(cid, !cur);
                                        cx.notify();
                                    }),
                                ),
                                format!("ch-solo-{}", cid.0),
                                "S",
                                cx,
                            ),
                            IoDirection::Output => with_abbreviated_tooltip(
                                small_toggle(format!("ch-mon-{}", cid.0), "MON", is_mon).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let cur = this
                                            .output_monitor_enabled
                                            .get(&cid)
                                            .copied()
                                            .unwrap_or(false);
                                        this.apply_output_monitor(cid, !cur);
                                        cx.notify();
                                    }),
                                ),
                                format!("ch-mon-{}", cid.0),
                                "MON",
                                cx,
                            ),
                        })
                        .child({
                            let duck_rules = self.channel_ducking_rules(cid);
                            let duck_active = duck_rules.iter().any(|r| r.enabled);
                            with_abbreviated_tooltip(
                                small_toggle(format!("ch-duck-{}", cid.0), "D", duck_active)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_channel_ducking_strip(cid);
                                        cx.notify();
                                    })),
                                format!("ch-duck-{}", cid.0),
                                "D",
                                cx,
                            )
                        })
                        .when(self.channel_has_active_legacy_eq(cid), |el| {
                            let badge_dbg = format!("sb-eq-badge-{}", cid.0);
                            el.child(
                                div()
                                    .id(SharedString::from(badge_dbg.clone()))
                                    .debug_selector(move || badge_dbg.clone())
                                    .px_1()
                                    .rounded_sm()
                                    .bg(rgb(0x451a03))
                                    .border_1()
                                    .border_color(rgb(0xf59e0b))
                                    .text_xs()
                                    .text_color(rgb(0xfbbf24))
                                    .child("EQ"),
                            )
                        })
                        .child(with_abbreviated_tooltip(
                            small_icon_toggle(
                                format!("ch-del-{}", cid.0),
                                render_close_icon(TEXT_MUTED),
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.request_delete_channel_consent(cid);
                                    cx.notify();
                                },
                            )),
                            format!("ch-del-{}", cid.0),
                            "Del",
                            cx,
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .pl_6()
                .child(self.render_gain_bar(
                    format!("sb-fader-{}", cid.0),
                    cid,
                    ch.gain_db,
                    10.0,
                    0x34d399,
                    cx,
                ))
                .child(
                    div()
                        .w(px(58.0))
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(format!(
                            "{:+.1}dB",
                            if ch.gain_db.abs() < 0.05 {
                                0.0
                            } else {
                                ch.gain_db
                            }
                        )),
                ),
        )
    }

    fn render_inline_rename_row(
        &self,
        rename: &InlineRenameState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_inline_rename_row_with_prefix("insp", rename, cx)
    }

    fn render_inline_rename_row_with_prefix(
        &self,
        id_prefix: &str,
        rename: &InlineRenameState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rename_input_id = format!("{id_prefix}-rename-input");
        let rename_input_dbg = rename_input_id.clone();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(
                div()
                    .id(SharedString::from(rename_input_id))
                    .debug_selector(move || rename_input_dbg.clone())
                    .flex_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(BG_TRACK))
                    .border_1()
                    .border_color(rgb(ACCENT_BLUE))
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .track_focus(&rename.focus_handle)
                    .on_scroll(cx.listener(|this, _, _, cx| {
                        if this.dismiss_tooltip() {
                            cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        this.handle_inline_rename_key_down(event, cx);
                    }))
                    .child(format!("{}|", rename.buffer)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        small_toggle(format!("{id_prefix}-rename-save"), "Save", true).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.commit_inline_rename();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        small_toggle(format!("{id_prefix}-rename-cancel"), "Cancel", false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_inline_rename();
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_channel_context_menu(
        &self,
        cid: ChannelId,
        x: f32,
        y: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let ch = self.state.channel(cid)?;
        let is_output = ch.direction == IoDirection::Output;
        let is_mon = self
            .output_monitor_enabled
            .get(&cid)
            .copied()
            .unwrap_or(false);
        let vp = window.viewport_size();
        let vw: f32 = vp.width.into();
        let vh: f32 = vp.height.into();
        let menu_w = 156.0_f32;
        let menu_h = if is_output { 200.0_f32 } else { 168.0_f32 };
        let mx = x.clamp(4.0, (vw - menu_w - 4.0).max(4.0));
        let my = y.clamp(4.0, (vh - menu_h - 4.0).max(4.0));

        Some(
            div()
                .id("channel-context-menu")
                .debug_selector(|| "channel-context-menu".to_string())
                .absolute()
                .left(px(mx))
                .top(px(my))
                .w(px(menu_w))
                .p_1()
                .rounded_md()
                .bg(rgb(BG_CARD))
                .border_1()
                .border_color(rgb(ACCENT_BLUE))
                .flex()
                .flex_col()
                .gap_1()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    pill_button_menu_item("ctx-ch-rename", "Rename")
                        .debug_selector(|| "ctx-ch-rename".to_string())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_channel_context_menu();
                            this.begin_inline_rename(SelectionTarget::Channel(cid), window, cx);
                            cx.notify();
                        })),
                )
                .child(
                    pill_button_menu_item(
                        "ctx-ch-enable",
                        if ch.enabled { "Disable" } else { "Enable" },
                    )
                    .debug_selector(|| "ctx-ch-enable".to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let cur = this.state.channel(cid).is_some_and(|c| c.enabled);
                        this.apply_channel_enabled(cid, !cur);
                        this.close_channel_context_menu();
                        cx.notify();
                    })),
                )
                .child(
                    pill_button_menu_item(
                        "ctx-ch-mute",
                        if ch.enabled { "Mute" } else { "Unmute" },
                    )
                    .debug_selector(|| "ctx-ch-mute".to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let cur = this.state.channel(cid).is_some_and(|c| c.enabled);
                        this.apply_channel_enabled(cid, !cur);
                        this.close_channel_context_menu();
                        cx.notify();
                    })),
                )
                .child(
                    pill_button_menu_item("ctx-ch-solo", if ch.solo { "Unsolo" } else { "Solo" })
                        .debug_selector(|| "ctx-ch-solo".to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let cur = this.state.channel(cid).is_some_and(|c| c.solo);
                            this.apply_channel_solo(cid, !cur);
                            this.close_channel_context_menu();
                            cx.notify();
                        })),
                )
                .when(is_output, |menu| {
                    menu.child(
                        pill_button_menu_item(
                            "ctx-ch-monitor",
                            if is_mon { "Monitor (ON)" } else { "Monitor" },
                        )
                        .debug_selector(|| "ctx-ch-monitor".to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let cur = this
                                .output_monitor_enabled
                                .get(&cid)
                                .copied()
                                .unwrap_or(false);
                            this.apply_output_monitor(cid, !cur);
                            this.close_channel_context_menu();
                            cx.notify();
                        })),
                    )
                })
                .child(
                    pill_button_danger("ctx-ch-delete", "Delete")
                        .debug_selector(|| "ctx-ch-delete".to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_channel_context_menu();
                            this.request_delete_channel_consent(cid);
                            cx.notify();
                        })),
                ),
        )
    }

    fn render_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div().flex().flex_col().gap_2();

        match self.state.selected_target {
            Some(SelectionTarget::Channel(cid)) => {
                if let Some(ch) = self.state.channel(cid) {
                    let is_output = ch.direction == IoDirection::Output;
                    let role_tag = if is_output { "Virtual Output" } else { "Input" };
                    let file_source_info = if !is_output {
                        self.input_source_info(cid)
                    } else {
                        None
                    };
                    let target = SelectionTarget::Channel(cid);
                    let editing = self.inline_rename.as_ref().filter(|r| r.target == target);
                    let header = if let Some(rename) = editing {
                        self.render_inline_rename_row(rename, cx).into_any_element()
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .id("insp-title-dev")
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .on_click(cx.listener(
                                        move |this, event: &ClickEvent, window, cx| {
                                            if event.click_count() >= 2 {
                                                this.begin_inline_rename(target, window, cx);
                                                cx.notify();
                                            }
                                        },
                                    ))
                                    .child(format!("{role_tag}: {}", ch.name)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        small_toggle("insp-rename-dev", "Rename", false).on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.begin_inline_rename(target, window, cx);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle("insp-remove-dev", "Remove", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.request_delete_channel_consent(cid);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
                            .into_any_element()
                    };
                    content = content
                        .child(header)
                        .when_some(
                            file_source_info,
                            |col, (str_id, kind, path_opt)| match kind {
                                InputSourceKind::LoopAudio => {
                                    let playing = self
                                        .file_loop_playing
                                        .get(&str_id)
                                        .copied()
                                        .unwrap_or(false);
                                    col.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                                                    format!(
                                                        "Loop WAV: {}",
                                                        path_opt.as_deref().unwrap_or("(none)")
                                                    ),
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .gap_1()
                                                    .child(
                                                        small_toggle(
                                                            "insp-loop-play",
                                                            if playing { "Stop" } else { "Play" },
                                                            playing,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_loop_channel(cid);
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        small_toggle(
                                                            "insp-loop-mode",
                                                            "Loop",
                                                            true,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_file_loop_mode(
                                                                    cid, false,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                    ),
                                            ),
                                    )
                                }
                                InputSourceKind::OneShotAudio => {
                                    let id_for_pad = str_id.clone();
                                    col.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                                                    format!(
                                                        "One-Shot WAV: {}",
                                                        path_opt.as_deref().unwrap_or("(none)")
                                                    ),
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .gap_1()
                                                    .child(
                                                        small_toggle(
                                                            "insp-sfx-trig",
                                                            "Trigger",
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.trigger_one_shot_channel(cid);
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        small_toggle(
                                                            "insp-add-to-se-pad",
                                                            "Add to SE Pad",
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.add_oneshot_input_as_se_button(
                                                                    &id_for_pad,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        small_toggle(
                                                            "insp-oneshot-loop",
                                                            "Loop",
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_file_loop_mode(
                                                                    cid, true,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        small_toggle(
                                                            "insp-sfx-stop",
                                                            "Stop",
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.stop_file_channel(cid);
                                                                cx.notify();
                                                            },
                                                        )),
                                                    ),
                                            ),
                                    )
                                }
                                InputSourceKind::SeQueue => {
                                    let status = self
                                        .cached_se_queue_statuses
                                        .iter()
                                        .find(|q| q.queue_id == str_id);
                                    let summary = status.as_ref().map_or_else(
                                        || format!("SE Queue: {str_id} (0 active, 0 queued)"),
                                        |q| {
                                            format!(
                                                "SE Queue: {} ({} active, {} queued)",
                                                q.name, q.active, q.queued
                                            )
                                        },
                                    );
                                    let qid = str_id.clone();
                                    col.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(TEXT_MUTED))
                                                    .child(summary),
                                            )
                                            .child(
                                                small_toggle("insp-se-clr", "Clear", false)
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.clear_se_queue(&qid);
                                                            cx.notify();
                                                        },
                                                    )),
                                            ),
                                    )
                                }
                                InputSourceKind::SystemAudio => {
                                    let mute_direct = self.is_system_audio_mute_direct(cid);
                                    col.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(TEXT_MUTED))
                                                    .child("System Audio"),
                                            )
                                            .child(
                                                small_toggle(
                                                    "insp-sys-mute-direct",
                                                    "Mute OS Direct",
                                                    mute_direct,
                                                )
                                                .debug_selector(|| {
                                                    "insp-sys-mute-direct".to_string()
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.toggle_system_audio_mute_direct(cid);
                                                    cx.notify();
                                                })),
                                            ),
                                    )
                                }
                                _ => col,
                            },
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(format!("Gain: {:+.1} dB", ch.gain_db)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap_1()
                                        .child(small_toggle("insp-gain-m", "-3", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(c) = this.state.channel(cid) {
                                                    let v = c.gain_db - 3.0;
                                                    this.apply_channel_gain_db(cid, v);
                                                    cx.notify();
                                                }
                                            }),
                                        ))
                                        .child(small_toggle("insp-gain-m1", "-1", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(c) = this.state.channel(cid) {
                                                    let v = c.gain_db - 1.0;
                                                    this.apply_channel_gain_db(cid, v);
                                                    cx.notify();
                                                }
                                            }),
                                        ))
                                        .child(small_toggle("insp-gain-0", "0", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.apply_channel_gain_db(cid, 0.0);
                                                cx.notify();
                                            }),
                                        ))
                                        .child(small_toggle("insp-gain-p1", "+1", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(c) = this.state.channel(cid) {
                                                    let v = c.gain_db + 1.0;
                                                    this.apply_channel_gain_db(cid, v);
                                                    cx.notify();
                                                }
                                            }),
                                        ))
                                        .child(small_toggle("insp-gain-p", "+3", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(c) = this.state.channel(cid) {
                                                    let v = c.gain_db + 3.0;
                                                    this.apply_channel_gain_db(cid, v);
                                                    cx.notify();
                                                }
                                            }),
                                        )),
                                ),
                        )
                        .child(self.render_gain_bar(
                            format!("insp-fader-{}", cid.0),
                            cid,
                            ch.gain_db,
                            14.0,
                            ACCENT_BLUE,
                            cx,
                        ))
                        .when(self.channel_has_active_legacy_eq(cid), |el| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(rgb(0x451a03))
                                    .border_1()
                                    .border_color(rgb(0xf59e0b))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0xfbbf24))
                                            .child("Legacy Device EQ Active"),
                                    )
                                    .child(
                                        small_toggle("insp-clear-device-eq", "Clear EQ", false)
                                            .debug_selector(|| "insp-clear-device-eq".to_string())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.clear_channel_legacy_eq_with_undo(cid);
                                                cx.notify();
                                            })),
                                    ),
                            )
                        });

                    if !is_output {
                        content = content
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(format!("Pan: {:+.2}", ch.pan)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_1()
                                            .child(with_abbreviated_tooltip(
                                                small_toggle("insp-pan-l", "L", false).on_click(
                                                    cx.listener(move |this, _, _, cx| {
                                                        if let Some(c) = this.state.channel(cid) {
                                                            let v = c.pan - 0.25;
                                                            this.apply_channel_pan(cid, v);
                                                            cx.notify();
                                                        }
                                                    }),
                                                ),
                                                "insp-pan-l",
                                                "L",
                                                cx,
                                            ))
                                            .child(with_abbreviated_tooltip(
                                                small_toggle("insp-pan-r", "R", false).on_click(
                                                    cx.listener(move |this, _, _, cx| {
                                                        if let Some(c) = this.state.channel(cid) {
                                                            let v = c.pan + 0.25;
                                                            this.apply_channel_pan(cid, v);
                                                            cx.notify();
                                                        }
                                                    }),
                                                ),
                                                "insp-pan-r",
                                                "R",
                                                cx,
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(format!("Delay: {:.1} ms", ch.delay_ms)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_1()
                                            .child(
                                                small_toggle("insp-del-m", "-5ms", false).on_click(
                                                    cx.listener(move |this, _, _, cx| {
                                                        if let Some(c) = this.state.channel(cid) {
                                                            let v = c.delay_ms - 5.0;
                                                            this.apply_channel_delay_ms(cid, v);
                                                            cx.notify();
                                                        }
                                                    }),
                                                ),
                                            )
                                            .child(
                                                small_toggle("insp-del-p", "+5ms", false).on_click(
                                                    cx.listener(move |this, _, _, cx| {
                                                        if let Some(c) = this.state.channel(cid) {
                                                            let v = c.delay_ms + 5.0;
                                                            this.apply_channel_delay_ms(cid, v);
                                                            cx.notify();
                                                        }
                                                    }),
                                                ),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        pill_button("insp-phi", "Phase φ", ch.phase_inverted)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let cur = this
                                                    .state
                                                    .channel(cid)
                                                    .is_some_and(|c| c.phase_inverted);
                                                this.apply_channel_phase_inverted(cid, !cur);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        pill_button("insp-byp", "Bypass", ch.conversion_bypass)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let cur = this
                                                    .state
                                                    .channel(cid)
                                                    .is_some_and(|c| c.conversion_bypass);
                                                this.apply_channel_conversion_bypass(cid, !cur);
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(self.render_input_channel_mode_row(
                                cid,
                                ch.channel_mode,
                                "insp-chmode-",
                                cx,
                            ));

                        // Output Routing from this Input
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Route to Virtual Outputs:"),
                        );
                        let outputs: Vec<(usize, ChannelId, String)> = self
                            .state
                            .channels
                            .iter()
                            .filter(|c| c.direction == IoDirection::Output)
                            .enumerate()
                            .map(|(idx, c)| (idx, c.id, c.name.clone()))
                            .collect();
                        if outputs.is_empty() {
                            content = content.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child("No virtual or physical output targets yet."),
                                    )
                                    .child(
                                        pill_button_with_icon(
                                            "insp-sends-add-out",
                                            render_svg_icon(
                                                IconKind::Plus,
                                                ICON_SIZE_SM_PX,
                                                TEXT_PRIMARY,
                                            ),
                                            "Output",
                                            self.active_picker == Some(PickerKind::OutputTarget),
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.open_picker(PickerKind::OutputTarget);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            );
                        } else {
                            for (bus_idx, _out_cid, out_name) in outputs {
                                let bus_id = BusId(bus_idx as u32);
                                let existing = ch.bus_sends.iter().find(|s| s.bus_id == bus_id);
                                let connected = existing.is_some_and(|s| s.enabled);
                                let level_db = existing.map_or(0.0, |s| s.level_db);
                                let mode = existing.map_or(PrePostMode::PostFader, |s| s.mode);
                                let tap_label = match mode {
                                    PrePostMode::PreFader => "Pre",
                                    PrePostMode::PostFader => "Post",
                                };
                                content = content.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(if connected {
                                                    TEXT_PRIMARY
                                                } else {
                                                    TEXT_MUTED
                                                }))
                                                .child(out_name),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    small_toggle(
                                                        format!("in-route-{}-{bus_idx}", cid.0),
                                                        if connected { "ON" } else { "OFF" },
                                                        connected,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.apply_send_update(
                                                            cid, bus_id, level_db, mode, !connected,
                                                        );
                                                        cx.notify();
                                                    })),
                                                )
                                                .when(connected, |row| {
                                                    let tap_id =
                                                        format!("in-tap-{}-{bus_idx}", cid.0);
                                                    row.child(with_abbreviated_tooltip(
                                                        small_toggle(
                                                            tap_id.clone(),
                                                            tap_label,
                                                            mode == PrePostMode::PreFader,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                let next_mode = match mode {
                                                                    PrePostMode::PreFader => {
                                                                        PrePostMode::PostFader
                                                                    }
                                                                    PrePostMode::PostFader => {
                                                                        PrePostMode::PreFader
                                                                    }
                                                                };
                                                                this.apply_send_update(
                                                                    cid, bus_id, level_db,
                                                                    next_mode, true,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                        tap_id,
                                                        tap_label,
                                                        cx,
                                                    ))
                                                    .child(
                                                        small_toggle(
                                                            format!(
                                                                "in-send-m-{}-{bus_idx}",
                                                                cid.0
                                                            ),
                                                            "-3",
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.apply_send_update(
                                                                    cid,
                                                                    bus_id,
                                                                    level_db - 3.0,
                                                                    mode,
                                                                    true,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        small_toggle(
                                                            format!(
                                                                "in-send-p-{}-{bus_idx}",
                                                                cid.0
                                                            ),
                                                            "+3",
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.apply_send_update(
                                                                    cid,
                                                                    bus_id,
                                                                    level_db + 3.0,
                                                                    mode,
                                                                    true,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                }),
                                        ),
                                );
                            }
                        }
                    } else {
                        // Virtual Output selected: choose which inputs connect to this output
                        let bus_idx = self
                            .state
                            .channels
                            .iter()
                            .filter(|c| c.direction == IoDirection::Output)
                            .position(|c| c.id == cid)
                            .unwrap_or(0);
                        let bus_id = BusId(bus_idx as u32);
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Connected Inputs (Routing):"),
                        );
                        let inputs: Vec<(ChannelId, String, Option<BusSend>)> = self
                            .state
                            .channels
                            .iter()
                            .filter(|c| c.direction == IoDirection::Input)
                            .map(|c| {
                                let send = c.bus_sends.iter().find(|s| s.bus_id == bus_id).cloned();
                                (c.id, c.name.clone(), send)
                            })
                            .collect();
                        if inputs.is_empty() {
                            content = content.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child("No inputs connected to this output yet."),
                                    )
                                    .child(
                                        pill_button_with_icon(
                                            "insp-routing-add-in",
                                            render_svg_icon(
                                                IconKind::Plus,
                                                ICON_SIZE_SM_PX,
                                                TEXT_PRIMARY,
                                            ),
                                            "Input",
                                            self.active_picker == Some(PickerKind::InputSource),
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.open_picker(PickerKind::InputSource);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            );
                        } else {
                            for (in_cid, in_name, existing) in inputs {
                                let connected = existing.as_ref().is_some_and(|s| s.enabled);
                                let level_db = existing.as_ref().map_or(0.0, |s| s.level_db);
                                let mode =
                                    existing.as_ref().map_or(PrePostMode::PostFader, |s| s.mode);
                                let tap_label = match mode {
                                    PrePostMode::PreFader => "Pre",
                                    PrePostMode::PostFader => "Post",
                                };
                                content = content.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(if connected {
                                                    TEXT_PRIMARY
                                                } else {
                                                    TEXT_MUTED
                                                }))
                                                .child(in_name),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    small_toggle(
                                                        format!("out-route-{bus_idx}-{}", in_cid.0),
                                                        if connected { "ON" } else { "OFF" },
                                                        connected,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.apply_send_update(
                                                            in_cid, bus_id, level_db, mode,
                                                            !connected,
                                                        );
                                                        cx.notify();
                                                    })),
                                                )
                                                .when(connected, |row| {
                                                    let tap_id =
                                                        format!("out-tap-{bus_idx}-{}", in_cid.0);
                                                    row.child(with_abbreviated_tooltip(
                                                        small_toggle(
                                                            tap_id.clone(),
                                                            tap_label,
                                                            mode == PrePostMode::PreFader,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                let next_mode = match mode {
                                                                    PrePostMode::PreFader => {
                                                                        PrePostMode::PostFader
                                                                    }
                                                                    PrePostMode::PostFader => {
                                                                        PrePostMode::PreFader
                                                                    }
                                                                };
                                                                this.apply_send_update(
                                                                    in_cid, bus_id, level_db,
                                                                    next_mode, true,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                        tap_id,
                                                        tap_label,
                                                        cx,
                                                    ))
                                                }),
                                        ),
                                );
                            }
                        }
                    }

                    // Sidechain Ducking section for selected Input or OutputBus
                    let duck_rules = self.channel_ducking_rules(cid);
                    let has_eligible_trigger = self
                        .bridge
                        .as_ref()
                        .is_some_and(|b| !b.eligible_ducking_triggers(cid).is_empty());
                    content = content.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt_1()
                            .border_t_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("Sidechain Ducking:"),
                            )
                            .when(has_eligible_trigger, |row| {
                                row.child(
                                    small_toggle_with_icon(
                                        format!("insp-duck-add-{}", cid.0),
                                        render_svg_icon(
                                            IconKind::Plus,
                                            ICON_SIZE_XS_PX,
                                            TEXT_PRIMARY,
                                        ),
                                        "Duck",
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.add_ducking_rule_for_channel(cid);
                                            cx.notify();
                                        },
                                    )),
                                )
                            }),
                    );
                    for rule in duck_rules {
                        let rule_id = rule.id.clone();
                        let r_toggle = rule_id.clone();
                        let r_cycle = rule_id.clone();
                        let r_del = rule_id.clone();
                        let r_th_m = rule_id.clone();
                        let r_th_p = rule_id.clone();
                        let r_rg_m = rule_id.clone();
                        let r_rg_p = rule_id.clone();
                        let r_rt_m = rule_id.clone();
                        let r_rt_p = rule_id.clone();
                        let r_at_m = rule_id.clone();
                        let r_at_p = rule_id.clone();
                        let r_hd_m = rule_id.clone();
                        let r_hd_p = rule_id.clone();
                        let r_rl_m = rule_id.clone();
                        let r_rl_p = rule_id.clone();
                        let enabled = rule.enabled;
                        let thresh = rule.threshold_db;
                        let range = rule.range_db;
                        let ratio = rule.ratio;
                        let attack = rule.attack_ms;
                        let hold = rule.hold_ms;
                        let release = rule.release_ms;

                        content = content.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .p_1()
                                .rounded_sm()
                                .bg(rgb(BG_PANEL))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            small_toggle(
                                                format!("insp-duck-trig-{rule_id}"),
                                                format!("Trig: {}", rule.trigger_source_id),
                                                false,
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.cycle_ducking_trigger(cid, &r_cycle);
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap_1()
                                                .child(
                                                    small_toggle(
                                                        format!("insp-duck-en-{rule_id}"),
                                                        if enabled { "ON" } else { "OFF" },
                                                        enabled,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.toggle_ducking_rule_enabled(
                                                            &r_toggle, !enabled,
                                                        );
                                                        cx.notify();
                                                    })),
                                                )
                                                .child(
                                                    small_icon_toggle(
                                                        format!("insp-duck-rm-{rule_id}"),
                                                        render_svg_icon(
                                                            IconKind::Close,
                                                            ICON_SIZE_XS_PX,
                                                            TEXT_PRIMARY,
                                                        ),
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.remove_ducking_rule(&r_del);
                                                        cx.notify();
                                                    })),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(TEXT_MUTED))
                                                .child(format!("Thresh {thresh:+.0}dB")),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap_1()
                                                .child(
                                                    small_toggle(
                                                        format!("insp-duck-thm-{rule_id}"),
                                                        "-",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_th_m,
                                                            DuckingRuleUpdate {
                                                                threshold_db: Some(
                                                                    (thresh - 3.0).clamp(
                                                                        DUCKING_THRESHOLD_DB_MIN,
                                                                        DUCKING_THRESHOLD_DB_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                )
                                                .child(
                                                    small_toggle(
                                                        format!("insp-duck-thp-{rule_id}"),
                                                        "+",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_th_p,
                                                            DuckingRuleUpdate {
                                                                threshold_db: Some(
                                                                    (thresh + 3.0).clamp(
                                                                        DUCKING_THRESHOLD_DB_MIN,
                                                                        DUCKING_THRESHOLD_DB_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                                                format!("Range {range:+.0}dB | {ratio:.1}:1"),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap_1()
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rgm-{rule_id}"),
                                                        "-R",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rg_m,
                                                            DuckingRuleUpdate {
                                                                range_db: Some(
                                                                    (range - 3.0).clamp(
                                                                        DUCKING_RANGE_DB_MIN,
                                                                        DUCKING_RANGE_DB_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rgm-{rule_id}"),
                                                    "-R",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rgp-{rule_id}"),
                                                        "+R",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rg_p,
                                                            DuckingRuleUpdate {
                                                                range_db: Some(
                                                                    (range + 3.0).clamp(
                                                                        DUCKING_RANGE_DB_MIN,
                                                                        DUCKING_RANGE_DB_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rgp-{rule_id}"),
                                                    "+R",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rtm-{rule_id}"),
                                                        "-:",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rt_m,
                                                            DuckingRuleUpdate {
                                                                ratio: Some((ratio - 1.0).clamp(
                                                                    DUCKING_RATIO_MIN,
                                                                    DUCKING_RATIO_MAX,
                                                                )),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rtm-{rule_id}"),
                                                    "-:",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rtp-{rule_id}"),
                                                        "+:",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rt_p,
                                                            DuckingRuleUpdate {
                                                                ratio: Some((ratio + 1.0).clamp(
                                                                    DUCKING_RATIO_MIN,
                                                                    DUCKING_RATIO_MAX,
                                                                )),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rtp-{rule_id}"),
                                                    "+:",
                                                    cx,
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                                            format!("A:{attack:.0} H:{hold:.0} R:{release:.0}ms"),
                                        ))
                                        .child(
                                            div()
                                                .flex()
                                                .gap_1()
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-atm-{rule_id}"),
                                                        "-A",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_at_m,
                                                            DuckingRuleUpdate {
                                                                attack_ms: Some(
                                                                    (attack - 5.0).clamp(
                                                                        DUCKING_ATTACK_MS_MIN,
                                                                        DUCKING_ATTACK_MS_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-atm-{rule_id}"),
                                                    "-A",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-atp-{rule_id}"),
                                                        "+A",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_at_p,
                                                            DuckingRuleUpdate {
                                                                attack_ms: Some(
                                                                    (attack + 5.0).clamp(
                                                                        DUCKING_ATTACK_MS_MIN,
                                                                        DUCKING_ATTACK_MS_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-atp-{rule_id}"),
                                                    "+A",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-hdm-{rule_id}"),
                                                        "-H",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_hd_m,
                                                            DuckingRuleUpdate {
                                                                hold_ms: Some((hold - 25.0).clamp(
                                                                    DUCKING_HOLD_MS_MIN,
                                                                    DUCKING_HOLD_MS_MAX,
                                                                )),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-hdm-{rule_id}"),
                                                    "-H",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-hdp-{rule_id}"),
                                                        "+H",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_hd_p,
                                                            DuckingRuleUpdate {
                                                                hold_ms: Some((hold + 25.0).clamp(
                                                                    DUCKING_HOLD_MS_MIN,
                                                                    DUCKING_HOLD_MS_MAX,
                                                                )),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-hdp-{rule_id}"),
                                                    "+H",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rlm-{rule_id}"),
                                                        "-R",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rl_m,
                                                            DuckingRuleUpdate {
                                                                release_ms: Some(
                                                                    (release - 50.0).clamp(
                                                                        DUCKING_RELEASE_MS_MIN,
                                                                        DUCKING_RELEASE_MS_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rlm-{rule_id}"),
                                                    "-R",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rlp-{rule_id}"),
                                                        "+R",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rl_p,
                                                            DuckingRuleUpdate {
                                                                release_ms: Some(
                                                                    (release + 50.0).clamp(
                                                                        DUCKING_RELEASE_MS_MIN,
                                                                        DUCKING_RELEASE_MS_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rlp-{rule_id}"),
                                                    "+R",
                                                    cx,
                                                )),
                                        ),
                                ),
                        );
                    }
                }
            }
            Some(SelectionTarget::Group(gid)) => {
                if let Some(grp) = self.state.group(gid) {
                    let target = SelectionTarget::Group(gid);
                    let editing = self.inline_rename.as_ref().filter(|r| r.target == target);
                    let header = if let Some(rename) = editing {
                        self.render_inline_rename_row(rename, cx).into_any_element()
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .id("insp-title-grp")
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .on_click(cx.listener(
                                        move |this, event: &ClickEvent, window, cx| {
                                            if event.click_count() >= 2 {
                                                this.begin_inline_rename(target, window, cx);
                                                cx.notify();
                                            }
                                        },
                                    ))
                                    .child(format!("Group Inspector: {}", grp.name)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        small_toggle("insp-rename-grp", "Rename", false).on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.begin_inline_rename(target, window, cx);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle("insp-remove-grp", "Remove", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.request_delete_group_consent(gid);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
                            .into_any_element()
                    };
                    content = content
                        .child(header)
                        .when(grp.direction == IoDirection::Output, |col| {
                            col.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(with_abbreviated_tooltip(
                                        on_off_toggle("insp-grp-en", grp.enabled).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                let cur = this
                                                    .state
                                                    .group(gid)
                                                    .is_some_and(|g| g.enabled);
                                                this.apply_group_enabled(gid, !cur);
                                                cx.notify();
                                            }),
                                        ),
                                        "insp-grp-en",
                                        on_off_toggle_label(grp.enabled),
                                        cx,
                                    ))
                                    .child(
                                        small_toggle("insp-grp-mon", "Monitor", grp.monitor)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let cur = this
                                                    .state
                                                    .group(gid)
                                                    .is_some_and(|g| g.monitor);
                                                this.apply_group_monitor(gid, !cur);
                                                cx.notify();
                                            })),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child(format!("Group Gain: {:+.1} dB", grp.gain_db)),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .child(small_toggle("grp-gain-m", "-3 dB", false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(g) = this.state.group(gid) {
                                            let v = g.gain_db - 3.0;
                                            this.apply_group_gain_db(gid, v);
                                            cx.notify();
                                        }
                                    }),
                                ))
                                .child(small_toggle("grp-gain-p", "+3 dB", false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(g) = this.state.group(gid) {
                                            let v = g.gain_db + 3.0;
                                            this.apply_group_gain_db(gid, v);
                                            cx.notify();
                                        }
                                    }),
                                )),
                        );
                }
            }
            None => match self.state.inspector_empty_state() {
                InspectorEmptyState::NoDevicesConfigured => {
                    content = content.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child("Get started"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("Add an input or output device first to inspect and adjust mixer parameters."),
                            )
                            .child(self.render_io_picker_buttons("insp-empty", cx)),
                    );
                }
                InspectorEmptyState::NothingSelected | InspectorEmptyState::Selected => {
                    content =
                        content.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                            "Select a channel or group from the left list to inspect details.",
                        ));
                }
            },
        }

        let desired_h = clamp_inspector_height(self.inspector_height_px);
        let effective_h = match *self.sidebar_body_bounds.borrow() {
            Some(b) => {
                let available_px = (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0);
                effective_panel_height(
                    desired_h,
                    INSPECTOR_HEIGHT_MIN_PX,
                    available_px,
                    SIDEBAR_LIST_MIN_HEIGHT_PX,
                )
            }
            None => desired_h,
        };

        div()
            .id("inspector-scroll")
            .debug_selector(|| "inspector-scroll".to_string())
            .h(px(effective_h))
            .flex_shrink_0()
            .p_2()
            .border_t_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_CARD))
            .overflow_y_scroll()
            .child(content)
    }

    fn begin_pane_height_drag(&mut self, target: PaneHeightDragTarget, start_mouse_y: f32) {
        let (start_value, container_height_px) = match target {
            PaneHeightDragTarget::SplitRatio => (
                self.split_ratio,
                self.split_body_bounds
                    .borrow()
                    .map(|b| (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0))
                    .unwrap_or(0.0),
            ),
            PaneHeightDragTarget::EqPanelHeight => (
                self.eq_panel_height_px,
                self.center_pane_bounds
                    .borrow()
                    .map(|b| f32::from(b.size.height))
                    .unwrap_or(0.0),
            ),
            PaneHeightDragTarget::BottomDeckHeight => (
                self.deck_height_px,
                self.window_root_bounds
                    .borrow()
                    .map(|b| f32::from(b.size.height))
                    .unwrap_or(0.0),
            ),
            PaneHeightDragTarget::InspectorHeight => {
                let container_height_px = self
                    .sidebar_body_bounds
                    .borrow()
                    .map(|b| (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0))
                    .unwrap_or(0.0);
                let start_value = if container_height_px > 0.0 {
                    effective_panel_height(
                        self.inspector_height_px,
                        INSPECTOR_HEIGHT_MIN_PX,
                        container_height_px,
                        SIDEBAR_LIST_MIN_HEIGHT_PX,
                    )
                    .max(INSPECTOR_HEIGHT_MIN_PX)
                } else {
                    clamp_inspector_height(self.inspector_height_px)
                };
                (start_value, container_height_px)
            }
        };
        self.pane_height_drag = Some(PaneHeightDragState {
            target,
            start_mouse_y,
            start_value,
            container_height_px,
        });
    }

    fn update_pane_height_drag(&mut self, current_mouse_y: f32) -> bool {
        let Some(drag) = self.pane_height_drag else {
            return false;
        };
        let next = apply_pane_height_drag(drag, current_mouse_y);
        match drag.target {
            PaneHeightDragTarget::SplitRatio => self.split_ratio = next,
            PaneHeightDragTarget::EqPanelHeight => self.eq_panel_height_px = next,
            PaneHeightDragTarget::BottomDeckHeight => self.deck_height_px = next,
            PaneHeightDragTarget::InspectorHeight => self.inspector_height_px = next,
        }
        true
    }

    pub(crate) fn persist_ui_layout(&mut self) {
        let layout = UiLayoutConfig {
            split_ratio: self.split_ratio,
            eq_panel_height_px: self.eq_panel_height_px,
            deck_height_px: self.deck_height_px,
            inspector_height_px: self.inspector_height_px,
            center_pane_mode: self.state.center_pane_mode,
            right_pane_collapsed: self.state.right_pane_collapsed,
            sidebar_tab: self.sidebar_tab,
            show_eq_panel: self.show_eq_panel,
            se_panel_collapsed: self.se_panel_collapsed,
            se_selected_queue_id: self.se_selected_queue_id.clone(),
            waveform_scope: self.state.waveform_scope,
            timebase: self.state.timebase,
            graph_zoom: self.graph_zoom,
            graph_pan_x: self.graph_pan.0,
            graph_pan_y: self.graph_pan.1,
            waveform_zoom: self.waveform_zoom,
            waveform_time_zoom: self.waveform_time_zoom,
        };
        if let Some(bridge) = &mut self.bridge {
            bridge.set_ui_layout(layout);
            self.sync_desired_from_bridge();
        }
    }

    fn finish_pane_height_drag(&mut self) -> bool {
        let Some(_) = self.pane_height_drag.take() else {
            return false;
        };
        self.persist_ui_layout();
        true
    }

    fn render_pane_height_divider(
        &self,
        id: &'static str,
        target: PaneHeightDragTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .w_full()
            .h(px(PANE_DIVIDER_HEIGHT_PX))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor_row_resize()
            .bg(rgb(BG_WINDOW))
            .hover(|s| s.bg(rgb(BORDER_SUBTLE)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.begin_pane_height_drag(target, event.position.y.into());
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(36.0))
                    .h(px(2.0))
                    .rounded_full()
                    .bg(rgb(BORDER_SUBTLE)),
            )
    }

    /// Returns the active states `(waveform, node_editor, eq_panel, split)` of the center toolbar buttons (ADR 0102).
    #[must_use]
    pub const fn center_toolbar_active_states(&self) -> (bool, bool, bool, bool) {
        (
            self.state.center_pane_mode.is_waveform_visible(),
            self.state.center_pane_mode.is_node_editor_visible(),
            self.show_eq_panel,
            matches!(self.state.center_pane_mode, CenterPaneMode::Split),
        )
    }

    fn render_center_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.state.center_pane_mode;
        let (wf_active, ne_active, eq_active, split_active) = self.center_toolbar_active_states();

        let center_toolbar = div()
            .id("center-toolbar")
            .debug_selector(|| "center-toolbar".to_string())
            .w_full()
            .min_h(px(40.0))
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
            );

        let (tracks, waveform_toolbar) = if mode.is_waveform_visible() {
            let scope = self.state.waveform_scope;
            let timebase = self.state.timebase;
            let waveform_zoom = UiLayoutConfig::clamp_waveform_zoom(self.waveform_zoom);
            let waveform_time_zoom =
                UiLayoutConfig::clamp_waveform_time_zoom(self.waveform_time_zoom);
            let frozen = self.state.frozen;
            let visible_channels = self.state.visible_waveform_channels();
            self.waveform_scratch_buckets.borrow_mut().clear();

            let mut tracks = div()
                .id("waveform-tracks")
                .min_h_full()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| {
                    if ev.modifiers.platform || ev.modifiers.control {
                        let delta_y: f32 = ev.delta.pixel_delta(px(16.0)).y.into();
                        if ev.modifiers.shift {
                            if let Some(new_zoom) =
                                scroll_waveform_zoom(this.waveform_zoom, delta_y, true)
                            {
                                this.waveform_zoom = new_zoom;
                                this.persist_ui_layout();
                                cx.notify();
                            }
                        } else if let Some(new_time_zoom) =
                            scroll_waveform_time_zoom(this.waveform_time_zoom, delta_y)
                        {
                            this.waveform_time_zoom = new_time_zoom;
                            this.persist_ui_layout();
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }
                }));
            match self.state.waveform_empty_state() {
                WaveformEmptyState::None => {
                    let visible_track_count = visible_channels.len();
                    for ch in visible_channels {
                        let cid = ch.id;
                        let history = self.state.histories.get(&cid);
                        tracks = tracks.child(self.render_waveform_track(
                            ch,
                            history,
                            timebase,
                            visible_track_count,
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
                        .child(self.render_io_picker_buttons("wf-empty", cx)),
                    );
                }
                WaveformEmptyState::NoEnabledChannels => {
                    tracks = tracks.child(
                        empty_state_card(
                            "No enabled channels",
                            "Enable a channel in the sidebar or switch the waveform scope to All.",
                        )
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
                        .child(
                            pill_button("wf-selected-show-all", "Show All Channels", false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.waveform_scope = WaveformScope::All;
                                    this.persist_ui_layout();
                                    cx.notify();
                                })),
                        ),
                    );
                }
            }

            let is_browser_demo = self.trial_banner.target == RuntimeTarget::BrowserDemo;
            let current_frames = self.active_buffer_preset_frames();
            let waveform_toolbar = div()
                .id("waveform-toolbar")
                .debug_selector(|| "waveform-toolbar".to_string())
                .w_full()
                .min_h(px(40.0))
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
                .gap_x_2()
                .gap_y_1()
                .child(
                    div()
                        .max_w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            pill_button(
                                "waveform-enabled-only",
                                "Enabled Only",
                                scope == WaveformScope::EnabledOnly,
                            )
                            .flex_shrink_0()
                            .debug_selector(|| "waveform-enabled-only".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.toggle_waveform_enabled_only();
                                this.persist_ui_layout();
                                cx.notify();
                            })),
                        )
                        .child(
                            pill_button("scope-all", "All", scope == WaveformScope::All)
                                .flex_shrink_0()
                                .debug_selector(|| "scope-all".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.waveform_scope = WaveformScope::All;
                                    this.persist_ui_layout();
                                    cx.notify();
                                })),
                        )
                        .child(
                            pill_button(
                                "scope-selected",
                                "Selected",
                                scope == WaveformScope::SelectedOnly,
                            )
                            .flex_shrink_0()
                            .debug_selector(|| "scope-selected".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.waveform_scope = WaveformScope::SelectedOnly;
                                this.persist_ui_layout();
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    div()
                        .max_w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            pill_button("tb-100ms", "100 ms", timebase == Timebase::Ms100)
                                .flex_shrink_0()
                                .debug_selector(|| "tb-100ms".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.timebase = Timebase::Ms100;
                                    this.persist_ui_layout();
                                    cx.notify();
                                })),
                        )
                        .child(
                            pill_button("tb-250ms", "250 ms", timebase == Timebase::Ms250)
                                .flex_shrink_0()
                                .debug_selector(|| "tb-250ms".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.timebase = Timebase::Ms250;
                                    this.persist_ui_layout();
                                    cx.notify();
                                })),
                        )
                        .child(
                            pill_button("tb-500ms", "500 ms", timebase == Timebase::Ms500)
                                .flex_shrink_0()
                                .debug_selector(|| "tb-500ms".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.timebase = Timebase::Ms500;
                                    this.persist_ui_layout();
                                    cx.notify();
                                })),
                        )
                        .child(
                            pill_button("tb-2s", "2 s", timebase == Timebase::Sec2)
                                .flex_shrink_0()
                                .debug_selector(|| "tb-2s".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.timebase = Timebase::Sec2;
                                    this.persist_ui_layout();
                                    cx.notify();
                                })),
                        )
                        .child(
                            pill_button("tb-10s", "10 s", timebase == Timebase::Sec10)
                                .flex_shrink_0()
                                .debug_selector(|| "tb-10s".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.timebase = Timebase::Sec10;
                                    this.persist_ui_layout();
                                    cx.notify();
                                })),
                        )
                        .child(
                            pill_button(
                                "freeze-toggle",
                                if frozen { "FROZEN" } else { "Freeze" },
                                frozen,
                            )
                            .flex_shrink_0()
                            .debug_selector(|| "freeze-toggle".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.toggle_freeze();
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    div()
                        .max_w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("T:"),
                        )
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
                )
                .child(
                    div()
                        .max_w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("V:"),
                        )
                        .child(render_zoom_controls(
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
                        )),
                )
                .when(!is_browser_demo, |group| {
                    let mut selector = div()
                        .id("waveform-buffer-presets")
                        .debug_selector(|| "waveform-buffer-presets".to_string())
                        .max_w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Buf:"),
                        );
                    let switching = self.is_buffer_switch_in_progress();
                    for preset in voxid::config::BUFFER_FRAME_PRESETS {
                        let active = current_frames == preset;
                        if switching {
                            selector = selector.child(
                                pill_button_disabled(
                                    format!("buffer-preset-{preset}"),
                                    format!("{preset}"),
                                )
                                .flex_shrink_0()
                                .debug_selector(move || format!("buffer-preset-{preset}")),
                            );
                        } else {
                            selector = selector.child(
                                pill_button(
                                    format!("buffer-preset-{preset}"),
                                    format!("{preset}"),
                                    active,
                                )
                                .flex_shrink_0()
                                .debug_selector(move || format!("buffer-preset-{preset}"))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.apply_buffer_frames(preset);
                                        cx.notify();
                                    },
                                )),
                            );
                        }
                    }
                    group.child(selector)
                });
            (Some(tracks), Some(waveform_toolbar))
        } else {
            (None, None)
        };

        let body = match mode {
            CenterPaneMode::Waveform2D => div()
                .flex_1()
                .min_h(px(0.0))
                .overflow_hidden()
                .flex()
                .flex_col()
                .children(waveform_toolbar)
                .child(
                    div()
                        .id("waveform-scroll")
                        .debug_selector(|| "waveform-scroll".to_string())
                        .flex_1()
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .track_scroll(&self.waveform_scroll_handle)
                        .children(tracks),
                )
                .into_any_element(),
            CenterPaneMode::NodeEditor => div()
                .flex_1()
                .min_h(px(0.0))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(self.render_node_editor(cx))
                .into_any_element(),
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
                    .child(self.render_node_editor(cx));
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
                            .child(
                                div()
                                    .id("waveform-scroll-split")
                                    .debug_selector(|| "waveform-scroll-split".to_string())
                                    .flex_1()
                                    .min_h(px(0.0))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.waveform_scroll_handle)
                                    .children(tracks),
                            ),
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
            .child(center_toolbar)
            .child(body);
        if self.show_eq_panel {
            root_col = root_col
                .child(self.render_pane_height_divider(
                    "eq-height-divider",
                    PaneHeightDragTarget::EqPanelHeight,
                    cx,
                ))
                .child(self.render_eq_panel(cx));
        }
        root_col
    }

    fn render_waveform_track(
        &self,
        ch: &ChannelMixerState,
        history: Option<&TrackWaveformHistory>,
        timebase: Timebase,
        visible_tracks: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.waveform_track_build_count_for_test.set(
            self.waveform_track_build_count_for_test
                .get()
                .saturating_add(1),
        );
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_RENDER_WAVEFORM);
        let cid = ch.id;
        let waveform_zoom = self.waveform_zoom;
        let waveform_time_zoom = self.waveform_time_zoom;
        let meter_levels = TrackMeterLevels::from_channel_and_history(ch, history);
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
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(ch.name.clone()),
                    )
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
                                div()
                                    .id(SharedString::from(format!("clip-{}", cid.0)))
                                    .px_2()
                                    .py(px(1.0))
                                    .rounded_sm()
                                    .bg(rgb(if clip_latched { ACCENT_RED } else { BG_CARD }))
                                    .text_xs()
                                    .text_color(rgb(if clip_latched {
                                        0xffffff
                                    } else {
                                        TEXT_MUTED
                                    }))
                                    .child("CLIP")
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
                    .h(px(84.0))
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .debug_selector(move || format!("waveform-canvas-{}", cid.0))
                            .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| {
                                let delta_y: f32 = ev.delta.pixel_delta(px(16.0)).y.into();
                                if ev.modifiers.shift {
                                    if let Some(new_zoom) =
                                        scroll_waveform_zoom(this.waveform_zoom, delta_y, true)
                                    {
                                        this.waveform_zoom = new_zoom;
                                        this.persist_ui_layout();
                                        cx.notify();
                                    }
                                } else if let Some(new_time_zoom) =
                                    scroll_waveform_time_zoom(this.waveform_time_zoom, delta_y)
                                {
                                    this.waveform_time_zoom = new_time_zoom;
                                    this.persist_ui_layout();
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }))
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
                    .child(render_vertical_stereo_meters(meter_levels)),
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
    #[cfg(all(unix, not(target_family = "wasm")))]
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
        let prev = self.desired_config.clone();
        let norm = next.normalized();
        self.desired_config = norm.clone();
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.commit(norm)
        {
            self.desired_config = prev;
            self.last_error = Some(err.to_string());
            return false;
        }
        self.push_config_undo(prev);
        self.project_desired_config_into_state();
        true
    }

    /// Applies an updated [`ParametricEqConfig`] to Master EQ and the engine (ADR 0040, ADR 0073).
    pub fn apply_active_eq_config(&mut self, eq: ParametricEqConfig) {
        self.commit_config_live(crate::state_actions::StateAction::SetMasterEq { eq });
    }

    /// Updates a specific band (initializing default 4-band EQ if empty) and syncs to config/runtime (ADR 0040).
    pub fn update_active_eq_band(&mut self, band_idx: usize, f: impl FnOnce(&mut EqBandConfig)) {
        if band_idx >= MAX_EQ_BANDS {
            return;
        }
        let mut eq = self.active_eq_config();
        if eq.bands.is_empty() {
            eq = ParametricEqConfig::default_4band();
        }
        while eq.bands.len() <= band_idx && eq.bands.len() < MAX_EQ_BANDS {
            eq.bands.push(EqBandConfig::default());
        }
        if let Some(band) = eq.bands.get_mut(band_idx) {
            f(band);
            *band = band.clamped();
        }
        self.apply_active_eq_config(eq);
    }

    /// Toggles bypass on the active EQ (ADR 0040).
    pub fn toggle_active_eq_bypass(&mut self) {
        let mut eq = self.active_eq_config();
        eq.bypass = !eq.bypass;
        self.apply_active_eq_config(eq);
    }

    /// Appends a new peaking band (up to `MAX_EQ_BANDS`) to the active EQ (ADR 0040).
    pub fn add_active_eq_band(&mut self) -> bool {
        let mut eq = self.active_eq_config();
        if eq.bands.is_empty() {
            eq = ParametricEqConfig::default_4band();
            self.apply_active_eq_config(eq);
            return true;
        }
        if eq.bands.len() >= MAX_EQ_BANDS {
            return false;
        }
        eq.bands.push(EqBandConfig::default());
        self.eq_selected_band = eq.bands.len() - 1;
        self.apply_active_eq_config(eq);
        true
    }

    /// Removes the specified band from the active EQ (ADR 0040).
    pub fn remove_active_eq_band(&mut self, band_idx: usize) -> bool {
        let mut eq = self.active_eq_config();
        if band_idx >= eq.bands.len() {
            return false;
        }
        eq.bands.remove(band_idx);
        if self.eq_selected_band >= eq.bands.len() {
            self.eq_selected_band = eq.bands.len().saturating_sub(1);
        }
        self.apply_active_eq_config(eq);
        true
    }

    /// Returns the active `VoiceConversion` node for the right-pane Voice Conversion panel (ADR 0046).
    #[must_use]
    pub fn active_voice_conversion_node(&self) -> Option<voxid::config::GraphNodeConfig> {
        let cfg = self.config_snapshot();
        let graph = cfg.graph.as_ref()?;
        let ordered = graph
            .validate_and_sort(&cfg.inputs, &cfg.outputs)
            .unwrap_or_else(|_| graph.nodes.iter().map(|n| n.id.clone()).collect());
        resolve_active_voice_conversion_node(graph, self.state.graph_selection.as_ref(), &ordered)
            .cloned()
    }

    fn render_eq_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_RENDER_EQ_PANEL);
        let eq = self.active_eq_config();
        let sr = self.state.audio_status.sample_rate_hz.max(1) as f32;
        let selected_band = self.eq_selected_band.min(eq.bands.len().saturating_sub(1));

        let legacy_eq_count = self.active_legacy_device_eq_count();

        let header = div()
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
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Master EQ"),
                    )
                    .when(legacy_eq_count > 0, |el| {
                        el.child(
                            div()
                                .id("eq-legacy-device-badge")
                                .debug_selector(|| "eq-legacy-device-badge".to_string())
                                .px_1()
                                .rounded_sm()
                                .bg(rgb(0x451a03))
                                .border_1()
                                .border_color(rgb(0xf59e0b))
                                .text_xs()
                                .text_color(rgb(0xfbbf24))
                                .child(format!("Device EQ Active ({legacy_eq_count})")),
                        )
                        .child(
                            small_toggle("eq-legacy-device-clear", "Clear", false)
                                .debug_selector(|| "eq-legacy-device-clear".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_all_legacy_device_eq_with_undo();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        small_toggle("eq-bypass", "Bypass", eq.bypass).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.toggle_active_eq_bypass();
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        small_toggle_with_icon(
                            "eq-add-band",
                            render_svg_icon(IconKind::Plus, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                            "Band",
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.add_active_eq_band();
                            cx.notify();
                        })),
                    )
                    .child(
                        small_toggle_with_icon(
                            "eq-rem-band",
                            render_svg_icon(IconKind::Minus, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                            "Band",
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_active_eq_band(selected_band);
                            cx.notify();
                        })),
                    ),
            );

        let eq_for_canvas = eq.clone();
        let eq_curve_cache = Rc::clone(&self.eq_curve_cache);
        let bounds_cell_paint = Rc::clone(&self.eq_curve_bounds);
        let curve_box = div()
            .id("eq-curve-box")
            .w_full()
            .flex_1()
            .min_h(px(EQ_CURVE_MIN_HEIGHT_PX))
            .rounded_sm()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(0x10131a))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    if this.pane_height_drag.is_some() {
                        return;
                    }
                    let Some(bounds) = *this.eq_curve_bounds.borrow() else {
                        return;
                    };
                    let eq_now = this.active_eq_config();
                    if eq_now.bands.is_empty() {
                        return;
                    }
                    let w: f32 = bounds.size.width.into();
                    let h: f32 = bounds.size.height.into();
                    if w <= 2.0 || h <= 2.0 {
                        return;
                    }
                    let x0: f32 = bounds.origin.x.into();
                    let y0: f32 = bounds.origin.y.into();
                    let mx: f32 = event.position.x.into();
                    let my: f32 = event.position.y.into();
                    let mut best_idx = this.eq_selected_band.min(eq_now.bands.len() - 1);
                    let mut best_dist = f32::MAX;
                    for (idx, b) in eq_now.bands.iter().enumerate() {
                        let (ntx, nty) = eq_band_handle_norm_pos(*b);
                        let bx = x0 + ntx * w;
                        let by = y0 + nty * h;
                        let d2 = (mx - bx) * (mx - bx) + (my - by) * (my - by);
                        if d2 < best_dist {
                            best_dist = d2;
                            best_idx = idx;
                        }
                    }
                    this.eq_selected_band = best_idx;
                    this.eq_dragging_band = Some(best_idx);
                    if let Some((tx, ty)) = Self::eq_curve_norm_from_pos(bounds, event.position) {
                        this.update_active_eq_band(best_idx, |b| {
                            let (freq, gain, q) = eq_curve_drag_params_from_norm(
                                b.filter_type,
                                tx,
                                ty,
                                b.gain_db,
                                b.q,
                            );
                            b.freq_hz = freq;
                            b.gain_db = gain;
                            b.q = q;
                        });
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    if this.pane_height_drag.is_some() {
                        return;
                    }
                    let Some(band_idx) = this.eq_dragging_band else {
                        return;
                    };
                    if event.pressed_button != Some(MouseButton::Left) {
                        this.eq_dragging_band = None;
                        return;
                    }
                    let Some(bounds) = *this.eq_curve_bounds.borrow() else {
                        return;
                    };
                    if let Some((tx, ty)) = Self::eq_curve_norm_from_pos(bounds, event.position) {
                        this.update_active_eq_band(band_idx, |b| {
                            let (freq, gain, q) = eq_curve_drag_params_from_norm(
                                b.filter_type,
                                tx,
                                ty,
                                b.gain_db,
                                b.q,
                            );
                            b.freq_hz = freq;
                            b.gain_db = gain;
                            b.q = q;
                        });
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.eq_dragging_band = None;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.eq_dragging_band = None;
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        *bounds_cell_paint.borrow_mut() = Some(bounds);
                        paint_eq_curve_canvas(
                            bounds,
                            &eq_for_canvas,
                            sr,
                            selected_band,
                            &mut eq_curve_cache.borrow_mut(),
                            window,
                        );
                    },
                )
                .size_full(),
            );

        let mut band_pills = div().flex().items_center().gap_1().flex_wrap();
        if eq.bands.is_empty() {
            band_pills = band_pills.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("Flat (click + Band to initialize 4-band EQ)"),
            );
        } else {
            for (idx, band) in eq.bands.iter().enumerate() {
                let label = format!("B{} {:.0}Hz", idx + 1, band.freq_hz);
                band_pills = band_pills.child(
                    pill_button(
                        SharedString::from(format!("eq-band-sel-{idx}")),
                        label,
                        idx == selected_band,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.eq_selected_band = idx;
                        cx.notify();
                    })),
                );
            }
        }

        let band_controls = if let Some(band) = eq.bands.get(selected_band).copied() {
            let mut type_buttons = div().flex().items_center().gap_1();
            for (id, label, ft) in [
                ("eq-type-hpf", "HPF", EqFilterType::HighPass),
                ("eq-type-low", "Low", EqFilterType::LowShelf),
                ("eq-type-peak", "Peak", EqFilterType::Peaking),
                ("eq-type-high", "High", EqFilterType::HighShelf),
                ("eq-type-lpf", "LPF", EqFilterType::LowPass),
            ] {
                type_buttons =
                    type_buttons.child(pill_button(id, label, band.filter_type == ft).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.set_active_eq_band_type(selected_band, ft);
                            cx.notify();
                        }),
                    ));
            }

            let slope_controls = if eq_band_uses_q_vertical_axis(band.filter_type) {
                let active_slope = normalize_eq_slope(band.slope_db_oct);
                let mut slope_row = div().flex().items_center().gap_1();
                for (id, label, slope) in [
                    ("eq-slope-12", "12dB", 12_u8),
                    ("eq-slope-24", "24dB", 24_u8),
                    ("eq-slope-48", "48dB", 48_u8),
                ] {
                    slope_row =
                        slope_row.child(pill_button(id, label, active_slope == slope).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.set_active_eq_band_slope(selected_band, slope);
                                cx.notify();
                            }),
                        ));
                }
                Some(slope_row)
            } else {
                None
            };

            let freq_value_widget = if let Some((edit_idx, ref buf, ref focus_handle)) =
                self.eq_freq_input
                && edit_idx == selected_band
            {
                div()
                    .id("eq-freq-input")
                    .px_2()
                    .py(px(2.0))
                    .rounded_sm()
                    .bg(rgb(BG_TRACK))
                    .border_1()
                    .border_color(rgb(ACCENT_BLUE))
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .track_focus(focus_handle)
                    .on_scroll(cx.listener(|this, _, _, cx| {
                        if this.dismiss_tooltip() {
                            cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        this.handle_eq_freq_input_key_down(event, cx);
                    }))
                    .child(format!("{buf}|"))
                    .into_any_element()
            } else {
                div()
                    .id("eq-freq-edit-btn")
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.begin_eq_freq_input(selected_band, band.freq_hz, window, cx);
                        cx.notify();
                    }))
                    .child(format!("{:.0} Hz", band.freq_hz))
                    .into_any_element()
            };

            let mut freq_presets = div().flex().items_center().gap_1();
            for (id, label, preset_hz) in [
                ("eq-freq-preset-80", "80Hz", 80.0_f32),
                ("eq-freq-preset-120", "120Hz", 120.0_f32),
                ("eq-freq-preset-200", "200Hz", 200.0_f32),
            ] {
                let active = (band.freq_hz - preset_hz).abs() < 0.5;
                freq_presets = freq_presets.child(pill_button(id, label, active).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.set_active_eq_band_freq(selected_band, preset_hz);
                        cx.notify();
                    }),
                ));
            }

            div()
                .flex()
                .items_center()
                .gap_2()
                .flex_wrap()
                .child(
                    small_toggle(
                        "eq-band-en",
                        if band.enabled { "On" } else { "Off" },
                        band.enabled,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_active_eq_band(selected_band, |b| b.enabled = !b.enabled);
                        cx.notify();
                    })),
                )
                .child(type_buttons)
                .children(slope_controls)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-freq-dn", "Freq-", false).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.freq_hz = (b.freq_hz * 0.85)
                                            .clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ);
                                    });
                                    cx.notify();
                                },
                            )),
                            "eq-freq-dn",
                            "Freq-",
                            cx,
                        ))
                        .child(freq_value_widget)
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-freq-up", "Freq+", false).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.freq_hz = (b.freq_hz * 1.18)
                                            .clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ);
                                    });
                                    cx.notify();
                                },
                            )),
                            "eq-freq-up",
                            "Freq+",
                            cx,
                        ))
                        .child(freq_presets),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-gain-dn", "Gain-", false).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.gain_db =
                                            (b.gain_db - 1.5).clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
                                    });
                                    cx.notify();
                                },
                            )),
                            "eq-gain-dn",
                            "Gain-",
                            cx,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(format!("{:+.1} dB", band.gain_db)),
                        )
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-gain-up", "Gain+", false).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.gain_db =
                                            (b.gain_db + 1.5).clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
                                    });
                                    cx.notify();
                                },
                            )),
                            "eq-gain-up",
                            "Gain+",
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-q-dn", "Q-", false).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.q = (b.q * 0.8).clamp(EQ_MIN_Q, EQ_MAX_Q);
                                    });
                                    cx.notify();
                                },
                            )),
                            "eq-q-dn",
                            "Q-",
                            cx,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(format!("Q {:.2}", band.q)),
                        )
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-q-up", "Q+", false).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.q = (b.q * 1.25).clamp(EQ_MIN_Q, EQ_MAX_Q);
                                    });
                                    cx.notify();
                                },
                            )),
                            "eq-q-up",
                            "Q+",
                            cx,
                        )),
                )
                .into_any_element()
        } else {
            div().into_any_element()
        };

        let desired_h = clamp_eq_panel_height(self.eq_panel_height_px);
        let effective_h = match *self.center_pane_bounds.borrow() {
            Some(b) => effective_panel_height(
                desired_h,
                EQ_PANEL_HEIGHT_MIN_PX,
                (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0),
                MAIN_PANE_MIN_HEIGHT_PX,
            ),
            None => desired_h,
        };

        let axis_width_px = if let Some(bounds) = *self.eq_curve_bounds.borrow() {
            f32::from(bounds.size.width)
        } else if let Some(center_bounds) = *self.center_pane_bounds.borrow() {
            (f32::from(center_bounds.size.width) - 18.0).max(0.0)
        } else {
            320.0
        };
        let mut axis_inner = div().relative().w_full().h_full();
        for p in plan_eq_freq_axis_labels(axis_width_px) {
            let label_el = match p.align {
                EqAxisLabelAlign::Left => div()
                    .absolute()
                    .left(px(0.0))
                    .top_0()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(p.label),
                EqAxisLabelAlign::Right => div()
                    .absolute()
                    .right(px(0.0))
                    .top_0()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(p.label),
                EqAxisLabelAlign::Center => div()
                    .absolute()
                    .left(px(p.left_px))
                    .top_0()
                    .w(px(p.right_px - p.left_px))
                    .flex()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(p.label),
            };
            axis_inner = axis_inner.child(label_el);
        }
        let freq_axis = div()
            .id("eq-freq-axis")
            .w_full()
            .h(px(EQ_FREQ_AXIS_HEIGHT_PX))
            .flex_shrink_0()
            .px(px(1.0))
            .overflow_hidden()
            .child(axis_inner);
        let curve_section = div()
            .w_full()
            .flex_1()
            .min_h(px(64.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(curve_box)
            .child(freq_axis);

        div()
            .h(px(effective_h))
            .flex_shrink_0()
            .overflow_hidden()
            .border_t_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_PANEL))
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(header)
            .child(curve_section)
            .child(band_pills)
            .child(band_controls)
    }

    fn render_right_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.state.right_pane_collapsed {
            return div().id("right-pane-collapsed").w(px(0.0)).h_full();
        }
        let (profiles, active_profile_id) = match &self.bridge {
            Some(b) => (
                b.profiles().to_vec(),
                b.active_profile_id().map(ToString::to_string),
            ),
            None => (Vec::new(), None),
        };
        let mut presets_row = div()
            .id("right-pane-profile-presets")
            .debug_selector(|| "right-pane-profile-presets".to_string())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1();
        for &preset in BUILT_IN_VOICE_PRESETS {
            let preset_id = preset.id();
            let exists = profiles.iter().any(|p| p.id == preset_id);
            let is_active = active_profile_id.as_deref() == Some(preset_id);
            let btn_id = format!("prof-preset-{preset_id}");
            let dbg_id = btn_id.clone();
            let preset_btn = if exists {
                small_toggle(btn_id, preset.display_name(), is_active)
            } else {
                small_toggle_with_icon(
                    btn_id,
                    render_svg_icon(IconKind::Plus, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                    preset.display_name(),
                    false,
                )
            };
            presets_row =
                presets_row.child(preset_btn.debug_selector(move || dbg_id.clone()).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(b) = &mut this.bridge {
                            if exists {
                                let _ = b.switch_profile(preset_id);
                            } else {
                                let _ = b.activate_preset_profile(preset);
                            }
                            this.sync_desired_from_bridge();
                        }
                        cx.notify();
                    }),
                ));
        }

        let mut profiles_list = div().flex().flex_col().gap_1();
        if profiles.is_empty() {
            profiles_list = profiles_list.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("No voice profiles yet. Click + New to create one."),
            );
        } else {
            for prof in profiles {
                let is_active = active_profile_id.as_deref() == Some(prof.id.as_str());
                let is_renaming = self
                    .profile_rename
                    .as_ref()
                    .is_some_and(|(rid, _, _)| rid == &prof.id);
                let pid_sel = prof.id.clone();
                let pid_ren = prof.id.clone();
                let pname_ren = prof.name.clone();
                let pname_dbl = prof.name.clone();
                let pid_del = prof.id.clone();

                if is_renaming && let Some((_, buf, focus_handle)) = &self.profile_rename {
                    profiles_list = profiles_list.child(
                        div()
                            .p_2()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(ACCENT_BLUE))
                            .bg(rgb(BG_CARD))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .id(SharedString::from(format!("prof-ren-input-{}", prof.id)))
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(rgb(BG_TRACK))
                                    .border_1()
                                    .border_color(rgb(ACCENT_BLUE))
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .track_focus(focus_handle)
                                    .on_key_down(cx.listener(
                                        |this, event: &KeyDownEvent, _, cx| {
                                            this.handle_profile_rename_key_down(event, cx);
                                        },
                                    ))
                                    .child(format!("{buf}|")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(
                                        small_toggle(
                                            format!("prof-ren-save-{}", prof.id),
                                            "Save",
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.commit_profile_rename();
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle(
                                            format!("prof-ren-cancel-{}", prof.id),
                                            "Cancel",
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.profile_rename = None;
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    );
                } else {
                    profiles_list = profiles_list.child(
                        div()
                            .p_2()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(if is_active {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .bg(rgb(if is_active { 0x1c283d } else { BG_CARD }))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child({
                                let prof_row_id = format!("prof-row-{}", prof.id);
                                let prof_name_tooltip = prof.name.clone();
                                with_truncated_tooltip(
                                    div()
                                        .id(SharedString::from(prof_row_id.clone()))
                                        .debug_selector({
                                            let dbg_id = prof_row_id.clone();
                                            move || dbg_id.clone()
                                        })
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .cursor_pointer()
                                        .text_xs()
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, window, cx| {
                                                if event.click_count() >= 2 {
                                                    this.begin_profile_rename(
                                                        pid_sel.clone(),
                                                        pname_dbl.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                } else if let Some(b) = &mut this.bridge {
                                                    let _ = b.switch_profile(&pid_sel);
                                                    this.sync_desired_from_bridge();
                                                }
                                                cx.notify();
                                            },
                                        ))
                                        .child(div().truncate().child(prof.name)),
                                    prof_row_id,
                                    prof_name_tooltip,
                                    12.0,
                                    Rc::clone(&self.tooltip_text_bounds_map),
                                    cx,
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        small_toggle(
                                            format!("prof-ren-{}", prof.id),
                                            "Rename",
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.begin_profile_rename(
                                                    pid_ren.clone(),
                                                    pname_ren.clone(),
                                                    window,
                                                    cx,
                                                );
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .when(!is_active, |d| {
                                        let del_id = format!("prof-del-{}", prof.id);
                                        let dbg_del = del_id.clone();
                                        d.child(with_abbreviated_tooltip(
                                            small_toggle(del_id.clone(), "Del", false)
                                                .debug_selector(move || dbg_del.clone())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(b) = &mut this.bridge {
                                                        let _ = b.delete_profile(&pid_del);
                                                    }
                                                    cx.notify();
                                                })),
                                            del_id,
                                            "Del",
                                            cx,
                                        ))
                                    }),
                            ),
                    );
                }
            }
        }

        let active_vc_node = self.active_voice_conversion_node();
        let vc_section = div()
            .id("right-pane-vc")
            .debug_selector(|| "right-pane-vc".to_string())
            .pt_2()
            .border_t_1()
            .border_color(rgb(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .debug_selector(|| "right-pane-vc-header".to_string())
                            .text_sm()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Voice Conversion"),
                    )
                    .when_some(active_vc_node.as_ref(), |hdr, node| {
                        let label = node.label.clone().unwrap_or_else(|| node.id.clone());
                        hdr.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(label))
                    }),
            )
            .child(match active_vc_node {
                Some(vc_node) => self
                    .render_voice_conversion_controls(&vc_node, "", "Calibrate 3s", cx)
                    .into_any_element(),
                None => div()
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .bg(rgb(BG_CARD))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("No Voice Conversion node in graph."),
                    )
                    .child(
                        pill_button_with_icon(
                            "vc-add-btn",
                            render_svg_icon(IconKind::Plus, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            "Add Voice Conversion",
                            false,
                        )
                        .debug_selector(|| "vc-add-btn".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.add_intermediate_node(GraphNodeKind::VoiceConversion);
                            cx.notify();
                        })),
                    )
                    .into_any_element(),
            });

        div()
            .id("right-pane-scroll")
            .w(px(280.0))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .bg(rgb(BG_PANEL))
            .border_l_1()
            .border_color(rgb(BORDER_SUBTLE))
            .p_3()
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
                            .debug_selector(|| "right-pane-profiles-header".to_string())
                            .text_sm()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Voice Profiles"),
                    )
                    .child(
                        small_toggle_with_icon(
                            "prof-add-btn",
                            render_svg_icon(IconKind::Plus, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                            "New",
                            false,
                        )
                        .debug_selector(|| "prof-add-btn".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.create_next_voice_profile();
                            cx.notify();
                        })),
                    ),
            )
            .child(presets_row)
            .child(profiles_list)
            .child(vc_section)
    }
}

impl Drop for VoxidApp {
    fn drop(&mut self) {
        if self.should_restore_os_mute_on_exit() {
            self.restore_os_output_mute_on_exit();
        }
        if let Some(bridge) = &mut self.bridge {
            let _ = bridge.shutdown();
        }
    }
}

impl Render for VoxidApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_RENDER_FRAME);
        if !self.window_activation_observed {
            self.window_activation_observed = true;
            let weak_app = cx.entity().downgrade();
            window.on_window_should_close(cx, move |_window, cx| {
                let Some(app) = weak_app.upgrade() else {
                    return true;
                };
                app.update(cx, |this, cx| {
                    let outcome = this.request_quit(QuitRequestSource::WindowClose);
                    match outcome {
                        QuitRequestOutcome::ProceedQuit(mode) => {
                            match resolve_quit_execution_action(mode, this.tray_active) {
                                QuitExecutionAction::EnterTrayResident => {
                                    apply_tray_resident_hide(cx);
                                    cx.notify();
                                    false
                                }
                                QuitExecutionAction::DetachAndExitProcess
                                | QuitExecutionAction::StopEngineAndExitProcess => {
                                    cx.quit();
                                    true
                                }
                            }
                        }
                        QuitRequestOutcome::ShowConfirmation(_) => {
                            apply_tray_resident_show(cx);
                            cx.notify();
                            false
                        }
                        QuitRequestOutcome::Ignored => {
                            cx.notify();
                            false
                        }
                    }
                })
            });
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.refresh_preflight();
                    cx.notify();
                }
            })
            .detach();
            cx.observe_window_bounds(window, |this, window, cx| {
                let b = window.bounds();
                let display_uuid = window
                    .display(cx)
                    .and_then(|d| d.uuid().ok())
                    .map(|u| u.to_string());
                let wb = voxid::config::WindowBoundsConfig {
                    x: b.origin.x.into(),
                    y: b.origin.y.into(),
                    width: b.size.width.into(),
                    height: b.size.height.into(),
                    display_uuid,
                };
                if wb.width >= 320.0
                    && wb.height >= 240.0
                    && let Some(bridge) = &mut this.bridge
                {
                    let _ = bridge.set_window_bounds(wb);
                    this.sync_desired_from_bridge();
                }
            })
            .detach();
        }
        let mut root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG_WINDOW))
            .text_color(rgb(TEXT_PRIMARY))
            .track_focus(&self.root_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    let mut changed = this.dismiss_tooltip();
                    if this.active_picker.is_some() {
                        this.active_picker = None;
                        this.picker_search_query.clear();
                        changed = true;
                    }
                    if this.channel_context_menu.is_some() {
                        this.close_channel_context_menu();
                        changed = true;
                    }
                    if this.group_context_menu.is_some() {
                        this.group_context_menu = None;
                        changed = true;
                    }
                    if this.stage_rename.is_some() {
                        this.commit_stage_rename();
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }),
            )
            .on_scroll(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if this.dismiss_tooltip() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if is_quit_shortcut(&event.keystroke) {
                    let outcome = this.request_quit(QuitRequestSource::CmdQ);
                    cx.notify();
                    cx.stop_propagation();
                    match outcome {
                        QuitRequestOutcome::ProceedQuit(mode) => {
                            match resolve_quit_execution_action(mode, this.tray_active) {
                                QuitExecutionAction::EnterTrayResident => {
                                    apply_tray_resident_hide(cx);
                                }
                                QuitExecutionAction::DetachAndExitProcess
                                | QuitExecutionAction::StopEngineAndExitProcess => {
                                    cx.quit();
                                }
                            }
                        }
                        QuitRequestOutcome::ShowConfirmation(_) => {
                            apply_tray_resident_show(cx);
                        }
                        QuitRequestOutcome::Ignored => {}
                    }
                    return;
                }
                if is_settings_shortcut(&event.keystroke) {
                    this.toggle_settings_panel();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                let key = event.keystroke.key.as_str();
                let cmd_or_ctrl =
                    event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
                if cmd_or_ctrl
                    && !event.keystroke.modifiers.alt
                    && event.keystroke.key.eq_ignore_ascii_case("z")
                    && !this.is_text_input_focused()
                {
                    let changed = if event.keystroke.modifiers.shift {
                        this.redo_graph()
                    } else {
                        this.undo_graph()
                    };
                    if changed {
                        cx.notify();
                    }
                    return;
                }
                if key == "escape" {
                    if this.cancel_quit_confirmation() {
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    if this.degraded_diagnosis_modal.open {
                        this.close_degraded_diagnosis_modal();
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    let mut changed = this.dismiss_tooltip();
                    if this.active_picker.is_some() {
                        this.active_picker = None;
                        this.picker_search_query.clear();
                        changed = true;
                    }
                    if this.channel_context_menu.is_some() {
                        this.close_channel_context_menu();
                        changed = true;
                    }
                    if this.group_context_menu.is_some() {
                        this.group_context_menu = None;
                        changed = true;
                    }
                    if this.se_search_focused {
                        this.se_search_focused = false;
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                    return;
                }
                if matches!(key, "delete" | "backspace")
                    && !this.is_text_input_focused()
                    && this.state.center_pane_mode == CenterPaneMode::NodeEditor
                    && this.state.graph_selection.is_some()
                {
                    this.delete_selected_graph_target();
                    cx.notify();
                    return;
                }
                if this.se_search_focused {
                    if key == "backspace" {
                        this.se_search_query.pop();
                        this.se_page_index = 0;
                        cx.notify();
                    } else if let Some(ch) = &event.keystroke.key_char
                        && !ch.is_empty()
                        && !event.keystroke.modifiers.control
                        && !event.keystroke.modifiers.platform
                    {
                        this.se_search_query.push_str(ch);
                        this.se_page_index = 0;
                        cx.notify();
                    }
                    return;
                }
                if this.active_picker.is_none()
                    && this.inline_rename.is_none()
                    && this.active_asset_text_field.is_none()
                    && this.profile_rename.is_none()
                    && this.handle_se_shortcut(key)
                {
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.update_pane_height_drag(event.position.y.into()) {
                    cx.notify();
                    return;
                }
                if let Some(drag) = this.dragging_dsp_param.clone() {
                    if event.pressed_button != Some(MouseButton::Left) {
                        if this.finish_dsp_param_drag() {
                            cx.notify();
                        }
                        return;
                    }
                    if drag.width > 1.0 {
                        let pos_x: f32 = event.position.x.into();
                        let ratio = ((pos_x - drag.left_x) / drag.width).clamp(0.0, 1.0) as f64;
                        let (min, max) =
                            crate::node_editor::dsp_node_param_range(drag.kind, drag.key);
                        let next = crate::node_editor::clamp_dsp_node_param(
                            drag.kind,
                            drag.key,
                            crate::node_editor::ratio_to_param_value(
                                ratio,
                                min,
                                max,
                                drag.drag_step,
                            ),
                        );
                        let curr_val = this.current_graph_snapshot().and_then(|g| {
                            g.nodes
                                .iter()
                                .find(|n| n.id == drag.node_id)
                                .and_then(|n| n.params.get(drag.key))
                                .and_then(|v| {
                                    v.as_float().or_else(|| v.as_integer().map(|i| i as f64))
                                })
                        });
                        if curr_val.is_none_or(|c| (c - next).abs() > f64::EPSILON) {
                            this.set_graph_node_param_live(
                                &drag.node_id,
                                drag.key,
                                toml::Value::Float(next),
                            );
                            cx.notify();
                        }
                    }
                    return;
                }
                if let Some((cid, left_x, width)) = this.dragging_fader {
                    if event.pressed_button != Some(MouseButton::Left) {
                        this.dragging_fader = None;
                        this.finish_config_drag();
                        cx.notify();
                        return;
                    }
                    let pos_x: f32 = event.position.x.into();
                    let db = gain_db_from_bar_x(pos_x - left_x, width);
                    this.apply_channel_gain_db(cid, db);
                    cx.notify();
                    return;
                }
                let _ = this.handle_endpoint_drag_mouse_move(
                    event.position.x.into(),
                    event.position.y.into(),
                    cx,
                );
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.finish_pane_height_drag() {
                        cx.notify();
                    }
                    if this.finish_dsp_param_drag() {
                        cx.notify();
                    }
                    if this.dragging_fader.take().is_some() && this.finish_config_drag() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.finish_pane_height_drag() {
                        cx.notify();
                    }
                    if this.finish_dsp_param_drag() {
                        cx.notify();
                    }
                    if this.dragging_fader.take().is_some() && this.finish_config_drag() {
                        cx.notify();
                    }
                }),
            )
            .child(bounds_tracker(Rc::clone(&self.window_root_bounds)))
            .child(self.render_top_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(self.render_sidebar(cx))
                    .child(self.render_center_pane(cx))
                    .child(self.render_right_pane(cx)),
            )
            .child(self.render_pane_height_divider(
                "deck-height-divider",
                PaneHeightDragTarget::BottomDeckHeight,
                cx,
            ))
            .child(self.render_bottom_bgm_se_deck(window, cx));

        if self.show_settings_panel {
            root = root.child(self.render_settings_panel(cx));
        }

        if self.config_profile_menu_open {
            root = root.child(self.render_config_profile_menu(cx));
        }

        if self.config_profile_manage_open {
            root = root.child(self.render_config_profile_manage_modal(cx));
        }

        if self.chain_export.open {
            root = root.child(self.render_chain_export_modal(cx));
        }

        if self.chain_import.open {
            root = root.child(self.render_chain_import_modal(cx));
        }

        if self.chain_import.preview.is_some() {
            root = root.child(self.render_chain_preview_modal(cx));
        }

        if let Some(toast) = self.render_chain_toast(cx) {
            root = root.child(toast);
        }

        if self.foley_editor.is_some() {
            root = root.child(self.render_foley_editor_modal(cx));
        }

        if let Some((cid, mx, my)) = self.channel_context_menu
            && let Some(menu) = self.render_channel_context_menu(cid, mx, my, window, cx)
        {
            root = root.child(menu);
        }

        if self.state.blocking_reason() == Some(UiBlockingReason::UserConsentRequired)
            && let Some(prompt) = &self.state.consent_prompt
        {
            root = root.child(self.render_consent_modal(prompt, cx));
        }

        if self.degraded_diagnosis_modal.open {
            root = root.child(self.render_degraded_diagnosis_modal(cx));
        }

        if let Some(confirm) = self.restart_confirmation {
            root = root.child(self.render_restart_confirmation_modal(confirm, cx));
        }

        if let Some(confirm) = self.quit_confirmation.clone() {
            root = root.child(self.render_quit_confirmation_modal(confirm, cx));
        }

        if let Some(tooltip_overlay) = self.render_tooltip_overlay(window) {
            root = root.child(tooltip_overlay);
        }

        root
    }
}

impl VoxidApp {
    /// Returns `true` when at least one enabled `LoopAudio` input is configured (ADR 0058).
    #[must_use]
    pub fn is_bgm_deck_enabled(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|b| b.config().has_enabled_loop_audio_input())
    }

    /// Returns the reason the BGM deck is disabled, or `None` when enabled (ADR 0058).
    #[must_use]
    pub fn bgm_deck_disabled_reason(&self) -> Option<&'static str> {
        (!self.is_bgm_deck_enabled()).then_some("Add a Loop Audio input to enable BGM Deck")
    }

    /// Returns `true` when at least one enabled `SeQueue` input is configured (ADR 0058).
    #[must_use]
    pub fn is_se_deck_enabled(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|b| b.config().has_enabled_se_queue_input())
    }

    /// Returns `true` when `queue_id` has a matching enabled `SeQueue` input (ADR 0058).
    #[must_use]
    pub fn is_se_queue_enabled(&self, queue_id: &str) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|b| b.config().is_se_queue_input_enabled(queue_id))
    }

    /// Returns the reason the SE pads are disabled, or `None` when enabled (ADR 0058).
    #[must_use]
    pub fn se_deck_disabled_reason(&self) -> Option<&'static str> {
        (!self.is_se_deck_enabled()).then_some("Add an SE Queue input to enable SE Pads")
    }

    /// Returns configured `LoopAudio` tracks as `(id, display_name)` pairs (ADR 0041).
    #[must_use]
    pub fn bgm_tracks(&self) -> Vec<(String, String)> {
        self.bridge
            .as_ref()
            .map(|b| {
                b.config()
                    .inputs
                    .iter()
                    .filter(|d| d.source_kind == InputSourceKind::LoopAudio)
                    .map(|d| (d.id.clone(), d.name.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Starts or resumes the bottom BGM deck playback (ADR 0041, ADR 0058).
    pub fn bgm_play(&mut self) {
        if !self.is_bgm_deck_enabled() {
            return;
        }
        let track_id = self.bgm_selected_track_id.clone();
        let mode = Some(self.bgm_transition_mode);
        let fade = Some(self.bgm_fade_seconds);
        if let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.bgm_play(track_id.as_deref(), mode, fade))
        {
            match res {
                Ok(()) => {
                    self.bgm_playing = true;
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Stops the bottom BGM deck using the active transition mode and fade duration (ADR 0041, ADR 0058).
    pub fn bgm_stop(&mut self) {
        if !self.is_bgm_deck_enabled() {
            return;
        }
        let mode = Some(self.bgm_transition_mode);
        let fade = Some(self.bgm_fade_seconds);
        if let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.bgm_stop(mode, fade))
        {
            match res {
                Ok(()) => {
                    self.bgm_playing = false;
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Switches the active BGM track on the bottom BGM deck (ADR 0041, ADR 0058).
    pub fn bgm_switch_track(&mut self, track_id: &str) {
        if !self
            .bridge
            .as_ref()
            .is_some_and(|b| b.config().is_loop_audio_input_enabled(track_id))
        {
            return;
        }
        self.bgm_selected_track_id = Some(track_id.to_string());
        let mode = Some(self.bgm_transition_mode);
        let fade = Some(self.bgm_fade_seconds);
        if let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.bgm_switch(track_id, mode, fade))
        {
            match res {
                Ok(()) => {
                    self.bgm_playing = true;
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Sets the BGM deck transition mode (`Instant` or `Fade`) (ADR 0041, ADR 0058).
    pub fn bgm_set_transition_mode(&mut self, mode: voxid::config::BgmTransitionMode) {
        if !self.is_bgm_deck_enabled() {
            return;
        }
        self.bgm_transition_mode = mode;
        if let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.bgm_set_transition_mode(mode))
        {
            match res {
                Ok(()) => {
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Sets the BGM deck fade duration in seconds (clamped to `0.1..=10.0`) (ADR 0041, ADR 0058).
    pub fn bgm_set_fade_seconds(&mut self, seconds: f32) {
        if !self.is_bgm_deck_enabled() {
            return;
        }
        let clamped = voxid::config::BgmDeckConfig::clamp_fade_seconds(seconds);
        self.bgm_fade_seconds = clamped;
        if let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.bgm_set_fade(clamped))
        {
            match res {
                Ok(()) => {
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Triggers an SE pad button by `button_id` and enqueues it on its target FIFO queue (ADR 0041, ADR 0058).
    pub fn trigger_se_button(&mut self, button_id: &str) -> bool {
        let Some(btn) = self.bridge.as_ref().and_then(|b| {
            b.config()
                .se_buttons
                .iter()
                .find(|entry| entry.id == button_id)
                .cloned()
        }) else {
            return false;
        };
        if !self.is_se_queue_enabled(&btn.queue_id) {
            return false;
        }
        if let Some(ref mut bridge) = self.bridge {
            match bridge.se_enqueue(&btn.queue_id, &btn.id) {
                Ok(()) => {
                    self.last_error = None;
                    let _ = self.refresh_se_queue_statuses();
                    return true;
                }
                Err(err) => {
                    self.last_error = Some(err.to_string());
                    return false;
                }
            }
        }
        false
    }

    /// Clears queued waiting items in the given SE queue (ADR 0041, ADR 0058).
    pub fn clear_se_queue(&mut self, queue_id: &str) {
        if !self.is_se_queue_enabled(queue_id) {
            return;
        }
        if let Some(ref mut bridge) = self.bridge {
            match bridge.se_clear_queue(queue_id) {
                Ok(()) => {
                    self.last_error = None;
                    let _ = self.refresh_se_queue_statuses();
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Refreshes `cached_se_queue_statuses` from live `se_queue_statuses()`, returning `true` when changed (ADR 0181).
    pub(crate) fn refresh_se_queue_statuses(&mut self) -> bool {
        let next = self.se_queue_statuses();
        if next == self.cached_se_queue_statuses {
            return false;
        }
        self.cached_se_queue_statuses = next;
        true
    }

    /// Throttled SE queue status polling for `tick_ui` (ADR 0181).
    pub(crate) fn poll_se_queue_statuses(&mut self, now_ms: u64) -> bool {
        if let Some(last_ms) = self.last_se_queue_poll_ms
            && now_ms.saturating_sub(last_ms) < SE_QUEUE_POLL_INTERVAL_MS
        {
            return false;
        }
        self.last_se_queue_poll_ms = Some(now_ms);
        self.se_queue_poll_count_for_test = self.se_queue_poll_count_for_test.saturating_add(1);
        self.refresh_se_queue_statuses()
    }

    /// Returns live SE queue status entries (ADR 0041).
    #[must_use]
    pub fn se_queue_statuses(&self) -> Vec<voxid::engine::SeQueueStatusEntry> {
        self.bridge
            .as_ref()
            .and_then(|b| b.se_queue_status(None).ok())
            .unwrap_or_default()
    }

    /// Returns the content state of the bottom SE deck pad area (ADR 0076).
    #[must_use]
    pub fn se_deck_empty_state(&self) -> SeDeckContentState {
        let queues = self.se_queue_statuses();
        if queues.is_empty() {
            return SeDeckContentState::NoQueues;
        }
        let total_se_count = self
            .bridge
            .as_ref()
            .map_or(0, |b| b.config().se_buttons.len());
        if total_se_count == 0 {
            return SeDeckContentState::NoSeButtons;
        }
        let (visible_buttons, _, _) = self.visible_se_buttons();
        if visible_buttons.is_empty() {
            SeDeckContentState::NoFilterMatches
        } else {
            SeDeckContentState::ButtonsVisible
        }
    }

    /// Returns configured `OneShotAudio` inputs as `(id, name, path)` tuples (ADR 0076).
    #[must_use]
    pub fn oneshot_inputs(&self) -> Vec<(String, String, Option<String>)> {
        self.bridge
            .as_ref()
            .map(|b| {
                b.config()
                    .inputs
                    .iter()
                    .filter(|d| d.source_kind == InputSourceKind::OneShotAudio)
                    .map(|d| {
                        (
                            d.id.clone(),
                            d.name.clone(),
                            d.audio_file.as_ref().map(|f| f.path.clone()),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Handles a global keyboard shortcut matching `SeButtonConfig.shortcut` (ADR 0041, ADR 0058).
    pub fn handle_se_shortcut(&mut self, key: &str) -> bool {
        let normalized = key.trim();
        if normalized.is_empty() {
            return false;
        }
        let matched_id = self.bridge.as_ref().and_then(|b| {
            let cfg = b.config();
            cfg.se_buttons
                .iter()
                .find(|btn| {
                    btn.shortcut
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(normalized))
                        && cfg.is_se_queue_input_enabled(&btn.queue_id)
                })
                .map(|btn| btn.id.clone())
        });
        if let Some(btn_id) = matched_id {
            return self.trigger_se_button(&btn_id);
        }
        false
    }

    /// Returns `true` when registered SE buttons exceed `SE_COMPACT_LIST_THRESHOLD` (32) (ADR 0041).
    #[must_use]
    pub fn is_se_compact_mode(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|b| b.config().se_buttons.len() > SE_COMPACT_LIST_THRESHOLD)
    }

    /// Returns filtered SE buttons bounded to at most `SE_PAGE_SIZE` when in compact/paged mode (ADR 0041).
    #[must_use]
    pub fn visible_se_buttons(&self) -> (Vec<voxid::config::SeButtonConfig>, usize, usize) {
        let Some(ref bridge) = self.bridge else {
            return (Vec::new(), 0, 1);
        };
        let query = self.se_search_query.trim().to_ascii_lowercase();
        let filtered: Vec<voxid::config::SeButtonConfig> = bridge
            .config()
            .se_buttons
            .iter()
            .filter(|b| {
                self.se_selected_queue_id
                    .as_deref()
                    .is_none_or(|qid| b.queue_id == qid)
            })
            .filter(|b| {
                query.is_empty()
                    || b.label.to_ascii_lowercase().contains(&query)
                    || b.id.to_ascii_lowercase().contains(&query)
                    || b.queue_id.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let total = filtered.len();
        if !self.is_se_compact_mode() && total <= SE_COMPACT_LIST_THRESHOLD {
            return (filtered, 0, 1);
        }
        let total_pages = total.div_ceil(SE_PAGE_SIZE).max(1);
        let page = self.se_page_index.min(total_pages - 1);
        let start = page * SE_PAGE_SIZE;
        let end = (start + SE_PAGE_SIZE).min(total);
        (filtered[start..end].to_vec(), page, total_pages)
    }

    fn deck_card_container(id: &'static str) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .rounded_md()
            .px(px(10.0))
            .py(px(7.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .min_w(px(0.0))
            .min_h(px(0.0))
    }

    fn render_bgm_deck_card(
        &self,
        two_columns: bool,
        left_card_width_px: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let bgm_enabled = self.is_bgm_deck_enabled();
        let bgm_disabled_reason = self.bgm_deck_disabled_reason();
        let tracks = self.bgm_tracks();
        let active_track = self.bgm_selected_track_id.clone();
        let active_track_name = active_track
            .as_deref()
            .and_then(|aid| tracks.iter().find(|(tid, _)| tid == aid))
            .map(|(_, name)| name.clone());
        let is_playing = self.bgm_playing;
        let mode = self.bgm_transition_mode;
        let fade_sec = self.bgm_fade_seconds;

        let mut track_row = div().w_full().flex().flex_wrap().items_center().gap_1();
        for (tid, tname) in tracks {
            let track_enabled = self
                .bridge
                .as_ref()
                .is_some_and(|b| b.config().is_loop_audio_input_enabled(&tid));
            if bgm_enabled && track_enabled {
                let selected = active_track.as_deref() == Some(tid.as_str());
                let tid_click = tid.clone();
                let tid_dbg = tid.clone();
                track_row = track_row.child(
                    small_toggle(format!("bgm-track-{tid}"), tname, selected)
                        .debug_selector(move || format!("bgm-track-{tid_dbg}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.bgm_switch_track(&tid_click);
                            cx.notify();
                        })),
                );
            } else {
                let tid_dbg = tid.clone();
                track_row = track_row.child(
                    small_toggle_disabled(format!("bgm-track-{tid}"), tname)
                        .debug_selector(move || format!("bgm-track-{tid_dbg}")),
                );
            }
        }

        let header_row = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(if bgm_enabled {
                        TEXT_PRIMARY
                    } else {
                        TEXT_MUTED
                    }))
                    .child("BGM Deck"),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(if is_playing && bgm_enabled {
                        ACCENT_BLUE
                    } else {
                        TEXT_MUTED
                    }))
                    .child(if is_playing && bgm_enabled {
                        "PLAYING"
                    } else {
                        "STOPPED"
                    }),
            );

        let bgm_controls = if bgm_enabled {
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    small_toggle(
                        "bgm-deck-play",
                        if is_playing { "Stop" } else { "Play" },
                        is_playing,
                    )
                    .debug_selector(|| "bgm-deck-play".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.bgm_playing {
                            this.bgm_stop();
                        } else {
                            this.bgm_play();
                        }
                        cx.notify();
                    })),
                )
                .child(
                    small_toggle(
                        "bgm-mode-instant",
                        "Instant",
                        mode == voxid::config::BgmTransitionMode::Instant,
                    )
                    .debug_selector(|| "bgm-mode-instant".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bgm_set_transition_mode(voxid::config::BgmTransitionMode::Instant);
                        cx.notify();
                    })),
                )
                .child(
                    small_toggle(
                        "bgm-mode-fade",
                        "Fade",
                        mode == voxid::config::BgmTransitionMode::Fade,
                    )
                    .debug_selector(|| "bgm-mode-fade".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bgm_set_transition_mode(voxid::config::BgmTransitionMode::Fade);
                        cx.notify();
                    })),
                )
                .child(
                    small_toggle("bgm-fade-dec", "-0.5s", false)
                        .debug_selector(|| "bgm-fade-dec".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bgm_set_fade_seconds(this.bgm_fade_seconds - 0.5);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(format!("{fade_sec:.1}s")),
                )
                .child(
                    small_toggle("bgm-fade-inc", "+0.5s", false)
                        .debug_selector(|| "bgm-fade-inc".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bgm_set_fade_seconds(this.bgm_fade_seconds + 0.5);
                            cx.notify();
                        })),
                )
        } else {
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    small_toggle_disabled("bgm-deck-play", "Play")
                        .debug_selector(|| "bgm-deck-play".to_string()),
                )
                .child(
                    small_toggle_disabled("bgm-mode-instant", "Instant")
                        .debug_selector(|| "bgm-mode-instant".to_string()),
                )
                .child(
                    small_toggle_disabled("bgm-mode-fade", "Fade")
                        .debug_selector(|| "bgm-mode-fade".to_string()),
                )
                .child(
                    small_toggle_disabled("bgm-fade-dec", "-0.5s")
                        .debug_selector(|| "bgm-fade-dec".to_string()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(format!("{fade_sec:.1}s")),
                )
                .child(
                    small_toggle_disabled("bgm-fade-inc", "+0.5s")
                        .debug_selector(|| "bgm-fade-inc".to_string()),
                )
        };

        let status_row = if let Some(reason) = bgm_disabled_reason {
            div()
                .id("bgm-deck-disabled-reason")
                .debug_selector(|| "bgm-deck-disabled-reason".to_string())
                .w_full()
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child(reason)
        } else {
            let track_summary = match active_track_name {
                Some(name) => format!("Active: {name} (Loop)"),
                None => "No track selected".to_string(),
            };
            div()
                .id("bgm-deck-track-summary")
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(track_summary),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(48.0))
                        .h(px(6.0))
                        .rounded_full()
                        .bg(rgb(BG_TRACK))
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .overflow_hidden()
                        .child(div().h_full().w_full().bg(rgb(if is_playing {
                            ACCENT_GREEN
                        } else {
                            BORDER_SUBTLE
                        }))),
                )
        };

        let card = Self::deck_card_container("bgm-deck-card")
            .overflow_y_scroll()
            .child(header_row)
            .child(track_row)
            .child(bgm_controls)
            .child(status_row);

        if two_columns {
            card.w(px(left_card_width_px)).flex_shrink_0()
        } else {
            card.w_full().flex_shrink_0()
        }
    }

    fn render_se_queues_card(
        &mut self,
        two_columns: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let se_any_enabled = self.is_se_deck_enabled();
        let se_disabled_reason = self.se_deck_disabled_reason();
        let queues = &self.cached_se_queue_statuses;
        let total_se_count = self
            .bridge
            .as_ref()
            .map_or(0, |b| b.config().se_buttons.len());
        let compact_mode = self.is_se_compact_mode();
        let (visible_buttons, page, total_pages) = self.visible_se_buttons();
        let (bridge_enabled, bridge_port, bridge_addr) = self.bridge.as_ref().map_or_else(
            || (false, voxid::config::DEFAULT_LOCAL_BRIDGE_PORT, None),
            |b| {
                let cfg = &b.config().local_bridge;
                (cfg.enabled, cfg.port, b.local_bridge_addr())
            },
        );
        let bridge_pres = stream_deck_bridge_presentation(bridge_enabled, bridge_port, bridge_addr);

        let mut bridge_status = div()
            .id("se-bridge-status")
            .debug_selector(|| "se-bridge-status".to_string())
            .flex()
            .items_center()
            .gap_2();
        if let Some(endpoint) = bridge_pres.endpoint_label {
            bridge_status =
                bridge_status.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(endpoint));
        }
        bridge_status = bridge_status.child(
            div()
                .px(px(6.0))
                .py(px(2.0))
                .rounded_sm()
                .border_1()
                .border_color(rgb(if bridge_pres.is_active {
                    ACCENT_GREEN
                } else {
                    BORDER_SUBTLE
                }))
                .bg(rgb(BG_TRACK))
                .text_xs()
                .text_color(rgb(if bridge_pres.is_active {
                    ACCENT_GREEN
                } else {
                    TEXT_MUTED
                }))
                .child(bridge_pres.badge_label),
        );

        let se_queues_header = div()
            .id("se-queues-header")
            .debug_selector(|| "se-queues-header".to_string())
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(if se_any_enabled {
                        TEXT_PRIMARY
                    } else {
                        TEXT_MUTED
                    }))
                    .child(format!("SE Queues ({total_se_count})")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(bridge_status)
                    .child(
                        small_toggle(
                            "se-panel-collapse",
                            if self.se_panel_collapsed {
                                "Expand"
                            } else {
                                "Collapse"
                            },
                            self.se_panel_collapsed,
                        )
                        .debug_selector(|| "se-panel-collapse".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.se_panel_collapsed = !this.se_panel_collapsed;
                            this.persist_ui_layout();
                            cx.notify();
                        })),
                    ),
            );

        let mut card = Self::deck_card_container("se-queues-card").child(se_queues_header);
        if let Some(reason) = se_disabled_reason {
            card = card.child(
                div()
                    .id("se-deck-disabled-reason")
                    .debug_selector(|| "se-deck-disabled-reason".to_string())
                    .w_full()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(reason),
            );
        }

        if !self.se_panel_collapsed {
            if !queues.is_empty() {
                let mut status_row = div()
                    .id("se-queues-status-row")
                    .debug_selector(|| "se-queues-status-row".to_string())
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0));
                for q in queues {
                    let qid_clr = q.queue_id.clone();
                    let qid_dbg = q.queue_id.clone();
                    let qid_pill_dbg = q.queue_id.clone();
                    let q_enabled = self.is_se_queue_enabled(&q.queue_id);
                    let clr_btn = if q_enabled {
                        small_toggle(format!("se-clr-{}", q.queue_id), "Clear", false)
                            .debug_selector(move || format!("se-clr-{qid_dbg}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.clear_se_queue(&qid_clr);
                                cx.notify();
                            }))
                    } else {
                        small_toggle_disabled(format!("se-clr-{}", q.queue_id), "Clear")
                            .debug_selector(move || format!("se-clr-{qid_dbg}"))
                    };
                    let pill = div()
                        .id(format!("se-queue-pill-{}", q.queue_id))
                        .debug_selector(move || format!("se-queue-pill-{qid_pill_dbg}"))
                        .min_w(px(140.0))
                        .flex_1()
                        .bg(rgb(BG_TRACK))
                        .border_1()
                        .border_color(rgb(if q.active > 0 {
                            ACCENT_GREEN
                        } else {
                            BORDER_SUBTLE
                        }))
                        .rounded_sm()
                        .px(px(7.0))
                        .py(px(4.0))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .child(q.name.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(TEXT_MUTED))
                                                .child(format!("Q:{}", q.queued)),
                                        )
                                        .child(clr_btn),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(if q.active > 0 {
                                    ACCENT_GREEN
                                } else {
                                    TEXT_MUTED
                                }))
                                .child(if q.active > 0 {
                                    format!("Playing: {}", q.active)
                                } else {
                                    "Idle".to_string()
                                }),
                        );
                    status_row = status_row.child(pill);
                }
                card = card.child(status_row);
            }

            let mut left_toolbar = div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    small_toggle(
                        "se-filter-all",
                        format!("All ({total_se_count})"),
                        self.se_selected_queue_id.is_none(),
                    )
                    .debug_selector(|| "se-filter-all".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.se_selected_queue_id = None;
                        this.se_page_index = 0;
                        this.persist_ui_layout();
                        cx.notify();
                    })),
                );
            for q in queues {
                let qid_sel = q.queue_id.clone();
                let qid_dbg = q.queue_id.clone();
                let is_sel = self.se_selected_queue_id.as_deref() == Some(q.queue_id.as_str());
                left_toolbar = left_toolbar.child(
                    small_toggle(format!("se-q-{}", q.queue_id), q.name.clone(), is_sel)
                        .debug_selector(move || format!("se-q-{qid_dbg}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.se_selected_queue_id = Some(qid_sel.clone());
                            this.se_page_index = 0;
                            this.persist_ui_layout();
                            cx.notify();
                        })),
                );
            }
            left_toolbar = left_toolbar.child(
                small_toggle("se-deck-add-queue", "+ Add SE Queue", false)
                    .debug_selector(|| "se-deck-add-queue".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.add_se_queue_from_deck();
                        cx.notify();
                    })),
            );

            let search_label = if self.se_search_query.is_empty() {
                "Filter SE...".to_string()
            } else {
                format!("Filter: {}", self.se_search_query)
            };
            let mut right_toolbar = div().flex().items_center().gap_2().flex_shrink_0().child(
                small_toggle_with_icon(
                    "se-search-box",
                    render_svg_icon(
                        IconKind::Search,
                        ICON_SIZE_SM_PX,
                        if self.se_search_focused {
                            TEXT_ON_ACCENT
                        } else {
                            TEXT_MUTED
                        },
                    ),
                    search_label,
                    self.se_search_focused,
                )
                .debug_selector(|| "se-search-box".to_string())
                .min_w(px(SE_SEARCH_BOX_MIN_WIDTH_PX))
                .flex_shrink_0()
                .justify_start()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.se_search_focused = !this.se_search_focused;
                    cx.notify();
                })),
            );
            if !self.se_search_query.is_empty() {
                right_toolbar = right_toolbar.child(
                    small_icon_toggle("se-search-clear", render_close_icon(TEXT_MUTED), false)
                        .debug_selector(|| "se-search-clear".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.se_search_query.clear();
                            this.se_page_index = 0;
                            cx.notify();
                        })),
                );
            }
            if compact_mode {
                right_toolbar = right_toolbar
                    .child(
                        small_icon_toggle(
                            "se-page-prev",
                            render_svg_icon(IconKind::ChevronLeft, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            false,
                        )
                        .debug_selector(|| "se-page-prev".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.se_page_index = this.se_page_index.saturating_sub(1);
                            cx.notify();
                        })),
                    )
                    .child(div().text_sm().text_color(rgb(TEXT_MUTED)).child(format!(
                        "{}/{}",
                        page + 1,
                        total_pages
                    )))
                    .child(
                        small_icon_toggle(
                            "se-page-next",
                            render_svg_icon(IconKind::ChevronRight, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            false,
                        )
                        .debug_selector(|| "se-page-next".to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.se_page_index + 1 < total_pages {
                                this.se_page_index += 1;
                            }
                            cx.notify();
                        })),
                    );
            }

            let se_pads_toolbar = div()
                .id("se-pads-toolbar")
                .debug_selector(|| "se-pads-toolbar".to_string())
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(left_toolbar)
                .child(right_toolbar);
            card = card.child(se_pads_toolbar);

            let content_state = if queues.is_empty() {
                SeDeckContentState::NoQueues
            } else if total_se_count == 0 {
                SeDeckContentState::NoSeButtons
            } else if visible_buttons.is_empty() {
                SeDeckContentState::NoFilterMatches
            } else {
                SeDeckContentState::ButtonsVisible
            };
            let oneshots = self.oneshot_inputs();

            match content_state {
                SeDeckContentState::NoQueues => {
                    card = card.child(
                        div()
                            .id("se-deck-empty-no-queue")
                            .debug_selector(|| "se-deck-empty-no-queue".to_string())
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .py_1()
                            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                                "No SE queues yet. Add an SE Queue to trigger soundboard pads.",
                            ))
                            .child(
                                small_toggle("se-empty-add-queue", "+ Add SE Queue", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.add_se_queue_from_deck();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                small_toggle("se-empty-open-assets", "Open Assets", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sidebar_tab = SidebarTab::Assets;
                                        this.persist_ui_layout();
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                SeDeckContentState::NoSeButtons => {
                    card = card.child(
                        div()
                            .id("se-deck-empty-no-pads")
                            .debug_selector(|| "se-deck-empty-no-pads".to_string())
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .py_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("No SE pads yet. Click + SE on SFX or Recorded items in the Assets tab."),
                            )
                            .child(
                                small_toggle("se-empty-open-assets", "Open Assets", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.sidebar_tab = SidebarTab::Assets;
                                        this.persist_ui_layout();
                                        cx.notify();
                                    }),
                                ),
                            ),
                    );
                }
                SeDeckContentState::NoFilterMatches => {
                    card = card.child(
                        div()
                            .id("se-deck-empty-no-matches")
                            .debug_selector(|| "se-deck-empty-no-matches".to_string())
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .py_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("No matching SE buttons."),
                            )
                            .child(
                                small_toggle("se-filter-reset", "Reset Filter", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.se_selected_queue_id = None;
                                        this.se_search_query.clear();
                                        this.se_page_index = 0;
                                        this.persist_ui_layout();
                                        cx.notify();
                                    }),
                                ),
                            ),
                    );
                }
                SeDeckContentState::ButtonsVisible => {
                    let mut pad_list = div()
                        .id("se-pad-list")
                        .debug_selector(|| "se-pad-list".to_string())
                        .w_full()
                        .flex_1()
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .flex()
                        .flex_wrap()
                        .gap(px(5.0));
                    for btn in visible_buttons {
                        let bid = btn.id.clone();
                        let bid_dbg = btn.id.clone();
                        let enabled = self.is_se_queue_enabled(&btn.queue_id);
                        if compact_mode {
                            let label = match btn.shortcut {
                                Some(ref k) => format!("[{k}] {}", btn.label),
                                None => btn.label.clone(),
                            };
                            let pad = if enabled {
                                small_toggle(format!("se-pad-{}", btn.id), label, false)
                                    .debug_selector(move || format!("se-pad-{bid_dbg}"))
                                    .min_w(px(145.0))
                                    .justify_start()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_se_button(&bid);
                                        cx.notify();
                                    }))
                            } else {
                                small_toggle_disabled(format!("se-pad-{}", btn.id), label)
                                    .debug_selector(move || format!("se-pad-{bid_dbg}"))
                                    .min_w(px(145.0))
                                    .min_h(px(WCAG_TARGET_MIN_PX))
                            };
                            pad_list = pad_list.child(pad);
                        } else {
                            let queue_name = queues
                                .iter()
                                .find(|q| q.queue_id == btn.queue_id)
                                .map_or_else(|| btn.queue_id.clone(), |q| q.name.clone());
                            let title = match btn.shortcut {
                                Some(ref k) => format!("[{k}] {}", btn.label),
                                None => btn.label.clone(),
                            };
                            let base = div()
                                .id(format!("se-pad-{}", btn.id))
                                .debug_selector(move || format!("se-pad-{bid_dbg}"))
                                .min_w(px(116.0))
                                .min_h(px(WCAG_TARGET_MIN_PX))
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded_sm()
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .bg(rgb(BG_TRACK))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(if enabled {
                                            TEXT_PRIMARY
                                        } else {
                                            TEXT_MUTED
                                        }))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(queue_name),
                                );
                            let pad = if enabled {
                                let pad_palette =
                                    control_visual_palette(ControlVisualKind::MenuItem);
                                apply_interactive_feedback(base, pad_palette).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.trigger_se_button(&bid);
                                        cx.notify();
                                    },
                                ))
                            } else {
                                apply_disabled_feedback(base)
                            };
                            pad_list = pad_list.child(pad);
                        }
                    }
                    card = card.child(pad_list);
                }
            }

            if !oneshots.is_empty() {
                let mut strip = div()
                    .id("se-oneshot-strip")
                    .debug_selector(|| "se-oneshot-strip".to_string())
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Foley / One-Shot:"),
                    );
                for (id, name, _) in oneshots {
                    let trig_id = id.clone();
                    let trig_dbg = id.clone();
                    let pad_id = id.clone();
                    strip = strip.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                small_toggle(format!("se-oneshot-trig-{id}"), name, false)
                                    .debug_selector(move || format!("se-oneshot-trig-{trig_dbg}"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_one_shot_by_id(&trig_id);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                small_toggle(format!("se-oneshot-to-pad-{id}"), "+ Pad", false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.add_oneshot_input_as_se_button(&pad_id);
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                card = card.child(strip);
            }
        }

        if two_columns {
            card.flex_1().min_w(px(0.0))
        } else {
            card.w_full().flex_shrink_0()
        }
    }

    fn render_bottom_bgm_se_deck(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_RENDER_BGM_SE_DECK);
        let available_width_px = {
            let vp_w = f32::from(window.viewport_size().width);
            if vp_w.is_finite() && vp_w > 0.0 {
                vp_w
            } else {
                match *self.window_root_bounds.borrow() {
                    Some(b) => f32::from(b.size.width),
                    None => 1280.0,
                }
            }
        };
        let deck_layout = plan_bottom_deck_layout(available_width_px);

        let desired_h = clamp_deck_height(self.deck_height_px);
        let effective_h = match *self.window_root_bounds.borrow() {
            Some(b) => effective_panel_height(
                desired_h,
                DECK_HEIGHT_MIN_PX,
                (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0),
                MAIN_PANE_MIN_HEIGHT_PX,
            ),
            None => desired_h,
        };

        let bgm_card =
            self.render_bgm_deck_card(deck_layout.two_columns, deck_layout.left_card_width_px, cx);
        let se_card = self.render_se_queues_card(deck_layout.two_columns, cx);

        let cards_grid = if deck_layout.two_columns {
            div()
                .id("deck-cards-grid")
                .debug_selector(|| "deck-cards-grid".to_string())
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(DECK_COLUMN_GAP_PX))
                .flex_1()
                .min_h(px(0.0))
                .child(bgm_card)
                .child(se_card)
        } else {
            div()
                .id("deck-cards-grid")
                .debug_selector(|| "deck-cards-grid".to_string())
                .flex()
                .flex_col()
                .gap(px(8.0))
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .child(bgm_card)
                .child(se_card)
        };

        div()
            .id("bottom-bgm-se-deck")
            .debug_selector(|| "bottom-bgm-se-deck".to_string())
            .w_full()
            .h(px(effective_h))
            .flex_shrink_0()
            .overflow_hidden()
            .bg(rgb(BG_PANEL))
            .border_t_1()
            .border_color(rgb(BORDER_SUBTLE))
            .px(px(DECK_OUTER_PADDING_X_PX))
            .py(px(DECK_OUTER_PADDING_Y_PX))
            .flex()
            .flex_col()
            .child(cards_grid)
    }

    fn render_settings_recording_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let effective_dir = self.bridge.as_ref().map_or_else(
            || "recordings".to_string(),
            |b| b.effective_recording_dir().display().to_string(),
        );
        let dir_focused = self.active_asset_text_field == Some(AssetTextField::RecordingOutputDir);
        let candidates = if let Some(bridge) = self.bridge.as_ref() {
            if !is_recording_target_active(bridge.config(), &self.recording_target_draft) {
                self.recording_target_draft = RecordingTarget::MonitorOutput;
            }
            eligible_recording_targets(bridge.config())
        } else {
            vec![voxid::config::RecordingTargetCandidate {
                target: RecordingTarget::MonitorOutput,
                label: "Monitor Output".to_string(),
            }]
        };

        let mut target_row = div().flex().flex_wrap().gap_1();
        let mut input_idx = 0usize;
        let mut bus_idx = 0usize;
        for candidate in candidates {
            let (elem_id, selector) = match &candidate.target {
                RecordingTarget::MonitorOutput => (
                    "rec-target-monitor".to_string(),
                    "rec-target-monitor".to_string(),
                ),
                RecordingTarget::Input { .. } => {
                    let id = format!("rec-target-in-{input_idx}");
                    input_idx += 1;
                    (id.clone(), id)
                }
                RecordingTarget::OutputBus { .. } => {
                    let id = format!("rec-target-bus-{bus_idx}");
                    bus_idx += 1;
                    (id.clone(), id)
                }
            };
            let target = candidate.target;
            let active = self.recording_target_draft == target;
            target_row = target_row.child(
                pill_button(elem_id, candidate.label, active)
                    .debug_selector(move || selector.clone())
                    .flex_shrink_0()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.recording_target_draft = target.clone();
                        cx.notify();
                    })),
            );
        }

        div()
            .id("settings-pane-recording")
            .debug_selector(|| "settings-pane-recording".to_string())
            .min_w(px(0.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(format!("Effective Output Dir: {effective_dir}")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("recording-dir-input")
                            .debug_selector(|| "recording-dir-input".to_string())
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if dir_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.recording_dir_input.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.recording_dir_input.is_empty() {
                                "Default OS Downloads directory".to_string()
                            } else {
                                self.recording_dir_input.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field =
                                    Some(AssetTextField::RecordingOutputDir);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_with_icon(
                            "recording-choose-folder",
                            render_svg_icon(IconKind::Folder, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            "Browse...",
                            false,
                        )
                        .debug_selector(|| "recording-choose-folder".to_string())
                        .flex_shrink_0()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.choose_recording_folder();
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Recording Target"),
                    )
                    .child(target_row),
            )
            .when_some(self.recording_settings_error.clone(), |panel, err| {
                panel.child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child(err),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        pill_button("recording-reset-default", "Reset Default", false)
                            .debug_selector(|| "recording-reset-default".to_string())
                            .flex_shrink_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reset_recording_dir_default();
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button("recording-save-settings", "Save", true)
                            .debug_selector(|| "recording-save-settings".to_string())
                            .flex_shrink_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_recording_settings();
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_settings_assets_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_cat = self.settings_asset_category;
        let dir_focused = self.active_asset_text_field == Some(AssetTextField::AssetLoadDir);
        let dirs: Vec<String> = self.bridge.as_ref().map_or_else(Vec::new, |b| {
            let asset_dirs = &b.config().assets.asset_dirs;
            match active_cat {
                AudioAssetCategory::Bgm => asset_dirs.bgm.clone(),
                AudioAssetCategory::Sfx => asset_dirs.sfx.clone(),
                AudioAssetCategory::Recorded => asset_dirs.recorded.clone(),
            }
        });

        let category_row = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                pill_button(
                    "settings-assets-cat-bgm",
                    "BGM",
                    active_cat == AudioAssetCategory::Bgm,
                )
                .debug_selector(|| "settings-assets-cat-bgm".to_string())
                .flex_shrink_0()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_asset_category(AudioAssetCategory::Bgm);
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "settings-assets-cat-sfx",
                    "SFX",
                    active_cat == AudioAssetCategory::Sfx,
                )
                .debug_selector(|| "settings-assets-cat-sfx".to_string())
                .flex_shrink_0()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_asset_category(AudioAssetCategory::Sfx);
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "settings-assets-cat-recorded",
                    "Recorded",
                    active_cat == AudioAssetCategory::Recorded,
                )
                .debug_selector(|| "settings-assets-cat-recorded".to_string())
                .flex_shrink_0()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_asset_category(AudioAssetCategory::Recorded);
                    cx.notify();
                })),
            );

        let mut dir_list = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .bg(rgb(BG_WINDOW))
            .border_1()
            .border_color(rgb(BORDER_SUBTLE));

        if dirs.is_empty() {
            dir_list = dir_list.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("No directories configured for this category."),
            );
        } else {
            for (index, dir) in dirs.into_iter().enumerate() {
                let remove_id = format!("settings-assets-dir-remove-{index}");
                let remove_selector = remove_id.clone();
                let dir_for_remove = dir.clone();
                dir_list = dir_list.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(dir),
                        )
                        .child(
                            pill_button(remove_id, "Remove", false)
                                .debug_selector(move || remove_selector.clone())
                                .flex_shrink_0()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_asset_load_dir(&dir_for_remove);
                                    cx.notify();
                                })),
                        ),
                );
            }
        }

        let add_button = if self.asset_dir_input.trim().is_empty() {
            pill_button_disabled("settings-assets-add-path", "Add")
                .debug_selector(|| "settings-assets-add-path".to_string())
                .flex_shrink_0()
        } else {
            pill_button("settings-assets-add-path", "Add", true)
                .debug_selector(|| "settings-assets-add-path".to_string())
                .flex_shrink_0()
                .on_click(cx.listener(|this, _, _, cx| {
                    let raw = this.asset_dir_input.clone();
                    this.add_asset_load_dir(&raw);
                    cx.notify();
                }))
        };

        div()
            .id("settings-pane-assets")
            .debug_selector(|| "settings-pane-assets".to_string())
            .min_w(px(0.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Asset Directories"),
                    )
                    .child(category_row),
            )
            .child(dir_list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("settings-assets-dir-input")
                            .debug_selector(|| "settings-assets-dir-input".to_string())
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if dir_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.asset_dir_input.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.asset_dir_input.is_empty() {
                                "Enter asset directory path...".to_string()
                            } else {
                                self.asset_dir_input.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field = Some(AssetTextField::AssetLoadDir);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(add_button)
                    .child(
                        pill_button_with_icon(
                            "settings-assets-add-folder",
                            render_svg_icon(IconKind::Folder, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            "+ Add Folder",
                            false,
                        )
                        .debug_selector(|| "settings-assets-add-folder".to_string())
                        .flex_shrink_0()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.choose_asset_folder();
                            cx.notify();
                        })),
                    ),
            )
            .when_some(self.asset_settings_error.clone(), |panel, err| {
                panel.child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child(err),
                )
            })
    }

    fn render_settings_obs_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let obs_cfg = self
            .bridge
            .as_ref()
            .map(|b| b.config().obs_websocket.clone())
            .unwrap_or_default();
        let status_label = self.obs_connection_state_label();
        let env_status = self.obs_password_env_status();
        let masked_pwd = self.obs_password_display_masked();
        let is_non_loopback = self.obs_url_is_non_loopback();
        let status_color = match status_label {
            "Connected" => ACCENT_GREEN,
            "AuthFailed" => ACCENT_RED,
            "Connecting" => ACCENT_BLUE,
            _ => TEXT_MUTED,
        };

        let url_focused = self.active_asset_text_field == Some(AssetTextField::ObsUrl);
        let env_focused = self.active_asset_text_field == Some(AssetTextField::ObsPasswordEnv);
        let pwd_focused = self.active_asset_text_field == Some(AssetTextField::ObsPassword);
        let fade_focused = self.active_asset_text_field == Some(AssetTextField::ObsCrossfadeMs);
        let fb_focused = self.active_asset_text_field == Some(AssetTextField::ObsFallbackSnapshot);
        let b_scene_focused = self.active_asset_text_field == Some(AssetTextField::ObsBindingScene);
        let b_snap_focused =
            self.active_asset_text_field == Some(AssetTextField::ObsBindingSnapshot);
        let b_prof_focused =
            self.active_asset_text_field == Some(AssetTextField::ObsBindingProfile);

        let bindings_list = obs_cfg.scene_bindings.iter().cloned().enumerate().fold(
            div().flex().flex_col().gap_1(),
            |col, (idx, b)| {
                let scene_for_remove = b.scene_name.clone();
                let target_summary = match (&b.snapshot_id, &b.profile_id) {
                    (Some(s), Some(p)) => format!("snapshot={s}, profile={p}"),
                    (Some(s), None) => format!("snapshot={s}"),
                    (None, Some(p)) => format!("profile={p}"),
                    (None, None) => "(none)".to_string(),
                };
                col.child(
                    div()
                        .w_full()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(rgb(BG_WINDOW))
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(format!("{} -> {target_summary}", b.scene_name)),
                        )
                        .child(
                            pill_button(
                                format!("settings-obs-binding-remove-{idx}"),
                                "Remove",
                                false,
                            )
                            .debug_selector(move || format!("settings-obs-binding-remove-{idx}"))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let _ = this.remove_obs_scene_binding(&scene_for_remove);
                                    cx.notify();
                                },
                            )),
                        ),
                )
            },
        );

        div()
            .id("settings-pane-obs")
            .debug_selector(|| "settings-pane-obs".to_string())
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("OBS WebSocket v5"),
                    )
                    .child(
                        div()
                            .id("settings-obs-status")
                            .debug_selector(|| "settings-obs-status".to_string())
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(status_color))
                            .text_xs()
                            .text_color(rgb(status_color))
                            .child(status_label),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        pill_button(
                            "settings-obs-enabled-toggle",
                            if obs_cfg.enabled {
                                "Enabled"
                            } else {
                                "Disabled"
                            },
                            obs_cfg.enabled,
                        )
                        .debug_selector(|| "settings-obs-enabled-toggle".to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.set_obs_enabled(!obs_cfg.enabled);
                            cx.notify();
                        })),
                    )
                    .child(
                        pill_button("settings-obs-save", "Apply", false)
                            .debug_selector(|| "settings-obs-save".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.save_obs_settings();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("WebSocket URL"),
                    )
                    .child(
                        div()
                            .id("settings-obs-url-input")
                            .debug_selector(|| "settings-obs-url-input".to_string())
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if url_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(self.obs_url_input.clone())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field = Some(AssetTextField::ObsUrl);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .when(is_non_loopback, |panel| {
                panel.child(
                    div()
                        .id("settings-obs-remote-warning")
                        .debug_selector(|| "settings-obs-remote-warning".to_string())
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(rgb(BG_WINDOW))
                        .border_1()
                        .border_color(rgb(ACCENT_RED))
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child("Warning: non-loopback OBS WebSocket endpoint. Remote ws:// requires allow_insecure_remote = true; remote wss:// TLS is not supported in this build."),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(format!("password_env (recommended) — {env_status}")),
                    )
                    .child(
                        div()
                            .id("settings-obs-password-env-input")
                            .debug_selector(|| "settings-obs-password-env-input".to_string())
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if env_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.obs_password_env_input.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.obs_password_env_input.is_empty() {
                                "VOXID_OBS_WS_PASSWORD".to_string()
                            } else {
                                self.obs_password_env_input.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field =
                                    Some(AssetTextField::ObsPasswordEnv);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Password (masked fallback / keychain ref)"),
                    )
                    .child(
                        div()
                            .id("settings-obs-password-input")
                            .debug_selector(|| "settings-obs-password-input".to_string())
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if pwd_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if masked_pwd.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if masked_pwd.is_empty() {
                                "(unset)".to_string()
                            } else {
                                masked_pwd
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field = Some(AssetTextField::ObsPassword);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("crossfade_ms (0..500)"),
                    )
                    .child(
                        div()
                            .id("settings-obs-crossfade-input")
                            .debug_selector(|| "settings-obs-crossfade-input".to_string())
                            .w(px(80.0))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if fade_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(self.obs_crossfade_ms_input.clone())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field =
                                    Some(AssetTextField::ObsCrossfadeMs);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("On disconnect policy"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                pill_button(
                                    "settings-obs-disconnect-keep",
                                    "Keep Current",
                                    obs_cfg.on_disconnect
                                        == voxid::config::ObsDisconnectPolicy::KeepCurrent,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.set_obs_on_disconnect(
                                        voxid::config::ObsDisconnectPolicy::KeepCurrent,
                                    );
                                    cx.notify();
                                })),
                            )
                            .child(
                                pill_button(
                                    "settings-obs-disconnect-fallback",
                                    "Fallback Snapshot",
                                    obs_cfg.on_disconnect
                                        == voxid::config::ObsDisconnectPolicy::FallbackSnapshot,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.set_obs_on_disconnect(
                                        voxid::config::ObsDisconnectPolicy::FallbackSnapshot,
                                    );
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-obs-fallback-input")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if fb_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.obs_fallback_snapshot_input.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.obs_fallback_snapshot_input.is_empty() {
                                "Fallback snapshot id (opt-in)...".to_string()
                            } else {
                                self.obs_fallback_snapshot_input.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field =
                                    Some(AssetTextField::ObsFallbackSnapshot);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(format!("Scene bindings ({})", obs_cfg.scene_bindings.len())),
                    )
                    .child(bindings_list)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("settings-obs-binding-scene")
                                    .flex_1()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(rgb(BG_WINDOW))
                                    .border_1()
                                    .border_color(rgb(if b_scene_focused {
                                        ACCENT_BLUE
                                    } else {
                                        BORDER_SUBTLE
                                    }))
                                    .text_xs()
                                    .text_color(rgb(if self.obs_binding_scene_input.is_empty() {
                                        TEXT_MUTED
                                    } else {
                                        TEXT_PRIMARY
                                    }))
                                    .child(if self.obs_binding_scene_input.is_empty() {
                                        "Scene".to_string()
                                    } else {
                                        self.obs_binding_scene_input.clone()
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.active_asset_text_field =
                                            Some(AssetTextField::ObsBindingScene);
                                        this.asset_text_focus.focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("settings-obs-binding-snapshot")
                                    .flex_1()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(rgb(BG_WINDOW))
                                    .border_1()
                                    .border_color(rgb(if b_snap_focused {
                                        ACCENT_BLUE
                                    } else {
                                        BORDER_SUBTLE
                                    }))
                                    .text_xs()
                                    .text_color(rgb(
                                        if self.obs_binding_snapshot_input.is_empty() {
                                            TEXT_MUTED
                                        } else {
                                            TEXT_PRIMARY
                                        },
                                    ))
                                    .child(if self.obs_binding_snapshot_input.is_empty() {
                                        "Snapshot".to_string()
                                    } else {
                                        self.obs_binding_snapshot_input.clone()
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.active_asset_text_field =
                                            Some(AssetTextField::ObsBindingSnapshot);
                                        this.asset_text_focus.focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("settings-obs-binding-profile")
                                    .flex_1()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(rgb(BG_WINDOW))
                                    .border_1()
                                    .border_color(rgb(if b_prof_focused {
                                        ACCENT_BLUE
                                    } else {
                                        BORDER_SUBTLE
                                    }))
                                    .text_xs()
                                    .text_color(rgb(if self.obs_binding_profile_input.is_empty() {
                                        TEXT_MUTED
                                    } else {
                                        TEXT_PRIMARY
                                    }))
                                    .child(if self.obs_binding_profile_input.is_empty() {
                                        "Profile".to_string()
                                    } else {
                                        self.obs_binding_profile_input.clone()
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.active_asset_text_field =
                                            Some(AssetTextField::ObsBindingProfile);
                                        this.asset_text_focus.focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button("settings-obs-binding-add", "+ Add", false)
                                    .debug_selector(|| "settings-obs-binding-add".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let scene = this.obs_binding_scene_input.clone();
                                        let snap = this.obs_binding_snapshot_input.clone();
                                        let prof = this.obs_binding_profile_input.clone();
                                        let _ = this.add_obs_scene_binding(
                                            &scene,
                                            (!snap.trim().is_empty()).then_some(snap.trim()),
                                            (!prof.trim().is_empty()).then_some(prof.trim()),
                                        );
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .when_some(self.obs_settings_error.clone(), |panel, err| {
                panel.child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child(err),
                )
            })
    }

    fn render_settings_driver_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let op_in_progress = self.is_driver_operation_in_progress();
        let compat = self.driver_status.compatibility;
        let installed_info = match &self.driver_status.install {
            DriverInstallState::Installed(info) => Some(info),
            DriverInstallState::NotInstalled | DriverInstallState::NotApplicable => None,
        };
        let (status_label, status_color, status_detail) = match compat {
            Compatibility::NotInstalled => (
                "Not Installed",
                ACCENT_AMBER,
                "Virtual audio driver is not installed yet.".to_string(),
            ),
            Compatibility::ProtocolMismatch { driver, engine } => (
                "Protocol Mismatch",
                ACCENT_RED,
                match installed_info {
                    Some(info) => format!(
                        "Installed version {} (protocol {driver}) does not match engine protocol {engine}.",
                        info.version
                    ),
                    None => format!(
                        "Installed protocol {driver} does not match engine protocol {engine}."
                    ),
                },
            ),
            Compatibility::Compatible => (
                "Installed (Compatible)",
                ACCENT_GREEN,
                match installed_info {
                    Some(info) => format!(
                        "Installed version {} (protocol {}).",
                        info.version, info.protocol_version
                    ),
                    None => format!(
                        "Protocol {} is compatible with engine {}.",
                        self.driver_status.engine_protocol_version,
                        self.driver_status.engine_protocol_version
                    ),
                },
            ),
            Compatibility::NotApplicable => (
                "Not Applicable",
                TEXT_MUTED,
                "No system driver is required on this platform.".to_string(),
            ),
        };

        let mut actions = div().flex().flex_wrap().gap_2();
        match compat {
            Compatibility::NotInstalled => {
                let install_btn = if op_in_progress {
                    pill_button_disabled("settings-driver-install-btn", "Install Driver")
                        .debug_selector(|| "settings-driver-install-btn".to_string())
                } else {
                    pill_button("settings-driver-install-btn", "Install Driver", true)
                        .debug_selector(|| "settings-driver-install-btn".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.handle_install_or_update_driver();
                            cx.notify();
                        }))
                };
                actions = actions
                    .child(install_btn)
                    .child(
                        pill_button_disabled("settings-driver-update-btn", "Update Driver")
                            .debug_selector(|| "settings-driver-update-btn".to_string()),
                    )
                    .child(
                        pill_button_disabled("settings-driver-uninstall-btn", "Uninstall Driver")
                            .debug_selector(|| "settings-driver-uninstall-btn".to_string()),
                    );
            }
            Compatibility::ProtocolMismatch { .. } => {
                let update_btn = if op_in_progress {
                    pill_button_disabled("settings-driver-update-btn", "Update Driver")
                        .debug_selector(|| "settings-driver-update-btn".to_string())
                } else {
                    pill_button("settings-driver-update-btn", "Update Driver", true)
                        .debug_selector(|| "settings-driver-update-btn".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.handle_install_or_update_driver();
                            cx.notify();
                        }))
                };
                let uninstall_btn = if op_in_progress {
                    pill_button_disabled("settings-driver-uninstall-btn", "Uninstall Driver")
                        .debug_selector(|| "settings-driver-uninstall-btn".to_string())
                } else {
                    pill_button_danger("settings-driver-uninstall-btn", "Uninstall Driver")
                        .debug_selector(|| "settings-driver-uninstall-btn".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.request_uninstall_driver_consent();
                            cx.notify();
                        }))
                };
                actions = actions.child(update_btn).child(uninstall_btn);
            }
            Compatibility::Compatible => {
                let update_btn = if op_in_progress {
                    pill_button_disabled("settings-driver-update-btn", "Reinstall / Update Driver")
                        .debug_selector(|| "settings-driver-update-btn".to_string())
                } else {
                    pill_button(
                        "settings-driver-update-btn",
                        "Reinstall / Update Driver",
                        false,
                    )
                    .debug_selector(|| "settings-driver-update-btn".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.handle_install_or_update_driver();
                        cx.notify();
                    }))
                };
                let uninstall_btn = if op_in_progress {
                    pill_button_disabled("settings-driver-uninstall-btn", "Uninstall Driver")
                        .debug_selector(|| "settings-driver-uninstall-btn".to_string())
                } else {
                    pill_button_danger("settings-driver-uninstall-btn", "Uninstall Driver")
                        .debug_selector(|| "settings-driver-uninstall-btn".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.request_uninstall_driver_consent();
                            cx.notify();
                        }))
                };
                actions = actions.child(update_btn).child(uninstall_btn);
            }
            Compatibility::NotApplicable => {
                actions = actions
                    .child(
                        pill_button_disabled("settings-driver-install-btn", "Install Driver")
                            .debug_selector(|| "settings-driver-install-btn".to_string()),
                    )
                    .child(
                        pill_button_disabled("settings-driver-update-btn", "Update Driver")
                            .debug_selector(|| "settings-driver-update-btn".to_string()),
                    )
                    .child(
                        pill_button_disabled("settings-driver-uninstall-btn", "Uninstall Driver")
                            .debug_selector(|| "settings-driver-uninstall-btn".to_string()),
                    );
            }
        }

        let mut body = div()
            .id("settings-pane-driver")
            .debug_selector(|| "settings-pane-driver".to_string())
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Virtual Audio Driver"),
                    )
                    .child(
                        pill_button("settings-driver-refresh-btn", "Refresh", false)
                            .debug_selector(|| "settings-driver-refresh-btn".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_preflight();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .p_3()
                    .rounded_sm()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(status_color))
                            .child(format!("Status: {status_label}")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(status_detail),
                    )
                    .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(format!(
                        "Platform: {} | Engine: {} (protocol {})",
                        self.platform.as_str(),
                        self.driver_status.engine_version,
                        self.driver_status.engine_protocol_version
                    ))),
            )
            .child(actions);

        if let Some(status) = &self.preflight_status_message {
            body = body.child(
                div()
                    .id("settings-driver-status-msg")
                    .w_full()
                    .min_w(px(0.0))
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .debug_selector(|| "settings-driver-status-msg".to_string())
                    .child(status.clone()),
            );
        }

        body
    }

    fn render_settings_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tab = self.active_settings_tab;
        let sidebar = div()
            .w(px(160.0))
            .flex_shrink_0()
            .pr_3()
            .border_r_1()
            .border_color(rgb(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                pill_button(
                    "settings-nav-recording",
                    "Recording",
                    active_tab == SettingsTab::Recording,
                )
                .debug_selector(|| "settings-nav-recording".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_tab(SettingsTab::Recording);
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "settings-nav-assets",
                    "Assets",
                    active_tab == SettingsTab::Assets,
                )
                .debug_selector(|| "settings-nav-assets".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_tab(SettingsTab::Assets);
                    cx.notify();
                })),
            )
            .child(
                pill_button("settings-nav-obs", "OBS", active_tab == SettingsTab::Obs)
                    .debug_selector(|| "settings-nav-obs".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_settings_tab(SettingsTab::Obs);
                        cx.notify();
                    })),
            )
            .child(
                pill_button(
                    "settings-nav-driver",
                    "Driver",
                    active_tab == SettingsTab::Driver,
                )
                .debug_selector(|| "settings-nav-driver".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_tab(SettingsTab::Driver);
                    cx.notify();
                })),
            );

        let right_pane = match active_tab {
            SettingsTab::Recording => self.render_settings_recording_tab(cx).into_any_element(),
            SettingsTab::Assets => self.render_settings_assets_tab(cx).into_any_element(),
            SettingsTab::Obs => self.render_settings_obs_tab(cx).into_any_element(),
            SettingsTab::Driver => self.render_settings_driver_tab(cx).into_any_element(),
        };

        div()
            .id("settings-panel-overlay")
            .occlude()
            .absolute()
            .inset_0()
            .bg(rgba(0x0000_00aa))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .track_focus(&self.asset_text_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if is_quit_shortcut(&event.keystroke) {
                    let outcome = this.request_quit(QuitRequestSource::CmdQ);
                    cx.notify();
                    cx.stop_propagation();
                    match outcome {
                        QuitRequestOutcome::ProceedQuit(mode) => {
                            match resolve_quit_execution_action(mode, this.tray_active) {
                                QuitExecutionAction::EnterTrayResident => {
                                    apply_tray_resident_hide(cx);
                                }
                                QuitExecutionAction::DetachAndExitProcess
                                | QuitExecutionAction::StopEngineAndExitProcess => {
                                    cx.quit();
                                }
                            }
                        }
                        QuitRequestOutcome::ShowConfirmation(_) => {
                            apply_tray_resident_show(cx);
                        }
                        QuitRequestOutcome::Ignored => {}
                    }
                    return;
                }
                if event.keystroke.key.as_str() == "escape" && this.cancel_quit_confirmation() {
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if this.active_asset_text_field.is_some() && !is_settings_shortcut(&event.keystroke)
                {
                    this.handle_asset_text_key_down(event, cx);
                    cx.stop_propagation();
                }
            }))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("settings-panel-modal")
                    .debug_selector(|| "settings-panel-modal".to_string())
                    .w(px(700.0))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(BG_PANEL))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child("Settings"),
                            )
                            .child(
                                small_icon_toggle(
                                    "settings-close",
                                    render_svg_icon(IconKind::Close, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.toggle_settings_panel();
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .child(
                        div().flex().items_start().gap_4().child(sidebar).child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .child(right_pane),
                        ),
                    ),
            )
    }
}

impl VoxidApp {
    fn render_gain_bar(
        &self,
        bar_id: String,
        cid: ChannelId,
        gain_db: f32,
        height_px: f32,
        fill_color: u32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ratio = gain_bar_ratio(gain_db);
        let unity_ratio = gain_bar_ratio(0.0);
        let bounds_map = Rc::clone(&self.fader_bounds_map);
        let bounds_map_down = Rc::clone(&self.fader_bounds_map);
        let bar_id_paint = bar_id.clone();
        let bar_id_down = bar_id.clone();

        div()
            .id(SharedString::from(bar_id))
            .flex()
            .flex_1()
            .min_w(px(40.0))
            .h(px(height_px))
            .min_h(px(height_px))
            .rounded_sm()
            .bg(rgb(BG_WINDOW))
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if this.pane_height_drag.is_some() {
                        return;
                    }
                    if event.click_count >= 2 {
                        this.dragging_fader = None;
                        this.drag_start_config_snapshot = None;
                        this.apply_channel_gain_db_with_undo(cid, 0.0);
                        cx.notify();
                        return;
                    }
                    if let Some(&(left_x, width)) = bounds_map_down.borrow().get(&bar_id_down) {
                        this.dismiss_tooltip();
                        let pos_x: f32 = event.position.x.into();
                        let db = gain_db_from_bar_x(pos_x - left_x, width);
                        this.drag_start_config_snapshot = Some(this.desired_config.clone());
                        this.dragging_fader = Some((cid, left_x, width));
                        this.apply_channel_gain_db(cid, db);
                        cx.notify();
                    }
                }),
            )
            .child(
                canvas(
                    move |_, _, _| {},
                    move |bounds, _, window, _| {
                        let origin_x: f32 = bounds.origin.x.into();
                        let origin_y: f32 = bounds.origin.y.into();
                        let w: f32 = bounds.size.width.into();
                        let h: f32 = bounds.size.height.into();
                        bounds_map
                            .borrow_mut()
                            .insert(bar_id_paint.clone(), (origin_x, w));

                        let fill_w = (w * ratio).clamp(0.0, w);
                        if fill_w > 0.5 {
                            window.paint_quad(quad(
                                Bounds::new(
                                    point(px(origin_x), px(origin_y)),
                                    size(px(fill_w), px(h)),
                                ),
                                gpui::Corners::default(),
                                rgb(fill_color),
                                gpui::Edges::default(),
                                rgb(fill_color),
                                gpui::BorderStyle::Solid,
                            ));
                        }

                        // 0 dB unity reference tick
                        let unity_x = origin_x + (w * unity_ratio);
                        window.paint_quad(quad(
                            Bounds::new(point(px(unity_x), px(origin_y)), size(px(1.5), px(h))),
                            gpui::Corners::default(),
                            rgba(0xffffff66),
                            gpui::Edges::default(),
                            rgba(0xffffff66),
                            gpui::BorderStyle::Solid,
                        ));

                        // Thumb handle
                        let thumb_x = (origin_x + fill_w - 2.0)
                            .clamp(origin_x, origin_x + (w - 4.0).max(0.0));
                        window.paint_quad(quad(
                            Bounds::new(point(px(thumb_x), px(origin_y)), size(px(4.0), px(h))),
                            gpui::Corners::default(),
                            rgb(TEXT_PRIMARY),
                            gpui::Edges::default(),
                            rgb(TEXT_PRIMARY),
                            gpui::BorderStyle::Solid,
                        ));
                    },
                )
                .size_full(),
            )
    }

    /// 500 ms 以上経過した非ブロッキング操作があるときのみ上部バーにスピナーを描画する (ADR 0018 A3, A4)。
    fn render_loading_indicator(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let now_ms = self.now_ms();
        if !self.state.loading_tracker.is_spinner_visible(now_ms) {
            return None;
        }
        let visible = self.state.loading_tracker.visible_operations(now_ms);
        let first = visible.first()?;
        let label = if visible.len() > 1 {
            format!("{} (+{})", first.label, visible.len() - 1)
        } else {
            first.label.clone()
        };
        let cancel_id = first.cancellable.then_some(first.id);
        let frame = self.state.loading_tracker.animation_frame();

        Some(
            div()
                .id("nonblocking-loading-indicator")
                .px_2()
                .py(px(2.0))
                .rounded_sm()
                .bg(rgb(BG_CARD))
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .items_center()
                .gap_2()
                .child(render_loading_spinner(frame, 12.0))
                .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(label))
                .when_some(cancel_id, |row, op_id| {
                    row.child(
                        small_icon_toggle(
                            "loading-cancel-btn",
                            render_svg_icon(IconKind::Close, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.loading_tracker.finish(op_id);
                            cx.notify();
                        })),
                    )
                }),
        )
    }

    /// 同意取得が必要な操作でのみ背景操作を遮断するモーダルを描画する (ADR 0018 I1, A2)。
    /// Returns the display label for the top bar `Config:` selector (`(inline)` when unset).
    #[must_use]
    pub fn config_profile_label(&self) -> String {
        self.bridge.as_ref().map_or_else(
            || "(inline)".to_string(),
            |b| b.active_config_profile_label(),
        )
    }

    pub fn toggle_config_profile_menu(&mut self) {
        self.config_profile_menu_open = !self.config_profile_menu_open;
        if self.config_profile_menu_open
            && let Some(bridge) = &mut self.bridge
        {
            bridge.refresh_config_profiles();
        }
    }

    pub fn open_config_profile_manage_modal(&mut self) {
        self.config_profile_menu_open = false;
        self.config_profile_manage_open = true;
        self.config_profile_error = None;
        if let Some(bridge) = &mut self.bridge {
            bridge.refresh_config_profiles();
        }
    }

    pub fn close_config_profile_manage_modal(&mut self) {
        self.config_profile_manage_open = false;
        self.config_profile_rename_target = None;
        self.config_profile_error = None;
    }

    pub fn save_active_config_profile(&mut self) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.save_active_config_profile() {
            Ok(_) => {
                self.config_profile_error = None;
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.config_profile_error = Some(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn save_config_profile_as(
        &mut self,
        id: &str,
        name: &str,
        include_audio: bool,
        activate: bool,
        force: bool,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.save_config_profile_as(id, name, None, include_audio, activate, force) {
            Ok(_) => {
                self.config_profile_error = None;
                self.last_error = None;
                self.config_profile_id_input.clear();
                self.config_profile_name_input.clear();
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.config_profile_error = Some(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn switch_config_profile(
        &mut self,
        id: &str,
        crossfade_ms: Option<f32>,
    ) -> Result<voxid::engine::ReconcilePlan, String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.switch_config_profile(id, crossfade_ms) {
            Ok(plan) => {
                self.sync_desired_from_bridge();
                self.config_profile_menu_open = false;
                self.config_profile_error = None;
                self.last_error = None;
                Ok(plan)
            }
            Err(err) => {
                let msg = err.to_string();
                self.config_profile_error = Some(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn duplicate_config_profile(
        &mut self,
        source_id: &str,
        target_id: &str,
        new_name: Option<&str>,
        force: bool,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.duplicate_config_profile(source_id, target_id, new_name, force) {
            Ok(_) => {
                self.config_profile_error = None;
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.config_profile_error = Some(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn rename_config_profile(
        &mut self,
        old_id: &str,
        new_id: &str,
        new_name: Option<&str>,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.rename_config_profile(old_id, new_id, new_name) {
            Ok(_) => {
                self.config_profile_rename_target = None;
                self.config_profile_error = None;
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.config_profile_error = Some(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn delete_config_profile(&mut self, id: &str, fallback_inline: bool) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.delete_config_profile(id, fallback_inline) {
            Ok(()) => {
                self.config_profile_error = None;
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.config_profile_error = Some(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn export_config_profile(
        &mut self,
        id: &str,
        output_path: &std::path::Path,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.export_config_profile(id, output_path) {
            Ok(_) => {
                self.config_profile_error = None;
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.config_profile_error = Some(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn import_config_profile(
        &mut self,
        input_path: &std::path::Path,
        id_override: Option<&str>,
        name_override: Option<&str>,
        force: bool,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.import_config_profile(input_path, id_override, name_override, force) {
            Ok(_) => {
                self.config_profile_error = None;
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.config_profile_error = Some(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    fn render_config_profile_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let profiles = self
            .bridge
            .as_ref()
            .map(|b| b.config_profiles().to_vec())
            .unwrap_or_default();
        let active_id = self
            .bridge
            .as_ref()
            .and_then(|b| b.active_config_profile_id().map(ToString::to_string));

        let mut menu = div()
            .id("config-profile-menu")
            .debug_selector(|| "config-profile-menu".to_string())
            .absolute()
            .top(px(44.0))
            .left(px(280.0))
            .min_w(px(220.0))
            .p_2()
            .rounded_md()
            .bg(rgb(BG_PANEL))
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            });

        if profiles.is_empty() {
            menu = menu.child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("No saved configuration profiles"),
            );
        } else {
            for profile in profiles {
                let pid = profile.id.clone();
                let is_active = active_id.as_deref() == Some(pid.as_str());
                let label = if is_active {
                    format!("{} ({}) [active]", profile.name, profile.id)
                } else {
                    format!("{} ({})", profile.name, profile.id)
                };
                let pid_click = pid.clone();
                let pid_dbg = pid.clone();
                menu = menu.child(
                    pill_button(
                        SharedString::from(format!("config-profile-switch-{pid}")),
                        label,
                        is_active,
                    )
                    .debug_selector(move || format!("config-profile-switch-{pid_dbg}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.switch_config_profile(&pid_click, None);
                        cx.notify();
                    })),
                );
            }
        }

        if active_id.is_some() {
            menu = menu.child(
                pill_button("config-profile-save", "Save", false)
                    .debug_selector(|| "config-profile-save".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.save_active_config_profile();
                        this.config_profile_menu_open = false;
                        cx.notify();
                    })),
            );
        }

        menu = menu
            .child(
                pill_button("config-profile-save-as", "Save As...", false)
                    .debug_selector(|| "config-profile-save-as".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_config_profile_manage_modal();
                        cx.notify();
                    })),
            )
            .child(
                pill_button("config-profile-manage", "Manage...", false)
                    .debug_selector(|| "config-profile-manage".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_config_profile_manage_modal();
                        cx.notify();
                    })),
            );

        menu
    }

    fn render_config_profile_manage_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let profiles = self
            .bridge
            .as_ref()
            .map(|b| b.config_profiles().to_vec())
            .unwrap_or_default();
        let active_id = self
            .bridge
            .as_ref()
            .and_then(|b| b.active_config_profile_id().map(ToString::to_string));

        let mut list = div().flex().flex_col().gap_1();
        for profile in profiles {
            let pid = profile.id.clone();
            let is_active = active_id.as_deref() == Some(pid.as_str());
            let dup_id = pid.clone();
            let del_id = pid.clone();
            let ren_id = pid.clone();
            let sw_id = pid.clone();
            let fallback_inline = self.config_profile_fallback_inline;
            let row_id = format!("config-profile-row-{pid}");
            let row_dbg = row_id.clone();
            let sw_btn_id = format!("config-profile-modal-switch-{pid}");
            let dup_btn_id = format!("config-profile-modal-dup-{pid}");
            let ren_btn_id = format!("config-profile-modal-rename-{pid}");
            let del_btn_id = format!("config-profile-modal-delete-{pid}");

            list = list.child(
                div()
                    .id(SharedString::from(row_id))
                    .debug_selector(move || row_dbg.clone())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(if is_active {
                        rgb(ACCENT_BLUE)
                    } else {
                        rgb(BORDER_SUBTLE)
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(format!("{} ({})", profile.name, profile.id)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                pill_button(SharedString::from(sw_btn_id), "Switch", is_active)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = this.switch_config_profile(&sw_id, None);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button(SharedString::from(dup_btn_id), "Duplicate", false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let target = format!("{dup_id}-copy");
                                        let _ = this.duplicate_config_profile(
                                            &dup_id, &target, None, false,
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button(SharedString::from(ren_btn_id), "Rename", false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.config_profile_rename_target = Some(ren_id.clone());
                                        this.config_profile_id_input = ren_id.clone();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button(SharedString::from(del_btn_id), "Delete", false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ =
                                            this.delete_config_profile(&del_id, fallback_inline);
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        div()
            .id("config-profile-manage-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x090d16cc))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .id("config-profile-manage-modal")
                    .debug_selector(|| "config-profile-manage-modal".to_string())
                    .w(px(560.0))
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child("Manage Configuration Profiles"),
                            )
                            .child(
                                pill_button("config-profile-manage-close", "Close", false)
                                    .debug_selector(|| "config-profile-manage-close".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_config_profile_manage_modal();
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when_some(self.config_profile_error.clone(), |card, err| {
                        card.child(
                            div()
                                .id("config-profile-error")
                                .debug_selector(|| "config-profile-error".to_string())
                                .text_xs()
                                .text_color(rgb(ACCENT_RED))
                                .child(err),
                        )
                    })
                    .child(list)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                pill_button(
                                    "config-profile-toggle-audio",
                                    if self.config_profile_include_audio {
                                        "Include Audio: ON"
                                    } else {
                                        "Include Audio: OFF"
                                    },
                                    self.config_profile_include_audio,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.config_profile_include_audio =
                                            !this.config_profile_include_audio;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                pill_button(
                                    "config-profile-toggle-fallback",
                                    if self.config_profile_fallback_inline {
                                        "Delete Fallback Inline: ON"
                                    } else {
                                        "Delete Fallback Inline: OFF"
                                    },
                                    self.config_profile_fallback_inline,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.config_profile_fallback_inline =
                                            !this.config_profile_fallback_inline;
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
                            .child(
                                pill_button(
                                    "config-profile-chain-export",
                                    "Export Shareable TOML",
                                    false,
                                )
                                .debug_selector(|| "config-profile-chain-export".to_string())
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.config_profile_manage_open = false;
                                        this.open_chain_export_modal();
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                pill_button(
                                    "config-profile-chain-import",
                                    "Import Shareable TOML",
                                    false,
                                )
                                .debug_selector(|| "config-profile-chain-import".to_string())
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.config_profile_manage_open = false;
                                        this.open_chain_import_modal();
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            )
    }

    /// Opens the audio status diagnosis and recovery modal, refreshing cached diagnostics first (ADR 0192).
    pub fn open_degraded_diagnosis_modal(&mut self) {
        if let Some(bridge) = &mut self.bridge {
            let _ = bridge.refresh_io_diagnostics();
        }
        self.degraded_diagnosis_modal.open = true;
    }

    /// Closes the audio status diagnosis modal without canceling in-flight background recovery (ADR 0192).
    pub fn close_degraded_diagnosis_modal(&mut self) {
        self.degraded_diagnosis_modal.open = false;
    }

    /// Evaluates the current audio diagnosis purely from cached UI and bridge state (ADR 0192).
    #[must_use]
    pub fn current_degraded_diagnosis(&self) -> DegradedDiagnosis {
        let runtime_mode = self.bridge.as_ref().map(GuiEngineBridge::mode);
        let planned_clock_mode = self.bridge.as_ref().map_or_else(
            || voxid::io::select_clock_plan_with_resolver(&self.desired_config, |_| None).mode,
            |bridge| voxid::io::select_clock_plan_with_resolver(bridge.config(), |_| None).mode,
        );
        let configured_buffer_frames = self
            .bridge
            .as_ref()
            .map_or(self.desired_config.audio.buffer_frames, |bridge| {
                bridge.config().audio.buffer_frames
            });
        let is_degraded = self.is_top_bar_degraded();
        let has_io_driver = self
            .bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::has_io_driver);
        let io_diagnostics = self
            .bridge
            .as_ref()
            .and_then(GuiEngineBridge::local_io_diagnostics_snapshot);
        let io_diagnostics_unavailable_over_ipc = self
            .bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::io_diagnostics_unavailable_over_ipc);
        let default_lifecycle = crate::tray::DaemonLifecycleState::Disconnected;
        let daemon_lifecycle = self
            .bridge
            .as_ref()
            .map_or(&default_lifecycle, GuiEngineBridge::daemon_lifecycle_state);
        let secrets = self.bridge.as_ref().map_or_else(
            || voxid::diagnostics::collect_config_secrets(&self.desired_config, None),
            GuiEngineBridge::diagnostic_redaction_secrets,
        );
        let io_driver_restarting = self.bridge.as_ref().is_some_and(|b| {
            b.is_monitor_device_switch_in_progress()
                || matches!(
                    b.daemon_lifecycle_state(),
                    crate::tray::DaemonLifecycleState::Restarting
                )
        });
        let input = DegradedDiagnosisInput {
            runtime_mode,
            audio_status: &self.state.audio_status,
            planned_clock_mode,
            configured_buffer_frames,
            is_degraded,
            has_io_driver,
            io_diagnostics: io_diagnostics.as_ref(),
            io_diagnostics_unavailable_over_ipc,
            daemon_lifecycle,
            preflight: &self.preflight_report,
            last_error: self.last_error.as_deref(),
            secrets: &secrets,
            io_driver_restarting,
            buffer_switch_in_progress: self.is_buffer_switch_in_progress(),
            driver_operation_in_progress: self.is_driver_operation_in_progress(),
        };
        diagnose_degraded_status(&input)
    }

    /// Periodically refreshes cached `IoDiagnosticsSnapshot` in `AttachedClient` mode (ADR 0192).
    pub(crate) fn poll_attached_io_diagnostics(&mut self, now_ms: u64) -> bool {
        if self.bridge.as_ref().map(GuiEngineBridge::mode)
            != Some(voxid::engine::RuntimeMode::AttachedClient)
        {
            return false;
        }
        if let Some(last_ms) = self.last_io_diagnostics_poll_ms
            && now_ms.saturating_sub(last_ms) < TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS
        {
            return false;
        }
        self.last_io_diagnostics_poll_ms = Some(now_ms);
        let prev_degraded = self.is_top_bar_degraded();
        let Some(bridge) = &mut self.bridge else {
            return false;
        };
        if matches!(
            bridge.daemon_lifecycle_state(),
            crate::tray::DaemonLifecycleState::Restarting
        ) {
            return false;
        }
        let _ = bridge.refresh_io_diagnostics();
        self.is_top_bar_degraded() != prev_degraded
    }

    /// Shared daemon restart path used by both `TrayAction::RestartDaemon` and the diagnosis modal (ADR 0174, ADR 0192).
    pub(crate) fn request_daemon_restart(&mut self) -> crate::tray::TrayDispatchOutcome {
        let Some(bridge) = &self.bridge else {
            return crate::tray::TrayDispatchOutcome::None;
        };
        if !bridge.daemon_lifecycle_state().can_restart(bridge.mode()) {
            return crate::tray::TrayDispatchOutcome::None;
        }
        let (recording_active, recording_elapsed_ms) =
            bridge.is_recording_active_for_quit(&self.state.audio_status);
        if recording_active {
            self.close_degraded_diagnosis_modal();
            self.restart_confirmation = Some(crate::tray::RestartConfirmationState {
                recording_elapsed_ms,
            });
            self.restore_window_from_hidden();
            return crate::tray::TrayDispatchOutcome::ConfirmRestartWhileRecording;
        }
        if self.start_daemon_restart_now() {
            crate::tray::TrayDispatchOutcome::RestartDaemonStarted
        } else {
            crate::tray::TrayDispatchOutcome::None
        }
    }

    /// Thin boundary opening daemon diagnostic logs from the diagnosis modal (ADR 0182, ADR 0192).
    pub(crate) fn open_degraded_logs(&mut self) -> Result<(), String> {
        self.open_daemon_logs()
    }

    /// Thin boundary navigating from the diagnosis modal to `Settings -> Driver` (ADR 0189, ADR 0192).
    pub(crate) fn open_driver_settings_from_diagnosis(&mut self) -> Result<(), String> {
        if self.preflight_report.compatibility == Compatibility::NotApplicable {
            return Err("No separate system driver is required on this platform.".to_string());
        }
        self.close_degraded_diagnosis_modal();
        self.open_settings_panel();
        self.set_settings_tab(SettingsTab::Driver);
        Ok(())
    }

    fn finalize_degraded_recovery_action(&mut self, success_msg: &str, failure_prefix: &str) {
        self.degraded_diagnosis_modal.active_action = None;
        let _ = self.drain_bridge_warnings();
        if let Some(bridge) = &mut self.bridge
            && bridge.mode() == voxid::engine::RuntimeMode::AttachedClient
        {
            let _ = bridge.refresh_io_diagnostics();
        }
        let is_degraded = self
            .bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_audio_degraded);
        if !is_degraded && self.last_error.is_none() && self.state.audio_status.running {
            if let Some(bridge) = &mut self.bridge {
                bridge.clear_recent_io_warnings();
            }
            self.last_error = None;
            self.degraded_diagnosis_modal.feedback = Some(DegradedRecoveryFeedback::Succeeded {
                message: success_msg.to_string(),
            });
        } else {
            let detail = self
                .last_error
                .clone()
                .unwrap_or_else(|| "Audio status is still degraded.".to_string());
            self.degraded_diagnosis_modal.feedback = Some(DegradedRecoveryFeedback::Failed {
                message: format!("{failure_prefix}: {detail}"),
            });
        }
    }

    /// Executes a recovery or inspection action from the diagnosis modal with double-trigger guards (ADR 0192).
    pub fn trigger_degraded_action(&mut self, action: DegradedAction) -> bool {
        let is_recovery_op = matches!(
            action,
            DegradedAction::RetryAudioIo
                | DegradedAction::RestartDaemon
                | DegradedAction::SwitchToSafeBuffer { .. }
        );
        if is_recovery_op {
            let active_recovery = matches!(
                self.degraded_diagnosis_modal.active_action,
                Some(
                    DegradedAction::RetryAudioIo
                        | DegradedAction::RestartDaemon
                        | DegradedAction::SwitchToSafeBuffer { .. }
                )
            );
            let bridge_busy = self.bridge.as_ref().is_some_and(|b| {
                b.is_monitor_device_switch_in_progress()
                    || matches!(
                        b.daemon_lifecycle_state(),
                        crate::tray::DaemonLifecycleState::Restarting
                    )
            });
            if active_recovery || self.is_buffer_switch_in_progress() || bridge_busy {
                return false;
            }
        }

        match action {
            DegradedAction::RetryAudioIo => {
                let Some(bridge) = &mut self.bridge else {
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed {
                            message: "Audio engine bridge is unavailable.".to_string(),
                        });
                    return false;
                };
                bridge.restart_io_driver_async();
                if bridge.is_monitor_device_switch_in_progress() {
                    self.degraded_diagnosis_modal.active_action =
                        Some(DegradedAction::RetryAudioIo);
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::InProgress {
                            message: "Restarting audio I/O driver...".to_string(),
                        });
                } else {
                    self.finalize_degraded_recovery_action(
                        "Audio I/O restart completed.",
                        "Audio I/O restart did not fully recover",
                    );
                }
                true
            }
            DegradedAction::RestartDaemon => match self.request_daemon_restart() {
                crate::tray::TrayDispatchOutcome::RestartDaemonStarted => {
                    self.degraded_diagnosis_modal.active_action =
                        Some(DegradedAction::RestartDaemon);
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::InProgress {
                            message: "Restarting background daemon...".to_string(),
                        });
                    true
                }
                crate::tray::TrayDispatchOutcome::ConfirmRestartWhileRecording => true,
                _ => {
                    let message = self
                        .bridge
                        .as_ref()
                        .and_then(|b| match b.daemon_lifecycle_state() {
                            crate::tray::DaemonLifecycleState::Error { message } => {
                                Some(message.clone())
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| "Daemon restart is currently unavailable.".to_string());
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed { message });
                    false
                }
            },
            DegradedAction::SwitchToSafeBuffer { target_frames } => {
                let current_frames = self
                    .bridge
                    .as_ref()
                    .map_or(self.desired_config.audio.buffer_frames, |b| {
                        b.config().audio.buffer_frames
                    });
                if current_frames >= target_frames {
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed {
                            message: "Already using 512 frames (or larger); switching to 512 frames is unnecessary.".to_string(),
                        });
                    return false;
                }
                self.last_error = None;
                self.apply_buffer_frames(target_frames);
                if self.buffer_switch_op_id.is_some() {
                    self.degraded_diagnosis_modal.active_action =
                        Some(DegradedAction::SwitchToSafeBuffer { target_frames });
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::InProgress {
                            message: format!("Switching buffer size to {target_frames} frames..."),
                        });
                    true
                } else {
                    self.finalize_degraded_recovery_action(
                        &format!("Switched buffer size to {target_frames} frames."),
                        "Buffer size switch did not fully recover",
                    );
                    matches!(
                        self.degraded_diagnosis_modal.feedback,
                        Some(DegradedRecoveryFeedback::Succeeded { .. })
                    )
                }
            }
            DegradedAction::InstallDriver | DegradedAction::UpdateDriver => {
                if self.preflight_report.compatibility == Compatibility::NotApplicable
                    || self.is_driver_operation_in_progress()
                {
                    return false;
                }
                self.degraded_diagnosis_modal.active_action = Some(action);
                self.degraded_diagnosis_modal.feedback =
                    Some(DegradedRecoveryFeedback::InProgress {
                        message: if action == DegradedAction::InstallDriver {
                            "Installing virtual audio driver...".to_string()
                        } else {
                            "Updating virtual audio driver...".to_string()
                        },
                    });
                self.handle_install_or_update_driver();
                if !self.is_driver_operation_in_progress() {
                    self.degraded_diagnosis_modal.active_action = None;
                    self.degraded_diagnosis_modal.feedback =
                        Some(match &self.preflight_status_message {
                            Some(msg) => DegradedRecoveryFeedback::Failed {
                                message: msg.clone(),
                            },
                            None => DegradedRecoveryFeedback::Succeeded {
                                message: "Driver operation completed.".to_string(),
                            },
                        });
                }
                true
            }
            DegradedAction::OpenDriverSettings => {
                match self.open_driver_settings_from_diagnosis() {
                    Ok(()) => true,
                    Err(message) => {
                        self.degraded_diagnosis_modal.feedback =
                            Some(DegradedRecoveryFeedback::Failed { message });
                        false
                    }
                }
            }
            DegradedAction::RequestMicrophoneAccess => {
                self.handle_request_microphone_access();
                self.degraded_diagnosis_modal.feedback =
                    Some(match &self.preflight_status_message {
                        Some(msg) => DegradedRecoveryFeedback::Failed {
                            message: msg.clone(),
                        },
                        None => DegradedRecoveryFeedback::Succeeded {
                            message: "Requested microphone permission.".to_string(),
                        },
                    });
                true
            }
            DegradedAction::RequestSystemAudioAccess => {
                self.handle_request_system_audio_access();
                self.degraded_diagnosis_modal.feedback =
                    Some(match &self.preflight_status_message {
                        Some(msg) => DegradedRecoveryFeedback::Failed {
                            message: msg.clone(),
                        },
                        None => DegradedRecoveryFeedback::Succeeded {
                            message: "Requested system audio recording permission.".to_string(),
                        },
                    });
                true
            }
            DegradedAction::OpenMicrophoneSettings => {
                self.handle_open_microphone_settings();
                self.degraded_diagnosis_modal.feedback =
                    Some(match &self.preflight_status_message {
                        Some(msg) => DegradedRecoveryFeedback::Failed {
                            message: msg.clone(),
                        },
                        None => DegradedRecoveryFeedback::Succeeded {
                            message: "Opened microphone privacy settings.".to_string(),
                        },
                    });
                true
            }
            DegradedAction::OpenSystemAudioSettings => {
                self.handle_open_system_audio_settings();
                self.degraded_diagnosis_modal.feedback =
                    Some(match &self.preflight_status_message {
                        Some(msg) => DegradedRecoveryFeedback::Failed {
                            message: msg.clone(),
                        },
                        None => DegradedRecoveryFeedback::Succeeded {
                            message: "Opened system audio privacy settings.".to_string(),
                        },
                    });
                true
            }
            DegradedAction::OpenLogs => match self.open_degraded_logs() {
                Ok(()) => {
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Succeeded {
                            message: "Opened daemon diagnostic logs.".to_string(),
                        });
                    true
                }
                Err(message) => {
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed { message });
                    false
                }
            },
            DegradedAction::CopyDiagnosticSummary => {
                self.degraded_diagnosis_modal.feedback =
                    Some(DegradedRecoveryFeedback::Succeeded {
                        message: "Copied diagnostic summary to clipboard.".to_string(),
                    });
                true
            }
        }
    }

    fn render_degraded_diagnosis_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let diagnosis = self.current_degraded_diagnosis();
        let border_color = match diagnosis.severity {
            DiagnosisSeverity::Healthy => ACCENT_GREEN,
            DiagnosisSeverity::Degraded | DiagnosisSeverity::StoppedOrDisconnected => ACCENT_AMBER,
        };
        let redacted_summary_for_copy = diagnosis.redacted_summary.clone();
        let disabled_notes: Vec<String> = diagnosis
            .actions
            .iter()
            .filter_map(|a| (!a.enabled).then_some(a.disabled_reason.clone()).flatten())
            .collect();

        div()
            .id("degraded-diagnosis-backdrop")
            .debug_selector(|| "degraded-diagnosis-backdrop".to_string())
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x090d16cc))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_degraded_diagnosis_modal();
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("degraded-diagnosis-modal")
                    .debug_selector(|| "degraded-diagnosis-modal".to_string())
                    .track_focus(&self.degraded_diagnosis_focus)
                    .w(px(540.0))
                    .max_w(px(640.0))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(BG_PANEL))
                    .border_1()
                    .border_color(rgb(border_color))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                        if ev.keystroke.key.as_str() == "escape" {
                            this.close_degraded_diagnosis_modal();
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(rgb(border_color))
                                            .child(diagnosis.headline.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(diagnosis.summary_line.clone()),
                                    ),
                            )
                            .child(
                                small_icon_toggle(
                                    "degraded-diagnosis-close",
                                    render_svg_icon(IconKind::Close, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                                    false,
                                )
                                .debug_selector(|| "degraded-diagnosis-close".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_degraded_diagnosis_modal();
                                    cx.notify();
                                })),
                            ),
                    )
                    .when(diagnosis.details_limited_over_ipc, |col| {
                        col.child(
                            div()
                                .id("degraded-diagnosis-ipc-note")
                                .p_2()
                                .rounded_sm()
                                .bg(rgb(BG_CARD))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Detailed I/O diagnostics are unavailable from the current background daemon over IPC. Showing summary information from status and preflight checks."),
                        )
                    })
                    .when(!diagnosis.reasons.is_empty(), |col| {
                        let mut list = div().flex().flex_col().gap_2();
                        for (idx, entry) in diagnosis.reasons.iter().enumerate() {
                            list = list.child(
                                div()
                                    .id(("degraded-diagnosis-reason", idx))
                                    .p_2()
                                    .rounded_sm()
                                    .bg(rgb(BG_CARD))
                                    .border_1()
                                    .border_color(rgb(BORDER_SUBTLE))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .child(entry.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(entry.explanation.clone()),
                                    ),
                            );
                        }
                        col.child(list)
                    })
                    .when_some(self.degraded_diagnosis_modal.feedback.clone(), |col, fb| {
                        let (fb_color, fb_msg) = match fb {
                            DegradedRecoveryFeedback::InProgress { message } => {
                                (ACCENT_BLUE, message)
                            }
                            DegradedRecoveryFeedback::Succeeded { message } => {
                                (ACCENT_GREEN, message)
                            }
                            DegradedRecoveryFeedback::Failed { message } => {
                                (ACCENT_AMBER, message)
                            }
                        };
                        col.child(
                            div()
                                .id("degraded-diagnosis-feedback")
                                .debug_selector(|| "degraded-diagnosis-feedback".to_string())
                                .p_2()
                                .rounded_sm()
                                .bg(rgb(BG_TRACK))
                                .border_1()
                                .border_color(rgb(fb_color))
                                .text_xs()
                                .text_color(rgb(fb_color))
                                .child(fb_msg),
                        )
                    })
                    .child({
                        let mut row = div().flex().flex_wrap().items_center().gap_2();
                        for (idx, spec) in diagnosis.actions.iter().enumerate() {
                            let btn_id = format!("degraded-action-{idx}");
                            let action = spec.action;
                            let summary_copy = redacted_summary_for_copy.clone();
                            let btn = if spec.enabled {
                                pill_button(btn_id.clone(), spec.label, spec.is_primary)
                                    .debug_selector(move || btn_id.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if action == DegradedAction::CopyDiagnosticSummary {
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                                summary_copy.clone(),
                                            ));
                                        }
                                        let _ = this.trigger_degraded_action(action);
                                        cx.notify();
                                    }))
                            } else {
                                pill_button_disabled(btn_id.clone(), spec.label)
                                    .debug_selector(move || btn_id.clone())
                            };
                            row = row.child(btn);
                        }
                        row
                    })
                    .when(!disabled_notes.is_empty(), |col| {
                        let mut notes = div().flex().flex_col().gap_0p5();
                        for note in disabled_notes {
                            notes = notes.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child(note),
                            );
                        }
                        col.child(notes)
                    }),
            )
    }

    fn render_restart_confirmation_modal(
        &self,
        confirm: crate::tray::RestartConfirmationState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let elapsed_sec = confirm.recording_elapsed_ms / 1000;
        let mins = elapsed_sec / 60;
        let secs = elapsed_sec % 60;
        div()
            .id("restart-confirm-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x090d16cc))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .id("restart-confirm-card")
                    .w(px(380.0))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(BG_PANEL))
                    .border_1()
                    .border_color(rgb(ACCENT_AMBER))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Restart Daemon While Recording?"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(format!(
                                "Recording is currently active ({mins:02}:{secs:02}). Restarting the daemon will stop the active recording."
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                pill_button("restart-confirm-cancel-btn", "Cancel", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_restart_daemon();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button("restart-confirm-proceed-btn", "Restart Daemon", true)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let _ = this.confirm_restart_daemon();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    fn render_quit_confirmation_modal(
        &self,
        confirm: QuitConfirmationState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let plan = confirm.plan;
        let message_lines: Vec<String> = plan
            .message
            .lines()
            .map(std::string::ToString::to_string)
            .collect();
        let mut actions = div().flex().items_center().justify_end().gap_2().child(
            pill_button("quit-confirm-cancel-btn", plan.cancel_label, false).on_click(cx.listener(
                |this, _, _, cx| {
                    this.resolve_quit_confirmation(QuitConfirmationChoice::Cancel);
                    cx.notify();
                },
            )),
        );
        if let Some(keep_label) = plan.keep_running_label {
            actions = actions.child(
                pill_button("quit-confirm-keep-btn", keep_label, false).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let QuitRequestOutcome::ProceedQuit(mode) = this
                            .resolve_quit_confirmation(
                                QuitConfirmationChoice::QuitKeepDaemonRunning,
                            )
                        {
                            match resolve_quit_execution_action(mode, this.tray_active) {
                                QuitExecutionAction::EnterTrayResident => {
                                    apply_tray_resident_hide(cx);
                                }
                                QuitExecutionAction::DetachAndExitProcess
                                | QuitExecutionAction::StopEngineAndExitProcess => {
                                    cx.quit();
                                }
                            }
                        }
                        cx.notify();
                    },
                )),
            );
        }
        actions = actions.child(
            pill_button_danger("quit-confirm-stop-btn", plan.stop_and_quit_label).on_click(
                cx.listener(|this, _, _, cx| {
                    if let QuitRequestOutcome::ProceedQuit(mode) =
                        this.resolve_quit_confirmation(QuitConfirmationChoice::StopActiveAndQuit)
                    {
                        match resolve_quit_execution_action(mode, this.tray_active) {
                            QuitExecutionAction::EnterTrayResident => {
                                apply_tray_resident_hide(cx);
                            }
                            QuitExecutionAction::DetachAndExitProcess
                            | QuitExecutionAction::StopEngineAndExitProcess => {
                                cx.quit();
                            }
                        }
                    }
                    cx.notify();
                }),
            ),
        );
        div()
            .id("quit-confirm-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .bg(rgba(0x090d16cc))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("quit-confirm-card")
                    .w(px(540.0))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(BG_PANEL))
                    .border_1()
                    .border_color(rgb(ACCENT_AMBER))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(plan.title),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .children(message_lines.into_iter().map(|line| div().child(line))),
                    )
                    .child(actions),
            )
    }

    fn render_consent_modal(
        &self,
        prompt: &ConsentPromptState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("consent-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x090d16cc))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .id("consent-modal-card")
                    .w(px(380.0))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(BG_PANEL))
                    .border_1()
                    .border_color(rgb(ACCENT_RED))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(prompt.title.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(prompt.message.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                pill_button(
                                    "consent-cancel-btn",
                                    prompt.cancel_label.clone(),
                                    false,
                                )
                                .debug_selector(|| "consent-cancel-btn".to_string())
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.cancel_consent_prompt();
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                pill_button_danger(
                                    "consent-confirm-btn",
                                    prompt.confirm_label.clone(),
                                )
                                .debug_selector(|| "consent-confirm-btn".to_string())
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.confirm_consent_prompt();
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            )
    }
}

/// 16 ms tick の `animation_frame` に応じて回転するローディングスピナーを描画する。
fn render_loading_spinner(frame: u64, size_px: f32) -> impl IntoElement {
    div().size(px(size_px)).child(
        canvas(
            move |_, _, _| {},
            move |bounds, _, window, _| {
                let w: f32 = bounds.size.width.into();
                let h: f32 = bounds.size.height.into();
                let r = (w.min(h) * 0.5 - 1.5).max(2.0);
                let cx_pos: f32 = bounds.origin.x.into();
                let cy_pos: f32 = bounds.origin.y.into();
                let center_x = cx_pos + w * 0.5;
                let center_y = cy_pos + h * 0.5;

                let base_angle = (frame % 36) as f32 * (std::f32::consts::TAU / 36.0);
                const SEGMENTS: usize = 8;
                let sweep = std::f32::consts::TAU * 0.65;
                let mut pb = gpui::PathBuilder::stroke(px(1.75));
                for i in 0..=SEGMENTS {
                    let angle = base_angle + sweep * (i as f32 / SEGMENTS as f32);
                    let p = point(
                        px(center_x + r * angle.cos()),
                        px(center_y + r * angle.sin()),
                    );
                    if i == 0 {
                        pb.move_to(p);
                    } else {
                        pb.line_to(p);
                    }
                }
                if let Ok(path) = pb.build() {
                    window.paint_path(path, rgb(ACCENT_BLUE));
                }
            },
        )
        .size_full(),
    )
}

pub(crate) fn empty_state_card(title: &str, description: &str) -> gpui::Div {
    div()
        .p_3()
        .rounded_sm()
        .bg(rgb(BG_CARD))
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(rgb(TEXT_PRIMARY))
                .child(title.to_string()),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child(description.to_string()),
        )
}

/// Interpolates the VOX Monogram linear gradient (`#F472B6` -> `#818CF8` -> `#38BDF8`)
/// along the SVG gradient vector `(12, 16) -> (52, 48)` in 64x64 viewBox space.
fn vox_monogram_color_at(x: f32, y: f32) -> u32 {
    const X1: f32 = 12.0;
    const Y1: f32 = 16.0;
    const DX: f32 = 40.0;
    const DY: f32 = 32.0;
    const LEN_SQ: f32 = DX * DX + DY * DY;

    let t = (((x - X1) * DX + (y - Y1) * DY) / LEN_SQ).clamp(0.0, 1.0);
    let (c0, c1, local_t) = if t <= 0.5 {
        ((0xF4, 0x72, 0xB6), (0x81, 0x8C, 0xF8), t * 2.0)
    } else {
        ((0x81, 0x8C, 0xF8), (0x38, 0xBD, 0xF8), (t - 0.5) * 2.0)
    };
    let lerp = |a: u8, b: u8| -> u32 {
        (f32::from(a) + (f32::from(b) - f32::from(a)) * local_t).round() as u32
    };
    (lerp(c0.0, c1.0) << 16) | (lerp(c0.1, c1.1) << 8) | lerp(c0.2, c1.2)
}

/// Renders the `assets/icon.svg` VOX Monogram mark using `gpui::canvas` for both Native and WASM.
fn render_vox_monogram_icon(size_px: f32) -> impl IntoElement {
    div()
        .size(px(size_px))
        .flex_shrink_0()
        .rounded(px(size_px * 14.0 / 64.0))
        .bg(rgb(0x090D16))
        .overflow_hidden()
        .child(
            canvas(
                move |_, _, _| {},
                move |bounds, _, window, _| {
                    let w: f32 = bounds.size.width.into();
                    let h: f32 = bounds.size.height.into();
                    let scale = w.min(h) / 64.0;
                    let stroke_w = (4.5 * scale).max(1.25);

                    const SEGMENTS: [((f32, f32), (f32, f32)); 4] = [
                        ((14.0, 18.0), (24.0, 46.0)),
                        ((24.0, 46.0), (34.0, 18.0)),
                        ((34.0, 18.0), (50.0, 46.0)),
                        ((50.0, 18.0), (34.0, 46.0)),
                    ];
                    const STEPS: usize = 6;

                    for ((x0, y0), (x1, y1)) in SEGMENTS {
                        for step in 0..STEPS {
                            let t0 = step as f32 / STEPS as f32;
                            let t1 = (step + 1) as f32 / STEPS as f32;
                            let sx0 = x0 + (x1 - x0) * t0;
                            let sy0 = y0 + (y1 - y0) * t0;
                            let sx1 = x0 + (x1 - x0) * t1;
                            let sy1 = y0 + (y1 - y0) * t1;
                            let color = vox_monogram_color_at((sx0 + sx1) * 0.5, (sy0 + sy1) * 0.5);

                            let mut pb = gpui::PathBuilder::stroke(px(stroke_w));
                            pb.move_to(bounds.origin + point(px(sx0 * scale), px(sy0 * scale)));
                            pb.line_to(bounds.origin + point(px(sx1 * scale), px(sy1 * scale)));
                            if let Ok(path) = pb.build() {
                                window.paint_path(path, rgb(color));
                            }
                        }
                    }
                },
            )
            .size_full(),
        )
}

/// Applies disabled pointer feedback (`cursor_default` + `opacity(0.5)`) without hover/active styles (ADR 0179).
pub(crate) fn apply_disabled_feedback(el: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    el.cursor_default().opacity(0.5)
}

/// Applies standardized pointer, hover, and active visual feedback once per element (ADR 0179).
pub(crate) fn apply_interactive_feedback(
    el: gpui::Stateful<gpui::Div>,
    palette: ControlVisualPalette,
) -> gpui::Stateful<gpui::Div> {
    if palette.is_disabled {
        return apply_disabled_feedback(el);
    }
    el.cursor_pointer()
        .hover(move |s| {
            let s = s
                .bg(rgb(palette.hover.bg_color))
                .text_color(rgb(palette.hover.text_color));
            match palette.hover.border_color {
                Some(border_color) => s.border_color(rgb(border_color)),
                None => s,
            }
        })
        .active(move |s| {
            let s = s
                .bg(rgb(palette.active.bg_color))
                .text_color(rgb(palette.active.text_color));
            match palette.active.border_color {
                Some(border_color) => s.border_color(rgb(border_color)),
                None => s,
            }
        })
}

fn pill_button_shell_scaled(
    id: impl Into<SharedString>,
    border_color: u32,
    bg_color: u32,
    text_color: u32,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let m = scaled_button_metrics(InteractiveButtonKind::PillButton, scale);
    div()
        .id(id.into())
        .min_w(px(m.min_width_px))
        .min_h(px(m.min_height_px))
        .px(px(m.pad_x_px))
        .py(px(m.pad_y_px))
        .rounded_sm()
        .border_1()
        .border_color(rgb(border_color))
        .bg(rgb(bg_color))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(m.gap_px))
        .text_size(px(m.font_size_px))
        .text_color(rgb(text_color))
}

fn pill_button_container_scaled(
    id: impl Into<SharedString>,
    palette: ControlVisualPalette,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let el = pill_button_shell_scaled(
        id,
        palette.default.border_color.unwrap_or(BORDER_SUBTLE),
        palette.default.bg_color,
        palette.default.text_color,
        scale,
    );
    apply_interactive_feedback(el, palette)
}

fn pill_button_container(
    id: impl Into<SharedString>,
    palette: ControlVisualPalette,
) -> gpui::Stateful<gpui::Div> {
    pill_button_container_scaled(id, palette, 1.0)
}

pub fn pill_button_colors(active: bool) -> (u32, u32) {
    (
        if active { ACCENT_BLUE } else { BORDER_SUBTLE },
        if active { BG_SELECTED } else { BG_CARD },
    )
}

pub(crate) fn pill_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    pill_button_scaled(id, label, active, 1.0)
}

pub(crate) fn pill_button_scaled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let kind = if active {
        ControlVisualKind::Selected
    } else {
        ControlVisualKind::Secondary
    };
    pill_button_container_scaled(id, control_visual_palette(kind), scale).child(label.into())
}

pub(crate) fn pill_button_danger(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    pill_button_container(id, control_visual_palette(ControlVisualKind::Danger)).child(label.into())
}

pub(crate) fn pill_button_menu_item(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    pill_button_container(id, control_visual_palette(ControlVisualKind::MenuItem))
        .child(label.into())
}

pub(crate) fn pill_icon_button(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let kind = if active {
        ControlVisualKind::Selected
    } else {
        ControlVisualKind::Secondary
    };
    pill_button_container(id, control_visual_palette(kind))
        .px_2()
        .flex_shrink_0()
        .child(icon)
}

pub(crate) struct ZoomControlIds {
    pub zoom_out: &'static str,
    pub label: &'static str,
    pub zoom_in: &'static str,
    pub reset: &'static str,
}

pub(crate) fn render_zoom_controls(
    ids: ZoomControlIds,
    zoom: f32,
    cx: &mut Context<VoxidApp>,
    on_zoom_out: impl Fn(&mut VoxidApp, &mut Window, &mut Context<VoxidApp>) + 'static,
    on_zoom_in: impl Fn(&mut VoxidApp, &mut Window, &mut Context<VoxidApp>) + 'static,
    on_reset: impl Fn(&mut VoxidApp, &mut Window, &mut Context<VoxidApp>) + 'static,
) -> gpui::Div {
    div()
        .max_w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(
            pill_icon_button(
                ids.zoom_out,
                render_svg_icon(IconKind::ZoomOut, ICON_SIZE_MD_PX, TEXT_PRIMARY),
                false,
            )
            .flex_shrink_0()
            .cursor_pointer()
            .debug_selector(move || ids.zoom_out.to_string())
            .on_click(cx.listener(move |this, _, window, cx| {
                on_zoom_out(this, window, cx);
                cx.stop_propagation();
            })),
        )
        .child(
            div()
                .id(ids.label)
                .debug_selector(move || ids.label.to_string())
                .flex_shrink_0()
                .min_w(px(36.0))
                .font_family("Menlo")
                .text_xs()
                .text_center()
                .text_color(rgb(TEXT_MUTED))
                .child(format!("{:.0}%", zoom * 100.0)),
        )
        .child(
            pill_icon_button(
                ids.zoom_in,
                render_svg_icon(IconKind::ZoomIn, ICON_SIZE_MD_PX, TEXT_PRIMARY),
                false,
            )
            .flex_shrink_0()
            .cursor_pointer()
            .debug_selector(move || ids.zoom_in.to_string())
            .on_click(cx.listener(move |this, _, window, cx| {
                on_zoom_in(this, window, cx);
                cx.stop_propagation();
            })),
        )
        .child(
            pill_button(ids.reset, "100%", false)
                .flex_shrink_0()
                .cursor_pointer()
                .debug_selector(move || ids.reset.to_string())
                .on_click(cx.listener(move |this, _, window, cx| {
                    on_reset(this, window, cx);
                    cx.stop_propagation();
                })),
        )
}

pub(crate) fn pill_button_with_icon(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let kind = if active {
        ControlVisualKind::Selected
    } else {
        ControlVisualKind::Secondary
    };
    pill_button_container(id, control_visual_palette(kind))
        .child(icon)
        .child(label.into())
}

pub(crate) fn pill_button_disabled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    apply_disabled_feedback(pill_button_shell_scaled(
        id,
        BORDER_SUBTLE,
        BG_CARD,
        TEXT_MUTED,
        1.0,
    ))
    .child(label.into())
}

pub(crate) fn small_icon_toggle(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let spec = button_target_spec(InteractiveButtonKind::SmallIconToggle);
    let palette = control_visual_palette(ControlVisualKind::SmallIconToggle { active });
    apply_interactive_feedback(
        div()
            .id(id.into())
            .min_w(px(spec.min_width_px))
            .min_h(px(spec.min_height_px))
            .flex_shrink_0()
            .px_1()
            .py(px(3.0))
            .rounded_sm()
            .border_1()
            .border_color(rgb(palette.default.border_color.unwrap_or(BORDER_SUBTLE)))
            .bg(rgb(palette.default.bg_color))
            .text_color(rgb(palette.default.text_color))
            .flex()
            .items_center()
            .justify_center(),
        palette,
    )
    .child(icon)
}

pub(crate) fn render_close_icon(color: u32) -> impl IntoElement {
    render_svg_icon(IconKind::Close, ICON_SIZE_XS_PX, color)
}

pub(crate) fn render_chevron_icon(collapsed: bool, color: u32) -> impl IntoElement {
    let kind = if collapsed {
        IconKind::ChevronRight
    } else {
        IconKind::ChevronDown
    };
    render_svg_icon(kind, ICON_SIZE_XS_PX, color)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnOffTogglePresentation {
    pub label: &'static str,
    pub active: bool,
    pub bg_color: u32,
    pub hover_bg_color: u32,
    pub border_color: u32,
    pub text_color: u32,
}

pub(crate) fn on_off_toggle_label(enabled: bool) -> &'static str {
    if enabled { "ON" } else { "OFF" }
}

pub(crate) fn on_off_toggle_presentation(enabled: bool) -> OnOffTogglePresentation {
    let palette = control_visual_palette(ControlVisualKind::SmallToggle { active: enabled });
    OnOffTogglePresentation {
        label: on_off_toggle_label(enabled),
        active: enabled,
        bg_color: palette.default.bg_color,
        hover_bg_color: palette.hover.bg_color,
        border_color: palette.default.border_color.unwrap_or(BORDER_SUBTLE),
        text_color: palette.default.text_color,
    }
}

pub(crate) fn on_off_toggle(
    id: impl Into<SharedString>,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    on_off_toggle_scaled(id, enabled, 1.0)
}

pub(crate) fn on_off_toggle_scaled(
    id: impl Into<SharedString>,
    enabled: bool,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let dbg_id = id.to_string();
    small_toggle_scaled(id, on_off_toggle_label(enabled), enabled, scale)
        .debug_selector(move || dbg_id.clone())
}

fn small_toggle_container_scaled(
    id: impl Into<SharedString>,
    active: bool,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let m = scaled_button_metrics(InteractiveButtonKind::SmallToggle, scale);
    let pres = on_off_toggle_presentation(active);
    let mut palette = control_visual_palette(ControlVisualKind::SmallToggle { active });
    palette.default.bg_color = pres.bg_color;
    palette.default.border_color = Some(pres.border_color);
    palette.default.text_color = pres.text_color;
    palette.hover.bg_color = pres.hover_bg_color;
    apply_interactive_feedback(
        div()
            .id(id.into())
            .min_w(px(m.min_width_px))
            .min_h(px(m.min_height_px))
            .px(px(m.pad_x_px))
            .py(px(m.pad_y_px))
            .rounded_sm()
            .border_1()
            .border_color(rgb(pres.border_color))
            .bg(rgb(pres.bg_color))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(m.gap_px))
            .text_size(px(m.font_size_px))
            .text_color(rgb(pres.text_color)),
        palette,
    )
}

fn small_toggle_container(id: impl Into<SharedString>, active: bool) -> gpui::Stateful<gpui::Div> {
    small_toggle_container_scaled(id, active, 1.0)
}

pub(crate) fn small_toggle(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    small_toggle_scaled(id, label, active, 1.0)
}

pub(crate) fn small_toggle_scaled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    small_toggle_container_scaled(id, active, scale).child(label.into())
}

pub(crate) fn small_toggle_with_icon(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    small_toggle_container(id, active)
        .child(icon)
        .child(label.into())
}

pub(crate) fn small_toggle_disabled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    apply_disabled_feedback(
        div()
            .id(id.into())
            .px(px(5.0))
            .py(px(1.0))
            .rounded_sm()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_CARD))
            .text_xs()
            .text_color(rgb(TEXT_MUTED)),
    )
    .child(label.into())
}

#[cfg(not(target_family = "wasm"))]
fn format_import_skip_summary(report: &voxid::fs::AssetImportReport) -> Option<String> {
    if report.skipped.is_empty() {
        return None;
    }
    let details: Vec<String> = report
        .skipped
        .iter()
        .take(3)
        .map(|item| {
            let name = item
                .source_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| item.source_path.display().to_string());
            let reason = match &item.reason {
                voxid::fs::AssetImportSkipReason::NotFound => "not found",
                voxid::fs::AssetImportSkipReason::IsDirectory => "directory",
                voxid::fs::AssetImportSkipReason::UnsupportedExtension => {
                    "unsupported audio format"
                }
                voxid::fs::AssetImportSkipReason::InvalidFileName => "invalid filename",
                voxid::fs::AssetImportSkipReason::CopyFailed(msg) => msg.as_str(),
            };
            format!("{name} ({reason})")
        })
        .collect();
    let extra = report.skipped.len().saturating_sub(3);
    if extra > 0 {
        Some(format!(
            "Skipped {} item(s): {}, +{extra} more",
            report.skipped.len(),
            details.join(", ")
        ))
    } else {
        Some(format!(
            "Skipped {} item(s): {}",
            report.skipped.len(),
            details.join(", ")
        ))
    }
}

fn gain_bar_ratio(gain_db: f32) -> f32 {
    if !gain_db.is_finite() {
        return gain_bar_ratio(0.0);
    }
    let span = MAX_GAIN_DB - MIN_GAIN_DB;
    ((gain_db - MIN_GAIN_DB) / span).clamp(0.0, 1.0)
}

fn gain_db_from_bar_x(x_rel: f32, width: f32) -> f32 {
    if !width.is_finite() || width <= 1.0 || !x_rel.is_finite() {
        return 0.0;
    }
    let ratio = (x_rel / width).clamp(0.0, 1.0);
    let raw = MIN_GAIN_DB + ratio * (MAX_GAIN_DB - MIN_GAIN_DB);
    if raw.abs() <= 1.5 {
        return 0.0;
    }
    // Round to 0.5 dB steps for clean, predictable adjustment.
    let snapped = ((raw * 2.0).round() * 0.5).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
    if snapped == 0.0 { 0.0 } else { snapped }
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

/// 波形振幅を知覚スケール (`sign * |v|^0.55`) へ写像し、-20..-6 dBFS 帯の視認性を高める。
#[must_use]
pub fn shape_waveform_sample(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    let clamped = v.clamp(-1.0, 1.0);
    clamped.signum() * clamped.abs().powf(0.55)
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

/// Returns `true` when the EQ curve canvas maps vertical drag/handle position to `q` instead of `gain_db` (ADR 0057).
#[must_use]
pub const fn eq_band_uses_q_vertical_axis(filter_type: EqFilterType) -> bool {
    matches!(filter_type, EqFilterType::HighPass | EqFilterType::LowPass)
}

/// Maps normalized canvas coordinates `(tx, ty)` in `0.0..=1.0` to `(freq_hz, gain_db, q)` (ADR 0057).
#[must_use]
pub fn eq_curve_drag_params_from_norm(
    filter_type: EqFilterType,
    tx: f32,
    ty: f32,
    current_gain_db: f32,
    current_q: f32,
) -> (f32, f32, f32) {
    let tx = tx.clamp(0.0, 1.0);
    let ty = ty.clamp(0.0, 1.0);
    let freq_hz = eq_norm_x_to_freq(tx);
    if eq_band_uses_q_vertical_axis(filter_type) {
        let min_q_log = EQ_MIN_Q.ln();
        let max_q_log = EQ_MAX_Q.ln();
        let q = (max_q_log - ty * (max_q_log - min_q_log))
            .exp()
            .clamp(EQ_MIN_Q, EQ_MAX_Q);
        (freq_hz, current_gain_db, q)
    } else {
        let gain_db = (EQ_MAX_GAIN_DB - ty * (EQ_MAX_GAIN_DB - EQ_MIN_GAIN_DB))
            .clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
        (freq_hz, gain_db, current_q)
    }
}

/// Computes normalized `(tx, ty)` handle coordinates in `0.0..=1.0` for an EQ band (ADR 0057).
#[must_use]
pub fn eq_band_handle_norm_pos(band: EqBandConfig) -> (f32, f32) {
    let b = band.clamped();
    let tx = eq_freq_to_norm_x(b.freq_hz);
    let ty = if eq_band_uses_q_vertical_axis(b.filter_type) {
        let min_q_log = EQ_MIN_Q.ln();
        let max_q_log = EQ_MAX_Q.ln();
        ((max_q_log - b.q.ln()) / (max_q_log - min_q_log)).clamp(0.0, 1.0)
    } else {
        ((EQ_MAX_GAIN_DB - b.gain_db) / (EQ_MAX_GAIN_DB - EQ_MIN_GAIN_DB)).clamp(0.0, 1.0)
    };
    (tx, ty)
}

/// Parses a user-entered EQ frequency string (e.g. `"200"` or `"120.5"`) into a clamped Hz value (ADR 0057).
#[must_use]
pub fn parse_eq_freq_input(text: &str) -> Option<f32> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let val: f32 = trimmed.parse().ok()?;
    if !val.is_finite() {
        return None;
    }
    Some(val.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ))
}

fn paint_eq_curve_canvas(
    bounds: Bounds<Pixels>,
    eq: &ParametricEqConfig,
    sample_rate_hz: f32,
    selected_band: usize,
    cache: &mut EqCurveCache,
    window: &mut Window,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if w <= 2.0 || h <= 2.0 {
        return;
    }
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let mid_y = y0 + h * 0.5;
    let db_to_y = |db: f32| -> f32 {
        let clamped = db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
        let norm = (EQ_MAX_GAIN_DB - clamped) / (EQ_MAX_GAIN_DB - EQ_MIN_GAIN_DB);
        y0 + norm * h
    };

    // Horizontal dB grid lines (+12, 0, -12 dB)
    for db in [12.0_f32, 0.0, -12.0] {
        let gy = db_to_y(db);
        let color = if db == 0.0 { BORDER_SUBTLE } else { 0x202530 };
        window.paint_quad(quad(
            Bounds {
                origin: point(px(x0), px(gy)),
                size: size(px(w), px(1.0)),
            },
            gpui::Corners::default(),
            rgb(color),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
    }

    // Vertical logarithmic frequency grid lines (internal 1-2-5 ticks, excluding 20 Hz and 20 kHz edges)
    for tick in EQ_FREQ_AXIS_TICKS
        .iter()
        .filter(|t| t.align == EqAxisLabelAlign::Center)
    {
        let gx = x0 + eq_freq_to_norm_x(tick.freq_hz) * w;
        let color = if tick.is_major {
            BORDER_SUBTLE
        } else {
            0x202530
        };
        window.paint_quad(quad(
            Bounds {
                origin: point(px(gx), px(y0)),
                size: size(px(1.0), px(h)),
            },
            gpui::Corners::default(),
            rgb(color),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
    }

    // Sample combined EQ magnitude response via cache and paint columns via paint_quad (ADR 0181).
    let samples = cache.get_or_compute(eq, sample_rate_hz, w);
    let count = samples.len();
    let col_w = (w / count as f32).max(1.0);
    let curve_color = if eq.bypass { 0x64748b } else { 0x38bdf8 };
    let fill_color = if eq.bypass { 0x64748b18 } else { 0x38bdf828 };

    for (i, sample) in samples.iter().enumerate() {
        let cx = x0 + i as f32 * col_w;
        let cy = db_to_y(sample.gain_db);
        let (fill_top, fill_h) = if cy <= mid_y {
            (cy, (mid_y - cy).max(1.0))
        } else {
            (mid_y, (cy - mid_y).max(1.0))
        };
        window.paint_quad(quad(
            Bounds {
                origin: point(px(cx), px(fill_top)),
                size: size(px(col_w), px(fill_h)),
            },
            gpui::Corners::default(),
            rgba(fill_color),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
        window.paint_quad(quad(
            Bounds {
                origin: point(px(cx), px((cy - 1.0).clamp(y0, y0 + h - 2.0))),
                size: size(px(col_w), px(2.0)),
            },
            gpui::Corners::default(),
            rgb(curve_color),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
    }

    // Paint band handles as small quads
    for (idx, band) in eq.bands.iter().take(MAX_EQ_BANDS).enumerate() {
        if !band.enabled {
            continue;
        }
        let (ntx, nty) = eq_band_handle_norm_pos(*band);
        let hx = (x0 + ntx * w - 4.0).clamp(x0, x0 + w - 8.0);
        let hy = (y0 + nty * h - 4.0).clamp(y0, y0 + h - 8.0);
        let handle_color = if idx == selected_band {
            0xf59e0b
        } else {
            0xe2e8f0
        };
        window.paint_quad(quad(
            Bounds {
                origin: point(px(hx), px(hy)),
                size: size(px(8.0), px(8.0)),
            },
            gpui::Corners::all(px(4.0)),
            rgb(handle_color),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
    }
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

#[allow(clippy::too_many_arguments)]
fn paint_waveform_canvas(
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
            rgba((WAVE_PEAK_L << 8) | 0x70),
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
            rgba((WAVE_PEAK_R << 8) | 0x70),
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

fn paint_meter_bar_segments(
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

fn paint_peak_hold_tick(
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

fn render_vertical_stereo_meters(levels: TrackMeterLevels) -> impl IntoElement {
    div()
        .w(px(108.0))
        .h_full()
        .flex_shrink_0()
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
                        .w(px(22.0))
                        .h_full()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .items_end()
                        .text_size(px(8.0))
                        .line_height(px(8.0))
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
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .pr(px(24.0))
                .text_size(px(9.0))
                .line_height(px(10.0))
                .text_color(rgb(TEXT_MUTED))
                .child("In")
                .child("Out"),
        )
}

/// Resolves the active `VoiceConversion` node in `graph` for the right-pane panel.
///
/// Prefers `graph_selection` when it points to an existing `VoiceConversion` node;
/// otherwise returns the first `VoiceConversion` node in `pipeline_order` (falling
/// back to `graph.nodes` order). Returns `None` when no `VoiceConversion` node exists.
#[must_use]
pub fn resolve_active_voice_conversion_node<'a>(
    graph: &'a voxid::config::AudioGraphConfig,
    graph_selection: Option<&GraphSelectionTarget>,
    pipeline_order: &[String],
) -> Option<&'a voxid::config::GraphNodeConfig> {
    if let Some(GraphSelectionTarget::GraphNode(selected_id)) = graph_selection
        && let Some(node) = graph
            .nodes
            .iter()
            .find(|n| n.id == *selected_id && n.kind == GraphNodeKind::VoiceConversion)
    {
        return Some(node);
    }

    for stage_id in pipeline_order {
        if let Some(node) = graph
            .nodes
            .iter()
            .find(|n| n.id == *stage_id && n.kind == GraphNodeKind::VoiceConversion)
        {
            return Some(node);
        }
    }

    graph
        .nodes
        .iter()
        .find(|n| n.kind == GraphNodeKind::VoiceConversion)
}

/// Returns whether `keystroke` matches the OS-standard settings shortcut
/// (`Cmd+,` on macOS, `Ctrl+,` on other platforms).
#[must_use]
pub fn is_settings_shortcut(keystroke: &gpui::Keystroke) -> bool {
    if keystroke.key.as_str() != "," {
        return false;
    }
    let modifiers = &keystroke.modifiers;
    #[cfg(target_os = "macos")]
    {
        modifiers.platform && !modifiers.control && !modifiers.alt && !modifiers.shift
    }
    #[cfg(not(target_os = "macos"))]
    {
        modifiers.control && !modifiers.platform && !modifiers.alt && !modifiers.shift
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const TRUSTED_ZENITY_PATHS: &[&str] = &["/usr/bin/zenity", "/bin/zenity", "/usr/local/bin/zenity"];

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn resolve_trusted_binary_path<'a>(candidates: &[&'a str]) -> Option<&'a str> {
    candidates
        .iter()
        .copied()
        .find(|candidate| std::path::Path::new(candidate).is_file())
}

#[cfg(not(target_family = "wasm"))]
fn pick_directory_via_system_dialog(macos_prompt: &str) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "POSIX path of (choose folder with prompt \"{}\")",
            voxid::driver::inspect::applescript_escape(macos_prompt)
        );
        let output = std::process::Command::new("/usr/bin/osascript")
            .args(["-e", &script])
            .output()
            .ok()?;
        if output.status.success() {
            let trimmed = String::from_utf8_lossy(&output.stdout).trim().to_string();
            return (!trimmed.is_empty()).then_some(trimmed);
        }
        None
    }
    #[cfg(target_os = "linux")]
    {
        let _ = macos_prompt;
        let zenity_bin = resolve_trusted_binary_path(TRUSTED_ZENITY_PATHS)?;
        let output = std::process::Command::new(zenity_bin)
            .args(["--file-selection", "--directory"])
            .output()
            .ok()?;
        if output.status.success() {
            let trimmed = String::from_utf8_lossy(&output.stdout).trim().to_string();
            return (!trimmed.is_empty()).then_some(trimmed);
        }
        None
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = macos_prompt;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BG_CARD, BG_PANEL, BG_WINDOW, InteractiveButtonKind, PRIMARY_ACTION_MIN_HEIGHT_PX,
        SE_SEARCH_BOX_MIN_WIDTH_PX, TEXT_MUTED, TRUSTED_ZENITY_PATHS, WCAG_AA_MIN_CONTRAST_RATIO,
        WCAG_TARGET_MIN_PX, button_target_spec, gain_bar_ratio, gain_db_from_bar_x,
        is_settings_shortcut, plan_se_header_layout, resolve_trusted_binary_path,
        vox_monogram_color_at, wcag_contrast_ratio,
    };
    use voxid::ui_state::{MAX_GAIN_DB, MIN_GAIN_DB};

    #[test]
    fn adr0056_a1_interactive_button_specs_meet_wcag_minimum_sizes() {
        for kind in [
            InteractiveButtonKind::SmallToggle,
            InteractiveButtonKind::SmallIconToggle,
            InteractiveButtonKind::PillButton,
            InteractiveButtonKind::SePadButton,
            InteractiveButtonKind::NodeCardToggle,
        ] {
            let spec = button_target_spec(kind);
            assert!(spec.min_width_px >= WCAG_TARGET_MIN_PX);
            assert!(spec.min_height_px >= WCAG_TARGET_MIN_PX);
        }
        assert!(button_target_spec(InteractiveButtonKind::SmallIconToggle).flex_shrink_zero);
        assert!(
            button_target_spec(InteractiveButtonKind::PillButton).min_height_px
                >= PRIMARY_ACTION_MIN_HEIGHT_PX
        );
    }

    #[test]
    fn adr0056_a2_text_muted_contrast_exceeds_wcag_aa_on_all_backgrounds() {
        for bg in [BG_WINDOW, BG_PANEL, BG_CARD] {
            assert!(wcag_contrast_ratio(TEXT_MUTED, bg) >= WCAG_AA_MIN_CONTRAST_RATIO);
        }
    }

    #[test]
    fn adr0056_i2_se_header_plan_preserves_search_box_width_across_widths() {
        let std_plan = plan_se_header_layout(1280.0, 1, true);
        assert!(!std_plan.splits_into_two_rows);
        assert!(std_plan.se_search_box_min_width_px >= SE_SEARCH_BOX_MIN_WIDTH_PX);
        assert!(std_plan.search_box_rendered_width_px >= 160.0);

        let narrow_plan = plan_se_header_layout(760.0, 2, true);
        assert!(narrow_plan.splits_into_two_rows);
        assert!(narrow_plan.se_search_box_flex_shrink_zero);
        assert!(narrow_plan.search_box_rendered_width_px >= 160.0);
    }

    #[test]
    fn vox_monogram_gradient_endpoints_match_svg() {
        assert_eq!(vox_monogram_color_at(12.0, 16.0), 0xF472B6);
        assert_eq!(vox_monogram_color_at(32.0, 32.0), 0x818CF8);
        assert_eq!(vox_monogram_color_at(52.0, 48.0), 0x38BDF8);
    }

    #[test]
    fn gain_bar_mapping_roundtrips_endpoints_and_unity() {
        assert!((gain_bar_ratio(MIN_GAIN_DB) - 0.0).abs() < 1e-6);
        assert!((gain_bar_ratio(MAX_GAIN_DB) - 1.0).abs() < 1e-6);
        assert!((gain_db_from_bar_x(0.0, 120.0) - MIN_GAIN_DB).abs() < 1e-5);
        assert!((gain_db_from_bar_x(120.0, 120.0) - MAX_GAIN_DB).abs() < 1e-5);
        let unity_x = gain_bar_ratio(0.0) * 120.0;
        assert_eq!(gain_db_from_bar_x(unity_x, 120.0), 0.0);
        // Near unity (+/-1.5 dB) snaps cleanly to 0.0 dB without -0.0 sign bit.
        let near_unity_x = gain_bar_ratio(-1.0) * 120.0;
        let snapped = gain_db_from_bar_x(near_unity_x, 120.0);
        assert_eq!(snapped, 0.0);
        assert!(!snapped.is_sign_negative());
    }

    #[test]
    fn adr0052_i1_settings_shortcut_matches_os_modifier_only() {
        let mut primary = gpui::Modifiers::default();
        #[cfg(target_os = "macos")]
        {
            primary.platform = true;
        }
        #[cfg(not(target_os = "macos"))]
        {
            primary.control = true;
        }

        assert!(is_settings_shortcut(&gpui::Keystroke {
            modifiers: primary,
            key: ",".to_string(),
            key_char: Some(",".to_string()),
        }));
        assert!(!is_settings_shortcut(&gpui::Keystroke {
            modifiers: gpui::Modifiers::default(),
            key: ",".to_string(),
            key_char: Some(",".to_string()),
        }));
        let mut with_shift = primary;
        with_shift.shift = true;
        assert!(!is_settings_shortcut(&gpui::Keystroke {
            modifiers: with_shift,
            key: ",".to_string(),
            key_char: Some(",".to_string()),
        }));
        let mut with_alt = primary;
        with_alt.alt = true;
        assert!(!is_settings_shortcut(&gpui::Keystroke {
            modifiers: with_alt,
            key: ",".to_string(),
            key_char: Some(",".to_string()),
        }));
        assert!(!is_settings_shortcut(&gpui::Keystroke {
            modifiers: primary,
            key: ".".to_string(),
            key_char: Some(".".to_string()),
        }));
    }

    #[test]
    fn adr0068_i1_a1_log_freq_mapping_roundtrip_and_clamping() {
        use super::{
            eq_band_handle_norm_pos, eq_curve_drag_params_from_norm, eq_freq_to_norm_x,
            eq_norm_x_to_freq,
        };
        use voxid::config::{EQ_MAX_FREQ_HZ, EQ_MIN_FREQ_HZ, EqBandConfig, EqFilterType};

        // Endpoints and geometric midpoints: 20 -> 0.0, 200 -> 1/3, 2000 -> 2/3, 20000 -> 1.0
        assert!((eq_freq_to_norm_x(20.0) - 0.0).abs() < 1e-6);
        assert!((eq_freq_to_norm_x(200.0) - (1.0 / 3.0)).abs() < 1e-5);
        assert!((eq_freq_to_norm_x(2000.0) - (2.0 / 3.0)).abs() < 1e-5);
        assert!((eq_freq_to_norm_x(20_000.0) - 1.0).abs() < 1e-6);

        // Out-of-range and non-finite clamping
        assert_eq!(eq_freq_to_norm_x(1.0), 0.0);
        assert_eq!(eq_freq_to_norm_x(-100.0), 0.0);
        assert_eq!(eq_freq_to_norm_x(100_000.0), 1.0);
        assert_eq!(eq_freq_to_norm_x(f32::NAN), 0.0);
        assert_eq!(eq_freq_to_norm_x(f32::INFINITY), 0.0);
        assert_eq!(eq_freq_to_norm_x(f32::NEG_INFINITY), 0.0);

        assert_eq!(eq_norm_x_to_freq(-0.5), EQ_MIN_FREQ_HZ);
        assert_eq!(eq_norm_x_to_freq(1.5), EQ_MAX_FREQ_HZ);
        assert_eq!(eq_norm_x_to_freq(f32::NAN), EQ_MIN_FREQ_HZ);
        assert_eq!(eq_norm_x_to_freq(f32::INFINITY), EQ_MIN_FREQ_HZ);
        assert_eq!(eq_norm_x_to_freq(f32::NEG_INFINITY), EQ_MIN_FREQ_HZ);

        // Roundtrip consistency and strict monotonicity
        let mut prev_t = -1.0_f32;
        for &f in &[
            20.0_f32, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0, 20_000.0,
        ] {
            let t = eq_freq_to_norm_x(f);
            assert!(
                t > prev_t,
                "eq_freq_to_norm_x must be strictly increasing at {f}"
            );
            prev_t = t;
            let back = eq_norm_x_to_freq(t);
            assert!(
                (back - f).abs() / f < 1e-5,
                "roundtrip mismatch at {f}: got {back}"
            );
        }

        // Consistency with eq_band_handle_norm_pos, eq_curve_drag_params_from_norm, and sample_eq_curve_columns
        use super::{EqCurveSample, MAX_EQ_CURVE_COLUMNS, sample_eq_curve_columns};
        use voxid::config::ParametricEqConfig;

        let band = EqBandConfig {
            enabled: true,
            filter_type: EqFilterType::Peaking,
            freq_hz: 1000.0,
            gain_db: 3.0,
            q: 1.4,
            ..EqBandConfig::default()
        };
        let (hx, hy) = eq_band_handle_norm_pos(band);
        assert!((hx - eq_freq_to_norm_x(1000.0)).abs() < 1e-6);
        let (drag_f, _, _) =
            eq_curve_drag_params_from_norm(EqFilterType::Peaking, hx, hy, band.gain_db, band.q);
        assert!((drag_f - 1000.0).abs() < 0.05);

        let mut cols = [EqCurveSample::default(); MAX_EQ_CURVE_COLUMNS];
        let count =
            sample_eq_curve_columns(&ParametricEqConfig::default(), 48_000.0, 200.0, &mut cols);
        assert!(count > 1);
        for (i, sample) in cols.iter().take(count).enumerate() {
            let expected_t = i as f32 / (count - 1) as f32;
            assert!((eq_freq_to_norm_x(sample.freq_hz) - expected_t).abs() < 1e-5);
        }
    }

    #[test]
    fn adr0068_i2_a2_freq_axis_labels_thinning_and_edge_clamping() {
        use super::{
            EQ_AXIS_LABEL_MIN_GAP_PX, EQ_FREQ_AXIS_TICKS, EqAxisLabelAlign,
            plan_eq_freq_axis_labels,
        };

        // Zero, negative, NaN -> empty
        for bad_w in [0.0_f32, -50.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(
                plan_eq_freq_axis_labels(bad_w).is_empty(),
                "expected empty placements for width {bad_w}"
            );
        }

        // 10.0 px (< 14.0 px for "20") -> empty
        assert!(plan_eq_freq_axis_labels(10.0).is_empty());

        // 36.0 px (< 14.0 + 8.0 + 21.0 = 43.0 px) -> only "20"
        let only_20 = plan_eq_freq_axis_labels(36.0);
        assert_eq!(only_20.len(), 1);
        assert_eq!(only_20[0].label, "20");
        assert_eq!(only_20[0].align, EqAxisLabelAlign::Left);

        // Narrow width 160.0 px -> priority ticks, non-overlapping with >= 8 px gap
        let narrow = plan_eq_freq_axis_labels(160.0);
        assert!(narrow.len() >= 2 && narrow.len() < EQ_FREQ_AXIS_TICKS.len());
        assert_eq!(narrow.first().unwrap().label, "20");
        assert_eq!(narrow.last().unwrap().label, "20k");

        // Normal & wide widths: invariants across all tested widths
        for &w in &[160.0_f32, 320.0, 480.0, 640.0, 1200.0] {
            let placed = plan_eq_freq_axis_labels(w);
            assert!(!placed.is_empty(), "width {w} should place labels");
            assert_eq!(placed.first().unwrap().align, EqAxisLabelAlign::Left);
            assert_eq!(placed.last().unwrap().align, EqAxisLabelAlign::Right);
            for item in &placed {
                assert!(
                    item.left_px >= 0.0 && item.right_px <= w,
                    "label {} out of bounds [0, {w}]: [{}, {}]",
                    item.label,
                    item.left_px,
                    item.right_px
                );
            }
            for pair in placed.windows(2) {
                assert!(
                    pair[0].freq_hz < pair[1].freq_hz,
                    "labels not sorted by freq_hz at width {w}"
                );
                assert!(
                    pair[0].right_px + EQ_AXIS_LABEL_MIN_GAP_PX <= pair[1].left_px,
                    "gap violation between {} and {} at width {w}: {} + {} > {}",
                    pair[0].label,
                    pair[1].label,
                    pair[0].right_px,
                    EQ_AXIS_LABEL_MIN_GAP_PX,
                    pair[1].left_px
                );
            }
        }

        // 640.0 px and 1200.0 px should display all 10 ticks
        let wide_640 = plan_eq_freq_axis_labels(640.0);
        assert_eq!(wide_640.len(), EQ_FREQ_AXIS_TICKS.len());
        let wide_1200 = plan_eq_freq_axis_labels(1200.0);
        assert_eq!(wide_1200.len(), EQ_FREQ_AXIS_TICKS.len());
    }

    #[test]
    fn adr0071_i4_waveform_toolbar_layout_wraps_without_clipping() {
        use super::{WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX, plan_waveform_toolbar_layout};

        for width in [360.0_f32, 539.0, f32::NAN] {
            let plan = plan_waveform_toolbar_layout(width);
            assert!(plan.wraps);
            assert!(
                plan.wraps_onto_multiple_rows,
                "width {width} should wrap onto multiple rows"
            );
            assert!(plan.button_min_width_px >= WCAG_TARGET_MIN_PX);
            assert!(plan.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
            assert!(plan.buttons_flex_shrink_zero);
            assert_eq!(plan.clipped_button_count, 0);
        }

        for width in [WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX, 540.0_f32, 1280.0] {
            let plan = plan_waveform_toolbar_layout(width);
            assert!(plan.wraps);
            assert!(
                !plan.wraps_onto_multiple_rows,
                "width {width} should fit on a single row"
            );
            assert!(plan.button_min_width_px >= WCAG_TARGET_MIN_PX);
            assert!(plan.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
            assert!(plan.buttons_flex_shrink_zero);
            assert_eq!(plan.clipped_button_count, 0);
        }
    }

    #[test]
    fn adr0082_i3_a3_waveform_toolbar_with_buffer_and_top_bar_layout() {
        use super::{
            WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX,
            WAVEFORM_TOOLBAR_WITH_BUFFER_SINGLE_ROW_MIN_WIDTH_PX, plan_top_bar_layout,
            plan_waveform_toolbar_layout_with_buffer,
        };

        for width in [360.0_f32, 540.0, 759.0, f32::NAN] {
            let plan = plan_waveform_toolbar_layout_with_buffer(width, true);
            assert!(plan.wraps);
            assert!(
                plan.wraps_onto_multiple_rows,
                "with buffer presets, width {width} should wrap onto multiple rows"
            );
            assert!(plan.button_min_width_px >= WCAG_TARGET_MIN_PX);
            assert!(plan.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
            assert!(plan.buttons_flex_shrink_zero);
            assert_eq!(plan.clipped_button_count, 0);
        }

        for width in [
            WAVEFORM_TOOLBAR_WITH_BUFFER_SINGLE_ROW_MIN_WIDTH_PX,
            760.0_f32,
            1280.0,
        ] {
            let plan = plan_waveform_toolbar_layout_with_buffer(width, true);
            assert!(plan.wraps);
            assert!(
                !plan.wraps_onto_multiple_rows,
                "with buffer presets, width {width} should fit on a single row"
            );
            assert!(plan.button_min_width_px >= WCAG_TARGET_MIN_PX);
            assert!(plan.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
            assert!(plan.buttons_flex_shrink_zero);
            assert_eq!(plan.clipped_button_count, 0);
        }

        for width in [360.0_f32, 539.0, f32::NAN] {
            let plan = plan_waveform_toolbar_layout_with_buffer(width, false);
            assert!(plan.wraps_onto_multiple_rows);
            assert_eq!(plan.clipped_button_count, 0);
        }
        for width in [WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX, 1280.0] {
            let plan = plan_waveform_toolbar_layout_with_buffer(width, false);
            assert!(!plan.wraps_onto_multiple_rows);
            assert_eq!(plan.clipped_button_count, 0);
        }

        for width in [360.0_f32, 680.0, 1360.0, f32::NAN] {
            let top = plan_top_bar_layout(width);
            assert!(top.wraps);
            assert!(top.controls_justify_between);
            assert!(top.status_row_justify_start);
            assert!(top.toggle_right_pane_in_left_controls);
            assert!(!top.buffer_presets_in_top_bar);
            assert!(top.button_min_width_px >= WCAG_TARGET_MIN_PX);
            assert!(top.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
            assert!(top.buttons_flex_shrink_zero);
            assert_eq!(top.clipped_button_count, 0);
        }
    }

    #[test]
    fn adr0096_i3_a2_top_bar_layout_plan() {
        use super::plan_top_bar_layout;

        for width in [360.0_f32, 680.0, 1360.0, f32::NAN] {
            let top = plan_top_bar_layout(width);
            assert!(top.wraps);
            assert!(top.controls_justify_between);
            assert!(top.status_row_justify_start);
            assert!(top.toggle_right_pane_in_left_controls);
            assert!(!top.buffer_presets_in_top_bar);
            assert!(top.button_min_width_px >= WCAG_TARGET_MIN_PX);
            assert!(top.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
            assert!(top.buttons_flex_shrink_zero);
            assert_eq!(top.clipped_button_count, 0);
        }
    }

    #[test]
    fn adr0086_i1_a1_bottom_deck_layout_plan_two_columns_and_wrap() {
        use super::{
            DECK_COLUMN_GAP_PX, DECK_LEFT_COLUMN_WEIGHT, DECK_OUTER_PADDING_X_PX,
            DECK_RIGHT_COLUMN_WEIGHT, DECK_TWO_COLUMN_MIN_WIDTH_PX, plan_bottom_deck_layout,
        };

        let std_plan = plan_bottom_deck_layout(1280.0);
        assert!(std_plan.two_columns);
        assert!(!std_plan.scrolls_outer_cards);
        let expected_content_w = 1280.0 - 2.0 * DECK_OUTER_PADDING_X_PX - DECK_COLUMN_GAP_PX;
        let total_w = DECK_LEFT_COLUMN_WEIGHT + DECK_RIGHT_COLUMN_WEIGHT;
        assert!(
            (std_plan.left_card_width_px
                - expected_content_w * (DECK_LEFT_COLUMN_WEIGHT / total_w))
                .abs()
                < 0.01
        );
        assert!(
            (std_plan.right_card_width_px
                - expected_content_w * (DECK_RIGHT_COLUMN_WEIGHT / total_w))
                .abs()
                < 0.01
        );
        assert!(std_plan.left_card_width_px < std_plan.right_card_width_px);

        let boundary = plan_bottom_deck_layout(DECK_TWO_COLUMN_MIN_WIDTH_PX);
        assert!(boundary.two_columns);
        assert!(!boundary.scrolls_outer_cards);
        assert!(boundary.left_card_width_px > 0.0);
        assert!(boundary.right_card_width_px > boundary.left_card_width_px);

        for narrow_w in [919.0_f32, 760.0, 0.0, f32::NAN] {
            let wrap = plan_bottom_deck_layout(narrow_w);
            assert!(
                !wrap.two_columns,
                "width {narrow_w} must wrap into single column"
            );
            assert!(wrap.scrolls_outer_cards);
            assert_eq!(wrap.left_card_width_px, 0.0);
            assert_eq!(wrap.right_card_width_px, 0.0);
        }
    }

    #[test]
    fn adr0086_i2_a2_stream_deck_bridge_presentation_states() {
        use super::stream_deck_bridge_presentation;
        use std::net::{IpAddr, Ipv4Addr, SocketAddr};

        let bound = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 19840);
        let active = stream_deck_bridge_presentation(true, 19840, Some(bound));
        assert!(active.is_active);
        assert_eq!(active.badge_label, "Stream Deck Bridge: ON");
        assert_eq!(active.endpoint_label.as_deref(), Some("127.0.0.1:19840"));

        let inactive = stream_deck_bridge_presentation(true, 19845, None);
        assert!(!inactive.is_active);
        assert_eq!(inactive.badge_label, "Stream Deck Bridge: Inactive");
        assert_eq!(inactive.endpoint_label.as_deref(), Some("127.0.0.1:19845"));

        let disabled = stream_deck_bridge_presentation(false, 19840, None);
        assert!(!disabled.is_active);
        assert_eq!(disabled.badge_label, "Stream Deck Bridge: OFF");
        assert_eq!(disabled.endpoint_label, None);
    }

    #[test]
    fn adr0110_i1_i2_on_off_toggle_presentation_matches_enabled_state() {
        let on = super::on_off_toggle_presentation(true);
        assert_eq!(on.label, "ON");
        assert!(on.active);
        assert_eq!(on.bg_color, super::ACCENT_BLUE);
        assert_eq!(on.hover_bg_color, super::ACCENT_BLUE);
        assert_eq!(on.border_color, super::ACCENT_BLUE);
        assert_eq!(on.text_color, super::TEXT_ON_ACCENT);
        assert_eq!(super::on_off_toggle_label(true), "ON");

        let off = super::on_off_toggle_presentation(false);
        assert_eq!(off.label, "OFF");
        assert!(!off.active);
        assert_eq!(off.bg_color, 0x262c38);
        assert_eq!(off.hover_bg_color, 0x2d3544);
        assert_eq!(off.border_color, super::BORDER_SUBTLE);
        assert_eq!(off.text_color, super::TEXT_PRIMARY);
        assert_eq!(super::on_off_toggle_label(false), "OFF");
    }

    #[test]
    fn adr0110_i3_active_toggle_hover_preserves_accent_blue() {
        let on = super::on_off_toggle_presentation(true);
        assert_eq!(on.hover_bg_color, super::ACCENT_BLUE);

        let off = super::on_off_toggle_presentation(false);
        assert_eq!(off.hover_bg_color, 0x2d3544);
    }

    fn adr0119_temp_dir(label: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::path::PathBuf::from("/tmp")
            .join(format!("vx119-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("runtime")).unwrap();
        dir
    }

    fn adr0119_sample_config(buffer_frames: u32) -> voxid::config::VoxidConfig {
        let mut cfg = voxid::config::VoxidConfig::default();
        cfg.audio.buffer_frames = buffer_frames;
        cfg.inputs
            .push(voxid::config::InputDevice::new("mic", "Mic"));
        cfg.outputs
            .push(voxid::config::OutputDevice::new("main", "Main"));
        cfg
    }

    #[gpui::test]
    fn adr0119_i4_waveform_toolbar_active_preset_uses_target_or_config(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = adr0119_temp_dir("i4-preset");
        let cfg_path = dir.join("config.toml");
        let runtime_dir = dir.join("runtime");
        voxid::fs::save_config(&cfg_path, &adr0119_sample_config(256)).unwrap();
        let window = cx.open_window(gpui::size(gpui::px(1280.0), gpui::px(800.0)), |_, cx| {
            super::VoxidApp::new_with_config_and_runtime_dir(
                cx,
                cfg_path.clone(),
                runtime_dir.clone(),
            )
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, _| {
                // 1. Target overrides both bridge config and audio_status
                this.buffer_switch_target_frames = Some(512);
                this.state.audio_status.block_size_frames = 128;
                assert_eq!(this.active_buffer_preset_frames(), 512);

                // 2. Without target, bridge config (256) wins over audio_status (512)
                this.buffer_switch_target_frames = None;
                this.state.audio_status.block_size_frames = 512;
                assert!(
                    this.bridge.is_some(),
                    "bridge should be Some, last_error={:?}",
                    this.last_error
                );
                assert_eq!(this.active_buffer_preset_frames(), 256);

                // 3. Without bridge, falls back to state.audio_status.block_size_frames
                this.bridge = None;
                this.state.audio_status.block_size_frames = 128;
                assert_eq!(this.active_buffer_preset_frames(), 128);
            })
            .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn adr0119_i5_apply_buffer_frames_short_circuits_only_when_config_and_status_match(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = adr0119_temp_dir("i5-short-circuit");
        let cfg_path = dir.join("config.toml");
        let runtime_dir = dir.join("runtime");
        voxid::fs::save_config(&cfg_path, &adr0119_sample_config(256)).unwrap();
        let window = cx.open_window(gpui::size(gpui::px(1280.0), gpui::px(800.0)), |_, cx| {
            super::VoxidApp::new_with_config_and_runtime_dir(
                cx,
                cfg_path.clone(),
                runtime_dir.clone(),
            )
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, _| {
                // Both config (256) and status (256) match -> short-circuits without clearing last_error
                this.state.audio_status.block_size_frames = 256;
                this.last_error = Some("sentinel".to_string());
                this.apply_buffer_frames(256);
                assert!(!this.is_buffer_switch_in_progress());
                assert_eq!(this.buffer_switch_target_frames, None);
                assert_eq!(this.last_error.as_deref(), Some("sentinel"));

                // Config is 256, status is 512 -> does NOT short-circuit (runs bridge path & clears sentinel)
                this.state.audio_status.block_size_frames = 512;
                this.apply_buffer_frames(256);
                assert_eq!(this.last_error, None);
                assert_eq!(this.state.audio_status.block_size_frames, 256);

                // Config is 256, target is 128 -> starts async worker switch
                this.apply_buffer_frames(128);
                assert!(this.is_buffer_switch_in_progress());
                assert_eq!(this.buffer_switch_target_frames, Some(128));
            })
            .unwrap();

        // Wait for async worker to finish so temp_dir cleanup is clean
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            let done = window
                .update(&mut vcx, |this, _, _| {
                    let _ = this.tick_loading();
                    !this.is_buffer_switch_in_progress()
                })
                .unwrap();
            if done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        window
            .read_with(&vcx, |this, _| {
                assert!(!this.is_buffer_switch_in_progress());
                assert_eq!(this.state.audio_status.block_size_frames, 128);
            })
            .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0143_i1_i2_format_meter_readout_fixed_width_and_label_offsets() {
        let cases = [
            ((-120.0, -120.0), "-120.0 dBTP | -120.0 LUFS"),
            ((-60.0, -60.0), " -60.0 dBTP |  -60.0 LUFS"),
            ((-19.8, -14.2), " -19.8 dBTP |  -14.2 LUFS"),
            ((-1.0, 0.0), "  -1.0 dBTP |    0.0 LUFS"),
            ((6.0, 6.0), "   6.0 dBTP |    6.0 LUFS"),
        ];
        for ((tp, lufs), expected) in cases {
            let actual = super::format_meter_readout(tp, lufs);
            assert_eq!(actual, expected, "tp={tp}, lufs={lufs}");
            assert_eq!(
                actual.len(),
                25,
                "I1: length must be 25 bytes for ({tp}, {lufs})"
            );
            assert_eq!(
                actual.find("dBTP"),
                Some(7),
                "I2: dBTP offset for ({tp}, {lufs})"
            );
            assert_eq!(
                actual.find('|'),
                Some(12),
                "I2: | offset for ({tp}, {lufs})"
            );
            assert_eq!(
                actual.find("LUFS"),
                Some(21),
                "I2: LUFS offset for ({tp}, {lufs})"
            );
        }

        let samples = [-120.0_f32, -60.0, -19.8, -1.0, 0.0, 6.0];
        for &tp in &samples {
            for &lufs in &samples {
                let s = super::format_meter_readout(tp, lufs);
                assert_eq!(
                    s.len(),
                    25,
                    "I1: length must be 25 bytes for ({tp}, {lufs})"
                );
                assert_eq!(
                    s.find("dBTP"),
                    Some(7),
                    "I2: dBTP offset for ({tp}, {lufs})"
                );
                assert_eq!(s.find('|'), Some(12), "I2: | offset for ({tp}, {lufs})");
                assert_eq!(
                    s.find("LUFS"),
                    Some(21),
                    "I2: LUFS offset for ({tp}, {lufs})"
                );
            }
        }
    }

    #[gpui::test]
    fn adr0143_i3_a1_a2_waveform_header_meter_readout_monospace_width_stable(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = adr0119_temp_dir("adr0143-meter");
        let cfg_path = dir.join("config.toml");
        let runtime_dir = dir.join("runtime");
        voxid::fs::save_config(&cfg_path, &adr0119_sample_config(256)).unwrap();
        let window = cx.open_window(gpui::size(gpui::px(1280.0), gpui::px(800.0)), |_, cx| {
            super::VoxidApp::new_with_config_and_runtime_dir(
                cx,
                cfg_path.clone(),
                runtime_dir.clone(),
            )
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        let cid = window
            .read_with(&vcx, |this, _| {
                this.state
                    .visible_waveform_channels()
                    .first()
                    .expect("expected at least one waveform channel")
                    .id
            })
            .unwrap();
        assert_eq!(cid.0, 0, "expected first waveform channel to have id 0");
        let selector: &'static str = "meter-readout-0";

        let samples = [
            (-120.0_f32, -120.0_f32),
            (-60.0, -60.0),
            (-19.8, -14.2),
            (-1.0, 0.0),
            (6.0, 6.0),
        ];
        let mut widths = Vec::with_capacity(samples.len());
        for (tp, lufs) in samples {
            window
                .update(&mut vcx, |this, _, cx| {
                    let hist = this
                        .state
                        .histories
                        .entry(cid)
                        .or_insert_with(|| super::TrackWaveformHistory::new(cid));
                    hist.true_peak_hold_dbtp = tp;
                    hist.lufs_display = lufs;
                    cx.notify();
                })
                .unwrap();
            vcx.run_until_parked();

            let bounds = vcx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"));
            let width: f32 = bounds.size.width.into();
            assert!(width > 0.0, "meter readout width must be positive");
            widths.push(((tp, lufs), width));
        }

        let baseline = widths[0].1;
        for ((tp, lufs), width) in &widths {
            let diff = (*width - baseline).abs();
            assert!(
                diff < 1e-3,
                "I3/A2: meter readout width changed for ({tp}, {lufs}): width={width}, baseline={baseline}, diff={diff}"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0144_i1_clamp_waveform_zoom_handles_bounds_and_non_finite() {
        use voxid::config::{
            UiLayoutConfig, WAVEFORM_ZOOM_DEFAULT, WAVEFORM_ZOOM_MAX, WAVEFORM_ZOOM_MIN,
        };

        assert_eq!(UiLayoutConfig::clamp_waveform_zoom(0.05), WAVEFORM_ZOOM_MIN);
        assert_eq!(UiLayoutConfig::clamp_waveform_zoom(0.25), 0.25);
        assert_eq!(UiLayoutConfig::clamp_waveform_zoom(1.5), 1.5);
        assert_eq!(UiLayoutConfig::clamp_waveform_zoom(4.0), 4.0);
        assert_eq!(UiLayoutConfig::clamp_waveform_zoom(8.0), WAVEFORM_ZOOM_MAX);
        assert_eq!(
            UiLayoutConfig::clamp_waveform_zoom(f32::NAN),
            WAVEFORM_ZOOM_DEFAULT
        );
        assert_eq!(
            UiLayoutConfig::clamp_waveform_zoom(f32::INFINITY),
            WAVEFORM_ZOOM_DEFAULT
        );
        assert_eq!(
            UiLayoutConfig::clamp_waveform_zoom(f32::NEG_INFINITY),
            WAVEFORM_ZOOM_DEFAULT
        );
    }

    #[test]
    fn adr0153_i1_waveform_amplitude_ratio_clamps_bounds_and_non_finite() {
        use super::waveform_amplitude_ratio;

        assert_eq!(waveform_amplitude_ratio(0.0, 4.0), 0.0);
        assert_eq!(waveform_amplitude_ratio(-0.5, 2.0), 0.0);
        assert_eq!(waveform_amplitude_ratio(f32::NAN, 1.0), 0.0);
        assert_eq!(waveform_amplitude_ratio(f32::INFINITY, 1.0), 0.0);
        assert_eq!(waveform_amplitude_ratio(f32::NEG_INFINITY, 4.0), 0.0);

        for linear in [0.0_f32, 0.01, 0.1, 0.5, 1.0, 2.0, f32::MAX] {
            for zoom in [0.05_f32, 0.25, 1.0, 4.0, 8.0, f32::NAN, f32::INFINITY] {
                let ratio = waveform_amplitude_ratio(linear, zoom);
                assert!(
                    ratio.is_finite() && (0.0..=1.0).contains(&ratio),
                    "ratio={ratio} out of [0, 1] for linear={linear}, zoom={zoom}"
                );
            }
        }
    }

    #[test]
    fn adr0153_i2_i3_waveform_amplitude_ratio_scales_vertically() {
        use super::{shape_waveform_sample, waveform_amplitude_ratio};

        for linear in [0.01_f32, 0.1, 0.25, 0.5, 1.0] {
            assert_eq!(
                waveform_amplitude_ratio(linear, 1.0),
                shape_waveform_sample(linear).clamp(0.0, 1.0)
            );
        }

        let r_1x = waveform_amplitude_ratio(0.1, 1.0);
        let r_4x = waveform_amplitude_ratio(0.1, 4.0);
        assert_eq!(r_1x, shape_waveform_sample(0.1));
        assert_eq!(r_4x, shape_waveform_sample(0.4));
        assert!(r_4x > r_1x && r_4x <= 1.0);

        assert_eq!(waveform_amplitude_ratio(0.5, 4.0), 1.0);

        let r_half_1x = waveform_amplitude_ratio(0.5, 1.0);
        let r_half_quarter = waveform_amplitude_ratio(0.5, 0.25);
        assert_eq!(r_half_quarter, shape_waveform_sample(0.125));
        assert!(r_half_quarter < r_half_1x);
    }

    #[test]
    fn adr0153_i4_a2_waveform_zoom_preserves_timebase_visible_bucket_count() {
        use voxid::ui_state::{MAX_HISTORY_BUCKETS, Timebase};

        assert_eq!(Timebase::Ms100.visible_bucket_count(), 50);
        assert_eq!(Timebase::Ms250.visible_bucket_count(), 125);
        assert_eq!(Timebase::Ms500.visible_bucket_count(), 250);
        assert_eq!(Timebase::Sec2.visible_bucket_count(), 1_000);
        assert_eq!(Timebase::Sec10.visible_bucket_count(), 5_000);
        for tb in [
            Timebase::Ms100,
            Timebase::Ms250,
            Timebase::Ms500,
            Timebase::Sec2,
            Timebase::Sec10,
        ] {
            assert!((1..=MAX_HISTORY_BUCKETS).contains(&tb.visible_bucket_count()));
        }
    }

    #[test]
    fn adr0165_i2_effective_waveform_bucket_count_with_time_zoom() {
        use super::effective_waveform_bucket_count;
        use voxid::ui_state::{MAX_HISTORY_BUCKETS, Timebase};

        assert_eq!(effective_waveform_bucket_count(Timebase::Ms100, 1.0), 50);
        assert_eq!(effective_waveform_bucket_count(Timebase::Ms100, 8.0), 6);
        assert_eq!(
            effective_waveform_bucket_count(Timebase::Sec10, 0.25),
            5_000
        );
        assert_eq!(
            effective_waveform_bucket_count(Timebase::Sec2, f32::NAN),
            Timebase::Sec2.visible_bucket_count()
        );
        assert_eq!(
            effective_waveform_bucket_count(Timebase::Sec2, f32::INFINITY),
            Timebase::Sec2.visible_bucket_count()
        );

        for tb in [
            Timebase::Ms100,
            Timebase::Ms250,
            Timebase::Ms500,
            Timebase::Sec2,
            Timebase::Sec10,
        ] {
            assert_eq!(
                effective_waveform_bucket_count(tb, 1.0),
                tb.visible_bucket_count()
            );
            for zoom in [0.25_f32, 0.5, 1.0, 2.0, 4.0, 8.0, f32::NAN, f32::INFINITY] {
                let count = effective_waveform_bucket_count(tb, zoom);
                assert!(
                    (1..=MAX_HISTORY_BUCKETS).contains(&count),
                    "count={count} out of range for tb={tb:?}, zoom={zoom}"
                );
            }
        }
    }

    #[test]
    fn adr0165_i3_a2_plan_waveform_render_budget_caps_quads() {
        use super::{
            WAVEFORM_FRAME_QUAD_BUDGET, WAVEFORM_MAX_COLUMNS_PER_TRACK, plan_waveform_render_budget,
        };

        let zero = plan_waveform_render_budget(0.0, 2.0, 1, 200, 1.0);
        assert_eq!(zero.max_cols, 0);

        let p_std = plan_waveform_render_budget(750.0, 1.0, 1, 1_000, 1.0);
        assert_eq!(p_std.step_px, 2.0);
        assert_eq!(p_std.max_cols, 375);
        assert_eq!(p_std.quads_per_col, 4);
        assert!(!p_std.interpolate_envelope);

        let p_detail = plan_waveform_render_budget(750.0, 2.0, 1, 125, 2.0);
        assert_eq!(p_detail.step_px, 1.0);
        assert_eq!(p_detail.max_cols, 750);
        assert_eq!(p_detail.quads_per_col, 6);
        assert!(p_detail.interpolate_envelope);
        assert!(p_detail.max_cols * p_detail.quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET);

        let p_4 = plan_waveform_render_budget(750.0, 1.0, 4, 1_000, 1.0);
        assert_eq!(p_4.step_px, 2.0);
        assert_eq!(p_4.max_cols, 375);
        assert_eq!(p_4.quads_per_col, 2);
        assert!(4 * p_4.max_cols * p_4.quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET);

        let p_8 = plan_waveform_render_budget(750.0, 1.0, 8, 1_000, 1.0);
        assert_eq!(p_8.step_px, 4.0);
        assert_eq!(p_8.max_cols, 188);
        assert_eq!(p_8.quads_per_col, 2);
        assert!(8 * p_8.max_cols * p_8.quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET);

        let p_wide = plan_waveform_render_budget(2_000.0, 2.0, 1, 5_000, 1.0);
        assert!(p_wide.max_cols <= WAVEFORM_MAX_COLUMNS_PER_TRACK);
        assert!(p_wide.max_cols * p_wide.quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET);

        for width in [750.0_f32, 2_000.0] {
            for scale in [1.0_f32, 2.0] {
                for tracks in [1_usize, 2, 4, 8, 16, 30, 2_304] {
                    let plan = plan_waveform_render_budget(width, scale, tracks, 1_000, 2.0);
                    assert!(plan.max_cols <= WAVEFORM_MAX_COLUMNS_PER_TRACK);
                    assert!(matches!(plan.quads_per_col, 2 | 4 | 6));
                    assert!(
                        tracks * plan.max_cols * plan.quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET,
                        "budget exceeded for width={width}, scale={scale}, tracks={tracks}, plan={plan:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn adr0165_i4_a2_rms_core_and_quad_only_rendering() {
        use super::{WAVE_RMS_L, WAVE_RMS_R, clamp_waveform_rms_height};

        let app_rs = include_str!("app.rs");
        let start = app_rs
            .find("fn paint_waveform_canvas(")
            .expect("paint_waveform_canvas must exist");
        let end = app_rs[start..]
            .find("\n}\n")
            .expect("paint_waveform_canvas closing brace");
        let body = &app_rs[start..start + end];

        assert!(body.contains("window.paint_quad("));
        assert!(!body.contains("PathBuilder"));
        assert!(!body.contains("paint_path"));
        assert!(body.contains("WAVE_RMS_L"));
        assert!(body.contains("WAVE_RMS_R"));
        assert_eq!(WAVE_RMS_L, 0x0284c7);
        assert_eq!(WAVE_RMS_R, 0x059669);

        // Abnormal input: rms_h > peak_h must be clamped to peak_h <= lane_h.
        let lane_h = 39.0;
        let peak_h = 0.5 * lane_h;
        let rms_h = 0.8 * lane_h;
        let clamped = clamp_waveform_rms_height(rms_h, peak_h, lane_h);
        assert!((0.0..=peak_h).contains(&clamped));
        assert!((clamped - peak_h).abs() < 1e-6);

        assert_eq!(clamp_waveform_rms_height(f32::NAN, peak_h, lane_h), 0.0);
        assert_eq!(clamp_waveform_rms_height(-5.0, peak_h, lane_h), 0.0);
        assert_eq!(clamp_waveform_rms_height(100.0, 100.0, lane_h), lane_h);
    }

    #[test]
    fn adr0144_i3_waveform_scroll_requires_modifier_key() {
        use super::scroll_waveform_zoom;

        assert_eq!(scroll_waveform_zoom(1.0, 24.0, false), None);
        assert_eq!(scroll_waveform_zoom(1.0, -24.0, false), None);
        let zoomed_in = scroll_waveform_zoom(1.0, 24.0, true).expect("positive scroll zooms in");
        assert!((zoomed_in - 1.1).abs() < 1e-4);
        let zoomed_out = scroll_waveform_zoom(1.0, -24.0, true).expect("negative scroll zooms out");
        assert!((zoomed_out - (1.0 / 1.1)).abs() < 1e-4);
        assert_eq!(scroll_waveform_zoom(1.0, 0.005, true), None);
        assert_eq!(scroll_waveform_zoom(1.0, f32::NAN, true), None);
    }

    fn adr0181_temp_dir(label: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("voxid-adr0181-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn adr0181_extract_fn_body<'a>(src: &'a str, fn_sig: &str) -> &'a str {
        let start = src
            .find(fn_sig)
            .unwrap_or_else(|| panic!("missing function signature `{fn_sig}`"));
        let rest = &src[start..];
        let brace_open = rest.find('{').expect("missing opening brace");
        let mut depth = 0_usize;
        for (idx, ch) in rest[brace_open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &rest[..=brace_open + idx];
                    }
                }
                _ => {}
            }
        }
        panic!("unclosed function body for `{fn_sig}`");
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    #[gpui::test]
    fn adr0181_i1_a1_render_uses_cached_se_queue_status(cx: &mut gpui::TestAppContext) {
        use gpui::{VisualTestContext, px, size};
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        };
        use voxid::config::{
            InputDevice, InputSourceKind, OutputDevice, SeQueueConfig, VoxidConfig,
        };
        use voxid::engine::{
            AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, RuntimeLock, RuntimeMode,
            SeQueueStatusEntry, socket_file_path,
        };
        use voxid::fs::save_config;
        use voxid::ui_state::{ChannelId, SelectionTarget};

        let app_rs = include_str!("app.rs");
        for sig in [
            "fn render_se_queues_card(",
            "fn render_channel_row(",
            "fn render_inspector(",
        ] {
            let body = adr0181_extract_fn_body(app_rs, sig);
            assert!(
                !body.contains("se_queue_statuses("),
                "{sig} must not call se_queue_statuses() during render"
            );
            assert!(
                body.contains("cached_se_queue_statuses"),
                "{sig} must read cached_se_queue_statuses"
            );
        }

        let dir = adr0181_temp_dir("i1-a1");
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("run");
        std::fs::create_dir_all(&rt_dir).unwrap();

        let mut cfg = VoxidConfig::default();
        for i in 0..3 {
            let qid = format!("se-q-{i}");
            let name = format!("Queue {i}");
            cfg.se_queues.push(SeQueueConfig {
                id: qid.clone(),
                name: name.clone(),
                max_queue_len: 8,
            });
            let mut input = InputDevice::new(qid, name);
            input.source_kind = InputSourceKind::SeQueue;
            cfg.inputs.push(input);
        }
        cfg.outputs.push(OutputDevice::new("out-main", "Main"));
        save_config(&cfg_path, &cfg).unwrap();

        let _daemon_lock = RuntimeLock::acquire(&rt_dir).unwrap();
        let sock_path = socket_file_path(&rt_dir);
        let server = IpcServer::bind(&sock_path).unwrap();
        let runtime =
            AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
        let status = runtime.status();
        let entries: Vec<SeQueueStatusEntry> = (0..3)
            .map(|i| SeQueueStatusEntry {
                queue_id: format!("se-q-{i}"),
                name: format!("Queue {i}"),
                active: i,
                queued: i + 1,
                capacity: 8,
                rejected: 0,
            })
            .collect();
        let entries_srv = entries.clone();
        let cfg_srv = cfg;
        let recorded = Arc::new(Mutex::new(Vec::<IpcRequest>::new()));
        let recorded_srv = Arc::clone(&recorded);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop_flag);

        let srv_handle = std::thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                let _ = server.poll(|req| {
                    recorded_srv.lock().unwrap().push(req.clone());
                    match req {
                        IpcRequest::Status => IpcResponse::Status(status.clone()),
                        IpcRequest::GetConfig => IpcResponse::Config(cfg_srv.clone()),
                        IpcRequest::SeQueueStatus { .. } => {
                            IpcResponse::SeQueueStatus(entries_srv.clone())
                        }
                        _ => IpcResponse::Ok,
                    }
                });
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        });

        let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
            super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |app, _window, cx| {
                assert_eq!(
                    app.bridge_for_test().unwrap().mode(),
                    RuntimeMode::AttachedClient
                );
                assert_eq!(app.cached_se_queue_statuses, entries);
                app.se_panel_collapsed = false;
                app.sidebar_tab = super::SidebarTab::Devices;
                app.state.selected_target = Some(SelectionTarget::Channel(ChannelId(0)));
                app.bridge_for_test()
                    .unwrap()
                    .reset_attached_request_count();
                recorded.lock().unwrap().clear();
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        window
            .update(&mut vcx, |app, _window, _cx| {
                let count = app.bridge_for_test().unwrap().attached_request_count();
                assert_eq!(
                    count, 0,
                    "render must issue zero synchronous AttachedClient IPC requests"
                );
                {
                    let reqs = recorded.lock().unwrap();
                    assert!(
                        reqs.iter()
                            .all(|r| !matches!(r, IpcRequest::SeQueueStatus { .. })),
                        "render must not send SeQueueStatus IPC requests: {reqs:?}"
                    );
                }
                // Public method outside render preserves live contract.
                assert_eq!(app.se_queue_statuses(), entries);
            })
            .unwrap();

        stop_flag.store(true, Ordering::Relaxed);
        let _ = srv_handle.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn adr0181_i2_a2_se_queue_poll_interval_and_dirty_flag(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use voxid::config::{
            InputDevice, InputSourceKind, OutputDevice, SeButtonConfig, SeQueueConfig, VoxidConfig,
        };
        use voxid::fs::save_config;

        assert_eq!(super::SE_QUEUE_POLL_INTERVAL_MS, 250);

        let dir = adr0181_temp_dir("i2-a2");
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("run");
        let mut cfg = VoxidConfig::default();
        cfg.se_queues.push(SeQueueConfig {
            id: "q-1".to_string(),
            name: "Main SE".to_string(),
            max_queue_len: 8,
        });
        let mut se_in = InputDevice::new("q-1", "Main SE");
        se_in.source_kind = InputSourceKind::SeQueue;
        cfg.inputs.push(se_in);
        cfg.se_buttons.push(SeButtonConfig {
            id: "btn-1".to_string(),
            label: "Chime".to_string(),
            queue_id: "q-1".to_string(),
            asset_path: "missing.wav".to_string(),
            shortcut: None,
        });
        cfg.outputs.push(OutputDevice::new("out-1", "Main"));
        save_config(&cfg_path, &cfg).unwrap();

        let app = cx.new(|cx| {
            super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
        });
        app.update(cx, |this, _cx| {
            this.detach_bridge_for_test();
            // Align cache with detached state so baseline t=0 is unchanged.
            let _ = this.refresh_se_queue_statuses();
            this.last_se_queue_poll_ms = None;
            this.se_queue_poll_count_for_test = 0;

            this.set_now_ms_override_for_test(Some(0));
            assert!(!this.tick_ui());
            assert_eq!(this.se_queue_poll_count_for_test, 1);

            this.set_now_ms_override_for_test(Some(100));
            assert!(!this.tick_ui());
            assert_eq!(this.se_queue_poll_count_for_test, 1);

            this.set_now_ms_override_for_test(Some(249));
            assert!(!this.tick_ui());
            assert_eq!(this.se_queue_poll_count_for_test, 1);

            this.set_now_ms_override_for_test(Some(250));
            assert!(!this.tick_ui());
            assert_eq!(this.se_queue_poll_count_for_test, 2);

            // Simulate an external change reflected in cached diff at the next poll interval.
            this.cached_se_queue_statuses
                .push(voxid::engine::SeQueueStatusEntry {
                    queue_id: "q-1".to_string(),
                    name: "Main SE".to_string(),
                    active: 1,
                    queued: 2,
                    capacity: 8,
                    rejected: 0,
                });
            this.set_now_ms_override_for_test(Some(499));
            assert!(!this.poll_se_queue_statuses(499));
            assert_eq!(this.se_queue_poll_count_for_test, 2);

            this.set_now_ms_override_for_test(Some(500));
            assert!(this.poll_se_queue_statuses(500));
            assert_eq!(this.se_queue_poll_count_for_test, 3);
            assert!(this.cached_se_queue_statuses.is_empty());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn adr0181_i3_a3_inactive_views_skip_hidden_builders(cx: &mut gpui::TestAppContext) {
        use gpui::{VisualTestContext, px, size};
        use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
        use voxid::fs::save_config;
        use voxid::ui_state::CenterPaneMode;

        let dir = adr0181_temp_dir("i3-a3");
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("run");
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
        cfg.outputs.push(OutputDevice::new("out-1", "Main"));
        save_config(&cfg_path, &cfg).unwrap();

        let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
            super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |app, _window, cx| {
                app.state.center_pane_mode = CenterPaneMode::NodeEditor;
                app.sidebar_tab = super::SidebarTab::Assets;
                app.waveform_track_build_count_for_test.set(0);
                app.channel_row_build_count_for_test.set(0);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        window
            .update(&mut vcx, |app, _window, cx| {
                assert_eq!(app.waveform_track_build_count_for_test.get(), 0);
                assert_eq!(app.channel_row_build_count_for_test.get(), 0);

                app.state.center_pane_mode = CenterPaneMode::Waveform2D;
                app.sidebar_tab = super::SidebarTab::Devices;
                app.waveform_track_build_count_for_test.set(0);
                app.channel_row_build_count_for_test.set(0);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        window
            .update(&mut vcx, |app, _window, _cx| {
                assert!(app.waveform_track_build_count_for_test.get() > 0);
                assert!(app.channel_row_build_count_for_test.get() > 0);
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0181_i4_a4_eq_curve_cache_hit_and_invalidation() {
        use super::{EqCurveCache, EqCurveSample, MAX_EQ_CURVE_COLUMNS, sample_eq_curve_columns};
        use std::sync::Arc;
        use voxid::config::{EqBandConfig, EqFilterType, ParametricEqConfig};
        use voxid::file_source::DecodedAudioClip;
        use voxid::mixer::StereoFrame;

        let mut app_cache = EqCurveCache::new();
        let mut ref_buf = [EqCurveSample::default(); MAX_EQ_CURVE_COLUMNS];

        // 1. Empty bands
        let empty = ParametricEqConfig {
            bypass: false,
            bands: Vec::new(),
        };
        let got = app_cache.get_or_compute(&empty, 48_000.0, 640.0);
        let ref_count = sample_eq_curve_columns(&empty, 48_000.0, 640.0, &mut ref_buf);
        assert_eq!(got, &ref_buf[..ref_count]);
        assert_eq!(app_cache.compute_count(), 1);

        // Repeat with identical inputs: zero recompute.
        let got2 = app_cache.get_or_compute(&empty, 48_000.0, 640.0);
        assert_eq!(got2, &ref_buf[..ref_count]);
        assert_eq!(app_cache.compute_count(), 1);

        // 2. Single band
        let one_band = ParametricEqConfig {
            bypass: false,
            bands: vec![EqBandConfig {
                enabled: true,
                filter_type: EqFilterType::Peaking,
                freq_hz: 1_000.0,
                gain_db: 6.0,
                q: 1.4,
                slope_db_oct: 12,
            }],
        };
        let got = app_cache.get_or_compute(&one_band, 48_000.0, 640.0);
        let ref_count = sample_eq_curve_columns(&one_band, 48_000.0, 640.0, &mut ref_buf);
        assert_eq!(got, &ref_buf[..ref_count]);
        assert_eq!(app_cache.compute_count(), 2);

        // 3. Multi-band, 60 repeated frames -> still 1 compute for this key.
        let mut multi = one_band.clone();
        multi.bands.push(EqBandConfig {
            enabled: true,
            filter_type: EqFilterType::HighShelf,
            freq_hz: 6_000.0,
            gain_db: -3.5,
            q: 0.7,
            slope_db_oct: 12,
        });
        for _ in 0..60 {
            let got = app_cache.get_or_compute(&multi, 48_000.0, 640.0);
            let ref_count = sample_eq_curve_columns(&multi, 48_000.0, 640.0, &mut ref_buf);
            assert_eq!(got, &ref_buf[..ref_count]);
        }
        assert_eq!(app_cache.compute_count(), 3);

        // 4. Bypass toggle invalidates cache.
        let mut bypassed = multi.clone();
        bypassed.bypass = true;
        let got = app_cache.get_or_compute(&bypassed, 48_000.0, 640.0);
        let ref_count = sample_eq_curve_columns(&bypassed, 48_000.0, 640.0, &mut ref_buf);
        assert_eq!(got, &ref_buf[..ref_count]);
        assert_eq!(app_cache.compute_count(), 4);

        // 5. Sample rate change invalidates cache.
        let got = app_cache.get_or_compute(&bypassed, 44_100.0, 640.0);
        let ref_count = sample_eq_curve_columns(&bypassed, 44_100.0, 640.0, &mut ref_buf);
        assert_eq!(got, &ref_buf[..ref_count]);
        assert_eq!(app_cache.compute_count(), 5);

        // 6. Column count (width) change invalidates cache.
        let got = app_cache.get_or_compute(&bypassed, 44_100.0, 320.0);
        let ref_count = sample_eq_curve_columns(&bypassed, 44_100.0, 320.0, &mut ref_buf);
        assert_eq!(got, &ref_buf[..ref_count]);
        assert_eq!(app_cache.compute_count(), 6);

        // 7. WaveformEditorSession holds an independent EqCurveCache.
        let clip = DecodedAudioClip {
            sample_rate_hz: 48_000,
            frames: Arc::from(vec![[0.0_f32, 0.0_f32] as StereoFrame; 16]),
        };
        let session = super::WaveformEditorSession::from_clip(
            std::path::PathBuf::from("test.wav"),
            "test.wav".to_string(),
            clip,
        );
        let mut s_cache = session.eq_curve_cache.borrow_mut();
        assert_eq!(s_cache.compute_count(), 0);
        let s_got = s_cache.get_or_compute(&multi, 48_000.0, 640.0);
        let ref_count = sample_eq_curve_columns(&multi, 48_000.0, 640.0, &mut ref_buf);
        assert_eq!(s_got, &ref_buf[..ref_count]);
        assert_eq!(s_cache.compute_count(), 1);
        let _ = s_cache.get_or_compute(&multi, 48_000.0, 640.0);
        assert_eq!(s_cache.compute_count(), 1);
        assert_eq!(app_cache.compute_count(), 6);
    }

    #[gpui::test]
    fn adr0181_i5_a4_graph_render_cache_hit_and_invalidation(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use std::rc::Rc;
        use voxid::config::{
            AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
            NodePosition, VoxidConfig,
        };
        use voxid::fs::save_config;
        use voxid::ui_state::GraphSelectionTarget;

        let dir = adr0181_temp_dir("i5-a4");
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("run");
        save_config(&cfg_path, &VoxidConfig::default()).unwrap();

        let app = cx.new(|cx| {
            super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
        });
        app.update(cx, |this, _cx| {
            // Empty graph must not panic and reuses cache.
            let empty_graph = AudioGraphConfig::default();
            let c1 = this.get_or_build_graph_render_cache(&empty_graph, (0.0, 0.0), 1.0);
            let c2 = this.get_or_build_graph_render_cache(&empty_graph, (0.0, 0.0), 1.0);
            assert!(Rc::ptr_eq(&c1, &c2));
            assert_eq!(this.graph_cache_rebuild_count_for_test.get(), 1);

            // Single node + revision bump.
            let mut graph = AudioGraphConfig {
                nodes: vec![GraphNodeConfig {
                    id: "in-1".to_string(),
                    kind: GraphNodeKind::Input,
                    label: Some("In 1".to_string()),
                    device_id: Some("mic-1".to_string()),
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 0.0, y: 0.0 },
                    params: Default::default(),
                }],
                edges: Vec::new(),
                node_groups: Vec::new(),
            };
            this.bump_graph_revision();
            let single = this.get_or_build_graph_render_cache(&graph, (0.0, 0.0), 1.0);
            assert_eq!(single.endpoint_rects.len(), 1);
            assert_eq!(this.graph_cache_rebuild_count_for_test.get(), 2);

            // Multiple nodes + obstacle + edge.
            graph.nodes.push(GraphNodeConfig {
                id: "mid-1".to_string(),
                kind: GraphNodeKind::GainPan,
                label: Some("Mid".to_string()),
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 240.0, y: 0.0 },
                params: Default::default(),
            });
            graph.nodes.push(GraphNodeConfig {
                id: "out-1".to_string(),
                kind: GraphNodeKind::Output,
                label: Some("Out 1".to_string()),
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 480.0, y: 0.0 },
                params: Default::default(),
            });
            graph.edges.push(GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "in-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "out-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            });
            this.bump_graph_revision();
            let g1 = this.get_or_build_graph_render_cache(&graph, (0.0, 0.0), 1.0);
            assert_eq!(this.graph_cache_rebuild_count_for_test.get(), 3);
            assert_eq!(g1.routed_edges.len(), 1);

            // Selection-only change reuses cache.
            this.state.graph_selection = Some(GraphSelectionTarget::GraphEdge {
                from: graph.edges[0].from.clone(),
                to: graph.edges[0].to.clone(),
            });
            let g2 = this.get_or_build_graph_render_cache(&graph, (0.0, 0.0), 1.0);
            assert!(Rc::ptr_eq(&g1, &g2));
            assert_eq!(this.graph_cache_rebuild_count_for_test.get(), 3);

            // Zoom change invalidates.
            let g3 = this.get_or_build_graph_render_cache(&graph, (0.0, 0.0), 1.5);
            assert!(!Rc::ptr_eq(&g1, &g3));
            assert_eq!(this.graph_cache_rebuild_count_for_test.get(), 4);

            // Pan change invalidates.
            let g4 = this.get_or_build_graph_render_cache(&graph, (10.0, -5.0), 1.5);
            assert!(!Rc::ptr_eq(&g3, &g4));
            assert_eq!(this.graph_cache_rebuild_count_for_test.get(), 5);

            // Revision change invalidates.
            this.bump_graph_revision();
            let g5 = this.get_or_build_graph_render_cache(&graph, (10.0, -5.0), 1.5);
            assert!(!Rc::ptr_eq(&g4, &g5));
            assert_eq!(this.graph_cache_rebuild_count_for_test.get(), 6);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0181_i6_a5_cpu_tenths_change_detection() {
        use super::cpu_pct_tenths;

        assert_eq!(cpu_pct_tenths(None), cpu_pct_tenths(Some(f32::NAN)));
        assert_ne!(
            cpu_pct_tenths(Some(1.2)),
            cpu_pct_tenths(Some(f32::INFINITY))
        );
        assert_eq!(cpu_pct_tenths(Some(1.21)), cpu_pct_tenths(Some(1.24)));
        assert_ne!(cpu_pct_tenths(Some(1.24)), cpu_pct_tenths(Some(1.26)));
        assert_eq!(cpu_pct_tenths(Some(-3.0)), Some(0));
        assert_eq!(cpu_pct_tenths(Some(250.0)), Some(1000));

        let app_rs = include_str!("app.rs");
        let tick_ui_body = adr0181_extract_fn_body(app_rs, "pub fn tick_ui(");
        assert!(
            !tick_ui_body.contains("format!"),
            "tick_ui must not allocate via format! for CPU dirty checking"
        );
        assert!(tick_ui_body.contains("cpu_pct_tenths("));
    }

    #[test]
    fn adr0181_i7_a7_waveform_slice_and_decimate_into_reuse() {
        use super::{
            append_trailing_waveform_buckets, decimate_waveform_buckets,
            decimate_waveform_buckets_into,
        };
        use std::collections::VecDeque;
        use voxid::ui_state::{ChannelId, WaveformBucket};

        let make = |seq: u64| WaveformBucket {
            channel_id: ChannelId(0),
            seq,
            peak_l_linear: ((seq % 100) as f32) / 100.0,
            peak_r_linear: ((seq % 80) as f32) / 80.0,
            rms_l_linear: ((seq % 50) as f32) / 100.0,
            rms_r_linear: ((seq % 40) as f32) / 100.0,
            true_peak_dbtp: -6.0,
            lufs_momentary: -14.0,
            clipped: false,
        };

        // Force wrap-around so VecDeque::as_slices() returns two non-empty slices.
        let mut dq = VecDeque::with_capacity(5_000);
        for i in 0..3_000 {
            dq.push_back(make(i));
        }
        for _ in 0..2_000 {
            dq.pop_front();
        }
        for i in 3_000..7_000 {
            dq.push_back(make(i));
        }
        assert_eq!(dq.len(), 5_000);
        let (head, tail) = dq.as_slices();
        assert!(
            !head.is_empty() && !tail.is_empty(),
            "deque must be wrapped"
        );

        let mut scratch = Vec::new();
        let range = append_trailing_waveform_buckets(&dq, 400, &mut scratch);
        let expected: Vec<WaveformBucket> = dq.iter().skip(4_600).copied().collect();
        assert_eq!(&scratch[range.clone()], expected.as_slice());

        let mut out = Vec::new();
        decimate_waveform_buckets_into(&scratch[range.clone()], 128, &mut out);
        let ref_cols = decimate_waveform_buckets(&scratch[range.clone()], 128);
        assert_eq!(out, ref_cols);
        let cap_after_first = out.capacity();
        let ptr_after_first = out.as_ptr();

        decimate_waveform_buckets_into(&scratch[range], 128, &mut out);
        assert_eq!(out, ref_cols);
        assert_eq!(out.capacity(), cap_after_first);
        assert_eq!(out.as_ptr(), ptr_after_first);
    }

    #[test]
    fn adr0181_i8_a8_grid_step_caps_lines_per_axis() {
        use crate::node_editor::{CANVAS_GRID_MAX_LINES_PER_AXIS, compute_canvas_grid_step};

        assert_eq!(CANVAS_GRID_MAX_LINES_PER_AXIS, 40);
        for (bw, bh) in [(1280.0, 720.0), (2560.0, 1440.0), (3840.0, 2160.0)] {
            for zoom in [1.0, 0.5, 0.25, 0.01, f32::NAN] {
                let step = compute_canvas_grid_step(bw, bh, zoom);
                let v_lines = (bw / step).ceil() as usize;
                let h_lines = (bh / step).ceil() as usize;
                assert!(
                    v_lines <= CANVAS_GRID_MAX_LINES_PER_AXIS,
                    "v_lines={v_lines} exceeded cap for ({bw}x{bh}, zoom={zoom}, step={step})"
                );
                assert!(
                    h_lines <= CANVAS_GRID_MAX_LINES_PER_AXIS,
                    "h_lines={h_lines} exceeded cap for ({bw}x{bh}, zoom={zoom}, step={step})"
                );
            }
        }
    }

    #[test]
    fn adr0186_i5_a4_folder_picker_uses_trusted_absolute_paths() {
        let dir = std::env::temp_dir().join(format!("voxid-adr0186-a4-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let file = dir.join("fake-zenity");
        std::fs::write(&file, b"").expect("create temp file");
        let missing = dir.join("missing-zenity");
        let dir_str = dir.to_string_lossy().into_owned();
        let file_str = file.to_string_lossy().into_owned();
        let missing_str = missing.to_string_lossy().into_owned();

        assert_eq!(
            resolve_trusted_binary_path(&[missing_str.as_str(), dir_str.as_str()]),
            None
        );
        assert_eq!(
            resolve_trusted_binary_path(&[
                missing_str.as_str(),
                dir_str.as_str(),
                file_str.as_str(),
            ]),
            Some(file_str.as_str())
        );
        for candidate in TRUSTED_ZENITY_PATHS {
            assert!(
                candidate.starts_with('/'),
                "trusted zenity candidate must be absolute: {candidate}"
            );
        }

        let src = include_str!("app.rs");
        let bare_osascript = ["Command::new(\"", "osascript\")"].concat();
        let bare_zenity = ["Command::new(\"", "zenity\")"].concat();
        assert!(
            !src.contains(&bare_osascript),
            "app.rs must not invoke bare osascript"
        );
        assert!(
            !src.contains(&bare_zenity),
            "app.rs must not invoke bare zenity"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
