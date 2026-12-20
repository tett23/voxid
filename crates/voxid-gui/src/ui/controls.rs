//! Standardized button, toggle, and badge controls and ADR 0179 visual feedback palettes
//! (root ADR 0056, root ADR 0151, root ADR 0178, root ADR 0179).

use gpui::{
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, px, rgb,
};

use crate::ui::accessibility::{InteractiveButtonKind, button_target_spec, scaled_button_metrics};
use crate::ui::ia::NodePaletteCategory;
use crate::ui::icons::{
    ICON_SIZE_MD_PX, ICON_SIZE_XS_PX, IconKind, render_chevron_icon, render_svg_icon,
};
use crate::ui::primitives::{BadgeTone, badge_colors};
use crate::ui::tokens::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CARD, BG_CONTROL_ACTIVE,
    BG_CONTROL_HOVER, BG_DANGER, BG_DANGER_ACTIVE, BG_DANGER_HOVER, BG_GHOST_ACTIVE,
    BG_GHOST_HOVER, BG_SELECTED, BG_SELECTED_ACTIVE, BG_SELECTED_HOVER, BG_TOGGLE_OFF,
    BG_TOGGLE_OFF_ACTIVE, BG_TOGGLE_OFF_HOVER, BG_TRACK, BORDER_DANGER_HOVER, BORDER_HOVER,
    BORDER_SELECTED_HOVER, BORDER_SUBTLE, SPACE_XS_PX, TEXT_MUTED, TEXT_ON_ACCENT, TEXT_PRIMARY,
    WCAG_TARGET_MIN_PX,
};

/// Visual variant for standardized buttons (root ADR 0178).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Danger,
    Ghost,
}

impl ButtonVariant {
    /// Maps a [`ButtonVariant`] onto its corresponding ADR 0179 [`ControlVisualKind`].
    #[must_use]
    pub const fn to_control_visual_kind(self) -> ControlVisualKind {
        match self {
            ButtonVariant::Primary => ControlVisualKind::Selected,
            ButtonVariant::Secondary => ControlVisualKind::Secondary,
            ButtonVariant::Danger => ControlVisualKind::Danger,
            ButtonVariant::Ghost => ControlVisualKind::MenuItem,
        }
    }
}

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

/// Full state palette applied to interactive controls (ADR 0179).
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

/// Returns `(border_color, bg_color)` for active/inactive pill buttons (ADR 0102).
#[must_use]
pub const fn pill_button_colors(active: bool) -> (u32, u32) {
    (
        if active { ACCENT_BLUE } else { BORDER_SUBTLE },
        if active { BG_SELECTED } else { BG_CARD },
    )
}

/// Element IDs passed to zoom control clusters (ADR 0151).
pub struct ZoomControlIds {
    pub zoom_out: &'static str,
    pub label: &'static str,
    pub zoom_in: &'static str,
    pub reset: &'static str,
}

/// Visual presentation values for binary ON/OFF toggles (ADR 0110).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnOffTogglePresentation {
    pub label: &'static str,
    pub active: bool,
    pub bg_color: u32,
    pub hover_bg_color: u32,
    pub border_color: u32,
    pub text_color: u32,
}

/// Returns `"ON"` when `enabled`, otherwise `"OFF"` (ADR 0110).
#[must_use]
pub const fn on_off_toggle_label(enabled: bool) -> &'static str {
    if enabled { "ON" } else { "OFF" }
}

/// Computes the presentation model for an ON/OFF toggle from `control_visual_palette`.
#[must_use]
pub const fn on_off_toggle_presentation(enabled: bool) -> OnOffTogglePresentation {
    let palette = control_visual_palette(ControlVisualKind::SmallToggle { active: enabled });
    let border_color = match palette.default.border_color {
        Some(c) => c,
        None => BORDER_SUBTLE,
    };
    OnOffTogglePresentation {
        label: on_off_toggle_label(enabled),
        active: enabled,
        bg_color: palette.default.bg_color,
        hover_bg_color: palette.hover.bg_color,
        border_color,
        text_color: palette.default.text_color,
    }
}

/// Applies standardized pointer, hover, and active feedback to a `ui::controls` element.
pub fn apply_button_feedback(
    el: gpui::Stateful<gpui::Div>,
    palette: ControlVisualPalette,
) -> gpui::Stateful<gpui::Div> {
    if palette.is_disabled {
        return el.cursor_default().opacity(0.5);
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

/// Builds the base layout shell for a pill-sized button scaled by `scale`.
pub fn button_shell(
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

/// Builds an interactive text button styled by [`ButtonVariant`].
pub fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
) -> gpui::Stateful<gpui::Div> {
    button_scaled(id, label, variant, 1.0)
}

/// Builds a zoom-scaled interactive text button styled by [`ButtonVariant`].
pub fn button_scaled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let palette = control_visual_palette(variant.to_control_visual_kind());
    let el = button_shell(
        id,
        palette.default.border_color.unwrap_or(BORDER_SUBTLE),
        palette.default.bg_color,
        palette.default.text_color,
        scale,
    );
    apply_button_feedback(el, palette).child(label.into())
}

/// Builds a disabled button with frozen ADR 0179 feedback.
pub fn button_disabled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let palette = control_visual_palette(ControlVisualKind::Disabled);
    apply_button_feedback(
        button_shell(
            id,
            palette.default.border_color.unwrap_or(BORDER_SUBTLE),
            palette.default.bg_color,
            palette.default.text_color,
            1.0,
        ),
        palette,
    )
    .child(label.into())
}

/// Builds a compact icon-only button meeting ADR 0056 minimum target dimensions.
pub fn icon_button(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    variant: ButtonVariant,
) -> gpui::Stateful<gpui::Div> {
    let spec = button_target_spec(InteractiveButtonKind::SmallIconToggle);
    let palette = control_visual_palette(variant.to_control_visual_kind());
    apply_button_feedback(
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

/// Builds an interactive button containing a leading icon and text label.
pub fn button_with_icon(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
) -> gpui::Stateful<gpui::Div> {
    let palette = control_visual_palette(variant.to_control_visual_kind());
    let el = button_shell(
        id,
        palette.default.border_color.unwrap_or(BORDER_SUBTLE),
        palette.default.bg_color,
        palette.default.text_color,
        1.0,
    );
    apply_button_feedback(el, palette)
        .child(icon)
        .child(label.into())
}

/// Builds a zoom-scaled small toggle button styled by ADR 0179 `SmallToggle`.
pub fn toggle_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let m = scaled_button_metrics(InteractiveButtonKind::SmallToggle, scale);
    let palette = control_visual_palette(ControlVisualKind::SmallToggle { active });
    apply_button_feedback(
        div()
            .id(id.into())
            .min_w(px(m.min_width_px))
            .min_h(px(m.min_height_px))
            .px(px(m.pad_x_px))
            .py(px(m.pad_y_px))
            .rounded_sm()
            .border_1()
            .border_color(rgb(palette.default.border_color.unwrap_or(BORDER_SUBTLE)))
            .bg(rgb(palette.default.bg_color))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(m.gap_px))
            .text_size(px(m.font_size_px))
            .text_color(rgb(palette.default.text_color)),
        palette,
    )
    .child(label.into())
}

/// Builds a binary `"ON"` / `"OFF"` toggle button with a matching `debug_selector`.
pub fn on_off_toggle_button(
    id: impl Into<SharedString>,
    enabled: bool,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let dbg_id = id.to_string();
    toggle_button(id, on_off_toggle_label(enabled), enabled, scale)
        .debug_selector(move || dbg_id.clone())
}

/// Builds an identifiable status badge pill with a `debug_selector`.
pub fn status_badge(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    tone: BadgeTone,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let dbg_id = id.to_string();
    let (bg, border, text) = badge_colors(tone);
    div()
        .id(id)
        .debug_selector(move || dbg_id.clone())
        .px_1()
        .rounded_sm()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_xs()
        .text_color(rgb(text))
        .child(label.into())
}

/// Thin public alias for [`apply_button_feedback`] matching existing feature call sites (ADR 0179).
pub fn apply_disabled_feedback(el: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    el.cursor_default().opacity(0.5)
}

/// Thin public alias for [`apply_button_feedback`] matching existing feature call sites (ADR 0179).
pub fn apply_interactive_feedback(
    el: gpui::Stateful<gpui::Div>,
    palette: ControlVisualPalette,
) -> gpui::Stateful<gpui::Div> {
    apply_button_feedback(el, palette)
}

/// Builds a pill button styled as [`ButtonVariant::Primary`] when `active`, else [`ButtonVariant::Secondary`].
pub fn pill_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    pill_button_scaled(id, label, active, 1.0)
}

/// Builds a zoom-scaled pill button styled as `Primary` when `active`, else `Secondary`.
pub fn pill_button_scaled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let variant = if active {
        ButtonVariant::Primary
    } else {
        ButtonVariant::Secondary
    };
    button_scaled(id, label, variant, scale)
}

/// Builds a danger-styled pill button.
pub fn pill_button_danger(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    button(id, label, ButtonVariant::Danger)
}

/// Builds a ghost-styled context menu item pill button.
pub fn pill_button_menu_item(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    button(id, label, ButtonVariant::Ghost)
}

/// Builds a pill button with a leading icon and text label.
pub fn pill_button_with_icon(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let variant = if active {
        ButtonVariant::Primary
    } else {
        ButtonVariant::Secondary
    };
    button_with_icon(id, icon, label, variant)
}

/// Builds a disabled pill button with frozen ADR 0179 feedback.
pub fn pill_button_disabled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    button_disabled(id, label)
}

/// Builds a compact icon-only toggle button meeting ADR 0056 minimum target dimensions.
pub fn small_icon_toggle(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let variant = if active {
        ButtonVariant::Primary
    } else {
        ButtonVariant::Secondary
    };
    icon_button(id, icon, variant)
}

/// Builds a small toggle button at default scale (`1.0`).
pub fn small_toggle(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    toggle_button(id, label, active, 1.0)
}

/// Builds a zoom-scaled small toggle button.
pub fn small_toggle_scaled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    toggle_button(id, label, active, scale)
}

/// Builds a small toggle button with a leading icon and text label.
pub fn small_toggle_with_icon(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let m = scaled_button_metrics(InteractiveButtonKind::SmallToggle, 1.0);
    let palette = control_visual_palette(ControlVisualKind::SmallToggle { active });
    apply_button_feedback(
        div()
            .id(id.into())
            .min_w(px(m.min_width_px))
            .min_h(px(m.min_height_px))
            .px(px(m.pad_x_px))
            .py(px(m.pad_y_px))
            .rounded_sm()
            .border_1()
            .border_color(rgb(palette.default.border_color.unwrap_or(BORDER_SUBTLE)))
            .bg(rgb(palette.default.bg_color))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(m.gap_px))
            .text_size(px(m.font_size_px))
            .text_color(rgb(palette.default.text_color)),
        palette,
    )
    .child(icon)
    .child(label.into())
}

/// Builds a binary `"ON"` / `"OFF"` toggle button at default scale (`1.0`).
pub fn on_off_toggle(id: impl Into<SharedString>, enabled: bool) -> gpui::Stateful<gpui::Div> {
    on_off_toggle_button(id, enabled, 1.0)
}

/// Builds a zoom-scaled binary `"ON"` / `"OFF"` toggle button.
pub fn on_off_toggle_scaled(
    id: impl Into<SharedString>,
    enabled: bool,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    on_off_toggle_button(id, enabled, scale)
}

/// Builds a pill-sized icon-only button matching the standardized button feedback palette.
pub fn pill_icon_button(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let kind = if active {
        ControlVisualKind::Selected
    } else {
        ControlVisualKind::Secondary
    };
    let palette = control_visual_palette(kind);
    apply_button_feedback(
        button_shell(
            id,
            palette.default.border_color.unwrap_or(BORDER_SUBTLE),
            palette.default.bg_color,
            palette.default.text_color,
            1.0,
        )
        .px_2()
        .flex_shrink_0(),
        palette,
    )
    .child(icon)
}

/// Builds a disabled compact toggle button with frozen ADR 0179 feedback.
pub fn small_toggle_disabled(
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

/// Fixed column widths and inter-column gap (px) for aligned inspector routing rows (ADR 0056 >= 24.0 px).
pub const ROUTE_TOGGLE_COL_W: f32 = 40.0;
pub const ROUTE_TAP_COL_W: f32 = 44.0;
pub const ROUTE_STEP_COL_W: f32 = 30.0;
pub const ROUTE_COL_GAP_PX: f32 = 4.0;

/// Horizontal wrapping row container for labeled toolbar groups.
pub fn labeled_toolbar_row() -> gpui::Div {
    div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
}

/// Labeled toolbar section pairing a muted `text_xs` non-wrapping label with `content`.
pub fn toolbar_group(label: &'static str, content: impl IntoElement) -> gpui::Div {
    div()
        .max_w_full()
        .flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child(label),
        )
        .child(content)
}

/// Subtle 1 px vertical separator between adjacent toolbar groups.
pub fn toolbar_divider() -> gpui::Div {
    div()
        .w(px(1.0))
        .h(px(16.0))
        .bg(rgb(BORDER_SUBTLE))
        .flex_shrink_0()
}

/// Slot widgets rendered inside an [`aligned_route_row`].
pub struct AlignedRouteSlots {
    pub toggle: gpui::AnyElement,
    pub tap: Option<gpui::AnyElement>,
    pub step_down: Option<gpui::AnyElement>,
    pub step_up: Option<gpui::AnyElement>,
}

fn route_column_spacer(width_px: f32) -> gpui::Div {
    div()
        .w(px(width_px))
        .h(px(WCAG_TARGET_MIN_PX))
        .flex_shrink_0()
}

/// Renders a fixed-column inspector routing header aligned to [`AlignedRouteSlots`].
pub fn aligned_route_header(
    left_label: &'static str,
    toggle_label: &'static str,
    tap_label: &'static str,
    step_label: &'static str,
) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap_1()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child(left_label),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(ROUTE_COL_GAP_PX))
                .flex_shrink_0()
                .child(
                    div()
                        .w(px(ROUTE_TOGGLE_COL_W))
                        .text_xs()
                        .text_center()
                        .text_color(rgb(TEXT_MUTED))
                        .whitespace_nowrap()
                        .child(toggle_label),
                )
                .child(
                    div()
                        .w(px(ROUTE_TAP_COL_W))
                        .text_xs()
                        .text_center()
                        .text_color(rgb(TEXT_MUTED))
                        .whitespace_nowrap()
                        .child(tap_label),
                )
                .child(
                    div()
                        .w(px(ROUTE_STEP_COL_W * 2.0 + ROUTE_COL_GAP_PX))
                        .text_xs()
                        .text_center()
                        .text_color(rgb(TEXT_MUTED))
                        .whitespace_nowrap()
                        .child(step_label),
                ),
        )
}

/// Renders a routing row placing caller-built `label_el` (with truncation/tooltip) and fixed-width right columns.
pub fn aligned_route_row(
    row_id: impl Into<SharedString>,
    label_el: impl IntoElement,
    controls_id: impl Into<SharedString>,
    slots: AlignedRouteSlots,
) -> gpui::Stateful<gpui::Div> {
    let controls_id: SharedString = controls_id.into();
    let dbg_controls_id = controls_id.to_string();
    div()
        .id(row_id.into())
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap_1()
        .child(div().flex_1().min_w_0().overflow_hidden().child(label_el))
        .child(
            div()
                .id(controls_id)
                .debug_selector(move || dbg_controls_id.clone())
                .flex()
                .items_center()
                .gap(px(ROUTE_COL_GAP_PX))
                .flex_shrink_0()
                .child(slots.toggle)
                .child(
                    slots
                        .tap
                        .unwrap_or_else(|| route_column_spacer(ROUTE_TAP_COL_W).into_any_element()),
                )
                .child(
                    slots.step_down.unwrap_or_else(|| {
                        route_column_spacer(ROUTE_STEP_COL_W).into_any_element()
                    }),
                )
                .child(
                    slots.step_up.unwrap_or_else(|| {
                        route_column_spacer(ROUTE_STEP_COL_W).into_any_element()
                    }),
                ),
        )
}

/// Builds a compact `text_xs` `.border_1()` toggle using `ButtonVariant::Primary` / `Secondary` (`>= WCAG AA` & `>= 24.0 px`).
pub fn route_column_toggle(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    width_px: f32,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let dbg_id = id.to_string();
    let variant = if active {
        ButtonVariant::Primary
    } else {
        ButtonVariant::Secondary
    };
    let palette = control_visual_palette(variant.to_control_visual_kind());
    apply_button_feedback(
        div()
            .id(id)
            .debug_selector(move || dbg_id.clone())
            .w(px(width_px))
            .min_w(px(width_px))
            .min_h(px(WCAG_TARGET_MIN_PX))
            .px(px(SPACE_XS_PX))
            .py(px(3.0))
            .rounded_sm()
            .border_1()
            .border_color(rgb(palette.default.border_color.unwrap_or(BORDER_SUBTLE)))
            .bg(rgb(palette.default.bg_color))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .text_xs()
            .text_color(rgb(palette.default.text_color))
            .whitespace_nowrap(),
        palette,
    )
    .child(label.into())
}

/// Renders the unified zoom control cluster (`-`, percentage readout, `+`, `Reset 100%`) (ADR 0144, ADR 0151, ADR 0195).
pub fn render_zoom_controls<V: 'static>(
    ids: ZoomControlIds,
    zoom: f32,
    cx: &mut gpui::Context<V>,
    on_zoom_out: impl Fn(&mut V, &mut gpui::Window, &mut gpui::Context<V>) + 'static,
    on_zoom_in: impl Fn(&mut V, &mut gpui::Window, &mut gpui::Context<V>) + 'static,
    on_reset: impl Fn(&mut V, &mut gpui::Window, &mut gpui::Context<V>) + 'static,
) -> gpui::Div {
    div()
        .max_w_full()
        .flex()
        .flex_wrap()
        .items_stretch()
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
                .flex()
                .items_center()
                .justify_center()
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
            pill_button(ids.reset, "Reset 100%", false)
                .flex_shrink_0()
                .cursor_pointer()
                .debug_selector(move || ids.reset.to_string())
                .on_click(cx.listener(move |this, _, window, cx| {
                    on_reset(this, window, cx);
                    cx.stop_propagation();
                })),
        )
}

/// Trigger and menu specification for a progressive-disclosure overflow menu (root ADR 0201).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverflowMenuSpec {
    pub trigger_id: &'static str,
    pub trigger_label: &'static str,
    pub menu_id: &'static str,
}

/// Specification for a default-collapsed technical/secondary details disclosure (root ADR 0201).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollapsibleDetailsSpec {
    pub toggle_id: &'static str,
    pub summary_label: &'static str,
    pub expanded: bool,
}

/// Specification for the categorized `+ Add Node` palette popover menu (root ADR 0201).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddNodePaletteMenuSpec {
    pub trigger_id: &'static str,
    pub menu_id: &'static str,
    pub categories: &'static [NodePaletteCategory],
}

/// Renders a standardized trigger button for an [`OverflowMenuSpec`] using `ChevronDown`.
pub fn overflow_menu_trigger(
    spec: OverflowMenuSpec,
    open: bool,
) -> gpui::Stateful<gpui::Div> {
    let palette = control_visual_palette(if open {
        ControlVisualKind::Selected
    } else {
        ControlVisualKind::Secondary
    });
    let text_color = palette.default.text_color;
    let trigger_id = spec.trigger_id;
    apply_interactive_feedback(
        div()
            .id(trigger_id)
            .debug_selector(move || trigger_id.to_string())
            .flex_shrink_0()
            .min_w(px(WCAG_TARGET_MIN_PX))
            .min_h(px(WCAG_TARGET_MIN_PX))
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .flex()
            .items_center()
            .gap_1()
            .text_xs()
            .whitespace_nowrap()
            .cursor_pointer(),
        palette,
    )
    .child(spec.trigger_label)
    .child(render_chevron_icon(!open, text_color))
}

/// Renders a toggle row button for a [`CollapsibleDetailsSpec`] (root ADR 0201).
pub fn collapsible_details_toggle(spec: CollapsibleDetailsSpec) -> gpui::Stateful<gpui::Div> {
    let palette = control_visual_palette(ControlVisualKind::Secondary);
    let text_color = palette.default.text_color;
    let toggle_id = spec.toggle_id;
    apply_interactive_feedback(
        div()
            .id(toggle_id)
            .debug_selector(move || toggle_id.to_string())
            .flex_shrink_0()
            .min_w(px(WCAG_TARGET_MIN_PX))
            .min_h(px(WCAG_TARGET_MIN_PX))
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .flex()
            .items_center()
            .gap_1()
            .text_xs()
            .whitespace_nowrap()
            .cursor_pointer(),
        palette,
    )
    .child(render_chevron_icon(!spec.expanded, text_color))
    .child(spec.summary_label)
}

/// Renders a [`CollapsibleDetailsSpec`] container showing `details` only when `spec.expanded`.
pub fn collapsible_details(
    spec: CollapsibleDetailsSpec,
    details: impl IntoElement,
    on_toggle: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    let mut root = div().flex().flex_col().gap_1().child(
        collapsible_details_toggle(spec)
            .on_click(move |_, window, cx| on_toggle(window, cx)),
    );
    if spec.expanded {
        root = root.child(
            div()
                .p_2()
                .rounded_sm()
                .bg(rgb(BG_TRACK))
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .child(details),
        );
    }
    root
}

/// Renders the standardized `+ Add Node` palette trigger button (root ADR 0201).
pub fn add_node_palette_trigger(
    spec: AddNodePaletteMenuSpec,
    open: bool,
) -> gpui::Stateful<gpui::Div> {
    let palette = control_visual_palette(if open {
        ControlVisualKind::Selected
    } else {
        ControlVisualKind::Secondary
    });
    let text_color = palette.default.text_color;
    let trigger_id = spec.trigger_id;
    apply_interactive_feedback(
        div()
            .id(trigger_id)
            .debug_selector(move || trigger_id.to_string())
            .flex_shrink_0()
            .min_w(px(WCAG_TARGET_MIN_PX))
            .min_h(px(WCAG_TARGET_MIN_PX))
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .flex()
            .items_center()
            .gap_1()
            .text_xs()
            .whitespace_nowrap()
            .cursor_pointer(),
        palette,
    )
    .child(render_svg_icon(IconKind::Plus, ICON_SIZE_XS_PX, text_color))
    .child("Add Node")
    .child(render_chevron_icon(!open, text_color))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::accessibility::meets_wcag_aa;

    #[test]
    fn button_variant_maps_to_expected_control_visual_kind() {
        assert_eq!(
            ButtonVariant::Primary.to_control_visual_kind(),
            ControlVisualKind::Selected
        );
        assert_eq!(
            ButtonVariant::Secondary.to_control_visual_kind(),
            ControlVisualKind::Secondary
        );
        assert_eq!(
            ButtonVariant::Danger.to_control_visual_kind(),
            ControlVisualKind::Danger
        );
        assert_eq!(
            ButtonVariant::Ghost.to_control_visual_kind(),
            ControlVisualKind::MenuItem
        );
    }

    #[test]
    fn all_button_variants_meet_wcag_aa_across_states() {
        for variant in [
            ButtonVariant::Primary,
            ButtonVariant::Secondary,
            ButtonVariant::Danger,
            ButtonVariant::Ghost,
        ] {
            let palette = control_visual_palette(variant.to_control_visual_kind());
            assert!(!palette.is_disabled);
            for (state, style) in [
                ("default", palette.default),
                ("hover", palette.hover),
                ("active", palette.active),
            ] {
                assert!(
                    meets_wcag_aa(style.text_color, style.bg_color),
                    "{variant:?} {state} below WCAG AA"
                );
            }
        }
    }

    #[test]
    fn adr0195_i1_route_column_widths_and_contrast_meet_wcag() {
        for (name, width) in [
            ("ROUTE_TOGGLE_COL_W", ROUTE_TOGGLE_COL_W),
            ("ROUTE_TAP_COL_W", ROUTE_TAP_COL_W),
            ("ROUTE_STEP_COL_W", ROUTE_STEP_COL_W),
        ] {
            assert!(
                width >= WCAG_TARGET_MIN_PX,
                "{name} ({width}) must be >= WCAG_TARGET_MIN_PX ({WCAG_TARGET_MIN_PX})"
            );
        }
        const { assert!(ROUTE_COL_GAP_PX > 0.0) };
        assert_eq!(
            ROUTE_TOGGLE_COL_W + ROUTE_TAP_COL_W + ROUTE_STEP_COL_W * 2.0 + ROUTE_COL_GAP_PX * 3.0,
            156.0
        );
        for variant in [ButtonVariant::Primary, ButtonVariant::Secondary] {
            let palette = control_visual_palette(variant.to_control_visual_kind());
            for (state, style) in [
                ("default", palette.default),
                ("hover", palette.hover),
                ("active", palette.active),
            ] {
                assert!(
                    meets_wcag_aa(style.text_color, style.bg_color),
                    "route_column_toggle {variant:?} {state} must meet WCAG AA"
                );
            }
        }
    }
}
