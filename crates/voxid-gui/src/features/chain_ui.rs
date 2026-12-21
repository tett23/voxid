//! Dialog state for portable DSP chain TOML export/import, Preview & Slot
//! Mapping, and the single-step Undo toast (ADR 0170). The dialogs are
//! rendered by the `impl VoxidApp` adapter in `app::views::chain_ui`.

use voxid::chain::{
    ChainApplyMode, ChainSlotMapping, ChainSummary, EmbeddedProfileConflict, PortableChainPreset,
};

/// State for the Export Shareable TOML dialog (ADR 0170).
#[derive(Debug, Clone)]
pub struct ChainExportDialogState {
    pub open: bool,
    pub name: String,
    pub author: String,
    pub description: String,
    pub tags: String,
    pub include_howling_guard: bool,
    pub include_voice_profiles: bool,
    pub last_exported_toml: Option<String>,
    pub error: Option<String>,
}

impl Default for ChainExportDialogState {
    fn default() -> Self {
        Self {
            open: false,
            name: "My DSP Chain".to_string(),
            author: String::new(),
            description: String::new(),
            tags: String::new(),
            include_howling_guard: false,
            include_voice_profiles: false,
            last_exported_toml: None,
            error: None,
        }
    }
}

/// Preview & Slot Mapping state after a portable chain TOML passes validation (ADR 0170).
#[derive(Debug, Clone)]
pub struct ChainImportPreviewState {
    pub preset: PortableChainPreset,
    pub summary: ChainSummary,
    pub slot_mapping: ChainSlotMapping,
    pub apply_mode: ChainApplyMode,
    pub save_as_config_profile: bool,
    pub new_profile_id: String,
    pub new_profile_name: String,
    pub profile_conflicts: Vec<EmbeddedProfileConflict>,
    pub apply_error: Option<String>,
}

impl ChainImportPreviewState {
    /// Returns `true` when every input and output slot is mapped to an existing device.
    #[must_use]
    pub fn all_slots_mapped(&self) -> bool {
        self.preset
            .slots
            .inputs
            .iter()
            .all(|s| self.slot_mapping.inputs.contains_key(&s.id))
            && self
                .preset
                .slots
                .outputs
                .iter()
                .all(|s| self.slot_mapping.outputs.contains_key(&s.id))
    }
}

/// State for the Import Shareable TOML dialog and Preview transition (ADR 0170).
#[derive(Debug, Clone, Default)]
pub struct ChainImportDialogState {
    pub open: bool,
    pub raw_input: String,
    pub error: Option<String>,
    pub preview: Option<ChainImportPreviewState>,
}

/// Toast banner displayed after applying or exporting a portable chain (ADR 0170).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainToastState {
    pub message: String,
    pub can_undo: bool,
}

pub(crate) fn sanitize_suggested_profile_id(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "imported-chain".to_string()
    } else {
        trimmed.to_string()
    }
}
