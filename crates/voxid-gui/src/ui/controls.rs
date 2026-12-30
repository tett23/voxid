//! Standardized button, toggle, and badge controls and ADR 0179 visual feedback palettes
//! (root ADR 0056, root ADR 0151, root ADR 0178, root ADR 0179).

use gpui::{
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, px, rems, rgb,
};

use crate::ui::accessibility::{
    InteractiveButtonKind, TextSpacingSpec, normalize_layout_scale, scaled_button_metrics,
};
use crate::ui::ia::NodePaletteCategory;
use crate::ui::icons::{
    ICON_SIZE_MD_PX, ICON_SIZE_XS_PX, IconKind, render_chevron_icon, render_svg_icon,
};
use crate::ui::primitives::{BadgeTone, badge_colors};
use crate::ui::tokens::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BASE_REM_SIZE_PX, BG_CARD,
    BG_CONTROL_ACTIVE, BG_CONTROL_HOVER, BG_DANGER, BG_DANGER_ACTIVE, BG_DANGER_HOVER,
    BG_GHOST_ACTIVE, BG_GHOST_HOVER, BG_SELECTED, BG_SELECTED_ACTIVE, BG_SELECTED_HOVER,
    BG_TOGGLE_OFF, BG_TOGGLE_OFF_ACTIVE, BG_TOGGLE_OFF_HOVER, BG_TRACK, BORDER_DANGER_HOVER,
    BORDER_HOVER, BORDER_SELECTED_HOVER, BORDER_SUBTLE, CONTROL_HEIGHT_BASE_PX, CONTROL_PAD_Y_PX,
    FOCUS_RING_COLOR, FOCUS_RING_WIDTH_PX, SPACE_XS_PX, TEXT_MUTED, TEXT_ON_ACCENT, TEXT_PRIMARY,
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

/// Applies a high-contrast outer focus ring without changing layout dimensions
/// (root ADR 0200, WCAG 2.2 SC 2.4.11 / 1.4.11).
pub fn apply_focus_ring(
    el: gpui::Stateful<gpui::Div>,
    focusable: bool,
    tab_stop: bool,
) -> gpui::Stateful<gpui::Div> {
    if !focusable {
        return el;
    }
    if !tab_stop {
        return el.tab_stop(false);
    }
    el.focusable().tab_stop(true).focus_visible(|s| {
        s.border_color(rgb(FOCUS_RING_COLOR))
            .shadow(vec![gpui::BoxShadow {
                color: rgb(FOCUS_RING_COLOR).into(),
                offset: gpui::point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(FOCUS_RING_WIDTH_PX),
                inset: false,
            }])
    })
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

/// Applies the height and vertical padding shared by every control (root ADR 0235).
///
/// This is the only place that decides them. The height is a minimum, so a label that wraps grows
/// the control. `scale` is the node editor `zoom`, and `1.0` everywhere else.
pub fn apply_control_height<E: Styled>(el: E, scale: f32) -> E {
    let s = normalize_layout_scale(scale);
    let height = rems(CONTROL_HEIGHT_BASE_PX * s / BASE_REM_SIZE_PX);
    let el = el.py(px(CONTROL_PAD_Y_PX * s));
    if s < 1.0 {
        // Labels stay on one line in a zoomed-out node editor, so fix the height and keep the
        // WCAG floor as the minimum.
        el.h(height).min_h(px(WCAG_TARGET_MIN_PX))
    } else {
        el.min_h(height)
    }
}

/// An element that deliberately does not use [`apply_control_height`] (root ADR 0235).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlHeightException {
    /// Text contained in the source of the `.id(` argument.
    pub id_source: &'static str,
    pub reason: &'static str,
}

const fn height_exception(id_source: &'static str, reason: &'static str) -> ControlHeightException {
    ControlHeightException { id_source, reason }
}

const EXCEPT_PORT: &str = "port chips stack in a card; edge ends depend on their height";
const EXCEPT_DRAG: &str = "dragged; only the hit area is wider than the thin visual";
const EXCEPT_CHECKBOX: &str = "a checkbox whose explanation wraps";
const EXCEPT_ROW: &str = "a list row that holds controls";
const EXCEPT_NAME: &str = "plain text that a double click renames";
const EXCEPT_PANEL: &str = "a panel that only holds focus for its inputs";
const EXCEPT_FIGURE: &str = "a figure, canvas, or card operated by dragging";

/// Every element whose height is deliberately different. Adding one needs a new ADR
/// (root ADR 0235).
pub const CONTROL_HEIGHT_EXCEPTIONS: &[ControlHeightException] = &[
    height_exception("debug_id", EXCEPT_PORT),
    height_exception("picker-search-clear", "fits inside the search field"),
    height_exception("slider_id", EXCEPT_DRAG),
    height_exception("bar_id", EXCEPT_DRAG),
    height_exception("divider_id", EXCEPT_DRAG),
    height_exception("se-pad-", "a card that shows the pad name and its queue"),
    height_exception("consent-remove-user-data-checkbox", EXCEPT_CHECKBOX),
    height_exception("onboarding-daemon-toggle", EXCEPT_CHECKBOX),
    height_exception("group-row-", EXCEPT_ROW),
    height_exception("ch-row-", EXCEPT_ROW),
    height_exception("asset-row-", EXCEPT_ROW),
    height_exception("prof_row_id", EXCEPT_ROW),
    height_exception("foley-eq-band-", EXCEPT_ROW),
    height_exception("grp_name_id", EXCEPT_NAME),
    height_exception("ch_name_id", EXCEPT_NAME),
    height_exception("insp-title-dev", EXCEPT_NAME),
    height_exception("insp-title-grp", EXCEPT_NAME),
    height_exception("assets-panel-drop-target", EXCEPT_PANEL),
    height_exception("picker-panel-container", EXCEPT_PANEL),
    height_exception("foley-editor-overview", EXCEPT_FIGURE),
    height_exception("foley-editor-waveform", EXCEPT_FIGURE),
    height_exception("eq-curve-box", EXCEPT_FIGURE),
    height_exception("pad_id", EXCEPT_FIGURE),
    height_exception("elev_id", EXCEPT_FIGURE),
    height_exception("node-editor-canvas", EXCEPT_FIGURE),
    height_exception("card_debug_id", EXCEPT_FIGURE),
    height_exception("frame_dbg", EXCEPT_FIGURE),
];

/// Builds the base layout shell for a pill-sized button scaled by `scale`.
pub fn button_shell(
    id: impl Into<SharedString>,
    border_color: u32,
    bg_color: u32,
    text_color: u32,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let m = scaled_button_metrics(InteractiveButtonKind::PillButton, scale);
    apply_control_height(div(), scale)
        .debug_selector(|| id.to_string())
        .id(id)
        .min_w(px(m.min_width_px))
        .px(px(m.pad_x_px))
        .rounded_sm()
        .border_1()
        .border_color(rgb(border_color))
        .bg(rgb(bg_color))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(m.gap_px))
        .text_size(rems(m.font_size_rem))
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
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    let palette = control_visual_palette(variant.to_control_visual_kind());
    let el = button_shell(
        id.clone(),
        palette.default.border_color.unwrap_or(BORDER_SUBTLE),
        palette.default.bg_color,
        palette.default.text_color,
        scale,
    );
    apply_focus_ring(apply_button_feedback(el, palette), true, true)
        .role(gpui::Role::Button)
        .accessibility_id(id)
        .aria_label(label.clone())
        .child(label)
}

/// Builds a disabled button with frozen ADR 0179 feedback.
pub fn button_disabled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    let palette = control_visual_palette(ControlVisualKind::Disabled);
    apply_button_feedback(
        button_shell(
            id.clone(),
            palette.default.border_color.unwrap_or(BORDER_SUBTLE),
            palette.default.bg_color,
            palette.default.text_color,
            1.0,
        ),
        palette,
    )
    .role(gpui::Role::Button)
    .accessibility_id(id)
    .aria_label(label.clone())
    .tab_stop(false)
    .child(label)
}

/// Builds a compact icon-only button meeting ADR 0056 minimum target dimensions and ADR 0200 a11y label contract.
pub fn icon_button(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    debug_assert!(
        !label.is_empty(),
        "icon_button({id}) requires a non-empty accessibility label"
    );
    let m = scaled_button_metrics(InteractiveButtonKind::SmallIconToggle, 1.0);
    let palette = control_visual_palette(variant.to_control_visual_kind());
    apply_focus_ring(
        apply_button_feedback(
            apply_control_height(div(), 1.0)
                .id(id.clone())
                .debug_selector(|| id.to_string())
                .min_w(px(m.min_width_px))
                .flex_shrink_0()
                .px(px(m.pad_x_px))
                .rounded_sm()
                .border_1()
                .border_color(rgb(palette.default.border_color.unwrap_or(BORDER_SUBTLE)))
                .bg(rgb(palette.default.bg_color))
                .text_color(rgb(palette.default.text_color))
                .flex()
                .items_center()
                .justify_center(),
            palette,
        ),
        true,
        true,
    )
    .role(gpui::Role::Button)
    .accessibility_id(id)
    .aria_label(label)
    .child(icon)
}

/// Builds an interactive button containing a leading icon and text label.
pub fn button_with_icon(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    let palette = control_visual_palette(variant.to_control_visual_kind());
    let el = button_shell(
        id.clone(),
        palette.default.border_color.unwrap_or(BORDER_SUBTLE),
        palette.default.bg_color,
        palette.default.text_color,
        1.0,
    );
    apply_focus_ring(apply_button_feedback(el, palette), true, true)
        .role(gpui::Role::Button)
        .accessibility_id(id)
        .aria_label(label.clone())
        .child(icon)
        .child(label)
}

/// Builds a button that shows `content` and is read out as `label`.
pub fn button_with_content(
    id: impl Into<SharedString>,
    content: impl IntoElement,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let palette = control_visual_palette(variant.to_control_visual_kind());
    let el = button_shell(
        id.clone(),
        palette.default.border_color.unwrap_or(BORDER_SUBTLE),
        palette.default.bg_color,
        palette.default.text_color,
        1.0,
    );
    apply_focus_ring(apply_button_feedback(el, palette), true, true)
        .role(gpui::Role::Button)
        .accessibility_id(id)
        .aria_label(label.into())
        .child(content)
}

/// Builds a zoom-scaled small toggle button styled by ADR 0179 `SmallToggle`.
pub fn toggle_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    let m = scaled_button_metrics(InteractiveButtonKind::SmallToggle, scale);
    let palette = control_visual_palette(ControlVisualKind::SmallToggle { active });
    apply_focus_ring(
        apply_button_feedback(
            apply_control_height(div(), scale)
                .id(id.clone())
                .debug_selector(|| id.to_string())
                .min_w(px(m.min_width_px))
                .px(px(m.pad_x_px))
                .rounded_sm()
                .border_1()
                .border_color(rgb(palette.default.border_color.unwrap_or(BORDER_SUBTLE)))
                .bg(rgb(palette.default.bg_color))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(m.gap_px))
                .text_size(rems(m.font_size_rem))
                .text_color(rgb(palette.default.text_color)),
            palette,
        ),
        true,
        true,
    )
    .role(gpui::Role::Switch)
    .accessibility_id(id)
    .aria_label(label.clone())
    .aria_toggled(gpui::Toggled::from(active))
    .child(label)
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
    let label: SharedString = label.into();
    let dbg_id = id.to_string();
    let (bg, border, text) = badge_colors(tone);
    div()
        .id(id.clone())
        .debug_selector(move || dbg_id.clone())
        .role(gpui::Role::Status)
        .accessibility_id(id)
        .aria_label(label.clone())
        .px_1()
        .rounded_sm()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_xs()
        .text_color(rgb(text))
        .child(label)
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
    button(id, label, ButtonVariant::Ghost).role(gpui::Role::MenuItem)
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

/// Builds a compact icon-only toggle button meeting ADR 0056 minimum target dimensions and ADR 0200 a11y label contract.
pub fn small_icon_toggle(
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
    icon_button(id, icon, label, variant)
        .role(gpui::Role::Switch)
        .aria_toggled(gpui::Toggled::from(active))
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
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    let m = scaled_button_metrics(InteractiveButtonKind::SmallToggle, 1.0);
    let palette = control_visual_palette(ControlVisualKind::SmallToggle { active });
    apply_focus_ring(
        apply_button_feedback(
            apply_control_height(div(), 1.0)
                .id(id.clone())
                .debug_selector(|| id.to_string())
                .min_w(px(m.min_width_px))
                .px(px(m.pad_x_px))
                .rounded_sm()
                .border_1()
                .border_color(rgb(palette.default.border_color.unwrap_or(BORDER_SUBTLE)))
                .bg(rgb(palette.default.bg_color))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(m.gap_px))
                .text_size(rems(m.font_size_rem))
                .text_color(rgb(palette.default.text_color)),
            palette,
        ),
        true,
        true,
    )
    .role(gpui::Role::Switch)
    .accessibility_id(id)
    .aria_label(label.clone())
    .aria_toggled(gpui::Toggled::from(active))
    .child(icon)
    .child(label)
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

/// Builds a pill-sized icon-only button matching the standardized button feedback palette and ADR 0200 a11y label contract.
pub fn pill_icon_button(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    debug_assert!(
        !label.is_empty(),
        "pill_icon_button({id}) requires a non-empty accessibility label"
    );
    let kind = if active {
        ControlVisualKind::Selected
    } else {
        ControlVisualKind::Secondary
    };
    let palette = control_visual_palette(kind);
    apply_focus_ring(
        apply_button_feedback(
            button_shell(
                id.clone(),
                palette.default.border_color.unwrap_or(BORDER_SUBTLE),
                palette.default.bg_color,
                palette.default.text_color,
                1.0,
            )
            .px_2()
            .flex_shrink_0(),
            palette,
        ),
        true,
        true,
    )
    .role(gpui::Role::Switch)
    .accessibility_id(id)
    .aria_label(label)
    .aria_toggled(gpui::Toggled::from(active))
    .child(icon)
}

/// Builds a disabled compact toggle button with frozen ADR 0179 feedback.
pub fn small_toggle_disabled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    let m = scaled_button_metrics(InteractiveButtonKind::SmallToggle, 1.0);
    apply_disabled_feedback(
        apply_control_height(div(), 1.0)
            .id(id.clone())
            .debug_selector(|| id.to_string())
            .role(gpui::Role::Switch)
            .accessibility_id(id)
            .aria_label(label.clone())
            .tab_stop(false)
            .min_w(px(m.min_width_px))
            .px(px(m.pad_x_px))
            .rounded_sm()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_CARD))
            .flex()
            .items_center()
            .justify_center()
            .text_size(rems(m.font_size_rem))
            .text_color(rgb(TEXT_MUTED)),
    )
    .child(label)
}

/// Rem-scaled column widths and minimum sizes for aligned routing rows and readouts (root ADR 0199).
pub const ROUTE_TOGGLE_COL_REM: f32 = 2.75;
pub const ROUTE_TAP_COL_REM: f32 = 3.25;
pub const ROUTE_STEP_COL_REM: f32 = 2.25;
pub const GAIN_DB_READOUT_MIN_W_REM: f32 = 4.5;
pub const ZOOM_LABEL_MIN_W_REM: f32 = 2.25;
pub const ROUTE_LABEL_MIN_W_PX: f32 = 72.0;
pub const ROUTE_COL_GAP_PX: f32 = 4.0;

/// Resolved pixel widths for the aligned routing controls cluster (root ADR 0199).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RouteColumnWidthsPx {
    pub toggle_w: f32,
    pub tap_w: f32,
    pub step_w: f32,
    pub gap_px: f32,
    pub total_w: f32,
}

/// Computes rem- and text-spacing-aware column widths for inspector routing rows (root ADR 0199).
#[must_use]
pub fn route_column_widths_px(
    rem_size_px: f32,
    spacing: Option<TextSpacingSpec>,
) -> RouteColumnWidthsPx {
    let rem = if rem_size_px.is_finite() && rem_size_px > 0.0 {
        rem_size_px
    } else {
        BASE_REM_SIZE_PX
    };
    let expand = spacing.map_or(1.0, TextSpacingSpec::char_width_expansion_factor);
    let toggle_w = (ROUTE_TOGGLE_COL_REM * rem * expand)
        .ceil()
        .max(WCAG_TARGET_MIN_PX);
    let tap_w = (ROUTE_TAP_COL_REM * rem * expand)
        .ceil()
        .max(WCAG_TARGET_MIN_PX);
    let step_w = (ROUTE_STEP_COL_REM * rem * expand)
        .ceil()
        .max(WCAG_TARGET_MIN_PX);
    let gap_px = ROUTE_COL_GAP_PX;
    let total_w = toggle_w + tap_w + step_w * 2.0 + gap_px * 3.0;
    RouteColumnWidthsPx {
        toggle_w,
        tap_w,
        step_w,
        gap_px,
        total_w,
    }
}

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

/// Renders a rem-scaled inspector routing header aligned to [`AlignedRouteSlots`] (root ADR 0195, root ADR 0199).
pub fn aligned_route_header_with_widths(
    left_label: &'static str,
    toggle_label: &'static str,
    tap_label: &'static str,
    step_label: &'static str,
    widths: RouteColumnWidthsPx,
) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_1()
        .child(
            div()
                .flex_1()
                .min_w(px(ROUTE_LABEL_MIN_W_PX))
                .truncate()
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child(left_label),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(widths.gap_px))
                .flex_shrink_0()
                .child(
                    div()
                        .w(px(widths.toggle_w))
                        .text_xs()
                        .text_center()
                        .text_color(rgb(TEXT_MUTED))
                        .whitespace_nowrap()
                        .child(toggle_label),
                )
                .child(
                    div()
                        .w(px(widths.tap_w))
                        .text_xs()
                        .text_center()
                        .text_color(rgb(TEXT_MUTED))
                        .whitespace_nowrap()
                        .child(tap_label),
                )
                .child(
                    div()
                        .w(px(widths.step_w * 2.0 + widths.gap_px))
                        .text_xs()
                        .text_center()
                        .text_color(rgb(TEXT_MUTED))
                        .whitespace_nowrap()
                        .child(step_label),
                ),
        )
}

/// Renders an inspector routing header using default 1x rem column widths (root ADR 0195, root ADR 0199).
pub fn aligned_route_header(
    left_label: &'static str,
    toggle_label: &'static str,
    tap_label: &'static str,
    step_label: &'static str,
) -> gpui::Div {
    aligned_route_header_with_widths(
        left_label,
        toggle_label,
        tap_label,
        step_label,
        route_column_widths_px(BASE_REM_SIZE_PX, None),
    )
}

/// Renders a responsive routing row that wraps into two stacked rows when `available_w` cannot fit
/// `ROUTE_LABEL_MIN_W_PX + widths.total_w` (root ADR 0199).
pub fn aligned_route_row_responsive(
    row_id: impl Into<SharedString>,
    label_el: impl IntoElement,
    controls_id: impl Into<SharedString>,
    slots: AlignedRouteSlots,
    widths: RouteColumnWidthsPx,
    available_w: Option<f32>,
) -> gpui::Stateful<gpui::Div> {
    let controls_id: SharedString = controls_id.into();
    let dbg_controls_id = controls_id.to_string();
    let controls = div()
        .id(controls_id)
        .debug_selector(move || dbg_controls_id.clone())
        .flex()
        .items_center()
        .gap(px(widths.gap_px))
        .flex_shrink_0()
        .child(slots.toggle)
        .child(
            slots
                .tap
                .unwrap_or_else(|| route_column_spacer(widths.tap_w).into_any_element()),
        )
        .child(
            slots
                .step_down
                .unwrap_or_else(|| route_column_spacer(widths.step_w).into_any_element()),
        )
        .child(
            slots
                .step_up
                .unwrap_or_else(|| route_column_spacer(widths.step_w).into_any_element()),
        );
    let wrap_stacked =
        available_w.is_some_and(|w| w.is_finite() && w < ROUTE_LABEL_MIN_W_PX + widths.total_w);
    if wrap_stacked {
        div()
            .id(row_id.into())
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().w_full().min_w_0().child(label_el))
            .child(div().w_full().flex().justify_start().child(controls))
    } else {
        div()
            .id(row_id.into())
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(div().flex_1().min_w_0().overflow_hidden().child(label_el))
            .child(controls)
    }
}

/// Renders a routing row placing caller-built `label_el` (with truncation/tooltip) and rem-scaled right columns.
pub fn aligned_route_row(
    row_id: impl Into<SharedString>,
    label_el: impl IntoElement,
    controls_id: impl Into<SharedString>,
    slots: AlignedRouteSlots,
) -> gpui::Stateful<gpui::Div> {
    aligned_route_row_responsive(
        row_id,
        label_el,
        controls_id,
        slots,
        route_column_widths_px(BASE_REM_SIZE_PX, None),
        None,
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
    let label: SharedString = label.into();
    let dbg_id = id.to_string();
    let variant = if active {
        ButtonVariant::Primary
    } else {
        ButtonVariant::Secondary
    };
    let palette = control_visual_palette(variant.to_control_visual_kind());
    apply_focus_ring(
        apply_button_feedback(
            apply_control_height(div(), 1.0)
                .id(id.clone())
                .debug_selector(move || dbg_id.clone())
                .w(px(width_px))
                .min_w(px(width_px))
                .px(px(SPACE_XS_PX))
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
        ),
        true,
        true,
    )
    .role(gpui::Role::Switch)
    .accessibility_id(id)
    .aria_label(label.clone())
    .aria_toggled(gpui::Toggled::from(active))
    .child(label)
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
                "Zoom Out",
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
                .min_w(rems(ZOOM_LABEL_MIN_W_REM))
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
                "Zoom In",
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
pub fn overflow_menu_trigger(spec: OverflowMenuSpec, open: bool) -> gpui::Stateful<gpui::Div> {
    let palette = control_visual_palette(if open {
        ControlVisualKind::Selected
    } else {
        ControlVisualKind::Secondary
    });
    let text_color = palette.default.text_color;
    let trigger_id = spec.trigger_id;
    apply_focus_ring(
        apply_interactive_feedback(
            apply_control_height(div(), 1.0)
                .id(trigger_id)
                .debug_selector(move || trigger_id.to_string())
                .flex_shrink_0()
                .min_w(px(WCAG_TARGET_MIN_PX))
                .px_2()
                .rounded_sm()
                .border_1()
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .whitespace_nowrap()
                .cursor_pointer(),
            palette,
        ),
        true,
        true,
    )
    .role(gpui::Role::Button)
    .accessibility_id(trigger_id)
    .aria_label(spec.trigger_label)
    .aria_expanded(open)
    .child(spec.trigger_label)
    .child(render_chevron_icon(!open, text_color))
}

/// Renders a toggle row button for a [`CollapsibleDetailsSpec`] (root ADR 0201).
pub fn collapsible_details_toggle(spec: CollapsibleDetailsSpec) -> gpui::Stateful<gpui::Div> {
    let palette = control_visual_palette(ControlVisualKind::Secondary);
    let text_color = palette.default.text_color;
    let toggle_id = spec.toggle_id;
    apply_focus_ring(
        apply_interactive_feedback(
            apply_control_height(div(), 1.0)
                .id(toggle_id)
                .debug_selector(move || toggle_id.to_string())
                .flex_shrink_0()
                .min_w(px(WCAG_TARGET_MIN_PX))
                .px_2()
                .rounded_sm()
                .border_1()
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .whitespace_nowrap()
                .cursor_pointer(),
            palette,
        ),
        true,
        true,
    )
    .role(gpui::Role::Button)
    .accessibility_id(toggle_id)
    .aria_label(spec.summary_label)
    .aria_expanded(spec.expanded)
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
        collapsible_details_toggle(spec).on_click(move |_, window, cx| on_toggle(window, cx)),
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
    apply_focus_ring(
        apply_interactive_feedback(
            apply_control_height(div(), 1.0)
                .id(trigger_id)
                .debug_selector(move || trigger_id.to_string())
                .flex_shrink_0()
                .min_w(px(WCAG_TARGET_MIN_PX))
                .px_2()
                .rounded_sm()
                .border_1()
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .whitespace_nowrap()
                .cursor_pointer(),
            palette,
        ),
        true,
        true,
    )
    .role(gpui::Role::Button)
    .accessibility_id(trigger_id)
    .aria_label("Add Node")
    .aria_expanded(open)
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
        let base = route_column_widths_px(BASE_REM_SIZE_PX, None);
        for (name, width) in [
            ("toggle_w", base.toggle_w),
            ("tap_w", base.tap_w),
            ("step_w", base.step_w),
        ] {
            assert!(
                width >= WCAG_TARGET_MIN_PX,
                "{name} ({width}) must be >= WCAG_TARGET_MIN_PX ({WCAG_TARGET_MIN_PX})"
            );
        }
        const { assert!(ROUTE_COL_GAP_PX > 0.0) };
        assert_eq!(base.toggle_w, 44.0);
        assert_eq!(base.tap_w, 52.0);
        assert_eq!(base.step_w, 36.0);
        assert_eq!(base.total_w, 180.0);
        let scaled_2x = route_column_widths_px(BASE_REM_SIZE_PX * 2.0, None);
        assert_eq!(scaled_2x.toggle_w, 88.0);
        assert_eq!(scaled_2x.tap_w, 104.0);
        assert_eq!(scaled_2x.step_w, 72.0);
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
