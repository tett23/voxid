//! UI icon wrapper re-exports and common monochrome icon helpers (root ADR 0075, root ADR 0178).

use gpui::IntoElement;

pub use crate::icons::{
    ICON_SIZE_MD_PX, ICON_SIZE_SM_PX, ICON_SIZE_XS_PX, IconKind, render_svg_icon,
};

/// Renders the standard close icon at `ICON_SIZE_XS_PX`.
pub fn render_close_icon(color: u32) -> impl IntoElement {
    render_svg_icon(IconKind::Close, ICON_SIZE_XS_PX, color)
}

/// Renders a right-pointing chevron when `collapsed`, or a down-pointing chevron when expanded.
pub fn render_chevron_icon(collapsed: bool, color: u32) -> impl IntoElement {
    let kind = if collapsed {
        IconKind::ChevronRight
    } else {
        IconKind::ChevronDown
    };
    render_svg_icon(kind, ICON_SIZE_XS_PX, color)
}
