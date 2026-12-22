//! Pane sizes, zooms, and visibility of the shell, and their conversion to and from
//! `UiLayoutConfig` (root ADR 0240).
//!
//! A new saved setting of the layout needs a field, [`LayoutState::from_config`],
//! [`LayoutState::apply_config`], and [`LayoutState::write_into`] in this file only.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{Bounds, Pixels};
use voxid::config::{
    INSPECTOR_HEIGHT_MIN_PX, SeQueueConfig, UiLayoutConfig, WAVEFORM_TIME_ZOOM_DEFAULT,
    WAVEFORM_ZOOM_DEFAULT, WaveformRefreshRate,
};
use voxid::ui_state::SidebarTab;

use super::NarrowReflowPane;
use super::views::inspector::PANE_DIVIDER_HEIGHT_PX;
use super::views::sidebar::SIDEBAR_LIST_MIN_HEIGHT_PX;
use super::views::waveform::{
    scroll_waveform_time_zoom, scroll_waveform_zoom, step_waveform_time_zoom, step_waveform_zoom,
};

/// Bounds of an element, written while it paints.
type MeasuredBounds = Rc<RefCell<Option<Bounds<Pixels>>>>;

/// Active splitter target during a vertical pane-height drag (ADR 0060, ADR 0084).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneHeightDragTarget {
    SplitRatio,
    EqPanelHeight,
    BottomDeckHeight,
    InspectorHeight,
}

/// Snapshot of pointer and container state at the start of a splitter drag (ADR 0060).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneHeightDragState {
    pub target: PaneHeightDragTarget,
    pub start_mouse_y: f32,
    pub start_value: f32,
    pub container_height_px: f32,
}

/// Clamps `split_ratio` into `[0.2, 0.8]` (ADR 0060).
#[must_use]
pub fn clamp_split_ratio(ratio: f32) -> f32 {
    UiLayoutConfig::clamp_split_ratio(ratio)
}

/// Clamps `eq_panel_height_px` into `[160.0, 420.0]` (ADR 0060).
#[must_use]
pub fn clamp_eq_panel_height(height_px: f32) -> f32 {
    UiLayoutConfig::clamp_eq_panel_height_px(height_px)
}

/// Clamps `deck_height_px` into `[96.0, 320.0]` (ADR 0060).
#[must_use]
pub fn clamp_deck_height(height_px: f32) -> f32 {
    UiLayoutConfig::clamp_deck_height_px(height_px)
}

/// Clamps `inspector_height_px` into `[280.0, 720.0]` (ADR 0084).
#[must_use]
pub fn clamp_inspector_height(height_px: f32) -> f32 {
    UiLayoutConfig::clamp_inspector_height_px(height_px)
}

/// Steps or resets a pane splitter value and clamps it to the domain range (root ADR 0200, SC 2.5.7).
#[must_use]
pub fn step_pane_height_value(
    target: PaneHeightDragTarget,
    current: f32,
    delta_steps: i32,
    reset: bool,
) -> f32 {
    let steps = delta_steps as f32;
    match target {
        PaneHeightDragTarget::SplitRatio => {
            if reset {
                voxid::config::SPLIT_RATIO_DEFAULT
            } else {
                clamp_split_ratio(current + steps * 0.10)
            }
        }
        PaneHeightDragTarget::EqPanelHeight => {
            if reset {
                voxid::config::EQ_PANEL_HEIGHT_DEFAULT_PX
            } else {
                clamp_eq_panel_height(current + steps * 32.0)
            }
        }
        PaneHeightDragTarget::BottomDeckHeight => {
            if reset {
                voxid::config::DECK_HEIGHT_DEFAULT_PX
            } else {
                clamp_deck_height(current + steps * 32.0)
            }
        }
        PaneHeightDragTarget::InspectorHeight => {
            if reset {
                voxid::config::INSPECTOR_HEIGHT_DEFAULT_PX
            } else {
                clamp_inspector_height(current + steps * 40.0)
            }
        }
    }
}

/// Computes the next clamped splitter value from a drag state and pointer Y coordinate (ADR 0060).
#[must_use]
pub fn apply_pane_height_drag(drag: PaneHeightDragState, current_mouse_y: f32) -> f32 {
    if !current_mouse_y.is_finite()
        || !drag.start_mouse_y.is_finite()
        || !drag.start_value.is_finite()
    {
        return match drag.target {
            PaneHeightDragTarget::SplitRatio => clamp_split_ratio(drag.start_value),
            PaneHeightDragTarget::EqPanelHeight => clamp_eq_panel_height(drag.start_value),
            PaneHeightDragTarget::BottomDeckHeight => clamp_deck_height(drag.start_value),
            PaneHeightDragTarget::InspectorHeight => clamp_inspector_height(drag.start_value),
        };
    }
    let dy = current_mouse_y - drag.start_mouse_y;
    match drag.target {
        PaneHeightDragTarget::SplitRatio => {
            if !drag.container_height_px.is_finite() || drag.container_height_px <= 0.0 {
                return clamp_split_ratio(drag.start_value);
            }
            clamp_split_ratio(drag.start_value + dy / drag.container_height_px)
        }
        PaneHeightDragTarget::EqPanelHeight => clamp_eq_panel_height(drag.start_value - dy),
        PaneHeightDragTarget::BottomDeckHeight => clamp_deck_height(drag.start_value - dy),
        PaneHeightDragTarget::InspectorHeight => {
            let raw = clamp_inspector_height(drag.start_value - dy);
            if drag.container_height_px.is_finite() && drag.container_height_px > 0.0 {
                let container_cap = (drag.container_height_px - SIDEBAR_LIST_MIN_HEIGHT_PX)
                    .max(INSPECTOR_HEIGHT_MIN_PX);
                raw.min(container_cap)
            } else {
                raw
            }
        }
    }
}

/// Constrains a collapsible/resizable panel's effective height so the main region retains at least
/// `min_main_px` within `available_px` (ADR 0060).
#[must_use]
pub fn effective_panel_height(
    desired_px: f32,
    min_px: f32,
    available_px: f32,
    min_main_px: f32,
) -> f32 {
    if !desired_px.is_finite() || !available_px.is_finite() || available_px <= 0.0 {
        return 0.0;
    }
    let safe_min_main = if min_main_px.is_finite() {
        min_main_px.max(0.0)
    } else {
        0.0
    };
    let safe_min = if min_px.is_finite() {
        min_px.max(0.0)
    } else {
        0.0
    };
    let max_allowed = (available_px - safe_min_main).max(0.0);
    desired_px.max(safe_min).min(max_allowed)
}

/// Layout of the shell: what `[ui_layout]` saves, except for the parts that `VoxidShellState`
/// holds, and what drawing and dragging measure.
#[derive(Debug)]
pub struct LayoutState {
    split_ratio: f32,
    eq_panel_height_px: f32,
    deck_height_px: f32,
    inspector_height_px: f32,
    sidebar_tab: SidebarTab,
    show_eq_panel: bool,
    /// Whether the three-pane layout shows the bottom deck (root ADR 0232).
    show_bottom_deck: bool,
    se_panel_collapsed: bool,
    se_selected_queue_id: Option<String>,
    graph_pan: (f32, f32),
    graph_zoom: f32,
    waveform_zoom: f32,
    waveform_time_zoom: f32,
    ui_text_scale: f32,
    /// Waveform redraw rate (root ADR 0222).
    waveform_refresh_rate: WaveformRefreshRate,
    pane_height_drag: Option<PaneHeightDragState>,
    narrow_reflow_pane: NarrowReflowPane,
    last_viewport_size: Cell<(f32, f32)>,
    split_body_bounds: MeasuredBounds,
    center_pane_bounds: MeasuredBounds,
    window_root_bounds: MeasuredBounds,
    sidebar_body_bounds: MeasuredBounds,
}

impl LayoutState {
    /// Layout saved in `config`, with nothing measured or dragged yet.
    #[must_use]
    pub fn from_config(config: &UiLayoutConfig, se_queues: &[SeQueueConfig]) -> Self {
        let config = config.clamped();
        Self {
            split_ratio: config.split_ratio,
            eq_panel_height_px: config.eq_panel_height_px,
            deck_height_px: config.deck_height_px,
            inspector_height_px: config.inspector_height_px,
            sidebar_tab: config.sidebar_tab,
            show_eq_panel: config.show_eq_panel,
            show_bottom_deck: config.show_bottom_deck,
            se_panel_collapsed: config.se_panel_collapsed,
            se_selected_queue_id: existing_queue(config.se_selected_queue_id, se_queues),
            graph_pan: (config.graph_pan_x, config.graph_pan_y),
            graph_zoom: config.graph_zoom,
            waveform_zoom: config.waveform_zoom,
            waveform_time_zoom: config.waveform_time_zoom,
            ui_text_scale: config.ui_text_scale,
            waveform_refresh_rate: config.waveform_refresh_rate,
            pane_height_drag: None,
            narrow_reflow_pane: NarrowReflowPane::default(),
            last_viewport_size: Cell::new((1360.0, 860.0)),
            split_body_bounds: MeasuredBounds::default(),
            center_pane_bounds: MeasuredBounds::default(),
            window_root_bounds: MeasuredBounds::default(),
            sidebar_body_bounds: MeasuredBounds::default(),
        }
    }

    /// Applies a reloaded `config`. A height drag and the measured bounds stay. Naming every field
    /// makes a setting that is not applied here a compile error.
    pub fn apply_config(&mut self, config: &UiLayoutConfig, se_queues: &[SeQueueConfig]) {
        let UiLayoutConfig {
            split_ratio,
            eq_panel_height_px,
            deck_height_px,
            inspector_height_px,
            // `VoxidShellState` holds these four.
            center_pane_mode: _,
            right_pane_collapsed: _,
            waveform_scope: _,
            timebase: _,
            sidebar_tab,
            show_eq_panel,
            show_bottom_deck,
            se_panel_collapsed,
            se_selected_queue_id,
            graph_zoom,
            graph_pan_x,
            graph_pan_y,
            waveform_zoom,
            waveform_time_zoom,
            ui_text_scale,
            waveform_refresh_rate,
        } = config.clamped();
        self.split_ratio = split_ratio;
        self.eq_panel_height_px = eq_panel_height_px;
        self.deck_height_px = deck_height_px;
        self.inspector_height_px = inspector_height_px;
        self.sidebar_tab = sidebar_tab;
        self.show_eq_panel = show_eq_panel;
        self.show_bottom_deck = show_bottom_deck;
        self.se_panel_collapsed = se_panel_collapsed;
        self.se_selected_queue_id = existing_queue(se_selected_queue_id, se_queues);
        self.graph_pan = (graph_pan_x, graph_pan_y);
        self.graph_zoom = graph_zoom;
        self.waveform_zoom = waveform_zoom;
        self.waveform_time_zoom = waveform_time_zoom;
        self.ui_text_scale = ui_text_scale;
        self.waveform_refresh_rate = waveform_refresh_rate;
    }

    /// Writes the settings of this type to `out` and keeps those of `VoxidShellState`.
    pub fn write_into(&self, out: &mut UiLayoutConfig) {
        out.split_ratio = self.split_ratio;
        out.eq_panel_height_px = self.eq_panel_height_px;
        out.deck_height_px = self.deck_height_px;
        out.inspector_height_px = self.inspector_height_px;
        out.sidebar_tab = self.sidebar_tab;
        out.show_eq_panel = self.show_eq_panel;
        out.show_bottom_deck = self.show_bottom_deck;
        out.se_panel_collapsed = self.se_panel_collapsed;
        out.se_selected_queue_id
            .clone_from(&self.se_selected_queue_id);
        out.graph_zoom = self.graph_zoom;
        (out.graph_pan_x, out.graph_pan_y) = self.graph_pan;
        out.waveform_zoom = self.waveform_zoom;
        out.waveform_time_zoom = self.waveform_time_zoom;
        out.ui_text_scale = self.ui_text_scale;
        out.waveform_refresh_rate = self.waveform_refresh_rate;
    }

    // Pane heights

    /// Share of the node editor in the split center pane.
    #[must_use]
    pub const fn split_ratio(&self) -> f32 {
        self.split_ratio
    }

    #[must_use]
    pub const fn eq_panel_height_px(&self) -> f32 {
        self.eq_panel_height_px
    }

    #[must_use]
    pub const fn deck_height_px(&self) -> f32 {
        self.deck_height_px
    }

    #[must_use]
    pub const fn inspector_height_px(&self) -> f32 {
        self.inspector_height_px
    }

    /// Height drag in progress.
    #[must_use]
    pub const fn pane_height_drag(&self) -> Option<PaneHeightDragState> {
        self.pane_height_drag
    }

    /// Starts dragging the splitter of `target` from the pointer height `start_mouse_y`.
    pub fn begin_height_drag(&mut self, target: PaneHeightDragTarget, start_mouse_y: f32) {
        let height =
            |bounds: &MeasuredBounds| bounds.borrow().map_or(0.0, |b| f32::from(b.size.height));
        let below_divider = |height: f32| (height - PANE_DIVIDER_HEIGHT_PX).max(0.0);
        let (start_value, container_height_px) = match target {
            PaneHeightDragTarget::SplitRatio => (
                self.split_ratio,
                below_divider(height(&self.split_body_bounds)),
            ),
            PaneHeightDragTarget::EqPanelHeight => {
                (self.eq_panel_height_px, height(&self.center_pane_bounds))
            }
            PaneHeightDragTarget::BottomDeckHeight => {
                (self.deck_height_px, height(&self.window_root_bounds))
            }
            PaneHeightDragTarget::InspectorHeight => {
                let container_height_px = below_divider(height(&self.sidebar_body_bounds));
                let start_value = if container_height_px > 0.0 {
                    effective_panel_height(
                        self.inspector_height_px,
                        INSPECTOR_HEIGHT_MIN_PX,
                        container_height_px,
                        SIDEBAR_LIST_MIN_HEIGHT_PX,
                    )
                    .max(INSPECTOR_HEIGHT_MIN_PX)
                } else {
                    clamp_inspector_height(self.inspector_height_px)
                };
                (start_value, container_height_px)
            }
        };
        self.pane_height_drag = Some(PaneHeightDragState {
            target,
            start_mouse_y,
            start_value,
            container_height_px,
        });
    }

    /// Moves the dragged splitter. Returns `false` when nothing is dragged.
    pub fn update_height_drag(&mut self, mouse_y: f32) -> bool {
        let Some(drag) = self.pane_height_drag else {
            return false;
        };
        *self.pane_size_mut(drag.target) = apply_pane_height_drag(drag, mouse_y);
        true
    }

    /// Ends the drag. Returns `false` when nothing was dragged.
    pub fn finish_height_drag(&mut self) -> bool {
        self.pane_height_drag.take().is_some()
    }

    /// Moves the splitter of `target` by `delta_steps`, or back to its default
    /// (root ADR 0200, SC 2.5.7).
    pub fn step_pane_height(
        &mut self,
        target: PaneHeightDragTarget,
        delta_steps: i32,
        reset: bool,
    ) {
        let size = self.pane_size_mut(target);
        *size = step_pane_height_value(target, *size, delta_steps, reset);
    }

    const fn pane_size_mut(&mut self, target: PaneHeightDragTarget) -> &mut f32 {
        match target {
            PaneHeightDragTarget::SplitRatio => &mut self.split_ratio,
            PaneHeightDragTarget::EqPanelHeight => &mut self.eq_panel_height_px,
            PaneHeightDragTarget::BottomDeckHeight => &mut self.deck_height_px,
            PaneHeightDragTarget::InspectorHeight => &mut self.inspector_height_px,
        }
    }

    // Visibility

    #[must_use]
    pub const fn sidebar_tab(&self) -> SidebarTab {
        self.sidebar_tab
    }

    pub const fn select_sidebar_tab(&mut self, tab: SidebarTab) {
        self.sidebar_tab = tab;
    }

    #[must_use]
    pub const fn show_eq_panel(&self) -> bool {
        self.show_eq_panel
    }

    pub const fn toggle_eq_panel(&mut self) {
        self.show_eq_panel = !self.show_eq_panel;
    }

    #[must_use]
    pub const fn show_bottom_deck(&self) -> bool {
        self.show_bottom_deck
    }

    /// Shows or hides the bottom deck. Returns whether that changed.
    pub const fn set_bottom_deck_visible(&mut self, visible: bool) -> bool {
        let changed = self.show_bottom_deck != visible;
        self.show_bottom_deck = visible;
        changed
    }

    #[must_use]
    pub const fn se_panel_collapsed(&self) -> bool {
        self.se_panel_collapsed
    }

    pub const fn toggle_se_panel(&mut self) {
        self.se_panel_collapsed = !self.se_panel_collapsed;
    }

    pub const fn expand_se_panel(&mut self) {
        self.se_panel_collapsed = false;
    }

    /// SE queue whose buttons the deck shows. `None` shows every queue.
    #[must_use]
    pub fn se_selected_queue_id(&self) -> Option<&str> {
        self.se_selected_queue_id.as_deref()
    }

    pub fn select_se_queue(&mut self, queue_id: Option<String>) {
        self.se_selected_queue_id = queue_id;
    }

    /// Pane shown while the window is too narrow for three.
    #[must_use]
    pub const fn narrow_reflow_pane(&self) -> NarrowReflowPane {
        self.narrow_reflow_pane
    }

    pub const fn select_narrow_pane(&mut self, pane: NarrowReflowPane) {
        self.narrow_reflow_pane = pane;
    }

    // Zooms and the text scale

    #[must_use]
    pub const fn graph_pan(&self) -> (f32, f32) {
        self.graph_pan
    }

    #[must_use]
    pub const fn graph_zoom(&self) -> f32 {
        self.graph_zoom
    }

    /// Changes the zoom of the node editor by `delta`.
    pub fn step_graph_zoom(&mut self, delta: f32) {
        self.graph_zoom = (self.graph_zoom + delta).clamp(0.5, 2.0);
    }

    /// Returns the node editor to its default zoom and pan.
    pub const fn reset_graph_view(&mut self) {
        self.graph_zoom = 1.0;
        self.graph_pan = (0.0, 0.0);
    }

    /// Shows the node editor at `pan` and `zoom`, which a `GraphView` computed.
    pub const fn show_graph_at(&mut self, pan: (f32, f32), zoom: f32) {
        self.graph_pan = pan;
        self.graph_zoom = zoom;
    }

    /// Follows a drag of the canvas by a world distance.
    pub fn drag_graph(&mut self, (dx, dy): (f32, f32)) {
        self.graph_pan.0 += dx;
        self.graph_pan.1 += dy;
    }

    /// Pans by a world distance within the saved range, or back to the origin.
    pub fn step_graph_pan(&mut self, dx: f32, dy: f32, reset: bool) {
        self.graph_pan = if reset {
            (0.0, 0.0)
        } else {
            (
                UiLayoutConfig::clamp_graph_pan(self.graph_pan.0 + dx),
                UiLayoutConfig::clamp_graph_pan(self.graph_pan.1 + dy),
            )
        };
    }

    /// Amplitude zoom of the waveforms.
    #[must_use]
    pub const fn waveform_zoom(&self) -> f32 {
        self.waveform_zoom
    }

    pub fn step_waveform_zoom(&mut self, delta: f32) {
        self.waveform_zoom = step_waveform_zoom(self.waveform_zoom, delta);
    }

    pub const fn reset_waveform_zoom(&mut self) {
        self.waveform_zoom = WAVEFORM_ZOOM_DEFAULT;
    }

    /// Follows the wheel. Returns whether the zoom changed.
    pub fn scroll_waveform_zoom(&mut self, delta: f32) -> bool {
        let next = scroll_waveform_zoom(self.waveform_zoom, delta, true);
        self.waveform_zoom = next.unwrap_or(self.waveform_zoom);
        next.is_some()
    }

    #[must_use]
    pub const fn waveform_time_zoom(&self) -> f32 {
        self.waveform_time_zoom
    }

    pub fn step_waveform_time_zoom(&mut self, direction: f32) {
        self.waveform_time_zoom = step_waveform_time_zoom(self.waveform_time_zoom, direction);
    }

    pub const fn reset_waveform_time_zoom(&mut self) {
        self.waveform_time_zoom = WAVEFORM_TIME_ZOOM_DEFAULT;
    }

    /// Follows the wheel. Returns whether the zoom changed.
    pub fn scroll_waveform_time_zoom(&mut self, delta: f32) -> bool {
        let next = scroll_waveform_time_zoom(self.waveform_time_zoom, delta);
        self.waveform_time_zoom = next.unwrap_or(self.waveform_time_zoom);
        next.is_some()
    }

    #[must_use]
    pub const fn ui_text_scale(&self) -> f32 {
        self.ui_text_scale
    }

    /// Changes the text scale within the saved range. Returns whether that changed.
    pub fn set_text_scale(&mut self, scale: f32) -> bool {
        let scale = crate::ui::normalize_text_scale(scale);
        let changed = (self.ui_text_scale - scale).abs() > 1e-5;
        if changed {
            self.ui_text_scale = scale;
        }
        changed
    }

    #[must_use]
    pub const fn waveform_refresh_rate(&self) -> WaveformRefreshRate {
        self.waveform_refresh_rate
    }

    /// Changes the redraw rate of the waveforms. Returns whether that changed.
    pub fn set_waveform_refresh_rate(&mut self, rate: WaveformRefreshRate) -> bool {
        let changed = self.waveform_refresh_rate != rate;
        self.waveform_refresh_rate = rate;
        changed
    }

    // Measurements

    #[must_use]
    pub const fn last_viewport_size(&self) -> (f32, f32) {
        self.last_viewport_size.get()
    }

    /// Remembers the window size of the frame that is being drawn.
    pub fn record_viewport_size(&self, width: f32, height: f32) {
        self.last_viewport_size.set((width, height));
    }

    /// Bounds of the split center pane, for the element that measures them.
    #[must_use]
    pub const fn split_body_bounds(&self) -> &Rc<RefCell<Option<Bounds<Pixels>>>> {
        &self.split_body_bounds
    }

    /// Bounds of the center pane, for the element that measures them.
    #[must_use]
    pub const fn center_pane_bounds(&self) -> &Rc<RefCell<Option<Bounds<Pixels>>>> {
        &self.center_pane_bounds
    }

    /// Bounds of the window content, for the element that measures them.
    #[must_use]
    pub const fn window_root_bounds(&self) -> &Rc<RefCell<Option<Bounds<Pixels>>>> {
        &self.window_root_bounds
    }

    /// Bounds of the sidebar body, for the element that measures them.
    #[must_use]
    pub const fn sidebar_body_bounds(&self) -> &Rc<RefCell<Option<Bounds<Pixels>>>> {
        &self.sidebar_body_bounds
    }

    /// Drags a splitter in a container that was not measured.
    pub const fn set_height_drag_for_test(&mut self, drag: PaneHeightDragState) {
        self.pane_height_drag = Some(drag);
    }

    /// Changes saved settings without the operations. Values are clamped to the saved ranges; the
    /// selected SE queue does not need to exist.
    pub fn edit_for_test(&mut self, edit: impl FnOnce(&mut UiLayoutConfig)) {
        let mut config = UiLayoutConfig::default();
        self.write_into(&mut config);
        edit(&mut config);
        let queue_id = config.se_selected_queue_id.take();
        self.apply_config(&config, &[]);
        self.se_selected_queue_id = queue_id;
    }
}

/// Keeps `id` when `queues` still has it.
fn existing_queue(id: Option<String>, queues: &[SeQueueConfig]) -> Option<String> {
    id.filter(|id| !id.trim().is_empty() && queues.iter().any(|queue| queue.id == *id))
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size};
    use voxid::ui_state::CenterPaneMode;

    use super::*;

    fn queues() -> Vec<SeQueueConfig> {
        vec![SeQueueConfig {
            id: "se-1".to_string(),
            name: "SE 1".to_string(),
            max_queue_len: 8,
        }]
    }

    fn extreme(value: f32) -> UiLayoutConfig {
        UiLayoutConfig {
            split_ratio: value,
            eq_panel_height_px: value,
            deck_height_px: value,
            inspector_height_px: value,
            sidebar_tab: SidebarTab::Assets,
            show_eq_panel: false,
            show_bottom_deck: false,
            se_panel_collapsed: true,
            se_selected_queue_id: Some("se-1".to_string()),
            graph_zoom: value,
            graph_pan_x: value,
            graph_pan_y: -value,
            waveform_zoom: value,
            waveform_time_zoom: value,
            ui_text_scale: value,
            waveform_refresh_rate: WaveformRefreshRate::Fps10,
            ..UiLayoutConfig::default()
        }
        .clamped()
    }

    #[test]
    fn adr0240_i3_layout_round_trips_through_ui_layout_config() {
        for config in [UiLayoutConfig::default(), extreme(-1e9), extreme(1e9)] {
            let layout = LayoutState::from_config(&config, &queues());
            let mut out = UiLayoutConfig::default();
            layout.write_into(&mut out);
            assert_eq!(out, config);

            let mut applied = LayoutState::from_config(&UiLayoutConfig::default(), &[]);
            applied.apply_config(&config, &queues());
            let mut out = UiLayoutConfig::default();
            applied.write_into(&mut out);
            assert_eq!(out, config);

            applied.apply_config(&config, &[]);
            assert_eq!(applied.se_selected_queue_id(), None);
        }
    }

    #[test]
    fn adr0240_i3_write_into_keeps_shell_owned_fields() {
        let shell = UiLayoutConfig {
            center_pane_mode: CenterPaneMode::Split,
            right_pane_collapsed: false,
            waveform_scope: voxid::ui_state::WaveformScope::SelectedOnly,
            timebase: voxid::ui_state::Timebase::Sec10,
            ..UiLayoutConfig::default()
        };
        let mut out = shell.clone();
        LayoutState::from_config(&extreme(1e9), &queues()).write_into(&mut out);
        assert_ne!(out, shell);
        LayoutState::from_config(&UiLayoutConfig::default(), &[]).write_into(&mut out);
        assert_eq!(out, shell);
    }

    #[test]
    fn adr0240_i4_apply_config_keeps_height_drag_and_bounds() {
        let mut layout = LayoutState::from_config(&UiLayoutConfig::default(), &[]);
        let measured = Some(Bounds::new(
            point(px(0.0), px(0.0)),
            size(px(300.0), px(500.0)),
        ));
        let all = [
            Rc::clone(layout.split_body_bounds()),
            Rc::clone(layout.center_pane_bounds()),
            Rc::clone(layout.window_root_bounds()),
            Rc::clone(layout.sidebar_body_bounds()),
        ];
        for bounds in &all {
            *bounds.borrow_mut() = measured;
        }
        layout.record_viewport_size(640.0, 480.0);
        layout.select_narrow_pane(NarrowReflowPane::Voice);
        layout.begin_height_drag(PaneHeightDragTarget::SplitRatio, 100.0);
        let drag = layout.pane_height_drag();
        assert!(drag.is_some_and(|d| d.container_height_px > 0.0));

        layout.apply_config(&extreme(1e9), &queues());
        assert_eq!(layout.pane_height_drag(), drag);
        assert_eq!(layout.last_viewport_size(), (640.0, 480.0));
        assert_eq!(layout.narrow_reflow_pane(), NarrowReflowPane::Voice);
        for bounds in &all {
            assert_eq!(*bounds.borrow(), measured);
        }
        assert!(Rc::ptr_eq(&all[0], layout.split_body_bounds()));
    }

    #[test]
    fn adr0240_a4_operations_report_whether_they_changed_the_layout() {
        let mut layout = LayoutState::from_config(&UiLayoutConfig::default(), &[]);
        assert!(!layout.update_height_drag(10.0) && !layout.finish_height_drag());
        assert!(layout.set_bottom_deck_visible(false) && !layout.set_bottom_deck_visible(false));
        assert!(layout.set_text_scale(9.0) && !layout.set_text_scale(8.0));
        assert_eq!(layout.ui_text_scale(), voxid::config::UI_TEXT_SCALE_MAX);
        assert!(layout.set_waveform_refresh_rate(WaveformRefreshRate::Fps15));
        assert!(!layout.set_waveform_refresh_rate(WaveformRefreshRate::Fps15));
        assert!(layout.scroll_waveform_zoom(1.0) && !layout.scroll_waveform_zoom(0.0));
        assert!(layout.scroll_waveform_time_zoom(1.0) && !layout.scroll_waveform_time_zoom(0.0));
    }
}
