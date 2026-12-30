//! Shared UI foundation: design tokens, accessibility helpers, icons, primitives, controls,
//! overlays, and interactive component catalog (root ADR 0178).

pub mod accessibility;
pub mod catalog;
pub mod controls;
pub mod ia;
pub mod icons;
pub mod overlay;
pub mod primitives;
pub mod tokens;

pub use accessibility::{
    ButtonTargetSpec, InteractiveButtonKind, ScaledButtonMetrics, TextSpacingSpec,
    WCAG_NON_TEXT_MIN_CONTRAST_RATIO, button_target_spec, control_height_px, meets_wcag_aa,
    meets_wcag_non_text_contrast, normalize_layout_scale, normalize_text_scale, rem_from_base_px,
    rem_size_px_for_scale, scaled_button_metrics, wcag_contrast_ratio, wcag_relative_luminance,
};
pub use catalog::{
    ALL_CATALOG_STATES, CatalogEntry, CatalogLayer, CatalogOverlayPreview, ContrastPair,
    DEFAULT_CATALOG_ENTRIES, UiCatalog, UiCatalogView,
};
pub use controls::{
    AddNodePaletteMenuSpec, AlignedRouteSlots, ButtonVariant, CONTROL_HEIGHT_EXCEPTIONS,
    CollapsibleDetailsSpec, ControlHeightException, ControlVisualKind, ControlVisualPalette,
    ControlVisualStyle, GAIN_DB_READOUT_MIN_W_REM, OnOffTogglePresentation, OverflowMenuSpec,
    ROUTE_COL_GAP_PX, ROUTE_LABEL_MIN_W_PX, ROUTE_STEP_COL_REM, ROUTE_TAP_COL_REM,
    ROUTE_TOGGLE_COL_REM, RouteColumnWidthsPx, ZOOM_LABEL_MIN_W_REM, ZoomControlIds,
    add_node_palette_trigger, aligned_route_header, aligned_route_header_with_widths,
    aligned_route_row, aligned_route_row_responsive, apply_button_feedback, apply_control_height,
    apply_disabled_feedback, apply_focus_ring, apply_interactive_feedback,
    audio_status_pill_palette, button, button_disabled, button_scaled, button_shell,
    button_with_content, button_with_icon, collapsible_details, collapsible_details_toggle,
    control_visual_palette, icon_button, labeled_toolbar_row, on_off_toggle, on_off_toggle_button,
    on_off_toggle_label, on_off_toggle_presentation, on_off_toggle_scaled, overflow_menu_trigger,
    pill_button, pill_button_colors, pill_button_danger, pill_button_disabled,
    pill_button_menu_item, pill_button_scaled, pill_button_with_icon, pill_icon_button,
    render_zoom_controls, route_column_toggle, route_column_widths_px, small_icon_toggle,
    small_toggle, small_toggle_disabled, small_toggle_scaled, small_toggle_with_icon, status_badge,
    toggle_button, toolbar_divider, toolbar_group,
};
pub use ia::{
    ADD_NODE_GROUP_ITEM_ID, NodePaletteCategory, REGION_DENSITY_BUDGETS, RegionDensityBudget,
    UiRegionId, UiTier, add_node_item_id, region_density_budget,
};
pub use icons::{
    ICON_SIZE_MD_PX, ICON_SIZE_SM_PX, ICON_SIZE_XS_PX, IconKind, render_chevron_icon,
    render_close_icon, render_svg_icon,
};
pub use overlay::{
    AddNodePaletteMenuFrame, ConfirmDialogFrame, ContextMenuFrame, ModalFrame, ModalFrameSpec,
    OverflowMenuFrame, RectF32, ToastBanner, ToastPlacement, TooltipCard, clamp_modal_card_bounds,
    resolve_toast_placement,
};
pub use primitives::{
    BadgeTone, badge, badge_colors, divider_horizontal, divider_vertical, empty_state_card,
    monospace_readout, panel_card, section_header,
};
pub use tokens::*;
