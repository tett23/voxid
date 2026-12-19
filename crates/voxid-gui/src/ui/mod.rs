//! Shared UI foundation: design tokens, accessibility helpers, icons, primitives, controls, and
//! overlays (root ADR 0178).

pub mod accessibility;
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
pub use controls::{
    ButtonVariant, ControlVisualKind, ControlVisualPalette, ControlVisualStyle,
    OnOffTogglePresentation, ZoomControlIds, apply_button_feedback, audio_status_pill_palette,
    button, button_disabled, button_scaled, button_shell, button_with_icon, control_visual_palette,
    icon_button, on_off_toggle_button, on_off_toggle_label, on_off_toggle_presentation,
    pill_button_colors, status_badge, toggle_button,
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
