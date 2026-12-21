//! Persisted GUI layout schema stored in `config.toml`: center pane mode,
//! sidebar tab, waveform scope, and timebase
//! (docs/adr/0011-node-editor-audio-graph.md,
//! docs/adr/0094-persist-and-restore-ui-state.md).
//!
//! The configuration model ([`crate::config`]) depends on these enums, so
//! they live outside [`crate::ui_state`] to keep the configuration layer
//! independent of the GUI state model. `ui_state` re-exports them.

/// Maximum number of 2 ms waveform sub-buckets retained per track (10 s, ADR 0165).
pub const MAX_HISTORY_BUCKETS: usize = 5_000;

/// Center pane display mode (ADR 0011, ADR 0094).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CenterPaneMode {
    #[default]
    Waveform2D,
    NodeEditor,
    Split,
}

impl CenterPaneMode {
    /// Returns whether the waveform pane is visible in this mode (ADR 0102).
    #[must_use]
    pub const fn is_waveform_visible(self) -> bool {
        matches!(self, Self::Waveform2D | Self::Split)
    }

    /// Returns whether the node editor pane is visible in this mode (ADR 0102).
    #[must_use]
    pub const fn is_node_editor_visible(self) -> bool {
        matches!(self, Self::NodeEditor | Self::Split)
    }

    /// Toggles the waveform pane while keeping at least one pane visible (ADR 0102).
    #[must_use]
    pub const fn toggle_waveform(self) -> Self {
        match self {
            Self::Waveform2D => Self::Waveform2D,
            Self::NodeEditor => Self::Split,
            Self::Split => Self::NodeEditor,
        }
    }

    /// Toggles the node editor pane while keeping at least one pane visible (ADR 0102).
    #[must_use]
    pub const fn toggle_node_editor(self) -> Self {
        match self {
            Self::Waveform2D => Self::Split,
            Self::NodeEditor => Self::NodeEditor,
            Self::Split => Self::Waveform2D,
        }
    }
}

/// Left sidebar tab selection (ADR 0019, ADR 0094).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarTab {
    #[default]
    Devices,
    Assets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveformScope {
    EnabledOnly,
    #[default]
    All,
    SelectedOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Timebase {
    Ms100,
    Ms250,
    Ms500,
    #[default]
    Sec2,
    Sec10,
}

impl Timebase {
    /// Returns the visible time window duration in milliseconds (ADR 0165).
    #[must_use]
    pub const fn duration_ms(self) -> u32 {
        match self {
            Self::Ms100 => 100,
            Self::Ms250 => 250,
            Self::Ms500 => 500,
            Self::Sec2 => 2_000,
            Self::Sec10 => 10_000,
        }
    }

    /// Returns the number of visible 2 ms waveform sub-buckets for this timebase (ADR 0165).
    #[must_use]
    pub const fn visible_bucket_count(self) -> usize {
        match self {
            Self::Ms100 => 50,
            Self::Ms250 => 125,
            Self::Ms500 => 250,
            Self::Sec2 => 1_000,
            Self::Sec10 => MAX_HISTORY_BUCKETS,
        }
    }
}
