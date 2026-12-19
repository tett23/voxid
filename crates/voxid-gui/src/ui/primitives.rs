//! Reusable stateless layout primitives: cards, section headers, dividers, badges, empty states,
//! and monospace readouts (root ADR 0178).

use gpui::{ParentElement, SharedString, Styled, div, px, rgb};

use crate::ui::tokens::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CARD, BG_DANGER, BG_DROP_BLUE,
    BG_DROP_GREEN, BG_WARN_SURFACE, BORDER_SUBTLE, FONT_FAMILY_MONO, TEXT_MUTED, TEXT_ON_ACCENT,
    TEXT_PRIMARY, TEXT_WARN,
};

/// Semantic color tone for [`badge`] and status pills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

/// Returns `(bg_color, border_color, text_color)` for a [`BadgeTone`].
#[must_use]
pub const fn badge_colors(tone: BadgeTone) -> (u32, u32, u32) {
    match tone {
        BadgeTone::Neutral => (BG_CARD, BORDER_SUBTLE, TEXT_PRIMARY),
        BadgeTone::Info => (BG_DROP_BLUE, ACCENT_BLUE, TEXT_PRIMARY),
        BadgeTone::Success => (BG_DROP_GREEN, ACCENT_GREEN, TEXT_PRIMARY),
        BadgeTone::Warning => (BG_WARN_SURFACE, ACCENT_AMBER, TEXT_WARN),
        BadgeTone::Danger => (BG_DANGER, ACCENT_RED, TEXT_ON_ACCENT),
    }
}

/// Standard bordered panel card container.
pub fn panel_card() -> gpui::Div {
    div()
        .p_3()
        .rounded_sm()
        .bg(rgb(BG_CARD))
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap_2()
}

/// Compact section header label styled with muted contrast-safe text.
pub fn section_header(title: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_xs()
        .text_color(rgb(TEXT_MUTED))
        .child(title.into())
}

/// 1 px horizontal divider line using `BORDER_SUBTLE`.
pub fn divider_horizontal() -> gpui::Div {
    div().w_full().h(px(1.0)).bg(rgb(BORDER_SUBTLE))
}

/// 1 px vertical divider line using `BORDER_SUBTLE`.
pub fn divider_vertical() -> gpui::Div {
    div().w(px(1.0)).h_full().bg(rgb(BORDER_SUBTLE))
}

/// Compact non-interactive semantic badge.
pub fn badge(label: impl Into<SharedString>, tone: BadgeTone) -> gpui::Div {
    let (bg, border, text) = badge_colors(tone);
    div()
        .px_1()
        .rounded_sm()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_xs()
        .text_color(rgb(text))
        .child(label.into())
}

/// Empty state message card with title and muted description.
pub fn empty_state_card(title: &str, description: &str) -> gpui::Div {
    panel_card()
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

/// Fixed-width monospace readout label for numeric telemetry and zoom percentages.
pub fn monospace_readout(text: impl Into<SharedString>, color: u32) -> gpui::Div {
    div()
        .font_family(FONT_FAMILY_MONO)
        .text_xs()
        .text_color(rgb(color))
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::accessibility::meets_wcag_aa;

    #[test]
    fn all_badge_tones_meet_wcag_aa_contrast() {
        for tone in [
            BadgeTone::Neutral,
            BadgeTone::Info,
            BadgeTone::Success,
            BadgeTone::Warning,
            BadgeTone::Danger,
        ] {
            let (bg, _border, fg) = badge_colors(tone);
            assert!(
                meets_wcag_aa(fg, bg),
                "{tone:?} badge contrast below WCAG AA (fg=0x{fg:06x}, bg=0x{bg:06x})"
            );
        }
    }
}
