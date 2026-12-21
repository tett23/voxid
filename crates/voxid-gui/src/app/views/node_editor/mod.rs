//! `impl VoxidApp` adapters that render the node editor canvas, inline
//! inspector panels, and handle node editor pointer interaction
//! (docs/adr/0011-node-editor-audio-graph.md, root ADR 0178).
//!
//! The graph geometry, layout, and parameter logic they call lives in
//! [`crate::features::node_editor`], which does not depend on `crate::app`.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, PathBuilder,
    Pixels, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point, px, quad,
    rgb, size,
};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioGraphConfig, BINAURAL_MAX_ELEVATION_DEG, BINAURAL_MIN_ELEVATION_DEG,
    BUILT_IN_VOICE_PRESETS, BinauralDirectionPreset, BinauralMode, GraphEdgeConfig,
    GraphNodeConfig, GraphNodeKind, GraphPortRef, NodeGroupConfig, NodePosition,
    VoiceConversionLatencyMode, VoiceIsolationPreset, VoiceTuningMode,
    binaural_preset_target_azimuth, effective_binaural_azimuth_deg,
};
use voxid::ui_state::{
    ChannelId, GraphSelectionTarget, NodeEditorEmptyState, node_editor_empty_state,
};

use crate::ui::controls::{
    AddNodePaletteMenuSpec, ControlVisualKind, ControlVisualPalette, ControlVisualStyle,
    OverflowMenuSpec, ZoomControlIds, add_node_palette_trigger, apply_interactive_feedback,
    control_visual_palette, labeled_toolbar_row, on_off_toggle, on_off_toggle_label,
    on_off_toggle_scaled, overflow_menu_trigger, pill_button, pill_button_danger,
    pill_button_disabled, pill_button_menu_item, pill_button_scaled, render_zoom_controls,
    small_icon_toggle, small_toggle, small_toggle_scaled, toolbar_divider, toolbar_group,
};
use crate::ui::ia::{ADD_NODE_GROUP_ITEM_ID, NodePaletteCategory, add_node_item_id};
use crate::ui::icons::{IconKind, render_close_icon, render_svg_icon};
use crate::ui::overlay::ContextMenuFrame;
use crate::ui::overlay::{AddNodePaletteMenuFrame, OverflowMenuFrame};
use crate::ui::primitives::{BadgeTone, badge, empty_state_card};
use crate::ui::tokens::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, BG_CARD, BG_PANEL, BG_TRACK, BG_WINDOW, BORDER_SUBTLE,
    TEXT_MUTED, TEXT_ON_ACCENT, TEXT_ON_BRIGHT, TEXT_PRIMARY, WCAG_TARGET_MIN_PX,
};

use crate::features::node_editor::*;

mod inspector;
mod interaction;
mod render;
