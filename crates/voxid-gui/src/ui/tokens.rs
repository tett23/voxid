//! Design tokens for colors, spacing, typography, radii, icon sizes, and WCAG thresholds
//! (root ADR 0056, root ADR 0178, root ADR 0179, root ADR 0198).

pub use crate::ui::icons::{ICON_SIZE_MD_PX, ICON_SIZE_SM_PX, ICON_SIZE_XS_PX};

// Surfaces and borders
pub const BG_WINDOW: u32 = 0x111318;
pub const BG_PANEL: u32 = 0x181b22;
pub const BG_CARD: u32 = 0x20242e;
pub const BG_TRACK: u32 = 0x14171d;
pub const BORDER_SUBTLE: u32 = 0x68768e;
pub const BACKDROP_MODAL: u32 = 0x090d_16cc;

// Text
pub const TEXT_PRIMARY: u32 = 0xe6eaf2;
pub const TEXT_MUTED: u32 = 0xa0a8bc;
pub const TEXT_ON_ACCENT: u32 = 0xffffff;
pub const TEXT_ON_BRIGHT: u32 = 0x0b0e14;
pub const TEXT_DANGER: u32 = 0xf87171;
pub const TEXT_INFO: u32 = 0x60a5fa;

// Interactive control states (ADR 0179)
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
pub const BORDER_HOVER: u32 = 0x8290a8;
pub const BORDER_SELECTED_HOVER: u32 = 0x60a5fa;
pub const BORDER_DANGER_HOVER: u32 = 0xf87171;

// Accents
pub const ACCENT_BLUE: u32 = 0x3b82f6;
pub const ACCENT_GREEN: u32 = 0x22c55e;
pub const ACCENT_AMBER: u32 = 0xf59e0b;
pub const ACCENT_RED: u32 = 0xef4444;

// Semantic surfaces and indicators extracted from app.rs
pub const BG_DROP_BLUE: u32 = 0x1e293b;
pub const BG_DROP_GREEN: u32 = 0x1e3a2f;
pub const BG_ROW_SELECTED: u32 = 0x263248;
pub const BG_WARN_SURFACE: u32 = 0x451a03;
pub const TEXT_WARN: u32 = 0xfbbf24;
pub const BORDER_REC_DEMO: u32 = 0x9f1239;
pub const TEXT_REC_DEMO: u32 = 0xfda4af;
pub const TEXT_REC_IDLE: u32 = 0xfca5a5;
pub const BG_REC_IDLE_HOVER: u32 = 0x3b1820;
pub const BG_REC_ACTIVE_HOVER: u32 = 0xdc2626;

// Waveform and EQ plot colors
pub const WAVE_PEAK_L: u32 = 0x38bdf8;
pub const WAVE_PEAK_R: u32 = 0x34d399;
pub const WAVE_PEAK_ALPHA: u8 = 0x88;
pub const WAVE_RMS_L: u32 = 0x0284c7;
pub const WAVE_RMS_R: u32 = 0x059669;
pub const BINAURAL_RING_COLOR: u32 = 0x606d85;
pub const BINAURAL_GUIDE_COLOR: u32 = 0x58647c;
pub const EQ_GRID_MINOR: u32 = 0x202530;
pub const EQ_CURVE_STEP_PX: f32 = 4.0;
pub const EQ_CURVE_BYPASS: u32 = 0x64748b;
pub const EQ_CURVE_BYPASS_FILL: u32 = 0x64748b18;
pub const EQ_CURVE_ACTIVE: u32 = WAVE_PEAK_L;
pub const EQ_CURVE_ACTIVE_FILL: u32 = 0x38bdf828;

// Spacing scale (logical px)
pub const SPACE_XS_PX: f32 = 4.0;
pub const SPACE_SM_PX: f32 = 8.0;
pub const SPACE_MD_PX: f32 = 12.0;
pub const SPACE_LG_PX: f32 = 16.0;

// Typography scale (logical px)
pub const FONT_SIZE_XS_PX: f32 = 12.0;
pub const FONT_SIZE_SM_PX: f32 = 13.0;
pub const FONT_SIZE_MD_PX: f32 = 14.0;
pub const FONT_FAMILY_MONO: &str = "Menlo";

// Corner radii (logical px)
pub const RADIUS_SM_PX: f32 = 4.0;
pub const RADIUS_MD_PX: f32 = 6.0;
pub const RADIUS_LG_PX: f32 = 8.0;

// WCAG 2.2 thresholds and minimum component sizes (ADR 0056, root ADR 0199)
pub const WCAG_TARGET_MIN_PX: f32 = 24.0;
pub const PRIMARY_ACTION_MIN_HEIGHT_PX: f32 = 28.0;
pub const WCAG_AA_MIN_CONTRAST_RATIO: f64 = 4.5;
/// Height of every operable control at text scale `1.0` (root ADR 0235).
pub const CONTROL_HEIGHT_BASE_PX: f32 = 32.0;
pub const CONTROL_PAD_Y_PX: f32 = 3.0;
pub const SE_SEARCH_BOX_MIN_WIDTH_PX: f32 = 160.0;
pub const BASE_REM_SIZE_PX: f32 = 16.0;
pub const LINE_HEIGHT_MIN_RATIO: f32 = 1.5;
pub const TEXT_SPACING_LETTER_EM: f32 = 0.12;
pub const TEXT_SPACING_WORD_EM: f32 = 0.16;
pub const TEXT_SPACING_PARA_RATIO: f32 = 2.0;
pub const MODAL_VIEWPORT_MARGIN_PX: f32 = 16.0;
pub const SHELL_NARROW_REFLOW_BREAKPOINT_PX: f32 = 640.0;
pub const PANE_DIVIDER_VISUAL_HEIGHT_PX: f32 = 6.0;
pub const PANE_DIVIDER_HIT_HEIGHT_PX: f32 = WCAG_TARGET_MIN_PX;

// Focus indicator tokens (root ADR 0200, WCAG 2.2 SC 2.4.11 / 1.4.11)
pub const FOCUS_RING_COLOR: u32 = TEXT_ON_ACCENT; // 0xffffff (>= 3.68:1 against all control bgs)
pub const FOCUS_RING_WIDTH_PX: f32 = 2.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_tokens_are_strictly_ascending() {
        const {
            assert!(SPACE_XS_PX < SPACE_SM_PX);
            assert!(SPACE_SM_PX < SPACE_MD_PX);
            assert!(SPACE_MD_PX < SPACE_LG_PX);
            assert!(FONT_SIZE_XS_PX < FONT_SIZE_SM_PX);
            assert!(FONT_SIZE_SM_PX < FONT_SIZE_MD_PX);
            assert!(RADIUS_SM_PX < RADIUS_MD_PX);
            assert!(RADIUS_MD_PX < RADIUS_LG_PX);
            assert!(ICON_SIZE_XS_PX < ICON_SIZE_SM_PX);
            assert!(ICON_SIZE_SM_PX < ICON_SIZE_MD_PX);
            assert!(WCAG_TARGET_MIN_PX <= PRIMARY_ACTION_MIN_HEIGHT_PX);
        };
        assert_eq!(BACKDROP_MODAL, 0x090d_16cc);
        assert_eq!(EQ_CURVE_ACTIVE, WAVE_PEAK_L);
    }
}
