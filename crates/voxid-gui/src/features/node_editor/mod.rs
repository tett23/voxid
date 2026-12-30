//! Node editor state and pure logic: graph geometry, layout, drag payloads,
//! and DSP parameter helpers (docs/adr/0011-node-editor-audio-graph.md).
//! The canvas, inspector, and pointer handling are `impl VoxidApp` adapters
//! in `app::views::node_editor`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::f32::consts::PI;

use gpui::{Bounds, PathBuilder, Pixels, Window, point, px, quad, rgb, size};
use voxid::config::{
    AudioAssetCategory, AudioGraphConfig, BINAURAL_MAX_DISTANCE_M, BINAURAL_MIN_DISTANCE_M,
    BinauralDirectionPreset, BinauralMode, BuiltInVoicePreset, GraphEdgeConfig, GraphNodeConfig,
    GraphNodeKind, GraphPortRef, NodeGroupConfig, NodeGroupKind, NodePosition,
    VoiceConversionLatencyMode, VoiceIsolationPreset, VoiceTuningMode, classify_node_group,
    effective_binaural_azimuth_deg, wrap_azimuth_deg,
};
use voxid::engine::EngineError;
use voxid::ui_state::ChannelId;

use crate::bridge::GuiEngineBridge;
use crate::ui::accessibility::{control_height_px, normalize_layout_scale, normalize_text_scale};
use crate::ui::icons::ICON_SIZE_XS_PX;
use crate::ui::primitives::BadgeTone;
use crate::ui::tokens::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BINAURAL_GUIDE_COLOR, BINAURAL_RING_COLOR,
    BORDER_SUBTLE, CONTROL_HEIGHT_BASE_PX, TEXT_MUTED, WCAG_TARGET_MIN_PX,
};

mod auto_align;
#[cfg(test)]
mod auto_align_tests;
#[cfg(test)]
mod edge_lane_tests;
mod edge_lanes;
mod geometry;
mod layout;
mod params;
mod routing;
mod state;
#[cfg(test)]
mod tests;

pub use self::auto_align::{apply_auto_align_layout, compute_auto_align_positions};
pub use self::geometry::{
    EdgeObstacleRect, edge_bezier_geometry_with_width, edge_routed_segments, hit_test_edge,
    hit_test_edge_with_obstacles, hit_test_edge_with_widths, snap_endpoint_position,
};
pub use self::layout::{
    EdgeInsertPlan, INSERTABLE_EDGE_NODE_KINDS, build_graph_after_node_delete_with_reconnect,
    build_graph_with_inserted_node, clamp_context_menu_position, compute_canvas_grid_step,
    compute_group_bounds, compute_insert_node_on_edge, endpoint_bounds_world, is_node_in_any_group,
    node_card_height, node_card_height_for_group_state, place_or_move_channel_node_at,
};
pub use self::params::{
    binaural_pad_pos_to_polar, binaural_polar_to_pad_norm, clamp_dsp_node_param,
    dsp_node_param_range, dsp_node_param_summary, dsp_node_param_summary_for_graph,
    dsp_param_slider_step, node_has_ref_in_edge, param_value_to_ratio, ratio_to_param_value,
};

pub(crate) use self::routing::{graph_edge_color, reachable_graph_edges};

pub(crate) use self::geometry::RectF32;
pub(crate) use self::geometry::{
    GraphRenderCache, GraphView, NodeGraphCacheKey, hit_test_edge_with_cache, is_canvas_empty_click,
};
#[cfg(test)]
pub(crate) use self::layout::evaluate_drop_target_group_at;
pub(crate) use self::layout::rewire_group_edges;
pub(crate) use self::layout::{
    COMPACT_PORT_DIAMETER, CardGeometry, DropTargetEvaluation, EndpointZoomLayout,
    compatible_groups_for_node_menu, context_menu_height_for_items, derive_group_kind,
    endpoint_canvas_rect, endpoint_frame_border, endpoint_position,
    evaluate_drop_target_group_at_with_groups, evaluate_group_drop_compatibility_with_groups,
    group_card_layout, group_frame_drop_state, group_frame_state_badge, insert_node_into_group,
    make_intermediate_node, node_card_layout, node_context_menu_height, node_world_rect,
    rects_intersect, reorder_group_members_by_y,
};
pub(crate) use self::layout::{EndpointDragTarget, PortChipDirection, layout_group_members};
pub(crate) use self::params::{
    kind_slug, node_binaural_mode, node_param_bool, node_param_f64, node_voice_isolation_preset,
    node_voice_latency_mode, node_voice_mode, paint_binaural_elev_bar, paint_binaural_pad,
};

pub use self::state::{GraphSelection, NodeEditorState, NodeSelection};

/// Active drag state for a DSP parameter row slider (ADR 0066).
#[derive(Debug, Clone, PartialEq)]
pub struct DspParamDragState {
    pub slider_id: String,
    pub node_id: String,
    pub kind: GraphNodeKind,
    pub key: &'static str,
    pub drag_step: f64,
    pub left_x: f32,
    pub width: f32,
}

/// Asset drag payload carried from the asset browser to the node editor (ADR 0019).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraggedAsset {
    pub asset_id: String,
    pub name: String,
    pub path: String,
    pub category: AudioAssetCategory,
}

/// Sidebar channel drag payload carried to the node editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraggedChannel {
    pub channel_id: ChannelId,
}

pub(crate) const NODE_WIDTH: f32 = 176.0;

pub(crate) const NODE_HEADER_HEIGHT: f32 = 30.0;

pub(crate) const PORT_ROW_HEIGHT: f32 = 24.0;

pub(crate) const NODE_GRID_SNAP_PX: f32 = 16.0;

pub(crate) const CANVAS_GRID_STEP_PX: f32 = 32.0;

pub const CANVAS_GRID_MAX_LINES_PER_AXIS: usize = 40;

pub(crate) const CANVAS_CLICK_DRAG_THRESHOLD_PX: f32 = 4.0;

pub(crate) const GROUP_DROP_EDGE_TOLERANCE_PX: f32 = 4.0;

pub(crate) const GROUP_PAD_X: f32 = 18.0;

pub(crate) const GROUP_PAD_TOP: f32 = 66.0;

pub(crate) const GROUP_PAD_BOTTOM: f32 = 16.0;

pub(crate) const GROUP_MIN_WIDTH: f32 = 260.0;

pub(crate) const GROUP_EMPTY_WIDTH: f32 = GROUP_MIN_WIDTH;

pub(crate) const GROUP_EMPTY_HEIGHT: f32 = 110.0;

pub(crate) const GROUP_STACK_GAP_Y: f32 = 14.0;

pub(crate) const AUTO_ALIGN_START_X: f32 = 32.0;

pub(crate) const AUTO_ALIGN_START_Y: f32 = 32.0;

pub(crate) const AUTO_ALIGN_COL_PITCH_X: f32 = NODE_WIDTH + 64.0;

pub(crate) const AUTO_ALIGN_MIN_HORIZONTAL_GAP_PX: f32 = 64.0;

pub(crate) const AUTO_ALIGN_MIN_VERTICAL_GAP_PX: f32 = CANVAS_GRID_STEP_PX;

pub(crate) const NODE_CARD_BORDER_Y: f32 = 2.0;

pub(crate) const NODE_CARD_HEADER_HEIGHT: f32 = 38.0;

pub(crate) const NODE_PARAM_BADGE_HEIGHT: f32 = 20.0;

pub(crate) const NODE_PORTS_PADDING_Y: f32 = 8.0;

pub(crate) const PORT_ROW_GAP_Y: f32 = 4.0;

pub(crate) const NODE_CARD_HEIGHT_MARGIN: f32 = 4.0;

pub(crate) const NODE_ALIGN_THRESHOLD_PX: f32 = 10.0;

pub(crate) const EDGE_HIT_THRESHOLD_PX: f32 = 10.0;

pub(crate) const CONTEXT_MENU_CHROME_Y_PX: f32 = 10.0;

pub(crate) const CONTEXT_MENU_ITEM_HEIGHT_PX: f32 = CONTROL_HEIGHT_BASE_PX;

pub(crate) const CONTEXT_MENU_ITEM_GAP_PX: f32 = 4.0;

pub(crate) const EDGE_CONTEXT_MENU_HEADER_HEIGHT_PX: f32 = 20.0;

pub(crate) const EDGE_INSERT_LIST_MAX_HEIGHT_PX: f32 = 220.0;

pub(crate) const EDGE_CONTEXT_MENU_DIVIDER_HEIGHT_PX: f32 = 9.0;

pub(crate) const EDGE_CONTEXT_MENU_WIDTH: f32 = 180.0;

pub(crate) const EDGE_CONTEXT_MENU_HEIGHT: f32 = CONTEXT_MENU_CHROME_Y_PX
    + EDGE_CONTEXT_MENU_HEADER_HEIGHT_PX
    + EDGE_INSERT_LIST_MAX_HEIGHT_PX
    + EDGE_CONTEXT_MENU_DIVIDER_HEIGHT_PX
    + CONTEXT_MENU_ITEM_HEIGHT_PX
    + 3.0 * CONTEXT_MENU_ITEM_GAP_PX;

pub(crate) const NODE_CONTEXT_MENU_WIDTH: f32 = 156.0;

pub(crate) const GROUP_CONTEXT_MENU_WIDTH: f32 = 156.0;

pub(crate) const GROUP_CONTEXT_MENU_ITEM_COUNT: usize = 8;

pub(crate) const GROUP_CONTEXT_MENU_HEIGHT: f32 =
    context_menu_height_for_items(GROUP_CONTEXT_MENU_ITEM_COUNT);

pub const DSP_SLIDER_HEIGHT_PX: f32 = WCAG_TARGET_MIN_PX; // 24.0 px

pub const DSP_SLIDER_TRACK_HEIGHT_PX: f32 = 6.0;

pub const DSP_SLIDER_THUMB_WIDTH_PX: f32 = 10.0;

pub const DSP_SLIDER_THUMB_HEIGHT_PX: f32 = 14.0;
