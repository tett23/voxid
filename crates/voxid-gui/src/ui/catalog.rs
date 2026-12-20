//! Interactive GPUI UI component catalog and contract verification metadata
//! (root ADR 0056, root ADR 0075, root ADR 0178, root ADR 0179).

use gpui::prelude::FluentBuilder;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, Window, div, px, rgb,
};

use crate::ui::accessibility::{
    InteractiveButtonKind, TextSpacingSpec, button_target_spec, meets_wcag_aa,
    normalize_text_scale, rem_size_px_for_scale, wcag_contrast_ratio,
};
use crate::ui::controls::{
    AddNodePaletteMenuSpec, AlignedRouteSlots, ButtonVariant, CollapsibleDetailsSpec,
    OverflowMenuSpec, ZoomControlIds, add_node_palette_trigger, aligned_route_header_with_widths,
    aligned_route_row_responsive, button, button_disabled, button_with_icon,
    collapsible_details_toggle, icon_button, labeled_toolbar_row, on_off_toggle_button,
    overflow_menu_trigger, render_zoom_controls, route_column_toggle, route_column_widths_px,
    status_badge, toggle_button, toolbar_divider, toolbar_group,
};
use crate::ui::ia::NodePaletteCategory;
use crate::ui::icons::{
    ICON_SIZE_MD_PX, ICON_SIZE_SM_PX, ICON_SIZE_XS_PX, IconKind, render_chevron_icon,
    render_close_icon, render_svg_icon,
};
use crate::ui::overlay::{
    AddNodePaletteMenuFrame, ConfirmDialogFrame, ContextMenuFrame, ModalFrame, ModalFrameSpec,
    OverflowMenuFrame, ToastBanner, TooltipCard,
};
use crate::ui::primitives::{
    BadgeTone, badge, divider_horizontal, divider_vertical, empty_state_card, monospace_readout,
    panel_card, section_header,
};
use crate::ui::tokens::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CARD, BG_CONTROL_ACTIVE,
    BG_CONTROL_HOVER, BG_DANGER, BG_DANGER_ACTIVE, BG_DANGER_HOVER, BG_DROP_BLUE, BG_DROP_GREEN,
    BG_GHOST_ACTIVE, BG_GHOST_HOVER, BG_PANEL, BG_REC_IDLE_HOVER, BG_ROW_SELECTED, BG_SELECTED,
    BG_SELECTED_ACTIVE, BG_SELECTED_HOVER, BG_TOGGLE_OFF, BG_TRACK, BG_WARN_SURFACE, BG_WINDOW,
    BORDER_SUBTLE, EQ_CURVE_ACTIVE, EQ_CURVE_BYPASS, FONT_SIZE_MD_PX, FONT_SIZE_SM_PX,
    FONT_SIZE_XS_PX, PRIMARY_ACTION_MIN_HEIGHT_PX, RADIUS_LG_PX, RADIUS_MD_PX, RADIUS_SM_PX,
    SPACE_LG_PX, SPACE_MD_PX, SPACE_SM_PX, SPACE_XS_PX, TEXT_DANGER, TEXT_INFO, TEXT_MUTED,
    TEXT_ON_ACCENT, TEXT_PRIMARY, TEXT_REC_DEMO, TEXT_REC_IDLE, TEXT_WARN, WAVE_PEAK_L,
    WAVE_PEAK_R, WAVE_RMS_L, WAVE_RMS_R, WCAG_AA_MIN_CONTRAST_RATIO, WCAG_TARGET_MIN_PX,
};

/// Canonical state filter labels showcased by [`UiCatalogView`] (root ADR 0178).
pub const ALL_CATALOG_STATES: [&str; 7] = [
    "Default", "Active", "Disabled", "Danger", "Warning", "LongText", "Narrow",
];

const DEFAULT_STATES: &[&str] = &["Default"];
const INTERACTIVE_STATES: &[&str] = &ALL_CATALOG_STATES;
const OVERLAY_STATES: &[&str] = &["Default", "Danger", "Warning", "LongText", "Narrow"];

/// Five architectural layers registered in [`UiCatalog`] (root ADR 0178).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatalogLayer {
    Tokens,
    Primitives,
    Controls,
    Overlays,
    DomainParts,
}

impl CatalogLayer {
    pub const ALL: [CatalogLayer; 5] = [
        CatalogLayer::Tokens,
        CatalogLayer::Primitives,
        CatalogLayer::Controls,
        CatalogLayer::Overlays,
        CatalogLayer::DomainParts,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            CatalogLayer::Tokens => "Tokens",
            CatalogLayer::Primitives => "Primitives",
            CatalogLayer::Controls => "Controls",
            CatalogLayer::Overlays => "Overlays",
            CatalogLayer::DomainParts => "Domain Parts",
        }
    }

    #[must_use]
    pub const fn section_id(self) -> &'static str {
        match self {
            CatalogLayer::Tokens => "catalog-layer-tokens",
            CatalogLayer::Primitives => "catalog-layer-primitives",
            CatalogLayer::Controls => "catalog-layer-controls",
            CatalogLayer::Overlays => "catalog-layer-overlays",
            CatalogLayer::DomainParts => "catalog-layer-domain-parts",
        }
    }
}

/// Foreground/background token pair audited against WCAG 2.2 AA (`>= 4.5:1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContrastPair {
    pub name: &'static str,
    pub fg_rgb: u32,
    pub bg_rgb: u32,
}

impl ContrastPair {
    #[must_use]
    pub fn contrast_ratio(self) -> f64 {
        wcag_contrast_ratio(self.fg_rgb, self.bg_rgb)
    }

    #[must_use]
    pub fn meets_aa(self) -> bool {
        meets_wcag_aa(self.fg_rgb, self.bg_rgb)
    }
}

/// Registry entry describing one token set, primitive, control, overlay, or domain part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogEntry {
    pub id: &'static str,
    pub layer: CatalogLayer,
    pub title: &'static str,
    pub states: &'static [&'static str],
    pub contrast_pairs: &'static [ContrastPair],
    pub min_target: Option<InteractiveButtonKind>,
}

/// Static catalog registry checked by contract tests and rendered by [`UiCatalogView`].
#[derive(Debug, Clone, Copy)]
pub struct UiCatalog {
    pub entries: &'static [CatalogEntry],
}

const SURFACE_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "TEXT_PRIMARY / BG_WINDOW",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_WINDOW,
    },
    ContrastPair {
        name: "TEXT_PRIMARY / BG_PANEL",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_PANEL,
    },
    ContrastPair {
        name: "TEXT_PRIMARY / BG_CARD",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CARD,
    },
    ContrastPair {
        name: "TEXT_PRIMARY / BG_TRACK",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_TRACK,
    },
    ContrastPair {
        name: "TEXT_MUTED / BG_WINDOW",
        fg_rgb: TEXT_MUTED,
        bg_rgb: BG_WINDOW,
    },
    ContrastPair {
        name: "TEXT_MUTED / BG_PANEL",
        fg_rgb: TEXT_MUTED,
        bg_rgb: BG_PANEL,
    },
    ContrastPair {
        name: "TEXT_MUTED / BG_CARD",
        fg_rgb: TEXT_MUTED,
        bg_rgb: BG_CARD,
    },
    ContrastPair {
        name: "TEXT_MUTED / BG_TRACK",
        fg_rgb: TEXT_MUTED,
        bg_rgb: BG_TRACK,
    },
];

const ACCENT_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "ACCENT_GREEN / BG_TRACK",
        fg_rgb: ACCENT_GREEN,
        bg_rgb: BG_TRACK,
    },
    ContrastPair {
        name: "ACCENT_AMBER / BG_TRACK",
        fg_rgb: ACCENT_AMBER,
        bg_rgb: BG_TRACK,
    },
    ContrastPair {
        name: "ACCENT_RED / BG_WINDOW",
        fg_rgb: ACCENT_RED,
        bg_rgb: BG_WINDOW,
    },
    ContrastPair {
        name: "TEXT_WARN / BG_WARN_SURFACE",
        fg_rgb: TEXT_WARN,
        bg_rgb: BG_WARN_SURFACE,
    },
    ContrastPair {
        name: "TEXT_REC_DEMO / BG_WINDOW",
        fg_rgb: TEXT_REC_DEMO,
        bg_rgb: BG_WINDOW,
    },
    ContrastPair {
        name: "TEXT_REC_IDLE / BG_REC_IDLE_HOVER",
        fg_rgb: TEXT_REC_IDLE,
        bg_rgb: BG_REC_IDLE_HOVER,
    },
    ContrastPair {
        name: "TEXT_DANGER / BG_CARD",
        fg_rgb: TEXT_DANGER,
        bg_rgb: BG_CARD,
    },
    ContrastPair {
        name: "TEXT_INFO / BG_CARD",
        fg_rgb: TEXT_INFO,
        bg_rgb: BG_CARD,
    },
];

const BADGE_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "Badge Neutral",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CARD,
    },
    ContrastPair {
        name: "Badge Info",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_DROP_BLUE,
    },
    ContrastPair {
        name: "Badge Success",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_DROP_GREEN,
    },
    ContrastPair {
        name: "Badge Warning",
        fg_rgb: TEXT_WARN,
        bg_rgb: BG_WARN_SURFACE,
    },
    ContrastPair {
        name: "Badge Danger",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_DANGER,
    },
];

const PRIMARY_BUTTON_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "Primary Default",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED,
    },
    ContrastPair {
        name: "Primary Hover",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED_HOVER,
    },
    ContrastPair {
        name: "Primary Active",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED_ACTIVE,
    },
];

const SECONDARY_BUTTON_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "Secondary Default",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CARD,
    },
    ContrastPair {
        name: "Secondary Hover",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CONTROL_HOVER,
    },
    ContrastPair {
        name: "Secondary Active",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CONTROL_ACTIVE,
    },
];

const DANGER_BUTTON_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "Danger Default",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_DANGER,
    },
    ContrastPair {
        name: "Danger Hover",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_DANGER_HOVER,
    },
    ContrastPair {
        name: "Danger Active",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_DANGER_ACTIVE,
    },
];

const GHOST_BUTTON_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "Ghost Default",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_TRACK,
    },
    ContrastPair {
        name: "Ghost Hover",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_GHOST_HOVER,
    },
    ContrastPair {
        name: "Ghost Active",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_GHOST_ACTIVE,
    },
];

const TOGGLE_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "Toggle Off Default",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_TOGGLE_OFF,
    },
    ContrastPair {
        name: "Toggle On Default",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED,
    },
    ContrastPair {
        name: "Toggle On Hover",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED_HOVER,
    },
    ContrastPair {
        name: "Toggle On Active",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED_ACTIVE,
    },
    ContrastPair {
        name: "Row Selected",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_ROW_SELECTED,
    },
];

const TOOLBAR_GROUP_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "Toolbar Label / BG_PANEL",
        fg_rgb: TEXT_MUTED,
        bg_rgb: BG_PANEL,
    },
    ContrastPair {
        name: "Primary Default",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED,
    },
    ContrastPair {
        name: "Primary Hover",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED_HOVER,
    },
    ContrastPair {
        name: "Primary Active",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED_ACTIVE,
    },
    ContrastPair {
        name: "Secondary Default",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CARD,
    },
    ContrastPair {
        name: "Secondary Hover",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CONTROL_HOVER,
    },
    ContrastPair {
        name: "Secondary Active",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CONTROL_ACTIVE,
    },
];

const ALIGNED_ROUTE_ROW_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "Route Label / BG_CARD",
        fg_rgb: TEXT_MUTED,
        bg_rgb: BG_CARD,
    },
    ContrastPair {
        name: "Primary Default",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED,
    },
    ContrastPair {
        name: "Primary Hover",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED_HOVER,
    },
    ContrastPair {
        name: "Primary Active",
        fg_rgb: TEXT_ON_ACCENT,
        bg_rgb: BG_SELECTED_ACTIVE,
    },
    ContrastPair {
        name: "Secondary Default",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CARD,
    },
    ContrastPair {
        name: "Secondary Hover",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CONTROL_HOVER,
    },
    ContrastPair {
        name: "Secondary Active",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CONTROL_ACTIVE,
    },
];

const OVERLAY_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "Modal Title / BG_PANEL",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_PANEL,
    },
    ContrastPair {
        name: "Modal Body / BG_PANEL",
        fg_rgb: TEXT_MUTED,
        bg_rgb: BG_PANEL,
    },
    ContrastPair {
        name: "Menu / Tooltip Title / BG_CARD",
        fg_rgb: TEXT_PRIMARY,
        bg_rgb: BG_CARD,
    },
    ContrastPair {
        name: "Tooltip Body / BG_CARD",
        fg_rgb: TEXT_MUTED,
        bg_rgb: BG_CARD,
    },
];

const AUDIO_STATUS_PILL_CONTRAST_PAIRS: &[ContrastPair] = &[
    ContrastPair {
        name: "ACTIVE Pill / BG_TRACK",
        fg_rgb: ACCENT_GREEN,
        bg_rgb: BG_TRACK,
    },
    ContrastPair {
        name: "DEGRADED Pill / BG_TRACK",
        fg_rgb: ACCENT_AMBER,
        bg_rgb: BG_TRACK,
    },
];

/// Complete built-in UI catalog entries across all 5 architectural layers.
pub const DEFAULT_CATALOG_ENTRIES: &[CatalogEntry] = &[
    // Tokens
    CatalogEntry {
        id: "tokens-surfaces",
        layer: CatalogLayer::Tokens,
        title: "Surface & Text Tokens",
        states: DEFAULT_STATES,
        contrast_pairs: SURFACE_CONTRAST_PAIRS,
        min_target: None,
    },
    CatalogEntry {
        id: "tokens-accents",
        layer: CatalogLayer::Tokens,
        title: "Accent & Semantic Color Tokens",
        states: DEFAULT_STATES,
        contrast_pairs: ACCENT_CONTRAST_PAIRS,
        min_target: None,
    },
    CatalogEntry {
        id: "tokens-scales",
        layer: CatalogLayer::Tokens,
        title: "Spacing, Typography, Radii & Icons",
        states: DEFAULT_STATES,
        contrast_pairs: SURFACE_CONTRAST_PAIRS,
        min_target: None,
    },
    // Primitives
    CatalogEntry {
        id: "primitives-panel-card",
        layer: CatalogLayer::Primitives,
        title: "PanelCard, SectionHeader & Dividers",
        states: DEFAULT_STATES,
        contrast_pairs: SURFACE_CONTRAST_PAIRS,
        min_target: None,
    },
    CatalogEntry {
        id: "primitives-badges",
        layer: CatalogLayer::Primitives,
        title: "Badge (All Semantic Tones)",
        states: DEFAULT_STATES,
        contrast_pairs: BADGE_CONTRAST_PAIRS,
        min_target: None,
    },
    CatalogEntry {
        id: "primitives-empty-state",
        layer: CatalogLayer::Primitives,
        title: "EmptyStateCard & MonospaceReadout",
        states: &["Default", "LongText", "Narrow"],
        contrast_pairs: SURFACE_CONTRAST_PAIRS,
        min_target: None,
    },
    CatalogEntry {
        id: "primitives-icons",
        layer: CatalogLayer::Primitives,
        title: "SVG Icon Set (ADR 0075)",
        states: DEFAULT_STATES,
        contrast_pairs: SURFACE_CONTRAST_PAIRS,
        min_target: None,
    },
    // Controls
    CatalogEntry {
        id: "controls-button-primary",
        layer: CatalogLayer::Controls,
        title: "Button (Primary)",
        states: INTERACTIVE_STATES,
        contrast_pairs: PRIMARY_BUTTON_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "controls-button-secondary",
        layer: CatalogLayer::Controls,
        title: "Button (Secondary)",
        states: INTERACTIVE_STATES,
        contrast_pairs: SECONDARY_BUTTON_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "controls-button-danger",
        layer: CatalogLayer::Controls,
        title: "Button (Danger)",
        states: INTERACTIVE_STATES,
        contrast_pairs: DANGER_BUTTON_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "controls-button-ghost",
        layer: CatalogLayer::Controls,
        title: "Button (Ghost / MenuItem)",
        states: INTERACTIVE_STATES,
        contrast_pairs: GHOST_BUTTON_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "controls-icon-button",
        layer: CatalogLayer::Controls,
        title: "IconButton & ButtonWithIcon",
        states: INTERACTIVE_STATES,
        contrast_pairs: SECONDARY_BUTTON_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::SmallIconToggle),
    },
    CatalogEntry {
        id: "controls-toggles",
        layer: CatalogLayer::Controls,
        title: "SmallToggle & OnOffToggle",
        states: INTERACTIVE_STATES,
        contrast_pairs: TOGGLE_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::SmallToggle),
    },
    CatalogEntry {
        id: "controls-status-badge",
        layer: CatalogLayer::Controls,
        title: "StatusBadge",
        states: &["Default", "Active", "Warning", "Danger"],
        contrast_pairs: BADGE_CONTRAST_PAIRS,
        min_target: None,
    },
    CatalogEntry {
        id: "toolbar-group",
        layer: CatalogLayer::Controls,
        title: "Labeled Toolbar Group",
        states: &["Default", "Active", "Disabled", "LongText", "Narrow"],
        contrast_pairs: TOOLBAR_GROUP_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "aligned-route-row",
        layer: CatalogLayer::Controls,
        title: "Aligned Route Row",
        states: &["Default", "Active", "Disabled", "LongText", "Narrow"],
        contrast_pairs: ALIGNED_ROUTE_ROW_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::SmallToggle),
    },
    CatalogEntry {
        id: "zoom-controls",
        layer: CatalogLayer::Controls,
        title: "Zoom Controls",
        states: &["Default", "Active", "LongText", "Narrow"],
        contrast_pairs: TOOLBAR_GROUP_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "overflow-menu",
        layer: CatalogLayer::Controls,
        title: "OverflowMenu",
        states: INTERACTIVE_STATES,
        contrast_pairs: OVERLAY_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "collapsible-details",
        layer: CatalogLayer::Controls,
        title: "CollapsibleDetails",
        states: &["Default", "Active", "LongText", "Narrow"],
        contrast_pairs: OVERLAY_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    // Overlays
    CatalogEntry {
        id: "add-node-palette-menu",
        layer: CatalogLayer::Overlays,
        title: "AddNodePaletteMenu",
        states: OVERLAY_STATES,
        contrast_pairs: OVERLAY_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "overlays-modal-frame",
        layer: CatalogLayer::Overlays,
        title: "ModalFrame",
        states: OVERLAY_STATES,
        contrast_pairs: OVERLAY_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "overlays-confirm-two",
        layer: CatalogLayer::Overlays,
        title: "ConfirmDialogFrame (2-Choice)",
        states: OVERLAY_STATES,
        contrast_pairs: OVERLAY_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "overlays-confirm-three",
        layer: CatalogLayer::Overlays,
        title: "ConfirmDialogFrame (3-Choice)",
        states: OVERLAY_STATES,
        contrast_pairs: OVERLAY_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "overlays-context-menu",
        layer: CatalogLayer::Overlays,
        title: "ContextMenuFrame",
        states: OVERLAY_STATES,
        contrast_pairs: OVERLAY_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "overlays-toast-tooltip",
        layer: CatalogLayer::Overlays,
        title: "ToastBanner & TooltipCard",
        states: OVERLAY_STATES,
        contrast_pairs: OVERLAY_CONTRAST_PAIRS,
        min_target: None,
    },
    // Domain parts
    CatalogEntry {
        id: "domain-channel-row",
        layer: CatalogLayer::DomainParts,
        title: "ChannelRow",
        states: &["Default", "Active", "Disabled", "LongText", "Narrow"],
        contrast_pairs: TOGGLE_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::SmallToggle),
    },
    CatalogEntry {
        id: "domain-meter-pair",
        layer: CatalogLayer::DomainParts,
        title: "MeterPair",
        states: &["Default", "Warning", "Danger"],
        contrast_pairs: ACCENT_CONTRAST_PAIRS,
        min_target: None,
    },
    CatalogEntry {
        id: "domain-node-header",
        layer: CatalogLayer::DomainParts,
        title: "NodeHeader",
        states: &["Default", "Active", "Warning", "LongText", "Narrow"],
        contrast_pairs: SURFACE_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::NodeCardToggle),
    },
    CatalogEntry {
        id: "domain-eq-curve-view",
        layer: CatalogLayer::DomainParts,
        title: "EqCurveView",
        states: &["Default", "Active", "Disabled"],
        contrast_pairs: SURFACE_CONTRAST_PAIRS,
        min_target: None,
    },
    CatalogEntry {
        id: "domain-chain-preview-table",
        layer: CatalogLayer::DomainParts,
        title: "ChainPreviewTable",
        states: &["Default", "LongText", "Narrow"],
        contrast_pairs: SURFACE_CONTRAST_PAIRS,
        min_target: None,
    },
    CatalogEntry {
        id: "domain-audio-status-pill",
        layer: CatalogLayer::DomainParts,
        title: "AudioStatusPill",
        states: &["Default", "Active", "Warning", "LongText", "Narrow"],
        contrast_pairs: AUDIO_STATUS_PILL_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
    CatalogEntry {
        id: "overlays-degraded-diagnosis-modal",
        layer: CatalogLayer::Overlays,
        title: "DegradedDiagnosisModal",
        states: OVERLAY_STATES,
        contrast_pairs: OVERLAY_CONTRAST_PAIRS,
        min_target: Some(InteractiveButtonKind::PillButton),
    },
];

impl UiCatalog {
    pub const DEFAULT: Self = Self {
        entries: DEFAULT_CATALOG_ENTRIES,
    };

    #[must_use]
    pub const fn default_catalog() -> Self {
        Self::DEFAULT
    }

    /// Iterates entries belonging to `layer`.
    pub fn entries_in_layer(&self, layer: CatalogLayer) -> impl Iterator<Item = &CatalogEntry> {
        self.entries
            .iter()
            .filter(move |entry| entry.layer == layer)
    }

    /// Returns `true` when every registered contrast pair satisfies WCAG 2.2 AA (`>= 4.5:1`).
    #[must_use]
    pub fn all_contrast_pairs_meet_aa(&self) -> bool {
        self.entries
            .iter()
            .flat_map(|entry| entry.contrast_pairs.iter())
            .all(|pair| pair.meets_aa())
    }

    /// Returns `true` when every registered `min_target` meets ADR 0056 minimum sizes.
    #[must_use]
    pub fn all_targets_meet_adr0056(&self) -> bool {
        self.entries.iter().all(|entry| match entry.min_target {
            None => true,
            Some(kind) => {
                let spec = button_target_spec(kind);
                let min_h = match kind {
                    InteractiveButtonKind::PillButton => PRIMARY_ACTION_MIN_HEIGHT_PX,
                    _ => WCAG_TARGET_MIN_PX,
                };
                spec.min_width_px >= WCAG_TARGET_MIN_PX && spec.min_height_px >= min_h
            }
        })
    }
}

/// Interactive overlay preview state inside [`UiCatalogView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CatalogOverlayPreview {
    #[default]
    None,
    ModalFrame,
    ConfirmTwoChoice,
    ConfirmThreeChoice,
    ContextMenu,
}

/// Interactive scrollable visual catalog of all UI layers and states (root ADR 0178, root ADR 0199).
pub struct UiCatalogView {
    pub catalog: UiCatalog,
    pub selected_state: &'static str,
    pub preview_overlay: CatalogOverlayPreview,
    pub preview_text_scale: f32,
    pub preview_wcag_spacing: bool,
    pub preview_narrow_320: bool,
}

impl Default for UiCatalogView {
    fn default() -> Self {
        Self::new()
    }
}

impl UiCatalogView {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            catalog: UiCatalog::DEFAULT,
            selected_state: "Default",
            preview_overlay: CatalogOverlayPreview::None,
            preview_text_scale: 1.0,
            preview_wcag_spacing: false,
            preview_narrow_320: false,
        }
    }

    #[must_use]
    pub const fn with_catalog(catalog: UiCatalog) -> Self {
        Self {
            catalog,
            selected_state: "Default",
            preview_overlay: CatalogOverlayPreview::None,
            preview_text_scale: 1.0,
            preview_wcag_spacing: false,
            preview_narrow_320: false,
        }
    }

    /// Sets the catalog preview text scale clamped to `[1.0, 2.0]` (root ADR 0199).
    pub fn set_preview_text_scale(&mut self, scale: f32) {
        self.preview_text_scale = normalize_text_scale(scale);
    }

    /// Toggles WCAG `1.4.12` spacing margin simulation in the catalog preview (root ADR 0199).
    pub fn set_preview_wcag_spacing(&mut self, enabled: bool) {
        self.preview_wcag_spacing = enabled;
    }

    /// Toggles `320 × 640` narrow reflow width preview in the catalog (root ADR 0199).
    pub fn set_preview_narrow_320(&mut self, enabled: bool) {
        self.preview_narrow_320 = enabled;
    }

    /// Sets the active preview state if it is listed in [`ALL_CATALOG_STATES`].
    pub fn select_state(&mut self, state: &'static str) {
        if ALL_CATALOG_STATES.contains(&state) {
            self.selected_state = state;
        }
    }

    fn state_slug(state: &str) -> &'static str {
        match state {
            "Default" => "default",
            "Active" => "active",
            "Disabled" => "disabled",
            "Danger" => "danger",
            "Warning" => "warning",
            "LongText" => "longtext",
            "Narrow" => "narrow",
            _ => "other",
        }
    }

    fn sample_label(&self, short: &'static str, long: &'static str) -> &'static str {
        if self.selected_state == "LongText" {
            long
        } else {
            short
        }
    }

    fn render_entry_header(entry: &CatalogEntry) -> gpui::Stateful<gpui::Div> {
        let id = entry.id;
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(entry.title),
            )
            .child(monospace_readout(entry.id, TEXT_MUTED))
    }

    fn render_color_swatch(name: &'static str, color: u32) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(BG_PANEL))
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .child(
                div()
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded_sm()
                    .bg(rgb(color))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_xs().text_color(rgb(TEXT_PRIMARY)).child(name))
                    .child(monospace_readout(format!("0x{color:06x}"), TEXT_MUTED)),
            )
    }

    fn render_contrast_chip(pair: &ContrastPair) -> gpui::Div {
        let ratio = pair.contrast_ratio();
        let ok = ratio >= WCAG_AA_MIN_CONTRAST_RATIO;
        let tone = if ok {
            BadgeTone::Success
        } else {
            BadgeTone::Danger
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(pair.bg_rgb))
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(pair.fg_rgb))
                    .child(pair.name),
            )
            .child(badge(format!("{ratio:.2}:1"), tone))
    }

    fn render_tokens_section(&self) -> gpui::Stateful<gpui::Div> {
        let swatches = [
            ("BG_WINDOW", BG_WINDOW),
            ("BG_PANEL", BG_PANEL),
            ("BG_CARD", BG_CARD),
            ("BG_TRACK", BG_TRACK),
            ("BORDER_SUBTLE", BORDER_SUBTLE),
            ("TEXT_PRIMARY", TEXT_PRIMARY),
            ("TEXT_MUTED", TEXT_MUTED),
            ("ACCENT_BLUE", ACCENT_BLUE),
            ("ACCENT_GREEN", ACCENT_GREEN),
            ("ACCENT_AMBER", ACCENT_AMBER),
            ("ACCENT_RED", ACCENT_RED),
            ("BG_SELECTED", BG_SELECTED),
            ("BG_DANGER", BG_DANGER),
            ("BG_WARN_SURFACE", BG_WARN_SURFACE),
            ("WAVE_PEAK_L", WAVE_PEAK_L),
            ("WAVE_PEAK_R", WAVE_PEAK_R),
            ("WAVE_RMS_L", WAVE_RMS_L),
            ("WAVE_RMS_R", WAVE_RMS_R),
        ];
        let mut section = div()
            .id(CatalogLayer::Tokens.section_id())
            .debug_selector(|| CatalogLayer::Tokens.section_id().to_string())
            .flex()
            .flex_col()
            .gap_2()
            .child(section_header("Layer 1: Tokens"));

        for entry in self.catalog.entries_in_layer(CatalogLayer::Tokens) {
            let mut card = panel_card().child(Self::render_entry_header(entry));
            match entry.id {
                "tokens-surfaces" => {
                    card = card
                        .child(
                            div().flex().flex_wrap().gap_2().children(
                                swatches
                                    .iter()
                                    .map(|(n, c)| Self::render_color_swatch(n, *c)),
                            ),
                        )
                        .child(
                            div().flex().flex_wrap().gap_2().children(
                                entry.contrast_pairs.iter().map(Self::render_contrast_chip),
                            ),
                        );
                }
                "tokens-accents" => {
                    card =
                        card.child(
                            div().flex().flex_wrap().gap_2().children(
                                entry.contrast_pairs.iter().map(Self::render_contrast_chip),
                            ),
                        );
                }
                _ => {
                    card = card.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_3()
                            .child(monospace_readout(
                                format!(
                                    "space: {SPACE_XS_PX:.0}/{SPACE_SM_PX:.0}/{SPACE_MD_PX:.0}/{SPACE_LG_PX:.0}px"
                                ),
                                TEXT_PRIMARY,
                            ))
                            .child(monospace_readout(
                                format!(
                                    "font: {FONT_SIZE_XS_PX:.0}/{FONT_SIZE_SM_PX:.0}/{FONT_SIZE_MD_PX:.0}px"
                                ),
                                TEXT_PRIMARY,
                            ))
                            .child(monospace_readout(
                                format!(
                                    "radius: {RADIUS_SM_PX:.0}/{RADIUS_MD_PX:.0}/{RADIUS_LG_PX:.0}px"
                                ),
                                TEXT_PRIMARY,
                            ))
                            .child(monospace_readout(
                                format!(
                                    "icons: {ICON_SIZE_XS_PX:.0}/{ICON_SIZE_SM_PX:.0}/{ICON_SIZE_MD_PX:.0}px"
                                ),
                                TEXT_PRIMARY,
                            ))
                            .child(monospace_readout(
                                format!(
                                    "wcag: min {WCAG_TARGET_MIN_PX:.0}px, primary_h {PRIMARY_ACTION_MIN_HEIGHT_PX:.0}px"
                                ),
                                TEXT_MUTED,
                            )),
                    );
                }
            }
            section = section.child(card);
        }
        section
    }

    fn render_primitives_section(&self) -> gpui::Stateful<gpui::Div> {
        let mut section = div()
            .id(CatalogLayer::Primitives.section_id())
            .debug_selector(|| CatalogLayer::Primitives.section_id().to_string())
            .flex()
            .flex_col()
            .gap_2()
            .child(section_header("Layer 2: Primitives & SVG Icons"));

        for entry in self.catalog.entries_in_layer(CatalogLayer::Primitives) {
            let mut card = panel_card().child(Self::render_entry_header(entry));
            match entry.id {
                "primitives-panel-card" => {
                    card = card
                        .child(section_header("Sample SectionHeader"))
                        .child(divider_horizontal())
                        .child(
                            div()
                                .h(px(28.0))
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(monospace_readout("Left Cell", TEXT_PRIMARY))
                                .child(divider_vertical())
                                .child(monospace_readout("Right Cell", TEXT_MUTED)),
                        );
                }
                "primitives-badges" => {
                    card = card.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(badge("Neutral", BadgeTone::Neutral))
                            .child(badge("Info", BadgeTone::Info))
                            .child(badge("Success", BadgeTone::Success))
                            .child(badge("Warning", BadgeTone::Warning))
                            .child(badge("Danger", BadgeTone::Danger)),
                    );
                }
                "primitives-empty-state" => {
                    let title = self.sample_label(
                        "No items configured",
                        "No items configured for this long overflowing title showcase preview",
                    );
                    let desc = self.sample_label(
                        "Add a device or preset to get started.",
                        "Add a device or preset to get started. Long descriptive text wraps cleanly inside narrow viewports without clipping.",
                    );
                    card = card
                        .child(empty_state_card(title, desc))
                        .child(monospace_readout("  -6.2 dBTP | -14.0 LUFS", TEXT_PRIMARY));
                }
                _ => {
                    let icon_grid = div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(IconKind::ALL.into_iter().map(|kind| {
                            div()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .bg(rgb(BG_PANEL))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(render_svg_icon(kind, ICON_SIZE_XS_PX, TEXT_MUTED))
                                .child(render_svg_icon(kind, ICON_SIZE_SM_PX, TEXT_PRIMARY))
                                .child(render_svg_icon(kind, ICON_SIZE_MD_PX, ACCENT_BLUE))
                                .child(monospace_readout(format!("{kind:?}"), TEXT_MUTED))
                        }))
                        .child(render_close_icon(TEXT_PRIMARY))
                        .child(render_chevron_icon(true, TEXT_PRIMARY))
                        .child(render_chevron_icon(false, TEXT_PRIMARY));
                    card = card.child(icon_grid);
                }
            }
            section = section.child(card);
        }
        section
    }

    fn render_controls_section(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let is_active = self.selected_state == "Active";
        let is_disabled = self.selected_state == "Disabled";
        let is_danger = self.selected_state == "Danger";
        let is_warning = self.selected_state == "Warning";
        let primary_label = self.sample_label(
            "Primary",
            "Primary Action With Very Long Label For Wrapping Check",
        );
        let secondary_label = self.sample_label("Secondary", "Secondary Action Long Label");

        let mut section = div()
            .id(CatalogLayer::Controls.section_id())
            .debug_selector(|| CatalogLayer::Controls.section_id().to_string())
            .flex()
            .flex_col()
            .gap_2()
            .child(section_header("Layer 3: Controls"));

        for entry in self.catalog.entries_in_layer(CatalogLayer::Controls) {
            let mut card = panel_card().child(Self::render_entry_header(entry));
            match entry.id {
                "controls-button-primary" => {
                    card = card.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                button("cat-btn-primary", primary_label, ButtonVariant::Primary)
                                    .debug_selector(|| "cat-btn-primary".to_string()),
                            )
                            .when_disabled(
                                is_disabled,
                                "cat-btn-primary-disabled",
                                "Primary (Disabled)",
                            ),
                    );
                }
                "controls-button-secondary" => {
                    card = card.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                button(
                                    "cat-btn-secondary",
                                    secondary_label,
                                    ButtonVariant::Secondary,
                                )
                                .debug_selector(|| "cat-btn-secondary".to_string()),
                            )
                            .child(
                                button_disabled("cat-btn-disabled", "Disabled")
                                    .debug_selector(|| "cat-btn-disabled".to_string()),
                            ),
                    );
                }
                "controls-button-danger" => {
                    card = card.child(
                        div().flex().flex_wrap().gap_2().child(
                            button(
                                "cat-btn-danger",
                                if is_danger {
                                    "Confirm Delete"
                                } else {
                                    "Danger"
                                },
                                ButtonVariant::Danger,
                            )
                            .debug_selector(|| "cat-btn-danger".to_string()),
                        ),
                    );
                }
                "controls-button-ghost" => {
                    card = card.child(
                        div().flex().flex_wrap().gap_2().child(
                            button("cat-btn-ghost", "Ghost Menu Item", ButtonVariant::Ghost)
                                .debug_selector(|| "cat-btn-ghost".to_string()),
                        ),
                    );
                }
                "controls-icon-button" => {
                    card = card.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                icon_button(
                                    "cat-icon-btn",
                                    render_svg_icon(
                                        IconKind::Settings,
                                        ICON_SIZE_SM_PX,
                                        TEXT_PRIMARY,
                                    ),
                                    "Settings",
                                    if is_active {
                                        ButtonVariant::Primary
                                    } else {
                                        ButtonVariant::Secondary
                                    },
                                )
                                .debug_selector(|| "cat-icon-btn".to_string()),
                            )
                            .child(
                                button_with_icon(
                                    "cat-btn-with-icon",
                                    render_svg_icon(
                                        IconKind::Plus,
                                        ICON_SIZE_SM_PX,
                                        TEXT_ON_ACCENT,
                                    ),
                                    self.sample_label(
                                        "Add Node",
                                        "Add Intermediate Processing Node",
                                    ),
                                    ButtonVariant::Primary,
                                )
                                .debug_selector(|| "cat-btn-with-icon".to_string()),
                            ),
                    );
                }
                "controls-toggles" => {
                    card = card.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                toggle_button("cat-toggle-off", "Mute", false, 1.0)
                                    .debug_selector(|| "cat-toggle-off".to_string()),
                            )
                            .child(
                                toggle_button("cat-toggle-on", "Solo", true, 1.0)
                                    .debug_selector(|| "cat-toggle-on".to_string()),
                            )
                            .child(on_off_toggle_button("cat-onoff-off", false, 1.0))
                            .child(on_off_toggle_button("cat-onoff-on", true, 1.0)),
                    );
                }
                "toolbar-group" => {
                    let channels_content = div()
                        .max_w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(if is_disabled {
                            button_disabled("cat-tg-enabled", "Enabled Only")
                        } else {
                            button(
                                "cat-tg-enabled",
                                self.sample_label("Enabled Only", "Enabled Channels Only View"),
                                if is_active {
                                    ButtonVariant::Primary
                                } else {
                                    ButtonVariant::Secondary
                                },
                            )
                        })
                        .child(if is_disabled {
                            button_disabled("cat-tg-all", "All")
                        } else {
                            button("cat-tg-all", "All", ButtonVariant::Secondary)
                        });
                    let range_content = div()
                        .max_w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(button("cat-tg-500ms", "500 ms", ButtonVariant::Secondary))
                        .child(button("cat-tg-2s", "2 s", ButtonVariant::Primary));
                    card = card.child(
                        labeled_toolbar_row()
                            .id("cat-toolbar-group")
                            .debug_selector(|| "cat-toolbar-group".to_string())
                            .child(toolbar_group("Channels:", channels_content))
                            .child(toolbar_divider())
                            .child(toolbar_group("Range:", range_content)),
                    );
                }
                "aligned-route-row" => {
                    let rem_px = rem_size_px_for_scale(self.preview_text_scale);
                    let spacing = self
                        .preview_wcag_spacing
                        .then_some(TextSpacingSpec::wcag_minimum());
                    let route_widths = route_column_widths_px(rem_px, spacing);
                    let connected_name = self.sample_label(
                        "Main Out",
                        "FOSTEX USB AUDIO HP-A4 Long Virtual Output Device",
                    );
                    let disconnected_name = self.sample_label("Aux Bus", "Secondary Bus");
                    let avail_w = if self.preview_narrow_320 {
                        Some(288.0)
                    } else {
                        Some(314.0)
                    };
                    card = card.child(
                        div()
                            .id("cat-aligned-route-row")
                            .debug_selector(|| "cat-aligned-route-row".to_string())
                            .w_full()
                            .max_w(px(314.0))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(aligned_route_header_with_widths(
                                "Output",
                                "Send",
                                "Tap",
                                "dB",
                                route_widths,
                            ))
                            .child(aligned_route_row_responsive(
                                "cat-route-row-connected",
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .truncate()
                                    .child(connected_name),
                                "cat-route-controls-connected",
                                AlignedRouteSlots {
                                    toggle: route_column_toggle(
                                        "cat-route-on",
                                        "ON",
                                        !is_disabled,
                                        route_widths.toggle_w,
                                    )
                                    .into_any_element(),
                                    tap: Some(
                                        route_column_toggle(
                                            "cat-route-tap",
                                            if is_active { "Pre" } else { "Post" },
                                            is_active,
                                            route_widths.tap_w,
                                        )
                                        .into_any_element(),
                                    ),
                                    step_down: Some(
                                        route_column_toggle(
                                            "cat-route-m",
                                            "-3",
                                            false,
                                            route_widths.step_w,
                                        )
                                        .into_any_element(),
                                    ),
                                    step_up: Some(
                                        route_column_toggle(
                                            "cat-route-p",
                                            "+3",
                                            false,
                                            route_widths.step_w,
                                        )
                                        .into_any_element(),
                                    ),
                                },
                                route_widths,
                                avail_w,
                            ))
                            .child(aligned_route_row_responsive(
                                "cat-route-row-disconnected",
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .truncate()
                                    .child(disconnected_name),
                                "cat-route-controls-disconnected",
                                AlignedRouteSlots {
                                    toggle: route_column_toggle(
                                        "cat-route-off",
                                        "OFF",
                                        false,
                                        route_widths.toggle_w,
                                    )
                                    .into_any_element(),
                                    tap: None,
                                    step_down: None,
                                    step_up: None,
                                },
                                route_widths,
                                avail_w,
                            )),
                    );
                }
                "zoom-controls" => {
                    let zoom_val = if is_active { 1.5 } else { 1.0 };
                    card = card.child(
                        toolbar_group(
                            "Zoom:",
                            render_zoom_controls(
                                ZoomControlIds {
                                    zoom_out: "cat-zoom-out",
                                    label: "cat-zoom-label",
                                    zoom_in: "cat-zoom-in",
                                    reset: "cat-zoom-reset",
                                },
                                zoom_val,
                                cx,
                                |_, _, _| {},
                                |_, _, _| {},
                                |_, _, _| {},
                            ),
                        )
                        .id("cat-zoom-controls")
                        .debug_selector(|| "cat-zoom-controls".to_string()),
                    );
                }
                "overflow-menu" => {
                    card = card.child(div().flex().flex_wrap().items_center().gap_2().child(
                        overflow_menu_trigger(
                            OverflowMenuSpec {
                                trigger_id: "cat-overflow-trigger",
                                trigger_label: "More",
                                menu_id: "cat-overflow-menu",
                            },
                            is_active,
                        ),
                    ));
                }
                "collapsible-details" => {
                    card = card.child(div().flex().flex_col().gap_1().child(
                        collapsible_details_toggle(CollapsibleDetailsSpec {
                            toggle_id: "cat-collapsible-toggle",
                            summary_label: "Details / Advanced",
                            expanded: is_active,
                        }),
                    ));
                }
                _ => {
                    let tone = if is_danger {
                        BadgeTone::Danger
                    } else if is_warning {
                        BadgeTone::Warning
                    } else if is_active {
                        BadgeTone::Success
                    } else {
                        BadgeTone::Info
                    };
                    card = card.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(status_badge("cat-status-active", self.selected_state, tone))
                            .child(status_badge(
                                "cat-status-warn",
                                "Warning",
                                BadgeTone::Warning,
                            ))
                            .child(status_badge(
                                "cat-status-danger",
                                "Danger",
                                BadgeTone::Danger,
                            )),
                    );
                }
            }
            section = section.child(card);
        }
        section
    }

    fn render_overlays_section(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let mut section = div()
            .id(CatalogLayer::Overlays.section_id())
            .debug_selector(|| CatalogLayer::Overlays.section_id().to_string())
            .flex()
            .flex_col()
            .gap_2()
            .child(section_header("Layer 4: Overlays"));

        let launcher = panel_card()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("Open live full-screen overlay previews backed by ModalFrame / ConfirmDialogFrame / ContextMenuFrame."),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("catalog-overlay-modal", "Preview ModalFrame", ButtonVariant::Secondary)
                            .debug_selector(|| "catalog-overlay-modal".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.preview_overlay = CatalogOverlayPreview::ModalFrame;
                                cx.notify();
                            })),
                    )
                    .child(
                        button(
                            "catalog-overlay-confirm-2",
                            "Preview 2-Choice Confirm",
                            ButtonVariant::Secondary,
                        )
                        .debug_selector(|| "catalog-overlay-confirm-2".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preview_overlay = CatalogOverlayPreview::ConfirmTwoChoice;
                            cx.notify();
                        })),
                    )
                    .child(
                        button(
                            "catalog-overlay-confirm-3",
                            "Preview 3-Choice Confirm",
                            ButtonVariant::Secondary,
                        )
                        .debug_selector(|| "catalog-overlay-confirm-3".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preview_overlay = CatalogOverlayPreview::ConfirmThreeChoice;
                            cx.notify();
                        })),
                    )
                    .child(
                        button(
                            "catalog-overlay-context-menu",
                            "Preview ContextMenu",
                            ButtonVariant::Secondary,
                        )
                        .debug_selector(|| "catalog-overlay-context-menu".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preview_overlay = CatalogOverlayPreview::ContextMenu;
                            cx.notify();
                        })),
                    ),
            );
        section = section.child(launcher);

        for entry in self.catalog.entries_in_layer(CatalogLayer::Overlays) {
            let mut card = panel_card().child(Self::render_entry_header(entry));
            if entry.id == "overlays-toast-tooltip" {
                card = card.child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(120.0))
                        .rounded_sm()
                        .bg(rgb(BG_TRACK))
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .child(
                            TooltipCard::new(16.0, 14.0, 260.0, "TooltipCard")
                                .description("Non-interactive floating hint card."),
                        )
                        .child(
                            ToastBanner::new(
                                "catalog-inline-toast",
                                "Chain imported (Undo available)",
                            )
                            .bottom_px(12.0)
                            .right_px(12.0)
                            .action(button(
                                "catalog-inline-toast-undo",
                                "Undo",
                                ButtonVariant::Secondary,
                            )),
                        ),
                );
            } else if entry.id == "add-node-palette-menu" {
                card = card.child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(140.0))
                        .rounded_sm()
                        .bg(rgb(BG_TRACK))
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .child(div().p_2().child(add_node_palette_trigger(
                            AddNodePaletteMenuSpec {
                                trigger_id: "cat-add-node-trigger",
                                menu_id: "cat-add-node-menu",
                                categories: &NodePaletteCategory::ALL,
                            },
                            true,
                        )))
                        .child(
                            AddNodePaletteMenuFrame::new("cat-add-node-preview", 150.0, 8.0)
                                .category_header(NodePaletteCategory::DynamicsAndCleanup.label())
                                .child(button(
                                    "cat-palette-gate",
                                    "Noise Gate",
                                    ButtonVariant::Ghost,
                                ))
                                .child(button(
                                    "cat-palette-comp",
                                    "Compressor",
                                    ButtonVariant::Ghost,
                                )),
                        ),
                );
            } else if entry.id == "overlays-context-menu" {
                card = card.child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(96.0))
                        .rounded_sm()
                        .bg(rgb(BG_TRACK))
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .child(
                            OverflowMenuFrame::new("cat-overflow-preview", 12.0, 8.0).child(
                                button("cat-overflow-item", "Snapshot", ButtonVariant::Ghost),
                            ),
                        ),
                );
            } else {
                card = card.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(entry.contrast_pairs.iter().map(Self::render_contrast_chip)),
                );
            }
            section = section.child(card);
        }
        section
    }

    fn render_domain_parts_section(&self) -> gpui::Stateful<gpui::Div> {
        let mut section = div()
            .id(CatalogLayer::DomainParts.section_id())
            .debug_selector(|| CatalogLayer::DomainParts.section_id().to_string())
            .flex()
            .flex_col()
            .gap_2()
            .child(section_header("Layer 5: Domain Parts"));

        for entry in self.catalog.entries_in_layer(CatalogLayer::DomainParts) {
            let mut card = panel_card().child(Self::render_entry_header(entry));
            match entry.id {
                "domain-channel-row" => {
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_ROW_SELECTED))
                            .border_1()
                            .border_color(rgb(ACCENT_BLUE))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(render_svg_icon(
                                        IconKind::PortPin,
                                        ICON_SIZE_XS_PX,
                                        WAVE_PEAK_L,
                                    ))
                                    .child(div().text_xs().text_color(rgb(TEXT_PRIMARY)).child(
                                        self.sample_label(
                                            "Mic 1",
                                            "USB Condenser Microphone Primary Input Channel",
                                        ),
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(toggle_button(
                                        "cat-dom-mute",
                                        "M",
                                        self.selected_state == "Active",
                                        1.0,
                                    ))
                                    .child(on_off_toggle_button(
                                        "cat-dom-en",
                                        self.selected_state != "Disabled",
                                        1.0,
                                    )),
                            ),
                    );
                }
                "domain-meter-pair" => {
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(140.0))
                                    .h(px(8.0))
                                    .rounded_sm()
                                    .bg(rgb(BG_TRACK))
                                    .child(
                                        div().w_2_3().h_full().rounded_sm().bg(rgb(WAVE_PEAK_L)),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(140.0))
                                    .h(px(8.0))
                                    .rounded_sm()
                                    .bg(rgb(BG_TRACK))
                                    .child(
                                        div().w_1_2().h_full().rounded_sm().bg(rgb(WAVE_PEAK_R)),
                                    ),
                            )
                            .child(monospace_readout("L -8.4 | R -11.2 dBFS", TEXT_MUTED)),
                    );
                }
                "domain-node-header" => {
                    card = card.child(
                        div()
                            .w(px(220.0))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_PANEL))
                            .border_1()
                            .border_color(rgb(if self.selected_state == "Warning" {
                                ACCENT_AMBER
                            } else {
                                ACCENT_BLUE
                            }))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().text_xs().text_color(rgb(TEXT_PRIMARY)).child(
                                self.sample_label(
                                    "Parametric EQ",
                                    "Parametric Equalizer 5-Band Processing Node",
                                ),
                            ))
                            .child(badge("DSP", BadgeTone::Info)),
                    );
                }
                "domain-eq-curve-view" => {
                    let curve_color = if self.selected_state == "Disabled" {
                        EQ_CURVE_BYPASS
                    } else {
                        EQ_CURVE_ACTIVE
                    };
                    card = card.child(
                        div()
                            .w_full()
                            .h(px(48.0))
                            .rounded_sm()
                            .bg(rgb(BG_TRACK))
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .px_3()
                            .child(div().w_full().h(px(2.0)).bg(rgb(curve_color))),
                    );
                }
                _ => {
                    card = card.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .child(monospace_readout("Slot", TEXT_MUTED))
                                    .child(monospace_readout("Target", TEXT_MUTED)),
                            )
                            .child(divider_horizontal())
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .child(monospace_readout("in-1", TEXT_PRIMARY))
                                    .child(monospace_readout("Mic 1 (Mapped)", ACCENT_GREEN)),
                            ),
                    );
                }
            }
            section = section.child(card);
        }
        section
    }

    fn render_active_overlay_preview(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        match self.preview_overlay {
            CatalogOverlayPreview::None => None,
            CatalogOverlayPreview::ModalFrame => Some(
                ModalFrame::new(ModalFrameSpec {
                    backdrop_id: "catalog-preview-modal-backdrop",
                    card_id: "catalog-preview-modal-card",
                    width_px: 420.0,
                    max_height_px: Some(320.0),
                    border_color: ACCENT_BLUE,
                })
                .on_backdrop_mouse_down(cx.listener(|this, _, _, cx| {
                    this.preview_overlay = CatalogOverlayPreview::None;
                    cx.notify();
                }))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT_PRIMARY))
                        .child("ModalFrame Preview"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("Occludes and blocks all 8 pointer/scroll events."),
                )
                .child(
                    div().flex().justify_end().child(
                        button("catalog-overlay-close", "Close", ButtonVariant::Primary)
                            .debug_selector(|| "catalog-overlay-close".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.preview_overlay = CatalogOverlayPreview::None;
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element(),
            ),
            CatalogOverlayPreview::ConfirmTwoChoice => Some(
                ConfirmDialogFrame::new(
                    ModalFrameSpec {
                        backdrop_id: "catalog-preview-confirm2-backdrop",
                        card_id: "catalog-preview-confirm2-card",
                        width_px: 420.0,
                        max_height_px: None,
                        border_color: ACCENT_RED,
                    },
                    "Restart Daemon?",
                )
                .body("Two-choice confirmation dialog preview built on ConfirmDialogFrame.")
                .on_backdrop_mouse_down(cx.listener(|this, _, _, cx| {
                    this.preview_overlay = CatalogOverlayPreview::None;
                    cx.notify();
                }))
                .action(
                    button(
                        "catalog-confirm2-cancel",
                        "Cancel",
                        ButtonVariant::Secondary,
                    )
                    .debug_selector(|| "catalog-confirm2-cancel".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preview_overlay = CatalogOverlayPreview::None;
                        cx.notify();
                    })),
                )
                .action(
                    button("catalog-confirm2-confirm", "Restart", ButtonVariant::Danger)
                        .debug_selector(|| "catalog-confirm2-confirm".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preview_overlay = CatalogOverlayPreview::None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
            ),
            CatalogOverlayPreview::ConfirmThreeChoice => Some(
                ConfirmDialogFrame::new(
                    ModalFrameSpec {
                        backdrop_id: "catalog-preview-confirm3-backdrop",
                        card_id: "catalog-preview-confirm3-card",
                        width_px: 520.0,
                        max_height_px: None,
                        border_color: ACCENT_AMBER,
                    },
                    "Recording Active",
                )
                .body_lines([
                    "Three-choice confirmation dialog preview built on ConfirmDialogFrame.",
                    "Matches ADR 0175 quit confirmation layout conventions.",
                ])
                .on_backdrop_mouse_down(cx.listener(|this, _, _, cx| {
                    this.preview_overlay = CatalogOverlayPreview::None;
                    cx.notify();
                }))
                .action(
                    button(
                        "catalog-confirm3-cancel",
                        "Cancel",
                        ButtonVariant::Secondary,
                    )
                    .debug_selector(|| "catalog-confirm3-cancel".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preview_overlay = CatalogOverlayPreview::None;
                        cx.notify();
                    })),
                )
                .action(
                    button(
                        "catalog-confirm3-keep",
                        "Keep Running",
                        ButtonVariant::Primary,
                    )
                    .debug_selector(|| "catalog-confirm3-keep".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preview_overlay = CatalogOverlayPreview::None;
                        cx.notify();
                    })),
                )
                .action(
                    button(
                        "catalog-confirm3-stop",
                        "Stop & Quit",
                        ButtonVariant::Danger,
                    )
                    .debug_selector(|| "catalog-confirm3-stop".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preview_overlay = CatalogOverlayPreview::None;
                        cx.notify();
                    })),
                )
                .into_any_element(),
            ),
            CatalogOverlayPreview::ContextMenu => Some(
                ContextMenuFrame::new("catalog-preview-context-menu", 160.0, 120.0)
                    .width_px(210.0)
                    .child(
                        button("catalog-ctx-edit", "Edit Parameters", ButtonVariant::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.preview_overlay = CatalogOverlayPreview::None;
                                cx.notify();
                            })),
                    )
                    .child(divider_horizontal())
                    .child(
                        button("catalog-ctx-close", "Close Preview", ButtonVariant::Danger)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.preview_overlay = CatalogOverlayPreview::None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            ),
        }
    }
}

trait CatalogDivExt: Sized {
    fn when_disabled(self, show: bool, id: &'static str, label: &'static str) -> Self;
}

impl CatalogDivExt for gpui::Div {
    fn when_disabled(self, show: bool, id: &'static str, label: &'static str) -> Self {
        if show {
            self.child(button_disabled(id, label))
        } else {
            self
        }
    }
}

impl Render for UiCatalogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(rem_size_px_for_scale(self.preview_text_scale)));
        let content_width = if self.preview_narrow_320 {
            Some(px(320.0))
        } else if self.selected_state == "Narrow" {
            Some(px(520.0))
        } else {
            None
        };

        let wcag_preview_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                toggle_button(
                    "catalog-scale-100",
                    "100%",
                    (self.preview_text_scale - 1.0).abs() < 0.01,
                    1.0,
                )
                .debug_selector(|| "catalog-scale-100".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_preview_text_scale(1.0);
                    cx.notify();
                })),
            )
            .child(
                toggle_button(
                    "catalog-scale-200",
                    "200%",
                    (self.preview_text_scale - 2.0).abs() < 0.01,
                    1.0,
                )
                .debug_selector(|| "catalog-scale-200".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_preview_text_scale(2.0);
                    cx.notify();
                })),
            )
            .child(
                toggle_button(
                    "catalog-spacing-wcag",
                    "1.4.12 Spacing",
                    self.preview_wcag_spacing,
                    1.0,
                )
                .debug_selector(|| "catalog-spacing-wcag".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_preview_wcag_spacing(!this.preview_wcag_spacing);
                    cx.notify();
                })),
            )
            .child(
                toggle_button(
                    "catalog-reflow-320",
                    "320x640",
                    self.preview_narrow_320,
                    1.0,
                )
                .debug_selector(|| "catalog-reflow-320".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_preview_narrow_320(!this.preview_narrow_320);
                    cx.notify();
                })),
            );

        let state_bar = div().flex().flex_wrap().items_center().gap_1().children(
            ALL_CATALOG_STATES.into_iter().map(|state| {
                let slug = Self::state_slug(state);
                let id = format!("catalog-state-{slug}");
                let dbg_id = id.clone();
                let active = self.selected_state == state;
                toggle_button(id, state, active, 1.0)
                    .debug_selector(move || dbg_id.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_state(state);
                        cx.notify();
                    }))
            }),
        );

        let mut body = div()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            .child(self.render_tokens_section())
            .child(self.render_primitives_section())
            .child(self.render_controls_section(cx))
            .child(self.render_overlays_section(cx))
            .child(self.render_domain_parts_section());

        if let Some(max_w) = content_width {
            body = body.max_w(max_w);
        }

        let mut root = div()
            .id("ui-catalog-root")
            .debug_selector(|| "ui-catalog-root".to_string())
            .relative()
            .size_full()
            .bg(rgb(BG_WINDOW))
            .text_color(rgb(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .bg(rgb(BG_PANEL))
                    .border_b_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child("voxid UI Component Catalog"),
                            )
                            .child(badge(
                                format!("{} entries", self.catalog.entries.len()),
                                BadgeTone::Info,
                            )),
                    )
                    .child(state_bar)
                    .child(wcag_preview_bar),
            )
            .child(
                div()
                    .id("ui-catalog-scroll")
                    .debug_selector(|| "ui-catalog-scroll".to_string())
                    .flex_1()
                    .overflow_y_scroll()
                    .p_4()
                    .when(self.preview_wcag_spacing, |el| {
                        el.line_height(gpui::relative(crate::ui::tokens::LINE_HEIGHT_MIN_RATIO))
                    })
                    .child(body),
            );

        if let Some(overlay) = self.render_active_overlay_preview(cx) {
            root = root.child(overlay);
        }
        root
    }
}
