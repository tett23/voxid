//! Shared UI foundation: design tokens, accessibility helpers, icons, primitives, controls,
//! overlays, and interactive component catalog (root ADR 0178).

pub mod accessibility;
pub mod catalog;
pub mod controls;
pub mod icons;
pub mod overlay;
pub mod primitives;
pub mod tokens;

pub use accessibility::{
    ButtonTargetSpec, InteractiveButtonKind, ScaledButtonMetrics, button_target_spec,
    meets_wcag_aa, normalize_layout_scale, scaled_button_metrics, wcag_contrast_ratio,
    wcag_relative_luminance,
};
pub use catalog::{
    ALL_CATALOG_STATES, CatalogEntry, CatalogLayer, CatalogOverlayPreview, ContrastPair,
    DEFAULT_CATALOG_ENTRIES, UiCatalog, UiCatalogView,
};
pub use controls::{
    AlignedRouteSlots, ButtonVariant, ControlVisualKind, ControlVisualPalette, ControlVisualStyle,
    OnOffTogglePresentation, ROUTE_COL_GAP_PX, ROUTE_STEP_COL_W, ROUTE_TAP_COL_W,
    ROUTE_TOGGLE_COL_W, ZoomControlIds, aligned_route_header, aligned_route_row,
    apply_button_feedback, apply_disabled_feedback, apply_interactive_feedback,
    audio_status_pill_palette, button, button_disabled, button_scaled, button_shell,
    button_with_icon, control_visual_palette, icon_button, labeled_toolbar_row, on_off_toggle,
    on_off_toggle_button, on_off_toggle_label, on_off_toggle_presentation, on_off_toggle_scaled,
    pill_button, pill_button_colors, pill_button_danger, pill_button_disabled,
    pill_button_menu_item, pill_button_scaled, pill_button_with_icon, pill_icon_button,
    render_zoom_controls, route_column_toggle, small_icon_toggle, small_toggle,
    small_toggle_disabled, small_toggle_scaled, small_toggle_with_icon, status_badge,
    toggle_button, toolbar_divider, toolbar_group,
};
pub use icons::{
    ICON_SIZE_MD_PX, ICON_SIZE_SM_PX, ICON_SIZE_XS_PX, IconKind, render_chevron_icon,
    render_close_icon, render_svg_icon,
};
pub use overlay::{
    ConfirmDialogFrame, ContextMenuFrame, ModalFrame, ModalFrameSpec, ToastBanner, TooltipCard,
};
pub use primitives::{
    BadgeTone, badge, badge_colors, divider_horizontal, divider_vertical, empty_state_card,
    monospace_readout, panel_card, section_header,
};
pub use tokens::*;
