//! `VoxidApp` adapters that connect [`LayoutState`] to the saved configuration (root ADR 0240).

use super::*;

impl VoxidApp {
    /// Returns the pane sizes, zooms, and visibility.
    #[must_use]
    pub const fn layout(&self) -> &LayoutState {
        &self.layout
    }

    /// Returns the pane sizes, zooms, and visibility for integration tests to change.
    pub const fn layout_mut_for_test(&mut self) -> &mut LayoutState {
        &mut self.layout
    }

    /// Starts at the text scale of the browser without saving it.
    #[cfg(target_family = "wasm")]
    pub fn start_with_text_scale(&mut self, scale: f32) {
        self.layout.set_text_scale(scale);
    }

    /// Saves the layout, together with the parts of it that `VoxidShellState` holds.
    pub(crate) fn persist_ui_layout(&mut self) {
        if let Some(bridge) = &mut self.bridge {
            let mut layout = bridge.config().ui_layout.clone();
            layout.center_pane_mode = self.state.center_pane_mode;
            layout.right_pane_collapsed = self.state.right_pane_collapsed;
            layout.waveform_scope = self.state.waveform_scope;
            layout.timebase = self.state.timebase;
            self.layout.write_into(&mut layout);
            bridge.set_ui_layout(layout);
            self.sync_desired_from_bridge();
        }
    }

    pub(in crate::app) fn begin_pane_height_drag(
        &mut self,
        target: PaneHeightDragTarget,
        start_mouse_y: f32,
    ) {
        self.layout.begin_height_drag(target, start_mouse_y);
    }

    pub(in crate::app) fn update_pane_height_drag(&mut self, current_mouse_y: f32) -> bool {
        self.layout.update_height_drag(current_mouse_y)
    }

    pub(in crate::app) fn finish_pane_height_drag(&mut self) -> bool {
        if !self.layout.finish_height_drag() {
            return false;
        }
        self.persist_ui_layout();
        true
    }

    /// Steps or resets a pane splitter height/ratio and persists layout (root ADR 0200, SC 2.5.7).
    pub(crate) fn step_pane_height(
        &mut self,
        target: PaneHeightDragTarget,
        delta_steps: i32,
        reset: bool,
    ) {
        self.layout.step_pane_height(target, delta_steps, reset);
        self.persist_ui_layout();
    }
}
