//! GPUI 3-pane application shell and vertical stacked 2D waveform view
//! (docs/adr/0004-gpui-shell-and-2d-waveform-view.md).

pub mod actions;
pub mod lifecycle;
pub mod quit_controller;
pub mod state;

pub use self::actions::{AppAction, AppEffect, BridgeEffect, SessionAudioState, StateAction};
pub use self::driver_assets::{
    AudioFilePicker, SystemAudioFilePicker, VIRTUAL_INPUT_PICKER_LABEL,
    VIRTUAL_IO_PAIR_PICKER_LABEL, VIRTUAL_OUTPUT_PICKER_LABEL, matches_virtual_io_pair_query,
};
pub use self::quit_controller::execute_quit_action;
pub use self::state::{
    ContextMenuState, EscapeOutcome, GroupSyncConflictModalState, ModalFocusHandles,
    OnboardingStep, OnboardingWizardState, OverlayKind, OverlayState, TextFocusTarget,
    WorkspaceUiState, step_modal_focus,
};
use crate::degraded::redact_diagnostic_text;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

#[cfg(test)]
pub(in crate::app) use crate::ui::accessibility::wcag_contrast_ratio;
pub(in crate::app) use crate::ui::accessibility::{InteractiveButtonKind, button_target_spec};
#[cfg(test)]
pub(in crate::app) use crate::ui::controls::on_off_toggle_presentation;
pub(in crate::app) use crate::ui::controls::{
    ControlVisualKind, ControlVisualPalette, ControlVisualStyle, OverflowMenuSpec, ZoomControlIds,
    apply_control_height, audio_status_pill_palette, control_visual_palette, on_off_toggle_label,
    overflow_menu_trigger,
};
pub(in crate::app) use crate::ui::icons::{
    ICON_SIZE_SM_PX, ICON_SIZE_XS_PX, render_chevron_icon, render_close_icon,
};
use crate::ui::icons::{IconKind, render_svg_icon};
pub(in crate::app) use crate::ui::overlay::{
    ConfirmDialogFrame, ContextMenuFrame, ModalFrame, ModalFrameSpec, OverflowMenuFrame,
    TooltipCard,
};
pub(in crate::app) use crate::ui::primitives::empty_state_card;
#[cfg(test)]
pub(in crate::app) use crate::ui::tokens::WCAG_AA_MIN_CONTRAST_RATIO;
pub(in crate::app) use crate::ui::tokens::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CARD, BG_DANGER, BG_DANGER_HOVER,
    BG_DROP_BLUE, BG_DROP_GREEN, BG_PANEL, BG_REC_ACTIVE_HOVER, BG_REC_IDLE_ACTIVE,
    BG_REC_IDLE_HOVER, BG_ROW_SELECTED, BG_TRACK, BG_WARN_SURFACE, BG_WINDOW, BORDER_DANGER_HOVER,
    BORDER_REC_DEMO, BORDER_SUBTLE, EQ_CURVE_ACTIVE, EQ_CURVE_ACTIVE_FILL, EQ_CURVE_BYPASS,
    EQ_CURVE_BYPASS_FILL, EQ_GRID_MINOR, SE_SEARCH_BOX_MIN_WIDTH_PX, TEXT_DANGER, TEXT_INFO,
    TEXT_MUTED, TEXT_ON_ACCENT, TEXT_ON_BRIGHT, TEXT_PRIMARY, TEXT_REC_DEMO, TEXT_REC_IDLE,
    TEXT_WARN, WAVE_PEAK_ALPHA, WAVE_PEAK_L, WAVE_PEAK_R, WAVE_RMS_L, WAVE_RMS_R,
    WCAG_TARGET_MIN_PX,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled,
    Window, canvas, div, point, px, quad, rgb, rgba, size,
};
use voxid::asset_catalog::{
    AssetBrowserEmptyState, AssetBrowserFilter, AssetDeck, AssetScanOptions, AudioAssetCatalog,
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
use voxid::edit::{DuckingRuleUpdate, TrackDeck};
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

use crate::bridge::{ConfigReloadOutcome, GuiEngineBridge, IpcRecordingUpdate};
pub(in crate::app) use crate::degraded::{
    DegradedAction, DegradedDiagnosis, DegradedDiagnosisInput, DiagnosisSeverity,
    diagnose_degraded_status,
};
use crate::features::deck_playback::DeckPlaybackView;
pub(crate) use crate::foley_editor::EqCurveCache;
pub use crate::foley_editor::{
    EqCurveSample, FOLEY_EDIT_UNDO_LIMIT, MAX_EQ_CURVE_COLUMNS, WaveformEditSnapshot,
    WaveformEditorSession, eq_norm_x_to_freq, sample_eq_curve_columns, shape_waveform_sample,
};
pub(in crate::app) use crate::node_editor::{DraggedAsset, DraggedChannel, DspParamDragState};
pub use crate::quit_guard::{
    DEFAULT_QUIT_GUARD_PREDICATES, QuitConfirmationChoice, QuitConfirmationPlan,
    QuitConfirmationState, QuitExecutionAction, QuitGuardContext, QuitGuardPredicate,
    QuitGuardReason, QuitRequestOutcome, QuitRequestSource, QuitTargetMode,
    build_quit_confirmation_plan, evaluate_quit_guards, is_quit_shortcut,
    resolve_quit_execution_action, resolve_quit_target_mode,
};

pub(crate) use crate::ui::controls::{
    AlignedRouteSlots, GAIN_DB_READOUT_MIN_W_REM, aligned_route_header_with_widths,
    aligned_route_row_responsive, apply_disabled_feedback, apply_interactive_feedback,
    on_off_toggle, pill_button, pill_button_danger, pill_button_disabled, pill_button_menu_item,
    pill_button_with_icon, render_zoom_controls, route_column_toggle, route_column_widths_px,
    small_icon_toggle, small_toggle, small_toggle_disabled, small_toggle_with_icon, toolbar_group,
};

/// Track selected on the BGM deck when the user has not chosen one: the last active track, or the
/// first one.
fn initial_bgm_selection(deck: &voxid::config::BgmDeckConfig) -> Option<String> {
    deck.active_track_id
        .clone()
        .filter(|id| deck.has_track(id))
        .or_else(|| deck.tracks.first().map(|t| t.id.clone()))
}

mod channels;
mod driver_assets;
mod overlay_state;
mod regions;
#[cfg(test)]
mod tests;
pub mod tray_controller;
mod views;

pub use self::driver_assets::VoiceCalibrationOutcome;
pub use self::regions::UiTickOutcome;
pub(crate) use self::regions::{AppRegionKind, AppRegions, WaveformFrameGate};
pub use self::tray_controller::{
    TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS, apply_tray_resident_hide, apply_tray_resident_show,
};
pub use self::views::bgm_se::{
    BottomDeckCardsLayoutPlan, BottomDeckCardsMode, BottomDeckLayoutPlan,
    DECK_THREE_COLUMN_MIN_WIDTH_PX, DeckPlayingSummary, SE_COMPACT_LIST_THRESHOLD, SE_PAGE_SIZE,
    SeDeckContentState, SeHeaderLayoutPlan, StreamDeckBridgePresentation,
    plan_bottom_deck_cards_layout, plan_bottom_deck_layout, plan_se_header_layout,
    stream_deck_bridge_presentation,
};
pub use self::views::degraded_modal::{DegradedDiagnosisModalState, DegradedRecoveryFeedback};
pub use self::views::eq::{
    EQ_FREQ_AXIS_TICKS, EqAxisLabelAlign, EqAxisTickPlacement, EqBandHandleVisualSpec,
    EqFreqTickSpec, eq_band_handle_norm_pos, eq_band_handle_visual_spec,
    eq_curve_drag_params_from_norm, eq_freq_to_norm_x, parse_eq_freq_input,
    plan_eq_freq_axis_labels, plan_eq_freq_axis_labels_scaled,
};
pub use self::views::inspector::resolve_channel_inspector_role;
pub use self::views::inspector::{
    PaneHeightDragState, PaneHeightDragTarget, apply_pane_height_drag, clamp_deck_height,
    clamp_eq_panel_height, clamp_inspector_height, clamp_split_ratio, effective_panel_height,
    step_pane_height_value,
};
pub use self::views::right_pane::{
    resolve_active_voice_conversion_node, right_pane_toggle_presentation,
};
pub use self::views::settings::{AssetTextField, SettingsTab};
pub use self::views::sidebar::{
    InlineRenameState, PickerKind, SidebarDropTarget, StageRenameState,
};
pub use self::views::top_bar::{
    RecordingTogglePresentation, RecordingToggleStyle, TopBarLayoutPlan, plan_top_bar_layout,
    recording_target_summary, recording_toggle_presentation,
};
pub use self::views::waveform::{
    DecimatedWaveformColumn, TrackMeterLevels, WAVEFORM_MAX_COLUMNS_PER_TRACK, WaveformRenderPlan,
    WaveformToolbarLayoutPlan, decimate_waveform_buckets, decimate_waveform_buckets_into,
    effective_waveform_bucket_count, format_waveform_time_window, linear_to_dbfs,
    meter_db_to_ratio, plan_waveform_render_budget, plan_waveform_toolbar_layout,
    plan_waveform_toolbar_layout_with_buffer, recording_row_title, waveform_max_columns,
    waveform_meter_row_height_px,
};

pub use voxid::ui_state::SidebarTab;

/// Maximum number of graph edit snapshots retained in the Undo/Redo stacks (ADR 0045).
pub const GRAPH_UNDO_LIMIT: usize = 64;

/// Maximum number of recently recorded WAV paths kept for async scan reconciliation (ADR 0070).
pub const PENDING_RECORDED_PATHS_LIMIT: usize = 32;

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
                let scale = f32::from(window.rem_size()) / crate::ui::tokens::BASE_REM_SIZE_PX;
                let text_w = measure_text_width_px(window, &full_text, font_size_px * scale);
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

/// Converts optional CPU percentage into tenths of a percent (`0..=1000`) without heap allocation (ADR 0181).
pub(crate) fn cpu_pct_tenths(pct: Option<f32>) -> Option<u32> {
    pct.filter(|v| v.is_finite())
        .map(|v| (v.clamp(0.0, 100.0) * 10.0).round() as u32)
}

/// Background UI timer interval in milliseconds (~30 fps, ADR 0033).
pub const UI_TICK_INTERVAL_MS: u64 = 33;

#[cfg_attr(not(feature = "native-window"), allow(dead_code))]
#[derive(Debug, Clone)]
pub(crate) struct PendingSeAddRequest {
    pub asset: AudioAssetEntry,
    pub preferred_queue_id: Option<String>,
}

pub(crate) struct SeAddDecodeOutcome {
    pub request: PendingSeAddRequest,
    pub result: Result<voxid::file_source::DecodedAudioClip, String>,
}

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
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    bridge_config_path: PathBuf,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    bridge_runtime_dir: PathBuf,
    /// Reinitialization restarts the in-process test daemon (root ADR 0226 section 11).
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    bridge_in_process_test_daemon: bool,
    pub bridge_reinit_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    pub(crate) bridge_reinit_rx:
        Option<std::sync::mpsc::Receiver<Result<crate::bridge::PreparedBridgeReinit, String>>>,
    disconnected_daemon_lifecycle: crate::tray::DaemonLifecycleState,
    #[cfg(not(target_family = "wasm"))]
    bridge_reinit_spawner: Option<crate::bridge::DaemonSpawnerFn>,
    daemon_log_opener_override: Option<Box<dyn crate::bridge::DaemonLogOpener>>,
    pub last_error: Option<String>,
    pub graph_pan: (f32, f32),
    pub graph_zoom: f32,
    pub waveform_zoom: f32,
    pub waveform_time_zoom: f32,
    pub ui_text_scale: f32,
    pub narrow_reflow_pane: NarrowReflowPane,
    pub(crate) last_viewport_size: Cell<(f32, f32)>,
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
    pub(crate) se_pad_context_menu: Option<(String, f32, f32)>,
    pub(crate) deck_track_context_menu: Option<(TrackDeck, String, f32, f32)>,
    pub channel_context_menu: Option<(ChannelId, f32, f32)>,
    pub(crate) overflow_menu: Option<(&'static str, f32, f32)>,
    pub(crate) add_node_palette_menu: Option<(f32, f32)>,
    pub pending_wire_from: Option<GraphPortRef>,
    pub(crate) next_node_seq: u32,
    pub inline_rename: Option<InlineRenameState>,
    pub active_picker: Option<PickerKind>,
    pub active_picker_replace_channel: Option<ChannelId>,
    audio_file_picker: Box<dyn AudioFilePicker>,
    os_settings_supported_override: Option<bool>,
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
    pub se_add_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    pub(crate) se_add_rx: Option<std::sync::mpsc::Receiver<SeAddDecodeOutcome>>,
    pub(crate) se_add_in_flight: Option<PendingSeAddRequest>,
    pub(crate) se_add_queue: VecDeque<PendingSeAddRequest>,
    pub show_manual_asset_form: bool,
    pub manual_asset_name: String,
    pub manual_asset_path: String,
    pub manual_asset_category: AudioAssetCategory,
    pub active_asset_text_field: Option<AssetTextField>,
    pub asset_text_focus: gpui::FocusHandle,
    /// Asset ID currently loaded for non-persistent preview in the preview slot (ADR 0205).
    pub previewing_asset_input: Option<String>,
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
    /// Whether the three-pane layout shows the bottom deck (root ADR 0232).
    pub show_bottom_deck: bool,
    pub pipeline_add_kind: GraphNodeKind,
    pub profile_rename: Option<(String, String, gpui::FocusHandle)>,
    /// Playback state of the BGM deck and the foley loops (root ADR 0238). The playing BGM track
    /// may differ from the selection after a drop (ADR 0209).
    pub(crate) deck_playback: DeckPlaybackView,
    pub bgm_selected_track_id: Option<String>,
    pub bgm_transition_mode: voxid::config::BgmTransitionMode,
    pub bgm_fade_seconds: f32,
    pub se_selected_queue_id: Option<String>,
    pub se_search_query: String,
    pub se_search_focused: bool,
    pub se_page_index: usize,
    pub se_panel_collapsed: bool,
    pub stage_rename: Option<StageRenameState>,
    pub drag_preview_graph: Option<AudioGraphConfig>,
    pub session_audio: SessionAudioState,
    pub desired_config: VoxidConfig,
    pub undo_stack: VecDeque<VoxidConfig>,
    pub redo_stack: VecDeque<VoxidConfig>,
    pub drag_start_config_snapshot: Option<VoxidConfig>,
    pub selected_graph_nodes: std::collections::BTreeSet<String>,
    pub selected_graph_group: Option<String>,
    pub(crate) marquee_select: Option<((f32, f32), (f32, f32))>,
    pub(crate) group_rename_input: Option<(String, String, gpui::FocusHandle)>,
    window_activation_observed: bool,
    /// Number of `pump_engine_io` calls (root ADR 0228 `I2`, `I3`).
    engine_io_pump_count: u64,
    /// Set when the pump changes preview state; the next `tick_ui` redraws (root ADR 0230).
    pub(crate) preview_ui_dirty: bool,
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
    /// Open restart-GUI-while-recording confirmation (root ADR 0227).
    pub gui_restart_confirmation: Option<crate::quit_guard::GuiRestartConfirmationPlan>,
    pub ui: WorkspaceUiState,
    pub degraded_diagnosis_modal: DegradedDiagnosisModalState,
    pub group_sync_conflict_modal: Option<GroupSyncConflictModalState>,
    pub onboarding_wizard: Option<OnboardingWizardState>,
    pub modal_focus: ModalFocusHandles,
    last_io_diagnostics_poll_ms: Option<u64>,
    pub stop_engine_on_exit: bool,
    quit_committed: bool,
    cpu_sampler: crate::cpu_usage::ProcessCpuSampler,
    cached_se_queue_statuses: Vec<voxid::engine::SeQueueStatusEntry>,
    last_se_queue_poll_ms: Option<u64>,
    /// `None` makes the next tick read the playback state without waiting for the interval.
    last_playback_poll_ms: Option<u64>,
    eq_curve_cache: Rc<RefCell<EqCurveCache>>,
    graph_revision: u64,
    pub(crate) graph_render_cache: RefCell<
        Option<(
            crate::node_editor::NodeGraphCacheKey,
            Rc<crate::node_editor::GraphRenderCache>,
        )>,
    >,
    waveform_scratch_buckets: Rc<RefCell<Vec<WaveformBucket>>>,
    waveform_scratch_cols: Rc<RefCell<Vec<DecimatedWaveformColumn>>>,
    /// Cached child views created by the first `render` (root ADR 0222).
    pub(crate) regions: Option<AppRegions>,
    /// `true` when the last `render` embedded the `WaveformTracks` region as a cached view (root ADR 0222).
    waveform_region_embedded: bool,
    /// Waveform redraw rate persisted in `[ui_layout]` (root ADR 0222).
    pub waveform_refresh_rate: voxid::config::WaveformRefreshRate,
    waveform_frame_gate: WaveformFrameGate,
    /// Recording shown by the recording row: the outer `None` means not recording, the inner
    /// `None` means the output path is unknown (root ADR 0237).
    recording_waveform_source: Option<Option<String>>,
    #[cfg(test)]
    se_queue_poll_count_for_test: usize,
    #[cfg(test)]
    waveform_track_build_count_for_test: Cell<usize>,
    #[cfg(test)]
    channel_row_build_count_for_test: Cell<usize>,
    #[cfg(test)]
    pub(crate) graph_cache_rebuild_count_for_test: Cell<usize>,
    #[cfg(test)]
    pub(crate) node_editor_build_count_for_test: Cell<usize>,
}

impl Drop for VoxidApp {
    fn drop(&mut self) {
        quit_controller::finalize_app_exit(self);
    }
}

impl Render for VoxidApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_RENDER_FRAME);
        self.attach_window(window, cx);
        self.sync_modal_focus_transition(window, cx);
        let rem_px = crate::ui::rem_size_px_for_scale(self.ui_text_scale);
        window.set_rem_size(px(rem_px));
        let vp = window.viewport_size();
        let vp_w: f32 = vp.width.into();
        let vp_h: f32 = vp.height.into();
        let safe_vp_w = if vp_w.is_finite() && vp_w > 0.0 {
            vp_w
        } else {
            1360.0
        };
        let safe_vp_h = if vp_h.is_finite() && vp_h > 0.0 {
            vp_h
        } else {
            860.0
        };
        self.last_viewport_size.set((safe_vp_w, safe_vp_h));
        let reflow = plan_shell_reflow_layout(safe_vp_w, safe_vp_h);
        if self.regions.is_none() {
            let app = cx.entity();
            self.regions = Some(AppRegions::new(&app, cx));
        }
        // Regions are cached only in ThreePane, where every region has a definite size (root ADR 0222).
        self.waveform_region_embedded = reflow.mode == ReflowMode::ThreePane
            && self.state.center_pane_mode.is_waveform_visible();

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
                    if this.close_picker() {
                        changed = true;
                    }
                    if this.close_all_context_menus() {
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
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if is_quit_shortcut(&event.keystroke) {
                    let outcome = this.request_quit(QuitRequestSource::CmdQ);
                    cx.notify();
                    cx.stop_propagation();
                    let _ =
                        quit_controller::handle_quit_request_outcome(outcome, this.tray_active, cx);
                    return;
                }
                if is_settings_shortcut(&event.keystroke) {
                    let had_picker = this.active_picker.is_some();
                    this.toggle_settings_panel();
                    if had_picker && this.active_picker.is_none() {
                        window.focus(&this.root_focus, cx);
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                let key = event.keystroke.key.as_str();
                if key == "tab"
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                {
                    let reverse = event.keystroke.modifiers.shift;
                    let overlay = this.active_overlay_kind();
                    if overlay != OverlayKind::None {
                        if let Some(card) = this.modal_focus.card_focus_for(overlay).cloned() {
                            let ring = this.modal_focus.active_focus_ring.clone();
                            step_modal_focus(&ring, &card, reverse, window, cx);
                        }
                    } else if reverse {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                let cmd_or_ctrl =
                    event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
                if cmd_or_ctrl
                    && !event.keystroke.modifiers.alt
                    && !this.is_text_input_focused()
                    && let Some(delta) = ui_text_scale_shortcut_action(&event.keystroke)
                {
                    match delta {
                        UiTextScaleShortcut::ZoomIn => this.step_ui_text_scale(1.0),
                        UiTextScaleShortcut::ZoomOut => this.step_ui_text_scale(-1.0),
                        UiTextScaleShortcut::Reset => this.reset_ui_text_scale(),
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if cmd_or_ctrl
                    && !event.keystroke.modifiers.alt
                    && event.keystroke.key.eq_ignore_ascii_case("z")
                    && !this.is_text_input_focused()
                {
                    let changed = if event.keystroke.modifiers.shift {
                        this.redo_config()
                    } else {
                        this.undo_config()
                    };
                    if changed {
                        cx.notify();
                    }
                    return;
                }
                if key == "escape" {
                    let dismissed_tooltip = this.dismiss_tooltip();
                    let outcome = this.handle_escape_key();
                    if dismissed_tooltip || outcome != EscapeOutcome::None {
                        cx.notify();
                        cx.stop_propagation();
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
                if this.handle_endpoint_drag_mouse_move(
                    event.position.x.into(),
                    event.position.y.into(),
                    cx,
                ) {
                    cx.stop_propagation();
                }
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
            .child(self.render_top_bar(cx));

        let inline_toast = self.render_chain_toast(cx);
        root = match reflow.mode {
            ReflowMode::ThreePane => {
                let mut next = root.child(
                    div()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .flex()
                        .flex_row()
                        .overflow_hidden()
                        .child(self.cached_region(AppRegionKind::Sidebar))
                        .child(self.render_center_pane(cx))
                        .child(self.cached_region(AppRegionKind::RightPane)),
                );
                if let Some(toast) = inline_toast {
                    next = next.child(toast);
                }
                if self.show_bottom_deck {
                    next = next
                        .child(self.render_pane_height_divider(
                            "deck-height-divider",
                            PaneHeightDragTarget::BottomDeckHeight,
                            cx,
                        ))
                        .child(self.cached_region(AppRegionKind::BottomDeck));
                }
                next
            }
            ReflowMode::SinglePane => {
                let active_pane = self.narrow_reflow_pane;
                let tabs = div()
                    .id("narrow-pane-tabs")
                    .debug_selector(|| "narrow-pane-tabs".to_string())
                    .w_full()
                    .px_2()
                    .py_1()
                    .bg(rgb(BG_PANEL))
                    .border_b_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(
                        [
                            (
                                NarrowReflowPane::Channels,
                                "Channels",
                                "narrow-tab-channels",
                            ),
                            (
                                NarrowReflowPane::Workspace,
                                "Workspace",
                                "narrow-tab-workspace",
                            ),
                            (NarrowReflowPane::Voice, "Voice", "narrow-tab-voice"),
                            (NarrowReflowPane::Deck, "BGM / SE", "narrow-tab-deck"),
                        ]
                        .into_iter()
                        .map(|(pane, label, id)| {
                            let dbg_id = id;
                            pill_button(id, label, active_pane == pane)
                                .debug_selector(move || dbg_id.to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.narrow_reflow_pane = pane;
                                    cx.notify();
                                }))
                        }),
                    );
                let content = match active_pane {
                    NarrowReflowPane::Channels => {
                        self.render_sidebar_for_reflow(true, cx).into_any_element()
                    }
                    NarrowReflowPane::Workspace => self.render_center_pane(cx).into_any_element(),
                    NarrowReflowPane::Voice => self.render_right_pane(cx).into_any_element(),
                    NarrowReflowPane::Deck => self
                        .render_bottom_bgm_se_deck_for_reflow(true, window, cx)
                        .into_any_element(),
                };
                let mut next = root.child(tabs);
                if let Some(toast) = inline_toast {
                    next = next.child(toast);
                }
                next.child(
                    div()
                        .id("narrow-pane-body")
                        .debug_selector(|| "narrow-pane-body".to_string())
                        .flex_1()
                        .min_h(px(0.0))
                        .min_w(px(0.0))
                        .w_full()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(content),
                )
            }
        };

        match self.active_context_menu() {
            Some(ContextMenuState::ConfigProfileMenu) => {
                root = root.child(self.render_config_profile_menu(cx));
            }
            Some(ContextMenuState::Channel { id, x, y }) => {
                if let Some(menu) = self.render_channel_context_menu(id, x, y, window, cx) {
                    root = root.child(menu);
                }
            }
            Some(ContextMenuState::Overflow { menu_id, x, y }) => match menu_id {
                "node-editor-chain-menu" => {
                    root = root.child(self.render_node_editor_chain_menu(x, y, cx));
                }
                "node-editor-view-menu" => {
                    root = root.child(self.render_node_editor_view_menu(x, y, cx));
                }
                "waveform-channels-menu" => {
                    root = root.child(self.render_waveform_channels_menu(x, y, cx));
                }
                "waveform-range-menu" => {
                    root = root.child(self.render_waveform_range_menu(x, y, cx));
                }
                "waveform-view-menu" => {
                    root = root.child(self.render_waveform_view_menu(x, y, cx));
                }
                "sidebar-add-menu" => {
                    root = root.child(self.render_sidebar_add_menu(x, y, cx));
                }
                "se-queues-more-menu" => {
                    root = root.child(self.render_se_queues_more_menu(x, y, cx));
                }
                _ => {}
            },
            Some(ContextMenuState::AddNodePalette { x, y }) => {
                root = root.child(self.render_add_node_palette_menu(x, y, cx));
            }
            Some(ContextMenuState::SePad { button_id, x, y }) => {
                root = root.child(self.render_se_pad_context_menu(button_id, x, y, window, cx));
            }
            Some(ContextMenuState::DeckTrack {
                deck,
                track_id,
                x,
                y,
            }) => {
                root = root
                    .child(self.render_deck_track_context_menu(deck, track_id, x, y, window, cx));
            }
            Some(
                ContextMenuState::Node { .. }
                | ContextMenuState::Edge { .. }
                | ContextMenuState::Group { .. },
            )
            | None => {}
        }

        match self.active_overlay_kind() {
            OverlayKind::None => {}
            OverlayKind::Settings => {
                root = root.child(self.render_settings_panel(cx));
            }
            OverlayKind::ConfigProfileManage => {
                root = root.child(self.render_config_profile_manage_modal(cx));
            }
            OverlayKind::ChainExport => {
                root = root.child(self.render_chain_export_modal(cx));
            }
            OverlayKind::ChainImport => {
                root = root.child(self.render_chain_import_modal(cx));
            }
            OverlayKind::ChainPreview => {
                root = root.child(self.render_chain_preview_modal(cx));
            }
            OverlayKind::FoleyEditor => {
                root = root.child(self.render_foley_editor_modal(cx));
            }
            OverlayKind::DegradedDiagnosis => {
                root = root.child(self.render_degraded_diagnosis_modal(cx));
            }
            OverlayKind::GroupSyncConflict => {
                root = root.child(self.render_group_sync_conflict_modal(cx));
            }
            OverlayKind::Consent => {
                if let Some(prompt) = self.state.consent_prompt.clone() {
                    if self.show_settings_panel
                        && matches!(
                            prompt.action,
                            ConsentAction::UninstallDriver
                                | ConsentAction::UninstallApplication { .. }
                        )
                    {
                        root = root.child(self.render_settings_panel(cx));
                    }
                    root = root.child(self.render_consent_modal(&prompt, cx));
                }
            }
            OverlayKind::OnboardingWizard => {
                if let Some(wizard) = self.onboarding_wizard.clone() {
                    root = root.child(self.render_onboarding_wizard_modal(&wizard, cx));
                }
            }
            OverlayKind::RestartConfirmation => {
                if let Some(confirm) = self.restart_confirmation {
                    root = root.child(self.render_restart_confirmation_modal(confirm, cx));
                }
            }
            OverlayKind::QuitConfirmation => {
                if let Some(confirm) = self.quit_confirmation.clone() {
                    root = root.child(self.render_quit_confirmation_modal(confirm, cx));
                }
            }
            OverlayKind::GuiRestartConfirmation => {
                if let Some(plan) = self.gui_restart_confirmation.clone() {
                    root = root.child(self.render_gui_restart_confirmation_modal(plan, cx));
                }
            }
        }

        if let Some(tooltip_overlay) = self.render_tooltip_overlay(window) {
            root = root.child(tooltip_overlay);
        }

        root
    }
}

/// Top-level shell layout mode selected from viewport width (root ADR 0199).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReflowMode {
    #[default]
    ThreePane,
    SinglePane,
}

/// Active pane displayed when [`ReflowMode::SinglePane`] is active (root ADR 0199).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NarrowReflowPane {
    Channels,
    #[default]
    Workspace,
    Voice,
    Deck,
}

/// Shell layout plan derived purely from viewport dimensions (root ADR 0199).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShellReflowLayoutPlan {
    pub mode: ReflowMode,
    pub sidebar_stacks_vertically: bool,
    pub right_pane_full_width: bool,
    pub center_stacks_eq_in_scroll: bool,
}

/// Computes the shell reflow plan for `(viewport_w, viewport_h)` (root ADR 0199).
#[must_use]
pub fn plan_shell_reflow_layout(viewport_w: f32, viewport_h: f32) -> ShellReflowLayoutPlan {
    let _ = viewport_h;
    let narrow = viewport_w.is_finite()
        && viewport_w > 0.0
        && viewport_w < crate::ui::tokens::SHELL_NARROW_REFLOW_BREAKPOINT_PX;
    if narrow {
        ShellReflowLayoutPlan {
            mode: ReflowMode::SinglePane,
            sidebar_stacks_vertically: true,
            right_pane_full_width: true,
            center_stacks_eq_in_scroll: true,
        }
    } else {
        ShellReflowLayoutPlan {
            mode: ReflowMode::ThreePane,
            sidebar_stacks_vertically: false,
            right_pane_full_width: false,
            center_stacks_eq_in_scroll: false,
        }
    }
}

/// Keyboard shortcut action for adjusting `ui_text_scale` (root ADR 0199).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiTextScaleShortcut {
    ZoomIn,
    ZoomOut,
    Reset,
}

/// Recognizes `Cmd/Ctrl + =/+`, `Cmd/Ctrl + -`, and `Cmd/Ctrl + 0` (root ADR 0199).
#[must_use]
pub fn ui_text_scale_shortcut_action(keystroke: &gpui::Keystroke) -> Option<UiTextScaleShortcut> {
    let modifiers = &keystroke.modifiers;
    if !(modifiers.platform || modifiers.control) || modifiers.alt {
        return None;
    }
    match keystroke.key.as_str() {
        "=" | "+" => Some(UiTextScaleShortcut::ZoomIn),
        "-" | "_" => Some(UiTextScaleShortcut::ZoomOut),
        "0" => Some(UiTextScaleShortcut::Reset),
        _ => None,
    }
}

/// Daemon lifecycle shown after the GUI failed to attach at startup (root ADR
/// 0226 section 3): `Error` for a protocol mismatch, so the diagnosis reports
/// `ProtocolMismatch`, and `Disconnected` for every other failure.
#[must_use]
pub fn startup_failure_lifecycle(
    err: &voxid::engine::EngineError,
) -> crate::tray::DaemonLifecycleState {
    match err {
        voxid::engine::EngineError::ProtocolMismatch { .. } => {
            crate::tray::DaemonLifecycleState::Error {
                message: err.to_string(),
            }
        }
        _ => crate::tray::DaemonLifecycleState::Disconnected,
    }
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

impl VoxidApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let env_val = std::env::var("VOXID_CONFIG").ok();
        let config_path = crate::bridge::resolve_config_path(None, env_val.as_deref());
        Self::new_with_config(cx, config_path)
    }

    pub fn new_with_config(cx: &mut Context<Self>, config_path: PathBuf) -> Self {
        #[cfg(not(target_family = "wasm"))]
        let runtime_dir = voxid::engine::default_runtime_dir();
        #[cfg(target_family = "wasm")]
        let runtime_dir = PathBuf::new();
        Self::new_with_config_and_runtime_dir(cx, config_path, runtime_dir)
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
            #[cfg(not(target_family = "wasm"))]
            None,
        )
    }

    /// Test-friendly constructor that attaches to a daemon running on a thread
    /// of the test process with everything under `runtime_dir`
    /// ([`GuiEngineBridge::startup_for_test`], root ADR 0226 section 11).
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
            #[cfg(not(target_family = "wasm"))]
            None,
        )
    }

    /// Test-friendly constructor with an explicit daemon auto-start spawner used
    /// by startup and reinitialization (root ADR 0220, root ADR 0226).
    #[cfg(not(target_family = "wasm"))]
    pub fn new_with_config_and_runtime_dir_and_spawner_for_test(
        cx: &mut Context<Self>,
        config_path: PathBuf,
        runtime_dir: PathBuf,
        spawner: Option<crate::bridge::DaemonSpawnerFn>,
    ) -> Self {
        Self::new_with_config_and_runtime_dir_inner(cx, config_path, runtime_dir, false, spawner)
    }

    fn new_with_config_and_runtime_dir_inner(
        cx: &mut Context<Self>,
        config_path: PathBuf,
        runtime_dir: PathBuf,
        in_process_test_daemon: bool,
        #[cfg(not(target_family = "wasm"))] reinit_spawner: Option<crate::bridge::DaemonSpawnerFn>,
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

        // Periodic 33 ms (~30 fps) frame tick to feed demo telemetry and drain the SPSC ring.
        // Only notifies GPUI when UI-visible state changed. The engine IO pump (IPC, OBS,
        // I/O stall recovery, debounced save) runs on its own timer (root ADR 0228).
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(UI_TICK_INTERVAL_MS))
                    .await;
                let updated = this.update(cx, |app, cx| {
                    let outcome = app.tick_ui_outcome();
                    app.apply_tick_outcome(outcome, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self::spawn_engine_io_pump(cx);

        let target = if cfg!(target_family = "wasm") {
            RuntimeTarget::BrowserDemo
        } else {
            RuntimeTarget::Native
        };
        let trial_banner = BrowserTrialBannerState::new(target);

        let bridge_config_path = config_path.clone();
        let bridge_runtime_dir = runtime_dir.clone();
        let bridge_in_process_test_daemon = in_process_test_daemon;
        #[cfg(not(target_family = "wasm"))]
        let bridge_reinit_spawner = reinit_spawner;

        let mut last_error = None;
        #[cfg(not(target_family = "wasm"))]
        let mut disconnected_daemon_lifecycle = crate::tray::DaemonLifecycleState::Disconnected;
        #[cfg(target_family = "wasm")]
        let disconnected_daemon_lifecycle = crate::tray::DaemonLifecycleState::Disconnected;
        #[cfg(not(target_family = "wasm"))]
        let mut bridge = match if in_process_test_daemon {
            GuiEngineBridge::startup_for_test(config_path, runtime_dir)
        } else {
            GuiEngineBridge::prepare_reinit(
                config_path,
                runtime_dir,
                crate::bridge::DAEMON_AUTOSTART_TIMEOUT,
                reinit_spawner,
            )
            .map(GuiEngineBridge::finish_reinit)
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
                disconnected_daemon_lifecycle = startup_failure_lifecycle(&err);
                last_error = Some(err.to_string());
                None
            }
        };
        #[cfg(target_family = "wasm")]
        let mut bridge = {
            let _ = (config_path, runtime_dir, in_process_test_daemon);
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

        let bgm_selected_track_id = bridge
            .as_ref()
            .and_then(|b| initial_bgm_selection(&b.config().bgm_deck));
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
            quit_controller::finalize_app_exit(this);
            async {}
        })
        .detach();

        let os_output_mute_backend = default_os_output_mute_backend();
        let (os_output_muted, os_output_mute_supported) =
            Self::probe_os_output_mute_state(os_output_mute_backend.as_ref());

        let desired_config = bridge
            .as_ref()
            .map_or_else(VoxidConfig::default, |b| b.committed_config().clone());
        let session_audio = SessionAudioState {
            master_bypass: state.master_bypass,
        };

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
            bridge_config_path,
            bridge_runtime_dir,
            bridge_in_process_test_daemon,
            bridge_reinit_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            bridge_reinit_rx: None,
            disconnected_daemon_lifecycle,
            #[cfg(not(target_family = "wasm"))]
            bridge_reinit_spawner,
            daemon_log_opener_override: None,
            last_error,
            graph_pan: (ui_layout.graph_pan_x, ui_layout.graph_pan_y),
            graph_zoom: ui_layout.graph_zoom,
            waveform_zoom: ui_layout.waveform_zoom,
            waveform_time_zoom: ui_layout.waveform_time_zoom,
            ui_text_scale: ui_layout.ui_text_scale,
            narrow_reflow_pane: NarrowReflowPane::default(),
            last_viewport_size: Cell::new((1360.0, 860.0)),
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
            se_pad_context_menu: None,
            deck_track_context_menu: None,
            channel_context_menu: None,
            overflow_menu: None,
            add_node_palette_menu: None,
            pending_wire_from: None,
            next_node_seq: 1,
            inline_rename: None,
            active_picker: None,
            active_picker_replace_channel: None,
            audio_file_picker: Box::new(SystemAudioFilePicker),
            os_settings_supported_override: None,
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
            se_add_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            se_add_rx: None,
            se_add_in_flight: None,
            se_add_queue: VecDeque::new(),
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
            show_bottom_deck: ui_layout.show_bottom_deck,
            pipeline_add_kind: GraphNodeKind::NoiseSuppressor,
            profile_rename: None,
            deck_playback: DeckPlaybackView::default(),
            bgm_selected_track_id,
            bgm_transition_mode,
            bgm_fade_seconds,
            se_selected_queue_id: None,
            se_search_query: String::new(),
            se_search_focused: false,
            se_page_index: 0,
            se_panel_collapsed: ui_layout.se_panel_collapsed,
            stage_rename: None,
            drag_preview_graph: None,
            session_audio,
            desired_config,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            drag_start_config_snapshot: None,
            selected_graph_nodes: std::collections::BTreeSet::new(),
            selected_graph_group: None,
            marquee_select: None,
            group_rename_input: None,
            window_activation_observed: false,
            engine_io_pump_count: 0,
            preview_ui_dirty: false,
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
            gui_restart_confirmation: None,
            ui: WorkspaceUiState::default(),
            degraded_diagnosis_modal: DegradedDiagnosisModalState::default(),
            group_sync_conflict_modal: None,
            onboarding_wizard: None,
            modal_focus: ModalFocusHandles::new(cx),
            last_io_diagnostics_poll_ms: None,
            stop_engine_on_exit: false,
            quit_committed: false,
            cpu_sampler: crate::cpu_usage::ProcessCpuSampler::new(),
            cached_se_queue_statuses: Vec::new(),
            last_se_queue_poll_ms: None,
            last_playback_poll_ms: None,
            eq_curve_cache: Rc::new(RefCell::new(EqCurveCache::new())),
            graph_revision: 0,
            graph_render_cache: RefCell::new(None),
            waveform_scratch_buckets: Rc::new(RefCell::new(Vec::new())),
            waveform_scratch_cols: Rc::new(RefCell::new(Vec::new())),
            regions: None,
            waveform_region_embedded: false,
            waveform_refresh_rate: ui_layout.waveform_refresh_rate,
            waveform_frame_gate: WaveformFrameGate::new(),
            recording_waveform_source: None,
            #[cfg(test)]
            se_queue_poll_count_for_test: 0,
            #[cfg(test)]
            waveform_track_build_count_for_test: Cell::new(0),
            #[cfg(test)]
            channel_row_build_count_for_test: Cell::new(0),
            #[cfg(test)]
            graph_cache_rebuild_count_for_test: Cell::new(0),
            #[cfg(test)]
            node_editor_build_count_for_test: Cell::new(0),
        };
        app.apply_ui_layout_config(&ui_layout, &se_queues_for_layout);
        app.project_selected_monitor_device_idx();
        let _ = app.refresh_se_queue_statuses();
        // Before the first frame, so a deck that already plays never shows as stopped (root ADR 0238).
        let _ = app.poll_playback_state(app.now_ms());
        app.refresh_group_sync_conflicts_on_load();
        app
    }

    /// Synchronizes modal focus trapping and nested restore stack when `active_overlay_kind()` changes (root ADR 0200).
    pub(crate) fn sync_modal_focus_transition(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur = self.active_overlay_kind();
        let prev = self.modal_focus.last_active_overlay;
        if cur == prev {
            return;
        }
        self.modal_focus.last_active_overlay = cur;
        self.modal_focus.active_focus_ring.clear();

        if cur == OverlayKind::None {
            let mut restored = None;
            while let Some(handle) = self.modal_focus.focus_restore_stack.pop() {
                if handle.is_rendered(window) {
                    restored = Some(handle);
                    break;
                }
            }
            self.modal_focus.overlay_restore_stack.clear();
            let target = restored.unwrap_or_else(|| self.root_focus.clone());
            window.focus(&target, cx);
            return;
        }

        if let Some(pos) = self
            .modal_focus
            .overlay_restore_stack
            .iter()
            .rposition(|k| *k == cur)
        {
            self.modal_focus.overlay_restore_stack.truncate(pos);
            let popped: Vec<gpui::FocusHandle> =
                self.modal_focus.focus_restore_stack.drain(pos..).collect();
            let mut restored = None;
            for handle in popped.into_iter().rev() {
                if handle.is_rendered(window) {
                    restored = Some(handle);
                    break;
                }
            }
            if let Some(target) = restored {
                window.focus(&target, cx);
            } else if let Some(card) = self.modal_focus.card_focus_for(cur) {
                window.focus(card, cx);
            }
            return;
        }

        let prev_focus = window
            .focused(cx)
            .unwrap_or_else(|| self.root_focus.clone());
        self.modal_focus.overlay_restore_stack.push(prev);
        self.modal_focus.focus_restore_stack.push(prev_focus);
        if let Some(card) = self.modal_focus.card_focus_for(cur) {
            window.focus(card, cx);
        }
    }

    /// Handles `Tab` / `Shift+Tab` inside an active modal card to trap focus within the card (root ADR 0200).
    pub(crate) fn handle_modal_card_tab_key(
        &self,
        event: &KeyDownEvent,
        card_focus: &gpui::FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.keystroke.key.as_str() == "tab"
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.alt
        {
            step_modal_focus(
                &self.modal_focus.active_focus_ring,
                card_focus,
                event.keystroke.modifiers.shift,
                window,
                cx,
            );
            cx.notify();
            cx.stop_propagation();
            return true;
        }
        false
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
        self.set_bottom_deck_visible(clamped.show_bottom_deck);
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
        self.ui_text_scale = clamped.ui_text_scale;
        self.waveform_refresh_rate = clamped.waveform_refresh_rate;
    }

    /// Sets `ui_text_scale`, clamping to `[1.0, 2.0]`, and persists `ui_layout` (root ADR 0199).
    pub fn set_ui_text_scale(&mut self, scale: f32) {
        let clamped = crate::ui::normalize_text_scale(scale);
        if (self.ui_text_scale - clamped).abs() > 1e-5 {
            self.ui_text_scale = clamped;
            self.persist_ui_layout();
        }
    }

    /// Steps `ui_text_scale` by `direction * UI_TEXT_SCALE_STEP`, rounded to one decimal (root ADR 0199).
    pub fn step_ui_text_scale(&mut self, direction: f32) {
        let raw = self.ui_text_scale + direction * voxid::config::UI_TEXT_SCALE_STEP;
        let rounded = (raw * 10.0).round() / 10.0;
        self.set_ui_text_scale(rounded);
    }

    /// Resets `ui_text_scale` to `1.0` and persists `ui_layout` (root ADR 0199).
    pub fn reset_ui_text_scale(&mut self) {
        self.set_ui_text_scale(voxid::config::UI_TEXT_SCALE_DEFAULT);
    }

    /// Returns a clone of the root focus handle for keyboard shortcut integration tests.
    #[must_use]
    pub fn root_focus_handle_for_test(&self) -> gpui::FocusHandle {
        self.root_focus.clone()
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
                self.refresh_group_sync_conflicts_on_load();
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

    /// Returns `true` when asynchronous bridge reinitialization is running (root ADR 0218).
    #[must_use]
    pub fn is_bridge_reinit_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.bridge_reinit_op_id.is_some() || self.bridge_reinit_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.bridge_reinit_op_id.is_some()
        }
    }

    pub(crate) fn apply_reinitialized_bridge(&mut self, new_bridge: GuiEngineBridge) {
        new_bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled);
        self.bridge = Some(new_bridge);
        // The preview belonged to the replaced bridge (root ADR 0230).
        self.clear_preview_state();
        self.sync_desired_from_bridge();
        self.last_error = None;
        let _ = self.drain_bridge_warnings();

        if let Some(b) = &mut self.bridge
            && let Ok(snap) = b.refresh_catalog()
        {
            self.catalog_snapshot = snap;
        }
        let mut monitor_devices = vec!["System Default".to_string(), "None".to_string()];
        for dev in &self.catalog_snapshot.physical_outputs {
            if !monitor_devices.contains(&dev.uid) {
                monitor_devices.push(dev.uid.clone());
            }
        }
        if let Some(b) = &self.bridge
            && let Some(mon) = &b.config().monitor_device
            && !monitor_devices.contains(mon)
        {
            monitor_devices.insert(0, mon.clone());
        }
        self.monitor_devices = monitor_devices;
        self.project_selected_monitor_device_idx();

        self.refresh_preflight();
        let sync_data = self.bridge.as_ref().map(|b| {
            let cfg = b.config();
            let bgm_selected_track_id = initial_bgm_selection(&cfg.bgm_deck);
            (
                cfg.inputs.len() as u32 + 1,
                cfg.groups.len() as u32 + 1,
                b.scan_audio_assets(),
                cfg.recording.output_dir.clone().unwrap_or_default(),
                resolve_effective_recording_target(cfg).0,
                bgm_selected_track_id,
                cfg.bgm_deck.transition_mode,
                cfg.bgm_deck.fade_seconds,
                cfg.ui_layout.clamped(),
                cfg.se_queues.clone(),
            )
        });
        if let Some((
            min_next_ch,
            min_next_grp,
            asset_catalog,
            recording_dir_input,
            recording_target_draft,
            bgm_selected_track_id,
            bgm_transition_mode,
            bgm_fade_seconds,
            ui_layout,
            se_queues,
        )) = sync_data
        {
            self.next_channel_id = self.next_channel_id.max(min_next_ch);
            self.next_group_id = self.next_group_id.max(min_next_grp);
            self.asset_catalog = asset_catalog;
            self.recording_dir_input = recording_dir_input;
            self.recording_target_draft = recording_target_draft;
            self.bgm_selected_track_id = bgm_selected_track_id;
            self.bgm_transition_mode = bgm_transition_mode;
            self.bgm_fade_seconds = bgm_fade_seconds;
            self.apply_ui_layout_config(&ui_layout, &se_queues);
        }
        self.invalidate_playback_state();
    }

    /// Returns the expected [`voxid::engine::RuntimeMode`] when `self.bridge` is `None`:
    /// `AttachedClient` on every native OS (root ADR 0220, root ADR 0226 section 3).
    #[must_use]
    pub fn disconnected_runtime_mode(&self) -> voxid::engine::RuntimeMode {
        #[cfg(target_family = "wasm")]
        {
            voxid::engine::RuntimeMode::WasmInProcess
        }
        #[cfg(not(target_family = "wasm"))]
        {
            voxid::engine::RuntimeMode::AttachedClient
        }
    }

    /// Starts bridge reinitialization using the single shared path for both the diagnosis
    /// modal (`RetryAudioIo`) and tray/modal `RestartDaemon` when `self.bridge` is `None`
    /// (root ADR 0218, root ADR 0220).
    pub(crate) fn start_bridge_reinit(
        &mut self,
        active_action: Option<DegradedAction>,
        in_progress_message: Option<&str>,
    ) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            if self.is_bridge_reinit_in_progress() {
                return false;
            }
            let op_id =
                self.state
                    .loading_tracker
                    .start("Reconnecting audio engine", self.now_ms(), false);
            self.bridge_reinit_op_id = Some(op_id);
            if let Some(action) = active_action {
                self.degraded_diagnosis_modal.active_action = Some(action);
            }
            if let Some(message) = in_progress_message {
                self.degraded_diagnosis_modal.feedback =
                    Some(DegradedRecoveryFeedback::InProgress {
                        message: message.to_string(),
                    });
            }
            let config_path = self.bridge_config_path.clone();
            let runtime_dir = self.bridge_runtime_dir.clone();
            let in_process_test_daemon = self.bridge_in_process_test_daemon;
            let reinit_spawner = self.bridge_reinit_spawner;
            let (tx, rx) = std::sync::mpsc::channel();
            self.bridge_reinit_rx = Some(rx);
            std::thread::spawn(move || {
                let res = if in_process_test_daemon {
                    GuiEngineBridge::prepare_for_test(config_path, runtime_dir)
                } else {
                    GuiEngineBridge::prepare_reinit(
                        config_path,
                        runtime_dir,
                        crate::bridge::DAEMON_AUTOSTART_TIMEOUT,
                        reinit_spawner,
                    )
                };
                let _ = tx.send(res.map_err(|e| e.to_string()));
            });
            true
        }
        #[cfg(target_family = "wasm")]
        {
            let update_modal = active_action.is_some() || in_progress_message.is_some();
            if let Some(action) = active_action {
                self.degraded_diagnosis_modal.active_action = Some(action);
            }
            match GuiEngineBridge::new_wasm(VoxidConfig::default()) {
                Ok(new_bridge) => {
                    self.disconnected_daemon_lifecycle =
                        crate::tray::DaemonLifecycleState::Disconnected;
                    self.apply_reinitialized_bridge(new_bridge);
                    if update_modal {
                        self.finalize_degraded_recovery_action(
                            "Audio engine reconnected.",
                            "Audio engine bridge is unavailable",
                        );
                    }
                    true
                }
                Err(err) => {
                    let detail = err.to_string();
                    if update_modal {
                        self.degraded_diagnosis_modal.active_action = None;
                    }
                    self.last_error = Some(detail.clone());
                    self.disconnected_daemon_lifecycle = crate::tray::DaemonLifecycleState::Error {
                        message: detail.clone(),
                    };
                    if update_modal {
                        self.degraded_diagnosis_modal.feedback =
                            Some(DegradedRecoveryFeedback::Failed {
                                message: format!("Audio engine bridge is unavailable: {detail}"),
                            });
                    }
                    false
                }
            }
        }
    }

    pub(crate) fn poll_bridge_reinit(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.bridge_reinit_rx else {
                return false;
            };
            let outcome = match rx.try_recv() {
                Ok(res) => res,
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(
                    "Audio engine bridge reinitialization worker disconnected unexpectedly."
                        .to_string(),
                ),
            };
            self.bridge_reinit_rx = None;
            if let Some(op_id) = self.bridge_reinit_op_id.take() {
                self.state.loading_tracker.finish(op_id);
            }
            let should_update_modal = self.degraded_diagnosis_modal.open
                || self.degraded_diagnosis_modal.active_action.is_some();
            match outcome {
                Ok(prepared) => {
                    self.disconnected_daemon_lifecycle =
                        crate::tray::DaemonLifecycleState::Disconnected;
                    let new_bridge = GuiEngineBridge::finish_reinit(prepared);
                    self.apply_reinitialized_bridge(new_bridge);
                    if should_update_modal {
                        self.finalize_degraded_recovery_action(
                            "Audio engine reconnected.",
                            "Audio engine bridge is unavailable",
                        );
                    }
                }
                Err(detail) => {
                    self.degraded_diagnosis_modal.active_action = None;
                    self.last_error = Some(detail.clone());
                    self.disconnected_daemon_lifecycle = crate::tray::DaemonLifecycleState::Error {
                        message: detail.clone(),
                    };
                    if should_update_modal {
                        self.degraded_diagnosis_modal.feedback =
                            Some(DegradedRecoveryFeedback::Failed {
                                message: format!("Audio engine bridge is unavailable: {detail}"),
                            });
                    }
                }
            }
            true
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    pub fn tick_loading(&mut self) -> bool {
        let mut dirty = self.poll_bridge_reinit();
        dirty |= self.poll_buffer_switch();
        dirty |= self.poll_config_watch();
        dirty |= self.poll_asset_scan();
        dirty |= self.poll_external_asset_import();
        dirty |= self.poll_se_add();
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
    ///
    /// Compatibility wrapper equal to `app_dirty || waveform_dirty` of
    /// [`Self::tick_ui_outcome`] (root ADR 0222 I3).
    pub fn tick_ui(&mut self) -> bool {
        let outcome = self.tick_ui_outcome();
        outcome.app_dirty || outcome.waveform_dirty
    }

    /// Runs one periodic UI tick and splits the redraw need into a root redraw
    /// (`app_dirty`) and a waveform-region-only redraw (`waveform_dirty`) gated by
    /// [`voxid::config::WaveformRefreshRate`] (root ADR 0222).
    pub fn tick_ui_outcome(&mut self) -> UiTickOutcome {
        if !self.window_visible {
            let _ = self.poll_bridge_reinit();
            let _ = self.poll_daemon_restart();
            let _ = self.poll_config_watch();
            let _ = self.dispatch_effect(BridgeEffect::FlushDebouncedSave);
            return UiTickOutcome::default();
        }
        let waveform_updated = self.tick_waveform();
        let mut dirty = self.tick_loading();
        dirty |= self.poll_daemon_restart();
        dirty |= std::mem::take(&mut self.preview_ui_dirty);
        // Moves the playhead of the waveform editor.
        dirty |= self
            .foley_editor
            .as_ref()
            .is_some_and(|session| session.preview_playing);
        if let Some(bridge) = &mut self.bridge {
            match bridge.take_ipc_recording_update() {
                Some(IpcRecordingUpdate::Changed(status)) => {
                    if status.recording_active {
                        self.state.audio_status = status;
                        self.recording_status_notice = None;
                    } else {
                        self.handle_recording_stopped(status);
                    }
                    dirty = true;
                }
                // A new second marks the root dirty below.
                Some(IpcRecordingUpdate::Elapsed(ms)) => {
                    self.state.audio_status.recording_elapsed_ms = ms;
                }
                None if bridge.is_runtime_recording_active() => {
                    self.state.audio_status = bridge.status();
                }
                None => {}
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
        dirty |= self.poll_playback_state(now_ms);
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
        let waveform_dirty =
            self.waveform_frame_gate
                .on_tick(waveform_updated, dirty, self.waveform_refresh_rate);
        UiTickOutcome {
            app_dirty: dirty,
            waveform_dirty,
        }
    }

    /// Notifies the root for `app_dirty`, otherwise only the `WaveformTracks` region for
    /// `waveform_dirty` (root ADR 0222). Falls back to the root before the regions exist or
    /// while the waveform region is not embedded as a cached view.
    pub fn apply_tick_outcome(&mut self, outcome: UiTickOutcome, cx: &mut Context<Self>) {
        if outcome.app_dirty {
            cx.notify();
            return;
        }
        if !outcome.waveform_dirty {
            return;
        }
        match self.regions.as_ref() {
            Some(regions) if self.waveform_region_embedded => {
                regions.waveform_tracks.update(cx, |_, cx| cx.notify());
            }
            _ => cx.notify(),
        }
    }

    /// Sets the waveform refresh rate and persists `ui_layout` (root ADR 0222).
    pub fn set_waveform_refresh_rate(&mut self, rate: voxid::config::WaveformRefreshRate) {
        if self.waveform_refresh_rate != rate {
            self.waveform_refresh_rate = rate;
            self.persist_ui_layout();
        }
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

        Some(
            TooltipCard::new(
                x,
                y,
                crate::tooltip::TOOLTIP_MAX_WIDTH_PX,
                content.title.clone(),
            )
            .description(content.description.clone()),
        )
    }

    /// Layout style of the cached view for `kind`; mirrors the region's outer `div` (root ADR 0222).
    fn region_cached_style(&self, kind: AppRegionKind) -> gpui::StyleRefinement {
        let style = gpui::StyleRefinement::default();
        match kind {
            AppRegionKind::Sidebar => style.w(px(views::sidebar::SIDEBAR_WIDTH_PX)).h_full(),
            AppRegionKind::RightPane if self.state.right_pane_collapsed => {
                style.w(px(0.0)).h_full()
            }
            AppRegionKind::RightPane => style
                .w(px(views::right_pane::RIGHT_PANE_WIDTH_PX))
                .h_full()
                .flex_shrink_0(),
            AppRegionKind::BottomDeck => style
                .w_full()
                .h(px(self.bottom_deck_effective_height_px()))
                .flex_shrink_0(),
            AppRegionKind::NodeEditor | AppRegionKind::WaveformTracks => {
                style.flex_1().min_h(px(0.0)).w_full()
            }
        }
    }

    /// Embeds the region `kind` as a cached child view (root ADR 0222).
    pub(in crate::app) fn cached_region(&self, kind: AppRegionKind) -> gpui::AnyElement {
        let regions = self
            .regions
            .as_ref()
            .expect("regions are created at the start of VoxidApp::render");
        let entity = match kind {
            AppRegionKind::Sidebar => &regions.sidebar,
            AppRegionKind::NodeEditor => &regions.node_editor,
            AppRegionKind::RightPane => &regions.right_pane,
            AppRegionKind::BottomDeck => &regions.bottom_deck,
            AppRegionKind::WaveformTracks => &regions.waveform_tracks,
        };
        entity
            .clone()
            .cached(self.region_cached_style(kind))
            .into_any_element()
    }

    /// Renders the content of the cached region `kind` (root ADR 0222).
    pub(crate) fn render_region(
        &mut self,
        kind: AppRegionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let content = match kind {
            AppRegionKind::Sidebar => self.render_sidebar(cx).into_any_element(),
            AppRegionKind::NodeEditor => self.render_node_editor(cx).into_any_element(),
            AppRegionKind::RightPane => self.render_right_pane(cx).into_any_element(),
            AppRegionKind::BottomDeck => self
                .render_bottom_bgm_se_deck(window, cx)
                .into_any_element(),
            AppRegionKind::WaveformTracks => self.render_waveform_scroll(false, cx),
        };
        regions::region_frame(content)
    }

    /// Registers window-level lifecycle callbacks once per attachment (root ADR 0178 Phase 4).
    pub fn attach_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        lifecycle::attach_window(self, window, cx);
    }
}

pub use self::driver_assets::OsMuteTapFallbackGuard;
#[cfg(not(target_family = "wasm"))]
pub(in crate::app) use self::driver_assets::pick_directory_via_system_dialog;
#[cfg(test)]
pub(in crate::app) use self::driver_assets::resolve_trusted_binary_path;
pub use self::views::bgm_se::{
    DECK_COLUMN_GAP_PX, DECK_LEFT_COLUMN_WEIGHT, DECK_OUTER_PADDING_X_PX, DECK_OUTER_PADDING_Y_PX,
    DECK_RIGHT_COLUMN_WEIGHT, DECK_TWO_COLUMN_MIN_WIDTH_PX, PLAYBACK_POLL_INTERVAL_MS,
    SE_QUEUE_POLL_INTERVAL_MS,
};
pub use self::views::eq::{
    EQ_AXIS_CHAR_WIDTH_PX, EQ_AXIS_LABEL_MIN_GAP_PX, EQ_CURVE_MIN_HEIGHT_PX,
    EQ_FREQ_AXIS_HEIGHT_PX, eq_band_uses_q_vertical_axis,
};
pub use self::views::inspector::{MAIN_PANE_MIN_HEIGHT_PX, PANE_DIVIDER_HEIGHT_PX};
pub(in crate::app) use self::views::sidebar::DragAssetGhost;
pub use self::views::sidebar::SIDEBAR_LIST_MIN_HEIGHT_PX;
pub(in crate::app) use self::views::top_bar::gain_db_from_bar_x;
#[cfg(test)]
pub(in crate::app) use self::views::top_bar::{gain_bar_ratio, vox_monogram_color_at};
pub use self::views::waveform::{
    METER_CLIP_THRESHOLD_DB, METER_FIXED_CHROME_PX, METER_IO_LABEL_FONT_PX, METER_MAX_DB,
    METER_MIN_DB, METER_SCALE_LABEL_COUNT, METER_SCALE_LABEL_FONT_PX, METER_SCALE_TICKS_DB,
    WAVEFORM_COLUMN_STEP_COARSE_PX, WAVEFORM_COLUMN_STEP_DEFAULT_PX,
    WAVEFORM_COLUMN_STEP_DETAIL_PX, WAVEFORM_COLUMN_STEP_PX, WAVEFORM_FRAME_QUAD_BUDGET,
    WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX, WAVEFORM_TOOLBAR_WITH_BUFFER_SINGLE_ROW_MIN_WIDTH_PX,
};
#[cfg(test)]
pub(in crate::app) use self::views::waveform::{
    WaveformScrollIntent, append_trailing_waveform_buckets, clamp_waveform_rms_height,
    classify_waveform_scroll, format_meter_readout, primary_waveform_scroll_delta,
    scroll_waveform_zoom, waveform_amplitude_ratio,
};
