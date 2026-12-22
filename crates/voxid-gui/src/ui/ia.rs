//! Information architecture tiers, density budgets, and node palette categories (root ADR 0201).

use voxid::graph::GraphNodeKind;

/// Progressive disclosure tier assigned to every GUI control and readout (ADR 0201).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiTier {
    /// Always-visible live operation controls for broadcasters (Simple / Live).
    Primary,
    /// Contextual editing controls surfaced on selection, menus, or Edit modes (Studio / Edit).
    Studio,
    /// Diagnostic metrics, environment config, and accessibility settings (Diagnostics / Advanced).
    Diagnostics,
}

/// Canonical region identifier tracked by the always-visible density guardrail (ADR 0201).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiRegionId {
    TopBar,
    SidebarHeader,
    CenterToolbar,
    WaveformToolbar,
    NodeEditorToolbar,
    BgmDeckHeader,
    SeQueuesHeader,
    ModalPrimaryActions,
}

impl UiRegionId {
    pub const ALL: [UiRegionId; 8] = [
        UiRegionId::TopBar,
        UiRegionId::SidebarHeader,
        UiRegionId::CenterToolbar,
        UiRegionId::WaveformToolbar,
        UiRegionId::NodeEditorToolbar,
        UiRegionId::BgmDeckHeader,
        UiRegionId::SeQueuesHeader,
        UiRegionId::ModalPrimaryActions,
    ];

    /// Stable debug selector / identifier for this region.
    #[must_use]
    pub const fn selector(self) -> &'static str {
        match self {
            UiRegionId::TopBar => "top-bar",
            UiRegionId::SidebarHeader => "sidebar-header",
            UiRegionId::CenterToolbar => "center-toolbar",
            UiRegionId::WaveformToolbar => "waveform-toolbar",
            UiRegionId::NodeEditorToolbar => "node-editor-toolbar",
            UiRegionId::BgmDeckHeader => "bgm-deck-card",
            UiRegionId::SeQueuesHeader => "se-queues-header",
            UiRegionId::ModalPrimaryActions => "degraded-diagnosis-modal",
        }
    }
}

/// Maximum always-visible interactive control count allowed in a region (ADR 0201).
///
/// For `ModalPrimaryActions`, `max_always_visible_controls` (`3`) limits primary actions per
/// cause card and `max_abnormal_bonus` (`1`) caps the modal-wide total at `4` across multi-cause
/// diagnosis modals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionDensityBudget {
    pub region: UiRegionId,
    pub max_always_visible_controls: usize,
    /// Extra controls permitted while a degraded, conflict, howling, or multi-cause abnormal state is active.
    pub max_abnormal_bonus: usize,
    /// Extra contextual controls permitted while a node, edge, or group is selected or being wired.
    pub max_selection_bonus: usize,
    pub overflow_target: &'static str,
}

/// Canonical always-visible density budgets for all 8 tracked UI regions (ADR 0201).
pub const REGION_DENSITY_BUDGETS: [RegionDensityBudget; 8] = [
    RegionDensityBudget {
        region: UiRegionId::TopBar,
        max_always_visible_controls: 11,
        max_abnormal_bonus: 3,
        max_selection_bonus: 0,
        overflow_target: "settings-toggle",
    },
    RegionDensityBudget {
        region: UiRegionId::SidebarHeader,
        max_always_visible_controls: 4,
        max_abnormal_bonus: 0,
        max_selection_bonus: 0,
        overflow_target: "sidebar-add-menu",
    },
    RegionDensityBudget {
        region: UiRegionId::CenterToolbar,
        max_always_visible_controls: 5,
        max_abnormal_bonus: 0,
        max_selection_bonus: 0,
        overflow_target: "center-toolbar",
    },
    RegionDensityBudget {
        region: UiRegionId::WaveformToolbar,
        max_always_visible_controls: 8,
        max_abnormal_bonus: 0,
        max_selection_bonus: 0,
        overflow_target: "waveform-view-menu",
    },
    RegionDensityBudget {
        region: UiRegionId::NodeEditorToolbar,
        max_always_visible_controls: 8,
        max_abnormal_bonus: 0,
        max_selection_bonus: 3,
        overflow_target: "add-node-palette-menu",
    },
    RegionDensityBudget {
        region: UiRegionId::BgmDeckHeader,
        max_always_visible_controls: 5,
        max_abnormal_bonus: 0,
        max_selection_bonus: 0,
        overflow_target: "bgm-deck-card",
    },
    RegionDensityBudget {
        region: UiRegionId::SeQueuesHeader,
        max_always_visible_controls: 2,
        max_abnormal_bonus: 0,
        max_selection_bonus: 0,
        overflow_target: "se-queues-more-menu",
    },
    RegionDensityBudget {
        region: UiRegionId::ModalPrimaryActions,
        max_always_visible_controls: 3,
        max_abnormal_bonus: 1,
        max_selection_bonus: 0,
        overflow_target: "degraded-details-toggle",
    },
];

/// Looks up the [`RegionDensityBudget`] for `region`.
#[must_use]
pub const fn region_density_budget(region: UiRegionId) -> RegionDensityBudget {
    let mut i = 0;
    while i < REGION_DENSITY_BUDGETS.len() {
        if matches_region(REGION_DENSITY_BUDGETS[i].region, region) {
            return REGION_DENSITY_BUDGETS[i];
        }
        i += 1;
    }
    REGION_DENSITY_BUDGETS[0]
}

const fn matches_region(a: UiRegionId, b: UiRegionId) -> bool {
    a as u8 == b as u8
}

/// Stable debug selector for the `Group` item at the end of `AddNodePaletteMenu` (ADR 0201).
pub const ADD_NODE_GROUP_ITEM_ID: &str = "add-node-group";

/// Node palette categories used inside `AddNodePaletteMenu` (ADR 0201).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodePaletteCategory {
    /// `NoiseGate`, `NoiseSuppressor`, `VoiceIsolation`, `Compressor`, `Limiter`.
    DynamicsAndCleanup,
    /// `Equalizer`, `VoiceConversion`, `VoiceProfile`, `GainPan`.
    ToneAndVoice,
    /// `Delay`, `Reverb`, `BinauralPanner`.
    SpatialAndTime,
    /// `Splitter`, `Mixer`, plus trailing empty `Group`.
    RoutingAndUtility,
}

impl NodePaletteCategory {
    pub const ALL: [NodePaletteCategory; 4] = [
        NodePaletteCategory::DynamicsAndCleanup,
        NodePaletteCategory::ToneAndVoice,
        NodePaletteCategory::SpatialAndTime,
        NodePaletteCategory::RoutingAndUtility,
    ];

    /// Display heading rendered above this category in `AddNodePaletteMenu`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            NodePaletteCategory::DynamicsAndCleanup => "Dynamics / Cleanup",
            NodePaletteCategory::ToneAndVoice => "Tone / Voice",
            NodePaletteCategory::SpatialAndTime => "Spatial / Time",
            NodePaletteCategory::RoutingAndUtility => "Routing / Utility",
        }
    }

    /// DSP node kinds belonging to this category (14 total across all 4 categories).
    #[must_use]
    pub const fn node_kinds(self) -> &'static [GraphNodeKind] {
        match self {
            NodePaletteCategory::DynamicsAndCleanup => &[
                GraphNodeKind::NoiseGate,
                GraphNodeKind::NoiseSuppressor,
                GraphNodeKind::VoiceIsolation,
                GraphNodeKind::Compressor,
                GraphNodeKind::Limiter,
            ],
            NodePaletteCategory::ToneAndVoice => &[
                GraphNodeKind::Equalizer,
                GraphNodeKind::VoiceConversion,
                GraphNodeKind::VoiceProfile,
                GraphNodeKind::GainPan,
            ],
            NodePaletteCategory::SpatialAndTime => &[
                GraphNodeKind::Delay,
                GraphNodeKind::Reverb,
                GraphNodeKind::BinauralPanner,
            ],
            NodePaletteCategory::RoutingAndUtility => {
                &[GraphNodeKind::Splitter, GraphNodeKind::Mixer]
            }
        }
    }

    /// Returns `true` when the trailing empty `Group` action belongs to this category.
    #[must_use]
    pub const fn includes_empty_group(self) -> bool {
        matches!(self, NodePaletteCategory::RoutingAndUtility)
    }
}

/// Returns the canonical `add-node-*` selector ID for a DSP [`GraphNodeKind`].
#[must_use]
pub const fn add_node_item_id(kind: GraphNodeKind) -> &'static str {
    match kind {
        GraphNodeKind::Input => "add-node-input",
        GraphNodeKind::Output => "add-node-output",
        GraphNodeKind::GainPan => "add-node-gain",
        GraphNodeKind::Delay => "add-node-delay",
        GraphNodeKind::VoiceConversion => "add-node-vc",
        GraphNodeKind::VoiceProfile => "add-node-vp",
        GraphNodeKind::NoiseGate => "add-node-gate",
        GraphNodeKind::NoiseSuppressor => "add-node-ns",
        GraphNodeKind::Equalizer => "add-node-eq",
        GraphNodeKind::Compressor => "add-node-comp",
        GraphNodeKind::Limiter => "add-node-lim",
        GraphNodeKind::Splitter => "add-node-split",
        GraphNodeKind::Mixer => "add-node-mix",
        GraphNodeKind::BinauralPanner => "add-node-binaural",
        GraphNodeKind::Reverb => "add-node-reverb",
        GraphNodeKind::VoiceIsolation => "add-node-voice-isolation",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn adr0201_density_budgets_cover_all_regions() {
        assert_eq!(REGION_DENSITY_BUDGETS.len(), UiRegionId::ALL.len());
        for region in UiRegionId::ALL {
            let budget = region_density_budget(region);
            assert_eq!(budget.region, region);
            assert!(budget.max_always_visible_controls > 0);
        }
        assert_eq!(
            region_density_budget(UiRegionId::TopBar).max_always_visible_controls,
            11
        );
        assert_eq!(
            region_density_budget(UiRegionId::TopBar).max_abnormal_bonus,
            3
        );
        assert_eq!(
            region_density_budget(UiRegionId::NodeEditorToolbar).max_selection_bonus,
            3
        );
        assert_eq!(
            region_density_budget(UiRegionId::ModalPrimaryActions).max_always_visible_controls,
            3
        );
        assert_eq!(
            region_density_budget(UiRegionId::ModalPrimaryActions).max_abnormal_bonus,
            1
        );
        assert_eq!(
            region_density_budget(UiRegionId::BgmDeckHeader).max_always_visible_controls,
            5
        );
        assert_eq!(
            region_density_budget(UiRegionId::BgmDeckHeader).overflow_target,
            "bgm-deck-card"
        );
    }

    #[test]
    fn adr0201_node_palette_categories_cover_all_14_dsp_kinds_and_group_once() {
        let mut seen = HashSet::new();
        let mut total = 0usize;
        let mut group_count = 0usize;
        for category in NodePaletteCategory::ALL {
            for &kind in category.node_kinds() {
                assert!(seen.insert(kind), "duplicate node kind {kind:?}");
                total += 1;
            }
            if category.includes_empty_group() {
                group_count += 1;
            }
        }
        assert_eq!(total, 14);
        assert_eq!(group_count, 1);
    }
}
