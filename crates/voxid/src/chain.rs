//! Hardware-independent, shareable DSP chain preset (`*.voxid-chain.toml`)
//! export, strict parsing/validation, slot abstraction/mapping, and rollback-safe
//! application (docs/adr/0170-portable-dsp-chain-toml-import-export.md).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::config::{
    AudioGraphConfig, EQ_MAX_FREQ_HZ, EQ_MAX_GAIN_DB, EQ_MAX_Q, EQ_MIN_FREQ_HZ, EQ_MIN_GAIN_DB,
    EQ_MIN_Q, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, GraphValidationError,
    HowlingGuardConfig, InputDevice, InputSourceKind, MAX_EQ_BANDS, NodeGroupConfig, NodeGroupKind,
    NodePosition, OutputDevice, OutputTargetKind, ParametricEqConfig, VoiceProfileConfig,
    VoxidConfig, check_howling_guard, classify_node_group, is_valid_profile_id,
};
use crate::graph::{default_group_position, default_true, validate_node_params};

/// Only supported `format_version` for portable chain presets (ADR 0170).
pub const PORTABLE_CHAIN_FORMAT_VERSION: u32 = 1;
/// Hard byte limit for portable chain TOML inputs (256 KiB).
pub const MAX_CHAIN_BYTES: usize = 256 * 1024;
/// Maximum intermediate DSP nodes in a portable chain preset.
pub const MAX_CHAIN_NODES: usize = 128;
/// Maximum directed edges in a portable chain preset.
pub const MAX_CHAIN_EDGES: usize = 512;
/// Maximum `node_groups` entries in a portable chain preset.
pub const MAX_CHAIN_GROUPS: usize = 32;
/// Maximum slots per direction (inputs or outputs).
pub const MAX_CHAIN_SLOTS_PER_DIRECTION: usize = 32;
/// Maximum embedded voice profiles.
pub const MAX_EMBEDDED_VOICE_PROFILES: usize = 16;
/// Maximum character count for `metadata.name`.
pub const MAX_CHAIN_NAME_CHARS: usize = 128;
/// Maximum character count for `metadata.description`.
pub const MAX_CHAIN_DESCRIPTION_CHARS: usize = 2048;
/// Maximum number of tags in `metadata.tags`.
pub const MAX_CHAIN_TAGS: usize = 16;
/// Maximum character count for each tag in `metadata.tags`.
pub const MAX_CHAIN_TAG_CHARS: usize = 48;

/// Keys strictly forbidden anywhere inside a portable chain TOML document.
pub const FORBIDDEN_KEYS: &[&str] = &[
    "driver_device",
    "audio_file",
    "app_selector",
    "assets",
    "recording",
    "local_bridge",
    "auth_token",
    "obs_websocket",
    "password",
    "password_env",
    "network_audio",
    "window_bounds",
    "ui_layout",
    "monitor_device",
    "last_monitor_device",
    "active_config_profile",
];

/// Path-like keys forbidden inside `nodes[*].params`.
pub const FORBIDDEN_NODE_PARAM_KEYS: &[&str] = &["path", "file"];

/// Hardware-independent, shareable DSP chain preset (`*.voxid-chain.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableChainPreset {
    pub format_version: u32,
    pub metadata: ChainMetadata,
    #[serde(default)]
    pub slots: ChainSlots,
    #[serde(default)]
    pub nodes: Vec<PortableChainNode>,
    #[serde(default)]
    pub node_groups: Vec<PortableNodeGroup>,
    #[serde(default)]
    pub edges: Vec<PortableChainEdge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embedded_voice_profiles: Vec<VoiceProfileConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_eq: Option<ParametricEqConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub howling_guard: Option<HowlingGuardConfig>,
}

/// Descriptive metadata for a [`PortableChainPreset`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainMetadata {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_voxid_version: Option<String>,
}

/// Abstract input and output slots for hardware-independent routing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainSlots {
    #[serde(default)]
    pub inputs: Vec<ChainInputSlot>,
    #[serde(default)]
    pub outputs: Vec<ChainOutputSlot>,
}

/// Abstract input slot mapped onto a local `InputDevice` at import time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainInputSlot {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_source_kind: Option<InputSourceKind>,
}

/// Abstract output slot mapped onto a local `OutputDevice` at import time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainOutputSlot {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_target_kind: Option<OutputTargetKind>,
}

/// Intermediate DSP node without `device_id` or endpoint kinds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableChainNode {
    pub id: String,
    pub kind: GraphNodeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bypass: bool,
    pub position: NodePosition,
    #[serde(default)]
    pub params: BTreeMap<String, toml::Value>,
}

/// Serial 1-in/1-out node group (ADR 0091) inside a portable chain preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableNodeGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub node_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bypass: bool,
    #[serde(default = "default_group_position")]
    pub position: NodePosition,
}

/// Port reference inside a portable chain preset edge.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortablePortRef {
    pub node_id: String,
    pub port: String,
}

/// Directed edge between abstract slots, intermediate nodes, or node groups.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableChainEdge {
    pub from: PortablePortRef,
    pub to: PortablePortRef,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Strategy used when applying a validated preset to a local `VoxidConfig`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChainApplyMode {
    #[default]
    InsertIntoCurrent,
    ReplaceGraph,
}

/// Mapping from abstract preset slot IDs to concrete local device IDs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChainSlotMapping {
    pub inputs: BTreeMap<String, String>,
    pub outputs: BTreeMap<String, String>,
}

/// Options controlling what is written during [`export_portable_chain`].
#[derive(Debug, Clone)]
pub struct ChainExportOptions {
    pub name: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub tags: Vec<String>,
    /// `None` includes `master_eq` only when non-default (ADR 0170 default).
    pub include_master_eq: Option<bool>,
    pub include_howling_guard: bool,
    pub include_voice_profiles: bool,
    /// Available local voice profiles; only those referenced by `VoiceProfile` nodes are embedded.
    pub available_voice_profiles: Vec<VoiceProfileConfig>,
}

impl Default for ChainExportOptions {
    fn default() -> Self {
        Self {
            name: "Portable DSP Chain".to_string(),
            author: None,
            description: None,
            tags: Vec::new(),
            include_master_eq: None,
            include_howling_guard: false,
            include_voice_profiles: false,
            available_voice_profiles: Vec::new(),
        }
    }
}

/// Options controlling how [`apply_portable_chain`] builds the candidate `VoxidConfig`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainApplyOptions {
    pub mode: ChainApplyMode,
    pub apply_master_eq: bool,
    pub apply_howling_guard: bool,
}

impl Default for ChainApplyOptions {
    fn default() -> Self {
        Self {
            mode: ChainApplyMode::InsertIntoCurrent,
            apply_master_eq: true,
            apply_howling_guard: true,
        }
    }
}

/// Structured error returned when parsing, validating, or applying a portable chain fails.
///
/// Display and `user_message_*` methods intentionally never embed raw `serde` or `toml`
/// error strings or stack traces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainImportError {
    InputTooLarge {
        size_bytes: usize,
        limit_bytes: usize,
    },
    SyntaxError,
    ForbiddenField {
        key_path: String,
    },
    UnknownField {
        key: String,
    },
    UnsupportedFormatVersion {
        found: u32,
    },
    IncompatibleAppVersion {
        required: String,
        current: String,
    },
    LimitExceeded {
        kind: String,
        found: usize,
        limit: usize,
    },
    InvalidSlotMapping {
        slot: String,
        reason: String,
    },
    InvalidParameter {
        node: String,
        key: String,
    },
    InvalidTopology {
        detail: String,
    },
}

impl ChainImportError {
    /// Plain Japanese message suitable for non-engineer end users (ADR 0170 section 6).
    #[must_use]
    pub fn user_message_ja(&self) -> String {
        match self {
            Self::InputTooLarge { .. } => {
                "ファイルまたは貼り付け内容が大きすぎます（上限 256 KiB）。別のプリセットか確認してください。"
                    .to_string()
            }
            Self::SyntaxError => {
                "読み込んだ内容が正しい設定形式（TOML）ではありません。コピー漏れがないか確認してください。"
                    .to_string()
            }
            Self::ForbiddenField { key_path } => format!(
                "安全のため、このプリセットは読み込めません（機器情報や認証情報の項目 `{key_path}` が含まれています）。配布元に「共有用エクスポート」での書き出し直しを依頼してください。"
            ),
            Self::UnknownField { key } => format!(
                "このバージョンの voxid が知らない設定項目 `{key}` が含まれています。アプリを更新するか、配布元に確認してください。"
            ),
            Self::UnsupportedFormatVersion { found } => format!(
                "このプリセットは新しい形式（v{found}）で保存されています。voxid を最新版に更新してください。"
            ),
            Self::IncompatibleAppVersion { required, current } => format!(
                "このプリセットを使うには voxid {required} 以降が必要です（現在: {current}）。"
            ),
            Self::LimitExceeded { kind, found, limit } => format!(
                "プリセット内の処理が多すぎます（{kind}: {found} / 上限 {limit}）。"
            ),
            Self::InvalidSlotMapping { slot, .. } => format!(
                "接続先デバイスが選ばれていないか、見つかりません（スロット: {slot}）。"
            ),
            Self::InvalidParameter { node, key } => {
                format!("効果 `{node}` の設定値 `{key}` が正しい範囲にありません。")
            }
            Self::InvalidTopology { .. } => {
                "処理のつなぎ方に問題があります（循環接続や未対応ポートなど）。".to_string()
            }
        }
    }

    /// Plain English message suitable for non-engineer end users (ADR 0170 section 6).
    #[must_use]
    pub fn user_message_en(&self) -> String {
        match self {
            Self::InputTooLarge { .. } => {
                "This preset is too large (limit: 256 KiB). Please check that you selected the right file."
                    .to_string()
            }
            Self::SyntaxError => {
                "The pasted text or file is not valid TOML. Please make sure the entire preset was copied."
                    .to_string()
            }
            Self::ForbiddenField { key_path } => format!(
                "For your safety, this preset was blocked because it contains device or secret field `{key_path}`. Ask the author to re-export it using Shareable Export."
            ),
            Self::UnknownField { key } => format!(
                "This preset contains an unrecognized setting `{key}`. Try updating voxid or checking with the author."
            ),
            Self::UnsupportedFormatVersion { found } => format!(
                "This preset uses a newer format (v{found}). Please update voxid to import it."
            ),
            Self::IncompatibleAppVersion { required, current } => format!(
                "This preset requires voxid {required} or newer (you have {current})."
            ),
            Self::LimitExceeded { kind, found, limit } => {
                format!("This preset is too large ({kind}: {found} / max {limit}).")
            }
            Self::InvalidSlotMapping { slot, .. } => {
                format!("Slot `{slot}` is not mapped to an available device.")
            }
            Self::InvalidParameter { node, key } => {
                format!("Effect `{node}` has an out-of-range value for `{key}`.")
            }
            Self::InvalidTopology { .. } => {
                "The effect routing has an invalid connection (such as a loop or unsupported port)."
                    .to_string()
            }
        }
    }
}

impl fmt::Display for ChainImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message_en())
    }
}

impl std::error::Error for ChainImportError {}

/// Failure returned when exporting a [`PortableChainPreset`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainExportError {
    EmptyName,
    MetadataTooLong {
        field: String,
        found: usize,
        limit: usize,
    },
    SerializationFailed,
    SelfValidationFailed(ChainImportError),
}

impl fmt::Display for ChainExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyName => f.write_str("preset name must not be empty"),
            Self::MetadataTooLong {
                field,
                found,
                limit,
            } => {
                write!(f, "metadata `{field}` is too long ({found} / max {limit})")
            }
            Self::SerializationFailed => f.write_str("failed to serialize portable chain preset"),
            Self::SelfValidationFailed(err) => {
                write!(f, "exported preset failed safety validation: {err}")
            }
        }
    }
}

impl std::error::Error for ChainExportError {}

/// Human-oriented summary of a validated [`PortableChainPreset`] for preview UI and `--dry-run`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainSummary {
    pub name: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub node_kinds: Vec<GraphNodeKind>,
    pub included_en: String,
    pub included_ja: String,
    pub has_master_eq: bool,
    pub has_howling_guard: bool,
    pub embedded_voice_profile_ids: Vec<String>,
    pub input_slot_count: usize,
    pub output_slot_count: usize,
}

/// Warning entry when an embedded voice profile ID already exists locally with different content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedProfileConflict {
    pub id: String,
    pub existing_name: String,
    pub embedded_name: String,
}

/// Returns the Japanese display label for a [`GraphNodeKind`].
#[must_use]
pub const fn kind_display_name_ja(kind: GraphNodeKind) -> &'static str {
    match kind {
        GraphNodeKind::Input => "入力",
        GraphNodeKind::Output => "出力",
        GraphNodeKind::GainPan => "ゲイン / パン",
        GraphNodeKind::Delay => "ディレイ",
        GraphNodeKind::VoiceConversion => "声変換",
        GraphNodeKind::VoiceProfile => "ボイスプロファイル",
        GraphNodeKind::NoiseGate => "ノイズゲート",
        GraphNodeKind::NoiseSuppressor => "ノイズ抑制",
        GraphNodeKind::Equalizer => "イコライザー",
        GraphNodeKind::Compressor => "コンプレッサー",
        GraphNodeKind::Limiter => "リミッター",
        GraphNodeKind::Splitter => "スプリッター",
        GraphNodeKind::Mixer => "ミキサー",
        GraphNodeKind::BinauralPanner => "バイノーラルパンナー",
        GraphNodeKind::Reverb => "リバーブ",
        GraphNodeKind::VoiceIsolation => "音声分離 (NS+AEC)",
    }
}

impl PortableChainPreset {
    /// Serializes this preset deterministically to TOML and self-validates the output
    /// against size, forbidden-key, and topology rules.
    pub fn to_toml_string(&self) -> Result<String, ChainExportError> {
        let mut normalized = self.clone();
        normalized.normalize();
        let text =
            toml::to_string(&normalized).map_err(|_| ChainExportError::SerializationFailed)?;
        parse_portable_chain(&text).map_err(ChainExportError::SelfValidationFailed)?;
        Ok(text)
    }

    /// Sorts collections deterministically by stable identifier.
    pub fn normalize(&mut self) {
        self.slots.inputs.sort_by(|a, b| a.id.cmp(&b.id));
        self.slots.outputs.sort_by(|a, b| a.id.cmp(&b.id));
        self.nodes.sort_by(|a, b| a.id.cmp(&b.id));
        self.node_groups.sort_by(|a, b| a.id.cmp(&b.id));
        self.edges.sort();
        self.embedded_voice_profiles.sort_by(|a, b| a.id.cmp(&b.id));
    }
}

/// Builds a non-engineer-friendly summary for a validated preset.
#[must_use]
pub fn summarize_preset(preset: &PortableChainPreset) -> ChainSummary {
    let mut node_kinds = Vec::new();
    for node in &preset.nodes {
        if !node_kinds.contains(&node.kind) {
            node_kinds.push(node.kind);
        }
    }
    let included_en = if node_kinds.is_empty() {
        "Included: (pass-through routing only)".to_string()
    } else {
        let names: Vec<&str> = node_kinds.iter().map(|k| k.display_name()).collect();
        format!("Included: {}", names.join(", "))
    };
    let included_ja = if node_kinds.is_empty() {
        "含まれる処理: （接続のみ）".to_string()
    } else {
        let names: Vec<&str> = node_kinds
            .iter()
            .map(|k| kind_display_name_ja(*k))
            .collect();
        format!("含まれる処理: {}", names.join("、"))
    };
    let embedded_voice_profile_ids = preset
        .embedded_voice_profiles
        .iter()
        .map(|p| p.id.clone())
        .collect();
    ChainSummary {
        name: preset.metadata.name.clone(),
        author: preset.metadata.author.clone(),
        description: preset.metadata.description.clone(),
        tags: preset.metadata.tags.clone(),
        node_kinds,
        included_en,
        included_ja,
        has_master_eq: preset.master_eq.is_some(),
        has_howling_guard: preset.howling_guard.is_some(),
        embedded_voice_profile_ids,
        input_slot_count: preset.slots.inputs.len(),
        output_slot_count: preset.slots.outputs.len(),
    }
}

/// Returns auto-selected slot mappings when exactly one local device matches each slot's
/// suggested kind (or direction when no suggested kind is set).
#[must_use]
pub fn auto_map_slots(config: &VoxidConfig, preset: &PortableChainPreset) -> ChainSlotMapping {
    let mut mapping = ChainSlotMapping::default();

    for slot in &preset.slots.inputs {
        if let Some(suggested) = slot.suggested_source_kind {
            let matches: Vec<&InputDevice> = config
                .inputs
                .iter()
                .filter(|d| d.source_kind == suggested)
                .collect();
            if matches.len() == 1 {
                mapping
                    .inputs
                    .insert(slot.id.clone(), matches[0].id.clone());
            }
        } else if config.inputs.len() == 1 {
            mapping
                .inputs
                .insert(slot.id.clone(), config.inputs[0].id.clone());
        }
    }

    for slot in &preset.slots.outputs {
        if let Some(suggested) = slot.suggested_target_kind {
            let matches: Vec<&OutputDevice> = config
                .outputs
                .iter()
                .filter(|d| d.target_kind == suggested)
                .collect();
            if matches.len() == 1 {
                mapping
                    .outputs
                    .insert(slot.id.clone(), matches[0].id.clone());
            }
        } else if config.outputs.len() == 1 {
            mapping
                .outputs
                .insert(slot.id.clone(), config.outputs[0].id.clone());
        }
    }

    mapping
}

/// Detects embedded voice profiles whose IDs already exist locally with differing content.
#[must_use]
pub fn check_embedded_voice_profile_conflicts(
    preset: &PortableChainPreset,
    existing_profiles: &[VoiceProfileConfig],
) -> Vec<EmbeddedProfileConflict> {
    let by_id: BTreeMap<&str, &VoiceProfileConfig> = existing_profiles
        .iter()
        .map(|p| (p.id.as_str(), p))
        .collect();
    preset
        .embedded_voice_profiles
        .iter()
        .filter_map(|embedded| {
            let existing = by_id.get(embedded.id.as_str())?;
            if *existing != embedded {
                Some(EmbeddedProfileConflict {
                    id: embedded.id.clone(),
                    existing_name: existing.name.clone(),
                    embedded_name: embedded.name.clone(),
                })
            } else {
                None
            }
        })
        .collect()
}

/// Strictly parses and validates a portable chain TOML string without mutating any state.
pub fn parse_portable_chain(raw_toml: &str) -> Result<PortableChainPreset, ChainImportError> {
    if raw_toml.len() > MAX_CHAIN_BYTES {
        return Err(ChainImportError::InputTooLarge {
            size_bytes: raw_toml.len(),
            limit_bytes: MAX_CHAIN_BYTES,
        });
    }

    let value: toml::Value = toml::from_str(raw_toml).map_err(|_| ChainImportError::SyntaxError)?;

    // 1. Recursive forbidden-key scan across the entire TOML tree.
    scan_forbidden_keys(&value, "", false)?;

    let Some(root_table) = value.as_table() else {
        return Err(ChainImportError::SyntaxError);
    };

    // 2. Check format_version before strict struct deserialization so future/zero versions
    // always produce UnsupportedFormatVersion.
    match root_table.get("format_version") {
        Some(toml::Value::Integer(v)) => {
            if *v <= 0 || *v > i64::from(PORTABLE_CHAIN_FORMAT_VERSION) {
                let found = (*v).clamp(0, i64::from(u32::MAX)) as u32;
                return Err(ChainImportError::UnsupportedFormatVersion { found });
            }
        }
        Some(_) | None => return Err(ChainImportError::SyntaxError),
    }

    // 3. Explicit unknown-key check so callers always get a clean UnknownField key name
    // without parsing raw serde error strings.
    check_unknown_keys_root(root_table)?;

    // 4. Strict deserialization (`#[serde(deny_unknown_fields)]` acts as defense-in-depth).
    let preset: PortableChainPreset = value
        .try_into()
        .map_err(|_| ChainImportError::SyntaxError)?;

    validate_portable_chain(&preset)?;
    Ok(preset)
}

/// Validates a deserialized [`PortableChainPreset`] against version, size/count, metadata,
/// parameter, and topology invariants.
pub fn validate_portable_chain(preset: &PortableChainPreset) -> Result<(), ChainImportError> {
    if preset.format_version == 0 || preset.format_version > PORTABLE_CHAIN_FORMAT_VERSION {
        return Err(ChainImportError::UnsupportedFormatVersion {
            found: preset.format_version,
        });
    }

    if let Some(ref min_ver) = preset.metadata.min_voxid_version {
        let req = parse_semver(min_ver).ok_or_else(|| ChainImportError::InvalidParameter {
            node: "metadata".to_string(),
            key: "min_voxid_version".to_string(),
        })?;
        let cur = parse_semver(env!("CARGO_PKG_VERSION")).unwrap_or((0, 0, 0));
        if req > cur {
            return Err(ChainImportError::IncompatibleAppVersion {
                required: min_ver.clone(),
                current: env!("CARGO_PKG_VERSION").to_string(),
            });
        }
    }

    validate_metadata(&preset.metadata)?;

    check_limit(
        "slots.inputs",
        preset.slots.inputs.len(),
        MAX_CHAIN_SLOTS_PER_DIRECTION,
    )?;
    check_limit(
        "slots.outputs",
        preset.slots.outputs.len(),
        MAX_CHAIN_SLOTS_PER_DIRECTION,
    )?;
    check_limit("nodes", preset.nodes.len(), MAX_CHAIN_NODES)?;
    check_limit("edges", preset.edges.len(), MAX_CHAIN_EDGES)?;
    check_limit("node_groups", preset.node_groups.len(), MAX_CHAIN_GROUPS)?;
    check_limit(
        "embedded_voice_profiles",
        preset.embedded_voice_profiles.len(),
        MAX_EMBEDDED_VOICE_PROFILES,
    )?;

    // Ensure slot IDs are non-empty and unique across all slots, nodes, and groups.
    let mut seen_ids: BTreeSet<&str> = BTreeSet::new();
    let mut synth_inputs = Vec::with_capacity(preset.slots.inputs.len());
    let mut synth_outputs = Vec::with_capacity(preset.slots.outputs.len());
    let mut graph_nodes = Vec::with_capacity(
        preset.slots.inputs.len() + preset.slots.outputs.len() + preset.nodes.len(),
    );

    for (idx, slot) in preset.slots.inputs.iter().enumerate() {
        if slot.id.is_empty() {
            return Err(ChainImportError::InvalidTopology {
                detail: "empty input slot id".to_string(),
            });
        }
        if !seen_ids.insert(slot.id.as_str()) {
            return Err(ChainImportError::InvalidTopology {
                detail: format!("duplicate slot id `{}`", slot.id),
            });
        }
        synth_inputs.push(InputDevice::new(slot.id.clone(), slot.label.clone()));
        graph_nodes.push(GraphNodeConfig {
            id: slot.id.clone(),
            kind: GraphNodeKind::Input,
            label: Some(slot.label.clone()),
            device_id: Some(slot.id.clone()),
            enabled: true,
            bypass: false,
            position: NodePosition {
                x: 0.0,
                y: (idx as f32) * 100.0,
            },
            params: BTreeMap::new(),
        });
    }

    for (idx, slot) in preset.slots.outputs.iter().enumerate() {
        if slot.id.is_empty() {
            return Err(ChainImportError::InvalidTopology {
                detail: "empty output slot id".to_string(),
            });
        }
        if !seen_ids.insert(slot.id.as_str()) {
            return Err(ChainImportError::InvalidTopology {
                detail: format!("duplicate slot id `{}`", slot.id),
            });
        }
        synth_outputs.push(OutputDevice::new(slot.id.clone(), slot.label.clone()));
        graph_nodes.push(GraphNodeConfig {
            id: slot.id.clone(),
            kind: GraphNodeKind::Output,
            label: Some(slot.label.clone()),
            device_id: Some(slot.id.clone()),
            enabled: true,
            bypass: false,
            position: NodePosition {
                x: 600.0,
                y: (idx as f32) * 100.0,
            },
            params: BTreeMap::new(),
        });
    }

    for node in &preset.nodes {
        if matches!(node.kind, GraphNodeKind::Input | GraphNodeKind::Output) {
            return Err(ChainImportError::InvalidTopology {
                detail: format!(
                    "endpoint node kind `{}` is forbidden in nodes",
                    node.kind.display_name()
                ),
            });
        }
        if node.id.is_empty() {
            return Err(ChainImportError::InvalidTopology {
                detail: "empty node id".to_string(),
            });
        }
        if !seen_ids.insert(node.id.as_str()) {
            return Err(ChainImportError::InvalidTopology {
                detail: format!("duplicate node or slot id `{}`", node.id),
            });
        }
        let gnode = GraphNodeConfig {
            id: node.id.clone(),
            kind: node.kind,
            label: node.label.clone(),
            device_id: None,
            enabled: node.enabled,
            bypass: node.bypass,
            position: node.position,
            params: node.params.clone(),
        };
        if let Err(err) = validate_node_params(&gnode) {
            return Err(map_graph_error(err));
        }
        graph_nodes.push(gnode);
    }

    let slot_ids: BTreeSet<&str> = preset
        .slots
        .inputs
        .iter()
        .map(|s| s.id.as_str())
        .chain(preset.slots.outputs.iter().map(|s| s.id.as_str()))
        .collect();
    for g in &preset.node_groups {
        for nid in &g.node_ids {
            if slot_ids.contains(nid.as_str()) {
                return Err(ChainImportError::InvalidTopology {
                    detail: format!("node group `{}` cannot contain abstract slot `{nid}`", g.id),
                });
            }
        }
    }

    let graph_groups: Vec<NodeGroupConfig> = preset
        .node_groups
        .iter()
        .map(|g| NodeGroupConfig {
            id: g.id.clone(),
            name: g.name.clone(),
            node_ids: g.node_ids.clone(),
            enabled: g.enabled,
            bypass: g.bypass,
            position: g.position,
        })
        .collect();

    let graph_edges: Vec<GraphEdgeConfig> = preset
        .edges
        .iter()
        .map(|e| GraphEdgeConfig {
            from: GraphPortRef {
                node_id: e.from.node_id.clone(),
                port: e.from.port.clone(),
            },
            to: GraphPortRef {
                node_id: e.to.node_id.clone(),
                port: e.to.port.clone(),
            },
            enabled: e.enabled,
        })
        .collect();

    let synth_graph = AudioGraphConfig {
        nodes: graph_nodes,
        edges: graph_edges,
        node_groups: graph_groups,
    };
    if let Err(err) = synth_graph.validate_and_sort(&synth_inputs, &synth_outputs) {
        return Err(map_graph_error(err));
    }

    if let Some(ref eq) = preset.master_eq {
        validate_master_eq(eq)?;
    }
    if let Some(ref hg) = preset.howling_guard {
        check_howling_guard(hg).map_err(|err| {
            let key = match err {
                crate::config::ValidationError::InvalidHowlingGuardConfig { field } => {
                    field.to_string()
                }
                _ => "howling_guard".to_string(),
            };
            ChainImportError::InvalidParameter {
                node: "howling_guard".to_string(),
                key,
            }
        })?;
    }
    let mut seen_profile_ids = BTreeSet::new();
    for profile in &preset.embedded_voice_profiles {
        if !is_valid_profile_id(&profile.id) || !seen_profile_ids.insert(profile.id.as_str()) {
            return Err(ChainImportError::InvalidParameter {
                node: "embedded_voice_profiles".to_string(),
                key: "id".to_string(),
            });
        }
        profile
            .validate()
            .map_err(|_| ChainImportError::InvalidParameter {
                node: format!("embedded_voice_profiles.{}", profile.id),
                key: "params".to_string(),
            })?;
    }

    Ok(())
}

/// Extracts a hardware-independent [`PortableChainPreset`] from `config`, stripping all device
/// UIDs, local paths, and credentials, and self-validating the serialized output.
pub fn export_portable_chain(
    config: &VoxidConfig,
    options: &ChainExportOptions,
) -> Result<PortableChainPreset, ChainExportError> {
    let name = options.name.trim();
    if name.is_empty() {
        return Err(ChainExportError::EmptyName);
    }
    if name.chars().count() > MAX_CHAIN_NAME_CHARS {
        return Err(ChainExportError::MetadataTooLong {
            field: "name".to_string(),
            found: name.chars().count(),
            limit: MAX_CHAIN_NAME_CHARS,
        });
    }
    if let Some(ref desc) = options.description
        && desc.chars().count() > MAX_CHAIN_DESCRIPTION_CHARS
    {
        return Err(ChainExportError::MetadataTooLong {
            field: "description".to_string(),
            found: desc.chars().count(),
            limit: MAX_CHAIN_DESCRIPTION_CHARS,
        });
    }
    if options.tags.len() > MAX_CHAIN_TAGS {
        return Err(ChainExportError::MetadataTooLong {
            field: "tags".to_string(),
            found: options.tags.len(),
            limit: MAX_CHAIN_TAGS,
        });
    }
    for tag in &options.tags {
        if tag.chars().count() > MAX_CHAIN_TAG_CHARS {
            return Err(ChainExportError::MetadataTooLong {
                field: "tags".to_string(),
                found: tag.chars().count(),
                limit: MAX_CHAIN_TAG_CHARS,
            });
        }
    }

    let source_graph = config
        .graph
        .clone()
        .unwrap_or_else(|| AudioGraphConfig::from_legacy_sends(config));

    let sensitive_values = collect_sensitive_values(config);

    let input_dev_map: BTreeMap<&str, &InputDevice> =
        config.inputs.iter().map(|d| (d.id.as_str(), d)).collect();
    let output_dev_map: BTreeMap<&str, &OutputDevice> =
        config.outputs.iter().map(|d| (d.id.as_str(), d)).collect();

    let mut used_ids: BTreeSet<String> = source_graph
        .nodes
        .iter()
        .filter(|n| !matches!(n.kind, GraphNodeKind::Input | GraphNodeKind::Output))
        .map(|n| n.id.clone())
        .chain(source_graph.node_groups.iter().map(|g| g.id.clone()))
        .collect();

    let mut input_nodes: Vec<&GraphNodeConfig> = source_graph
        .nodes
        .iter()
        .filter(|n| n.kind == GraphNodeKind::Input)
        .collect();
    input_nodes.sort_by(|a, b| a.id.cmp(&b.id));

    let mut output_nodes: Vec<&GraphNodeConfig> = source_graph
        .nodes
        .iter()
        .filter(|n| n.kind == GraphNodeKind::Output)
        .collect();
    output_nodes.sort_by(|a, b| a.id.cmp(&b.id));

    let mut id_map: BTreeMap<String, String> = BTreeMap::new();
    let mut prefix_counters: BTreeMap<&'static str, usize> = BTreeMap::new();

    let mut input_slots = Vec::with_capacity(input_nodes.len());
    for (idx, node) in input_nodes.iter().enumerate() {
        let dev = node
            .device_id
            .as_deref()
            .and_then(|id| input_dev_map.get(id).copied());
        let prefix = input_slot_prefix(dev, node.id.as_str());
        let slot_id = alloc_slot_id(prefix, &mut prefix_counters, &mut used_ids);
        let raw_label = node
            .label
            .as_deref()
            .or_else(|| dev.map(|d| d.name.as_str()))
            .unwrap_or("");
        let label = sanitize_slot_label(raw_label, "Input", idx + 1, &sensitive_values);
        id_map.insert(node.id.clone(), slot_id.clone());
        input_slots.push(ChainInputSlot {
            id: slot_id,
            label,
            description: None,
            suggested_source_kind: dev.map(|d| d.source_kind),
        });
    }

    let mut output_slots = Vec::with_capacity(output_nodes.len());
    for (idx, node) in output_nodes.iter().enumerate() {
        let dev = node
            .device_id
            .as_deref()
            .and_then(|id| output_dev_map.get(id).copied());
        let slot_id = alloc_slot_id("out", &mut prefix_counters, &mut used_ids);
        let raw_label = node
            .label
            .as_deref()
            .or_else(|| dev.map(|d| d.name.as_str()))
            .unwrap_or("");
        let label = sanitize_slot_label(raw_label, "Output", idx + 1, &sensitive_values);
        id_map.insert(node.id.clone(), slot_id.clone());
        output_slots.push(ChainOutputSlot {
            id: slot_id,
            label,
            description: None,
            suggested_target_kind: dev.map(|d| d.target_kind),
        });
    }

    let mut nodes = Vec::new();
    let mut referenced_profile_ids = BTreeSet::new();
    for node in &source_graph.nodes {
        if matches!(node.kind, GraphNodeKind::Input | GraphNodeKind::Output) {
            continue;
        }
        if node.kind == GraphNodeKind::VoiceProfile
            && let Some(pid) = node.params.get("profile_id").and_then(|v| v.as_str())
        {
            referenced_profile_ids.insert(pid.to_string());
        }
        let params = strip_forbidden_params(&node.params);
        let label = node
            .label
            .as_deref()
            .filter(|l| !contains_sensitive_or_path(l, &sensitive_values))
            .map(ToString::to_string);
        nodes.push(PortableChainNode {
            id: node.id.clone(),
            kind: node.kind,
            label,
            enabled: node.enabled,
            bypass: node.bypass,
            position: node.position,
            params,
        });
    }

    let node_map: BTreeMap<&str, &GraphNodeConfig> = source_graph
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n))
        .collect();
    let mut input_endpoint_groups: BTreeMap<&str, &[String]> = BTreeMap::new();
    let mut output_endpoint_groups: BTreeMap<&str, &[String]> = BTreeMap::new();
    let mut node_groups = Vec::new();
    for g in &source_graph.node_groups {
        match classify_node_group(g, &node_map) {
            Ok(NodeGroupKind::InputEndpoint) => {
                input_endpoint_groups.insert(g.id.as_str(), g.node_ids.as_slice());
            }
            Ok(NodeGroupKind::OutputEndpoint) => {
                output_endpoint_groups.insert(g.id.as_str(), g.node_ids.as_slice());
            }
            _ => {
                node_groups.push(PortableNodeGroup {
                    id: g.id.clone(),
                    name: g.name.clone(),
                    node_ids: g.node_ids.clone(),
                    enabled: g.enabled,
                    bypass: g.bypass,
                    position: g.position,
                });
            }
        }
    }

    let mut edges = Vec::new();
    let mut seen_edges: BTreeSet<(PortablePortRef, PortablePortRef)> = BTreeSet::new();
    for e in &source_graph.edges {
        let from_ids: Vec<String> =
            if let Some(members) = input_endpoint_groups.get(e.from.node_id.as_str()) {
                members
                    .iter()
                    .map(|nid| id_map.get(nid).cloned().unwrap_or_else(|| nid.clone()))
                    .collect()
            } else {
                vec![
                    id_map
                        .get(&e.from.node_id)
                        .cloned()
                        .unwrap_or_else(|| e.from.node_id.clone()),
                ]
            };
        let to_ids: Vec<String> =
            if let Some(members) = output_endpoint_groups.get(e.to.node_id.as_str()) {
                members
                    .iter()
                    .map(|nid| id_map.get(nid).cloned().unwrap_or_else(|| nid.clone()))
                    .collect()
            } else {
                vec![
                    id_map
                        .get(&e.to.node_id)
                        .cloned()
                        .unwrap_or_else(|| e.to.node_id.clone()),
                ]
            };
        for from_id in &from_ids {
            for to_id in &to_ids {
                let from = PortablePortRef {
                    node_id: from_id.clone(),
                    port: e.from.port.clone(),
                };
                let to = PortablePortRef {
                    node_id: to_id.clone(),
                    port: e.to.port.clone(),
                };
                if seen_edges.insert((from.clone(), to.clone())) {
                    edges.push(PortableChainEdge {
                        from,
                        to,
                        enabled: e.enabled,
                    });
                }
            }
        }
    }

    let include_master_eq = options
        .include_master_eq
        .unwrap_or_else(|| !config.master_eq.is_default());
    let master_eq = include_master_eq.then(|| config.master_eq.clone());
    let howling_guard = options
        .include_howling_guard
        .then(|| config.howling_guard.clone());

    let embedded_voice_profiles = if options.include_voice_profiles {
        let mut profiles: Vec<VoiceProfileConfig> = options
            .available_voice_profiles
            .iter()
            .filter(|p| referenced_profile_ids.contains(&p.id))
            .cloned()
            .collect();
        profiles.sort_by(|a, b| a.id.cmp(&b.id));
        profiles.truncate(MAX_EMBEDDED_VOICE_PROFILES);
        profiles
    } else {
        Vec::new()
    };

    let mut preset = PortableChainPreset {
        format_version: PORTABLE_CHAIN_FORMAT_VERSION,
        metadata: ChainMetadata {
            name: name.to_string(),
            author: options
                .author
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            description: options
                .description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            tags: options
                .tags
                .iter()
                .map(|t| t.trim())
                .filter(|t| !t.is_empty())
                .map(ToString::to_string)
                .collect(),
            min_voxid_version: Some(env!("CARGO_PKG_VERSION").to_string()),
        },
        slots: ChainSlots {
            inputs: input_slots,
            outputs: output_slots,
        },
        nodes,
        node_groups,
        edges,
        embedded_voice_profiles,
        master_eq,
        howling_guard,
    };
    preset.normalize();

    // Self-check serialized TOML via the strict importer rules.
    let _ = preset.to_toml_string()?;
    Ok(preset)
}

/// Applies a validated [`PortableChainPreset`] onto `current_config` using `slot_mapping`
/// without mutating `current_config`.
pub fn apply_portable_chain(
    current_config: &VoxidConfig,
    preset: &PortableChainPreset,
    slot_mapping: &ChainSlotMapping,
    options: &ChainApplyOptions,
) -> Result<VoxidConfig, ChainImportError> {
    validate_portable_chain(preset)?;

    let input_dev_map: BTreeMap<&str, &InputDevice> = current_config
        .inputs
        .iter()
        .map(|d| (d.id.as_str(), d))
        .collect();
    let output_dev_map: BTreeMap<&str, &OutputDevice> = current_config
        .outputs
        .iter()
        .map(|d| (d.id.as_str(), d))
        .collect();

    let mut mapped_inputs: BTreeMap<&str, &str> = BTreeMap::new();
    for slot in &preset.slots.inputs {
        let Some(dev_id) = slot_mapping.inputs.get(&slot.id) else {
            return Err(ChainImportError::InvalidSlotMapping {
                slot: slot.id.clone(),
                reason: "slot is unmapped".to_string(),
            });
        };
        if !input_dev_map.contains_key(dev_id.as_str()) {
            return Err(ChainImportError::InvalidSlotMapping {
                slot: slot.id.clone(),
                reason: format!("input device `{dev_id}` not found"),
            });
        }
        mapped_inputs.insert(slot.id.as_str(), dev_id.as_str());
    }

    let mut mapped_outputs: BTreeMap<&str, &str> = BTreeMap::new();
    for slot in &preset.slots.outputs {
        let Some(dev_id) = slot_mapping.outputs.get(&slot.id) else {
            return Err(ChainImportError::InvalidSlotMapping {
                slot: slot.id.clone(),
                reason: "slot is unmapped".to_string(),
            });
        };
        if !output_dev_map.contains_key(dev_id.as_str()) {
            return Err(ChainImportError::InvalidSlotMapping {
                slot: slot.id.clone(),
                reason: format!("output device `{dev_id}` not found"),
            });
        }
        mapped_outputs.insert(slot.id.as_str(), dev_id.as_str());
    }

    let mut candidate = current_config.clone();
    let mut graph = match options.mode {
        ChainApplyMode::ReplaceGraph => AudioGraphConfig::default(),
        ChainApplyMode::InsertIntoCurrent => current_config
            .graph
            .clone()
            .unwrap_or_else(|| AudioGraphConfig::from_legacy_sends(current_config)),
    };

    let mut used_ids: BTreeSet<String> = graph
        .nodes
        .iter()
        .map(|n| n.id.clone())
        .chain(graph.node_groups.iter().map(|g| g.id.clone()))
        .collect();

    let grouped_node_ids: BTreeSet<String> = graph
        .node_groups
        .iter()
        .flat_map(|g| g.node_ids.iter().cloned())
        .collect();
    let mut endpoint_id_map: BTreeMap<String, String> = BTreeMap::new();

    for (idx, slot) in preset.slots.inputs.iter().enumerate() {
        let dev_id = mapped_inputs[slot.id.as_str()];
        if let Some(existing) = graph.nodes.iter().find(|n| {
            n.kind == GraphNodeKind::Input
                && n.device_id.as_deref() == Some(dev_id)
                && !grouped_node_ids.contains(&n.id)
        }) {
            endpoint_id_map.insert(slot.id.clone(), existing.id.clone());
        } else {
            let node_id = alloc_unique_id(&format!("in-{dev_id}"), &mut used_ids);
            let dev = input_dev_map[dev_id];
            graph.nodes.push(GraphNodeConfig {
                id: node_id.clone(),
                kind: GraphNodeKind::Input,
                label: Some(dev.name.clone()),
                device_id: Some(dev_id.to_string()),
                enabled: dev.enabled,
                bypass: dev.bypass,
                position: NodePosition {
                    x: 80.0,
                    y: 80.0 + (idx as f32) * 110.0,
                },
                params: BTreeMap::new(),
            });
            endpoint_id_map.insert(slot.id.clone(), node_id);
        }
    }

    for (idx, slot) in preset.slots.outputs.iter().enumerate() {
        let dev_id = mapped_outputs[slot.id.as_str()];
        if let Some(existing) = graph.nodes.iter().find(|n| {
            n.kind == GraphNodeKind::Output
                && n.device_id.as_deref() == Some(dev_id)
                && !grouped_node_ids.contains(&n.id)
        }) {
            endpoint_id_map.insert(slot.id.clone(), existing.id.clone());
        } else {
            let node_id = alloc_unique_id(&format!("out-{dev_id}"), &mut used_ids);
            let dev = output_dev_map[dev_id];
            graph.nodes.push(GraphNodeConfig {
                id: node_id.clone(),
                kind: GraphNodeKind::Output,
                label: Some(dev.name.clone()),
                device_id: Some(dev_id.to_string()),
                enabled: dev.enabled,
                bypass: false,
                position: NodePosition {
                    x: 560.0,
                    y: 80.0 + (idx as f32) * 110.0,
                },
                params: BTreeMap::new(),
            });
            endpoint_id_map.insert(slot.id.clone(), node_id);
        }
    }

    let has_collision = preset.nodes.iter().any(|n| used_ids.contains(&n.id))
        || preset.node_groups.iter().any(|g| used_ids.contains(&g.id));

    let prefix = if has_collision {
        Some(find_unique_prefix(&used_ids, preset))
    } else {
        None
    };

    let mut id_map = endpoint_id_map;
    for node in &preset.nodes {
        let new_id = match prefix.as_deref() {
            Some(p) => format!("{p}-{}", node.id),
            None => node.id.clone(),
        };
        used_ids.insert(new_id.clone());
        id_map.insert(node.id.clone(), new_id.clone());
        graph.nodes.push(GraphNodeConfig {
            id: new_id,
            kind: node.kind,
            label: node.label.clone(),
            device_id: None,
            enabled: node.enabled,
            bypass: node.bypass,
            position: node.position,
            params: node.params.clone(),
        });
    }

    for group in &preset.node_groups {
        let new_id = match prefix.as_deref() {
            Some(p) => format!("{p}-{}", group.id),
            None => group.id.clone(),
        };
        used_ids.insert(new_id.clone());
        id_map.insert(group.id.clone(), new_id.clone());
        let remapped_members = group
            .node_ids
            .iter()
            .map(|nid| id_map.get(nid).cloned().unwrap_or_else(|| nid.clone()))
            .collect();
        graph.node_groups.push(NodeGroupConfig {
            id: new_id,
            name: group.name.clone(),
            node_ids: remapped_members,
            enabled: group.enabled,
            bypass: group.bypass,
            position: group.position,
        });
    }

    let mut seen_edges: BTreeSet<(GraphPortRef, GraphPortRef)> = graph
        .edges
        .iter()
        .map(|e| (e.from.clone(), e.to.clone()))
        .collect();
    for edge in &preset.edges {
        let from = GraphPortRef {
            node_id: id_map
                .get(&edge.from.node_id)
                .cloned()
                .unwrap_or_else(|| edge.from.node_id.clone()),
            port: edge.from.port.clone(),
        };
        let to = GraphPortRef {
            node_id: id_map
                .get(&edge.to.node_id)
                .cloned()
                .unwrap_or_else(|| edge.to.node_id.clone()),
            port: edge.to.port.clone(),
        };
        if seen_edges.insert((from.clone(), to.clone())) {
            graph.edges.push(GraphEdgeConfig {
                from,
                to,
                enabled: edge.enabled,
            });
        }
    }

    candidate.graph = Some(graph.normalized());

    if options.apply_master_eq
        && let Some(ref eq) = preset.master_eq
    {
        candidate.master_eq = eq.clone();
    }
    if options.apply_howling_guard
        && let Some(ref hg) = preset.howling_guard
    {
        candidate.howling_guard = hg.clone();
    }

    candidate.validate().map_err(|err| match err {
        crate::config::ValidationError::InvalidGraph(gerr) => map_graph_error(gerr),
        crate::config::ValidationError::InvalidHowlingGuardConfig { field } => {
            ChainImportError::InvalidParameter {
                node: "howling_guard".to_string(),
                key: field.to_string(),
            }
        }
        other => ChainImportError::InvalidTopology {
            detail: other.to_string(),
        },
    })?;

    Ok(candidate.normalized())
}

fn check_limit(kind: &str, found: usize, limit: usize) -> Result<(), ChainImportError> {
    if found > limit {
        Err(ChainImportError::LimitExceeded {
            kind: kind.to_string(),
            found,
            limit,
        })
    } else {
        Ok(())
    }
}

fn validate_metadata(meta: &ChainMetadata) -> Result<(), ChainImportError> {
    if meta.name.trim().is_empty() {
        return Err(ChainImportError::InvalidParameter {
            node: "metadata".to_string(),
            key: "name".to_string(),
        });
    }
    check_limit(
        "metadata.name",
        meta.name.chars().count(),
        MAX_CHAIN_NAME_CHARS,
    )?;
    if let Some(ref desc) = meta.description {
        check_limit(
            "metadata.description",
            desc.chars().count(),
            MAX_CHAIN_DESCRIPTION_CHARS,
        )?;
    }
    check_limit("metadata.tags", meta.tags.len(), MAX_CHAIN_TAGS)?;
    for tag in &meta.tags {
        check_limit("metadata.tags[]", tag.chars().count(), MAX_CHAIN_TAG_CHARS)?;
    }
    Ok(())
}

fn validate_master_eq(eq: &ParametricEqConfig) -> Result<(), ChainImportError> {
    check_limit("master_eq.bands", eq.bands.len(), MAX_EQ_BANDS)?;
    for (idx, band) in eq.bands.iter().enumerate() {
        let node = format!("master_eq.bands[{idx}]");
        if !band.freq_hz.is_finite() || !(EQ_MIN_FREQ_HZ..=EQ_MAX_FREQ_HZ).contains(&band.freq_hz) {
            return Err(ChainImportError::InvalidParameter {
                node,
                key: "freq_hz".to_string(),
            });
        }
        if !band.gain_db.is_finite() || !(EQ_MIN_GAIN_DB..=EQ_MAX_GAIN_DB).contains(&band.gain_db) {
            return Err(ChainImportError::InvalidParameter {
                node,
                key: "gain_db".to_string(),
            });
        }
        if !band.q.is_finite() || !(EQ_MIN_Q..=EQ_MAX_Q).contains(&band.q) {
            return Err(ChainImportError::InvalidParameter {
                node,
                key: "q".to_string(),
            });
        }
    }
    Ok(())
}

fn scan_forbidden_keys(
    value: &toml::Value,
    path: &str,
    in_node_params: bool,
) -> Result<(), ChainImportError> {
    match value {
        toml::Value::Table(map) => {
            for (k, v) in map {
                let key_path = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                if FORBIDDEN_KEYS.contains(&k.as_str()) {
                    return Err(ChainImportError::ForbiddenField { key_path });
                }
                if in_node_params && FORBIDDEN_NODE_PARAM_KEYS.contains(&k.as_str()) {
                    return Err(ChainImportError::ForbiddenField { key_path });
                }
                let child_in_params = in_node_params
                    || (path.starts_with("nodes[") && !path.contains('.') && k == "params");
                scan_forbidden_keys(v, &key_path, child_in_params)?;
            }
        }
        toml::Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                let item_path = format!("{path}[{idx}]");
                scan_forbidden_keys(item, &item_path, in_node_params)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_allowed_keys(
    table: &toml::map::Map<String, toml::Value>,
    allowed: &[&str],
) -> Result<(), ChainImportError> {
    for key in table.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(ChainImportError::UnknownField { key: key.clone() });
        }
    }
    Ok(())
}

fn check_unknown_keys_root(
    root: &toml::map::Map<String, toml::Value>,
) -> Result<(), ChainImportError> {
    check_allowed_keys(
        root,
        &[
            "format_version",
            "metadata",
            "slots",
            "nodes",
            "node_groups",
            "edges",
            "embedded_voice_profiles",
            "master_eq",
            "howling_guard",
        ],
    )?;

    if let Some(toml::Value::Table(meta)) = root.get("metadata") {
        check_allowed_keys(
            meta,
            &["name", "author", "description", "tags", "min_voxid_version"],
        )?;
    }

    if let Some(toml::Value::Table(slots)) = root.get("slots") {
        check_allowed_keys(slots, &["inputs", "outputs"])?;
        if let Some(toml::Value::Array(inputs)) = slots.get("inputs") {
            for item in inputs {
                if let Some(tbl) = item.as_table() {
                    check_allowed_keys(
                        tbl,
                        &["id", "label", "description", "suggested_source_kind"],
                    )?;
                }
            }
        }
        if let Some(toml::Value::Array(outputs)) = slots.get("outputs") {
            for item in outputs {
                if let Some(tbl) = item.as_table() {
                    check_allowed_keys(
                        tbl,
                        &["id", "label", "description", "suggested_target_kind"],
                    )?;
                }
            }
        }
    }

    if let Some(toml::Value::Array(nodes)) = root.get("nodes") {
        for item in nodes {
            if let Some(tbl) = item.as_table() {
                check_allowed_keys(
                    tbl,
                    &[
                        "id", "kind", "label", "enabled", "bypass", "position", "params",
                    ],
                )?;
                if let Some(toml::Value::Table(pos)) = tbl.get("position") {
                    check_allowed_keys(pos, &["x", "y"])?;
                }
            }
        }
    }

    if let Some(toml::Value::Array(groups)) = root.get("node_groups") {
        for item in groups {
            if let Some(tbl) = item.as_table() {
                check_allowed_keys(
                    tbl,
                    &["id", "name", "node_ids", "enabled", "bypass", "position"],
                )?;
                if let Some(toml::Value::Table(pos)) = tbl.get("position") {
                    check_allowed_keys(pos, &["x", "y"])?;
                }
            }
        }
    }

    if let Some(toml::Value::Array(edges)) = root.get("edges") {
        for item in edges {
            if let Some(tbl) = item.as_table() {
                check_allowed_keys(tbl, &["from", "to", "enabled"])?;
                for side in ["from", "to"] {
                    if let Some(toml::Value::Table(port)) = tbl.get(side) {
                        check_allowed_keys(port, &["node_id", "port"])?;
                    }
                }
            }
        }
    }

    if let Some(toml::Value::Table(eq)) = root.get("master_eq") {
        check_allowed_keys(eq, &["bypass", "bands"])?;
        if let Some(toml::Value::Array(bands)) = eq.get("bands") {
            for band in bands {
                if let Some(tbl) = band.as_table() {
                    check_allowed_keys(
                        tbl,
                        &[
                            "enabled",
                            "filter_type",
                            "freq_hz",
                            "gain_db",
                            "q",
                            "slope_db_oct",
                        ],
                    )?;
                }
            }
        }
    }

    if let Some(toml::Value::Table(hg)) = root.get("howling_guard") {
        check_allowed_keys(
            hg,
            &[
                "mode",
                "threshold_dbfs",
                "sustain_ms",
                "attenuation_db",
                "safety_ceiling_dbfs",
            ],
        )?;
    }

    if let Some(toml::Value::Array(profiles)) = root.get("embedded_voice_profiles") {
        for prof in profiles {
            if let Some(tbl) = prof.as_table() {
                check_allowed_keys(
                    tbl,
                    &[
                        "schema_version",
                        "id",
                        "name",
                        "description",
                        "mode",
                        "params",
                        "target_f0_hz",
                        "baseline",
                        "stages",
                    ],
                )?;
            }
        }
    }

    Ok(())
}

fn parse_semver(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.trim().split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn map_graph_error(err: GraphValidationError) -> ChainImportError {
    match err {
        GraphValidationError::InvalidParameter { node_id, key, .. } => {
            ChainImportError::InvalidParameter { node: node_id, key }
        }
        other => ChainImportError::InvalidTopology {
            detail: other.to_string(),
        },
    }
}

fn collect_sensitive_values(config: &VoxidConfig) -> Vec<String> {
    let mut values = Vec::new();
    let mut push_non_empty = |s: &str| {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            values.push(trimmed.to_string());
        }
    };

    for input in &config.inputs {
        if let Some(ref uid) = input.driver_device {
            push_non_empty(uid);
        }
        if let Some(ref af) = input.audio_file {
            push_non_empty(&af.path);
        }
        if let Some(ref sel) = input.app_selector {
            if let Some(ref b) = sel.bundle_id {
                push_non_empty(b);
            }
            if let Some(ref p) = sel.process_name {
                push_non_empty(p);
            }
        }
    }
    for output in &config.outputs {
        if let Some(ref uid) = output.driver_device {
            push_non_empty(uid);
        }
    }
    if let Some(ref token) = config.local_bridge.auth_token {
        push_non_empty(token);
    }
    if let Some(ref pwd) = config.obs_websocket.password {
        push_non_empty(pwd);
    }
    if let Some(ref dir) = config.recording.output_dir {
        push_non_empty(dir);
    }
    if let Some(ref mon) = config.monitor_device {
        push_non_empty(mon);
    }
    if let Some(ref memo) = config.last_monitor_device {
        push_non_empty(&memo.uid);
        push_non_empty(&memo.name);
    }
    values
}

fn contains_sensitive_or_path(text: &str, sensitive: &[String]) -> bool {
    if text.contains('/') || text.contains('\\') {
        return true;
    }
    sensitive.iter().any(|s| text.contains(s.as_str()))
}

fn sanitize_slot_label(
    raw: &str,
    fallback_prefix: &str,
    index: usize,
    sensitive: &[String],
) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || contains_sensitive_or_path(trimmed, sensitive) {
        format!("{fallback_prefix} {index}")
    } else {
        trimmed.to_string()
    }
}

fn input_slot_prefix(dev: Option<&InputDevice>, node_id: &str) -> &'static str {
    let haystack = dev
        .map(|d| format!("{} {}", d.id, d.name))
        .unwrap_or_else(|| node_id.to_string())
        .to_ascii_lowercase();
    if haystack.contains("mic") {
        "mic"
    } else if haystack.contains("bgm") {
        "bgm"
    } else {
        "in"
    }
}

fn alloc_slot_id(
    prefix: &'static str,
    counters: &mut BTreeMap<&'static str, usize>,
    used_ids: &mut BTreeSet<String>,
) -> String {
    loop {
        let entry = counters.entry(prefix).or_insert(0);
        *entry += 1;
        let candidate = format!("{prefix}-{}", *entry);
        if used_ids.insert(candidate.clone()) {
            return candidate;
        }
    }
}

fn alloc_unique_id(base: &str, used_ids: &mut BTreeSet<String>) -> String {
    if used_ids.insert(base.to_string()) {
        return base.to_string();
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{base}-{idx}");
        if used_ids.insert(candidate.clone()) {
            return candidate;
        }
        idx += 1;
    }
}

fn find_unique_prefix(used_ids: &BTreeSet<String>, preset: &PortableChainPreset) -> String {
    let mut idx = 1usize;
    loop {
        let prefix = if idx == 1 {
            "chain".to_string()
        } else {
            format!("chain-{idx}")
        };
        let collides = preset
            .nodes
            .iter()
            .any(|n| used_ids.contains(&format!("{prefix}-{}", n.id)))
            || preset
                .node_groups
                .iter()
                .any(|g| used_ids.contains(&format!("{prefix}-{}", g.id)));
        if !collides {
            return prefix;
        }
        idx += 1;
    }
}

fn strip_forbidden_params(params: &BTreeMap<String, toml::Value>) -> BTreeMap<String, toml::Value> {
    params
        .iter()
        .filter(|(k, _)| {
            !FORBIDDEN_KEYS.contains(&k.as_str())
                && !FORBIDDEN_NODE_PARAM_KEYS.contains(&k.as_str())
        })
        .map(|(k, v)| (k.clone(), strip_forbidden_value(v)))
        .collect()
}

fn strip_forbidden_value(value: &toml::Value) -> toml::Value {
    match value {
        toml::Value::Table(map) => {
            let cleaned: toml::map::Map<String, toml::Value> = map
                .iter()
                .filter(|(k, _)| {
                    !FORBIDDEN_KEYS.contains(&k.as_str())
                        && !FORBIDDEN_NODE_PARAM_KEYS.contains(&k.as_str())
                })
                .map(|(k, v)| (k.clone(), strip_forbidden_value(v)))
                .collect();
            toml::Value::Table(cleaned)
        }
        toml::Value::Array(items) => {
            toml::Value::Array(items.iter().map(strip_forbidden_value).collect())
        }
        other => other.clone(),
    }
}
