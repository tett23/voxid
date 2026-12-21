//! WCAG 2.2 target size specifications, layout scaling metrics, and contrast helpers
//! (root ADR 0056, root ADR 0116, root ADR 0178).

use crate::ui::tokens::{
    BASE_REM_SIZE_PX, CONTROL_HEIGHT_BASE_PX, FONT_SIZE_MD_PX, LINE_HEIGHT_MIN_RATIO,
    PRIMARY_ACTION_MIN_HEIGHT_PX, SPACE_MD_PX, SPACE_SM_PX, SPACE_XS_PX, TEXT_SPACING_LETTER_EM,
    TEXT_SPACING_PARA_RATIO, TEXT_SPACING_WORD_EM, WCAG_AA_MIN_CONTRAST_RATIO, WCAG_TARGET_MIN_PX,
};
use voxid::config::{UI_TEXT_SCALE_DEFAULT, UI_TEXT_SCALE_MAX, UI_TEXT_SCALE_MIN};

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
#[must_use]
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

/// Zoom-scaled dimensions for an interactive button (ADR 0116, root ADR 0199).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScaledButtonMetrics {
    pub scale: f32,
    pub min_width_px: f32,
    pub min_height_px: f32,
    pub pad_x_px: f32,
    pub pad_y_px: f32,
    pub gap_px: f32,
    pub font_size_px: f32,
    pub font_size_rem: f32,
}

/// Clamps a layout scale factor to `[0.1, 1.0]`, falling back to `1.0` for non-finite inputs.
#[must_use]
pub fn normalize_layout_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(0.1, 1.0)
    } else {
        1.0
    }
}

/// Clamps a UI text scale factor to `[1.0, 2.0]`, falling back to `1.0` for non-finite inputs (root ADR 0199).
#[must_use]
pub fn normalize_text_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(UI_TEXT_SCALE_MIN, UI_TEXT_SCALE_MAX)
    } else {
        UI_TEXT_SCALE_DEFAULT
    }
}

/// Converts a UI text scale factor into the root GPUI `rem_size` in logical pixels (root ADR 0199).
#[must_use]
pub fn rem_size_px_for_scale(scale: f32) -> f32 {
    BASE_REM_SIZE_PX * normalize_text_scale(scale)
}

/// Converts a logical pixel font size measured at `1.0x` scale (`16 px` rem) into `gpui::Rems` (root ADR 0199).
#[must_use]
pub fn rem_from_base_px(px_at_1x: f32) -> gpui::Rems {
    gpui::rems(px_at_1x / BASE_REM_SIZE_PX)
}

/// On-screen height of a control (root ADR 0235).
///
/// `scale` is the node editor `zoom`, and `1.0` everywhere else.
#[must_use]
pub fn control_height_px(scale: f32, text_scale: f32) -> f32 {
    (CONTROL_HEIGHT_BASE_PX * normalize_layout_scale(scale) * normalize_text_scale(text_scale))
        .max(WCAG_TARGET_MIN_PX)
}

/// WCAG 2.2 `1.4.12` text spacing minimums and expansion multiplier (root ADR 0199).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextSpacingSpec {
    pub line_height_ratio: f32,
    pub paragraph_spacing_ratio: f32,
    pub letter_spacing_em: f32,
    pub word_spacing_em: f32,
}

impl TextSpacingSpec {
    /// Returns the WCAG 2.2 `1.4.12` minimum text spacing specification.
    #[must_use]
    pub const fn wcag_minimum() -> Self {
        Self {
            line_height_ratio: LINE_HEIGHT_MIN_RATIO,
            paragraph_spacing_ratio: TEXT_SPACING_PARA_RATIO,
            letter_spacing_em: TEXT_SPACING_LETTER_EM,
            word_spacing_em: TEXT_SPACING_WORD_EM,
        }
    }

    /// Returns the character advance expansion multiplier for `1.4.12` layout margin budgets
    /// (while native GPUI `TextStyle` applies `line_height_ratio` directly and WASM CSS applies all 4 properties).
    #[must_use]
    pub const fn char_width_expansion_factor(self) -> f32 {
        1.0 + self.letter_spacing_em + self.word_spacing_em
    }
}

/// Computes zoom-scaled dimensions for `kind` at `scale`, enforcing `>= WCAG_TARGET_MIN_PX` floors (ADR 0116, root ADR 0199).
#[must_use]
pub fn scaled_button_metrics(kind: InteractiveButtonKind, scale: f32) -> ScaledButtonMetrics {
    let s = normalize_layout_scale(scale);
    let spec = button_target_spec(kind);
    let (base_px, base_py) = match kind {
        InteractiveButtonKind::PillButton => (SPACE_MD_PX, SPACE_XS_PX),
        InteractiveButtonKind::SmallToggle
        | InteractiveButtonKind::SmallIconToggle
        | InteractiveButtonKind::SePadButton
        | InteractiveButtonKind::NodeCardToggle => (SPACE_SM_PX, 3.0),
    };
    let font_size_px = FONT_SIZE_MD_PX * s;
    ScaledButtonMetrics {
        scale: s,
        min_width_px: (spec.min_width_px * s).max(WCAG_TARGET_MIN_PX),
        min_height_px: (spec.min_height_px * s).max(WCAG_TARGET_MIN_PX),
        pad_x_px: base_px * s,
        pad_y_px: base_py * s,
        gap_px: SPACE_XS_PX * s,
        font_size_px,
        font_size_rem: font_size_px / BASE_REM_SIZE_PX,
    }
}

/// Computes WCAG 2.2 relative luminance for a 24-bit `0xRRGGBB` color (ADR 0056).
#[must_use]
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
#[must_use]
pub fn wcag_contrast_ratio(fg_rgb: u32, bg_rgb: u32) -> f64 {
    let l1 = wcag_relative_luminance(fg_rgb);
    let l2 = wcag_relative_luminance(bg_rgb);
    let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (lighter + 0.05) / (darker + 0.05)
}

/// WCAG 2.2 AA minimum contrast ratio for non-text UI components and graphical objects (ADR 0198).
pub const WCAG_AA_NON_TEXT_CONTRAST_RATIO: f64 = 3.0;

/// WCAG 2.2 minimum non-text contrast ratio alias specified by root ADR 0200.
pub const WCAG_NON_TEXT_MIN_CONTRAST_RATIO: f64 = WCAG_AA_NON_TEXT_CONTRAST_RATIO;

/// Returns `true` when `fg_rgb` against `bg_rgb` satisfies WCAG 2.2 AA normal text contrast (`>= 4.5`).
#[must_use]
pub fn meets_wcag_aa(fg_rgb: u32, bg_rgb: u32) -> bool {
    wcag_contrast_ratio(fg_rgb, bg_rgb) >= WCAG_AA_MIN_CONTRAST_RATIO
}

/// Returns `true` when `fg_rgb` against `bg_rgb` satisfies WCAG 2.2 AA non-text contrast (`>= 3.0`).
#[must_use]
pub fn meets_wcag_aa_non_text(fg_rgb: u32, bg_rgb: u32) -> bool {
    wcag_contrast_ratio(fg_rgb, bg_rgb) >= WCAG_AA_NON_TEXT_CONTRAST_RATIO
}

/// Returns `true` when `fg` against `bg` satisfies WCAG 2.2 non-text contrast (`>= 3.0`, root ADR 0200).
#[must_use]
pub fn meets_wcag_non_text_contrast(fg: u32, bg: u32) -> bool {
    wcag_contrast_ratio(fg, bg) >= WCAG_NON_TEXT_MIN_CONTRAST_RATIO
}

/// Alpha-composites a 24-bit sRGB foreground color over a background color using `f64` math and nearest-integer rounding.
#[must_use]
pub fn blend_srgb_over(fg_rgb: u32, bg_rgb: u32, alpha: u8) -> u32 {
    let a = f64::from(alpha) / 255.0;
    let blend = |fg: u8, bg: u8| -> u32 {
        (f64::from(fg) * a + f64::from(bg) * (1.0 - a))
            .round()
            .clamp(0.0, 255.0) as u32
    };
    let r = blend(((fg_rgb >> 16) & 0xff) as u8, ((bg_rgb >> 16) & 0xff) as u8);
    let g = blend(((fg_rgb >> 8) & 0xff) as u8, ((bg_rgb >> 8) & 0xff) as u8);
    let b = blend((fg_rgb & 0xff) as u8, (bg_rgb & 0xff) as u8);
    (r << 16) | (g << 8) | b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tokens::{BG_CARD, BG_PANEL, BG_WINDOW, TEXT_MUTED, TEXT_PRIMARY};

    #[test]
    fn contrast_ratio_reference_and_theme_pairs() {
        assert!((wcag_contrast_ratio(0xffffff, 0x000000) - 21.0).abs() < 1e-6);
        assert!((wcag_contrast_ratio(0x123456, 0x123456) - 1.0).abs() < 1e-6);
        for bg in [BG_WINDOW, BG_PANEL, BG_CARD] {
            assert!(meets_wcag_aa(TEXT_PRIMARY, bg));
            assert!(meets_wcag_aa(TEXT_MUTED, bg));
        }
    }

    #[test]
    fn normalize_layout_scale_clamps_and_sanitizes() {
        assert_eq!(normalize_layout_scale(f32::NAN), 1.0);
        assert_eq!(normalize_layout_scale(f32::INFINITY), 1.0);
        assert_eq!(normalize_layout_scale(0.01), 0.1);
        assert_eq!(normalize_layout_scale(2.5), 1.0);
    }
}
