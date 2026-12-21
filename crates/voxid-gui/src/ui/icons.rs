//! Monochrome SVG icon set and common icon helpers (root ADR 0075, root ADR 0178).

use gpui::{IntoElement, Styled, px, rgb, svg};

pub const ICON_SIZE_XS_PX: f32 = 10.0;
pub const ICON_SIZE_SM_PX: f32 = 12.0;
pub const ICON_SIZE_MD_PX: f32 = 14.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconKind {
    Close,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    Plus,
    Minus,
    ZoomIn,
    ZoomOut,
    RecordDot,
    StopSquare,
    PlayTriangle,
    PortPin,
    Search,
    Settings,
    Folder,
    VolumeMute,
    Warning,
}

impl IconKind {
    pub const ALL: [IconKind; 17] = [
        IconKind::Close,
        IconKind::ChevronLeft,
        IconKind::ChevronRight,
        IconKind::ChevronDown,
        IconKind::Plus,
        IconKind::Minus,
        IconKind::ZoomIn,
        IconKind::ZoomOut,
        IconKind::RecordDot,
        IconKind::StopSquare,
        IconKind::PlayTriangle,
        IconKind::PortPin,
        IconKind::Search,
        IconKind::Settings,
        IconKind::Folder,
        IconKind::VolumeMute,
        IconKind::Warning,
    ];

    #[must_use]
    pub const fn asset_rel_path(self) -> &'static str {
        match self {
            IconKind::Close => "assets/icons/close.svg",
            IconKind::ChevronLeft => "assets/icons/chevron-left.svg",
            IconKind::ChevronRight => "assets/icons/chevron-right.svg",
            IconKind::ChevronDown => "assets/icons/chevron-down.svg",
            IconKind::Plus => "assets/icons/plus.svg",
            IconKind::Minus => "assets/icons/minus.svg",
            IconKind::ZoomIn => "assets/icons/zoom-in.svg",
            IconKind::ZoomOut => "assets/icons/zoom-out.svg",
            IconKind::RecordDot => "assets/icons/record-dot.svg",
            IconKind::StopSquare => "assets/icons/stop-square.svg",
            IconKind::PlayTriangle => "assets/icons/play.svg",
            IconKind::PortPin => "assets/icons/port-pin.svg",
            IconKind::Search => "assets/icons/search.svg",
            IconKind::Settings => "assets/icons/settings.svg",
            IconKind::Folder => "assets/icons/folder.svg",
            IconKind::VolumeMute => "assets/icons/volume-mute.svg",
            IconKind::Warning => "assets/icons/warning.svg",
        }
    }

    #[must_use]
    pub const fn svg_bytes(self) -> &'static [u8] {
        match self {
            IconKind::Close => include_bytes!("../../../../assets/icons/close.svg"),
            IconKind::ChevronLeft => include_bytes!("../../../../assets/icons/chevron-left.svg"),
            IconKind::ChevronRight => include_bytes!("../../../../assets/icons/chevron-right.svg"),
            IconKind::ChevronDown => include_bytes!("../../../../assets/icons/chevron-down.svg"),
            IconKind::Plus => include_bytes!("../../../../assets/icons/plus.svg"),
            IconKind::Minus => include_bytes!("../../../../assets/icons/minus.svg"),
            IconKind::ZoomIn => include_bytes!("../../../../assets/icons/zoom-in.svg"),
            IconKind::ZoomOut => include_bytes!("../../../../assets/icons/zoom-out.svg"),
            IconKind::RecordDot => include_bytes!("../../../../assets/icons/record-dot.svg"),
            IconKind::StopSquare => include_bytes!("../../../../assets/icons/stop-square.svg"),
            IconKind::PlayTriangle => include_bytes!("../../../../assets/icons/play.svg"),
            IconKind::PortPin => include_bytes!("../../../../assets/icons/port-pin.svg"),
            IconKind::Search => include_bytes!("../../../../assets/icons/search.svg"),
            IconKind::Settings => include_bytes!("../../../../assets/icons/settings.svg"),
            IconKind::Folder => include_bytes!("../../../../assets/icons/folder.svg"),
            IconKind::VolumeMute => include_bytes!("../../../../assets/icons/volume-mute.svg"),
            IconKind::Warning => include_bytes!("../../../../assets/icons/warning.svg"),
        }
    }
}

/// Renders an embedded monochrome SVG icon tinted by a palette color token.
pub fn render_svg_icon(kind: IconKind, size_px: f32, color: u32) -> impl IntoElement {
    svg()
        .data(kind.svg_bytes())
        .size(px(size_px))
        .flex_shrink_0()
        .text_color(rgb(color))
}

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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn all_icons_have_unique_paths_and_valid_svg_markup() {
        let mut paths = HashSet::new();
        for kind in IconKind::ALL {
            assert!(paths.insert(kind.asset_rel_path()));
            let markup = std::str::from_utf8(kind.svg_bytes()).expect("svg must be UTF-8");
            assert!(markup.contains("<svg"), "{kind:?} missing <svg");
            assert!(markup.contains("viewBox="), "{kind:?} missing viewBox=");
            let _elem = render_svg_icon(kind, ICON_SIZE_SM_PX, 0xe6eaf2);
        }
        assert_eq!(paths.len(), 17);
    }
}
