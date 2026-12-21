//! Cached sub-views that isolate waveform redraws from the rest of the window, and the
//! waveform refresh-rate gate (root ADR 0222).
//!
//! `VoxidApp` stays the window root and the owner of all state. Heavy regions are
//! [`AppRegion`] child entities embedded with `Entity::cached`, so a waveform-only
//! update notifies just the `WaveformTracks` region while the other regions reuse
//! their previous prepaint and paint.

#[cfg(test)]
use std::cell::Cell;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Subscription, WeakEntity, Window, div,
};
use voxid::config::WaveformRefreshRate;

use super::VoxidApp;

/// Result of one periodic UI tick split by redraw scope (root ADR 0222).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UiTickOutcome {
    /// Root `VoxidApp` must be notified (all regions redraw via observation).
    pub app_dirty: bool,
    /// Only the `WaveformTracks` region must be notified.
    pub waveform_dirty: bool,
}

/// Throttles waveform-only redraws to the selected [`WaveformRefreshRate`] (root ADR 0222).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WaveformFrameGate {
    pending: bool,
    ticks_since_frame: u32,
}

impl Default for WaveformFrameGate {
    fn default() -> Self {
        Self::new()
    }
}

impl WaveformFrameGate {
    /// Starts with no pending update and `u32::MAX` ticks so the first bucket draws immediately.
    pub(crate) const fn new() -> Self {
        Self {
            pending: false,
            ticks_since_frame: u32::MAX,
        }
    }

    /// Advances one 33 ms tick and returns `waveform_dirty` for this tick.
    pub(crate) fn on_tick(
        &mut self,
        waveform_updated: bool,
        app_dirty: bool,
        rate: WaveformRefreshRate,
    ) -> bool {
        self.ticks_since_frame = self.ticks_since_frame.saturating_add(1);
        self.pending |= waveform_updated;
        if app_dirty {
            // The root redraw repaints the waveform region too.
            self.pending = false;
            self.ticks_since_frame = 0;
            return false;
        }
        if self.pending && self.ticks_since_frame >= rate.ticks_per_frame() {
            self.pending = false;
            self.ticks_since_frame = 0;
            return true;
        }
        false
    }
}

/// Window regions rendered as cached child views (root ADR 0222).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AppRegionKind {
    Sidebar,
    NodeEditor,
    RightPane,
    BottomDeck,
    WaveformTracks,
}

/// Cached child view that renders one region of `VoxidApp` (root ADR 0222).
pub(crate) struct AppRegion {
    app: WeakEntity<VoxidApp>,
    kind: AppRegionKind,
    _app_observer: Subscription,
    #[cfg(test)]
    pub(crate) render_count_for_test: Cell<usize>,
}

impl AppRegion {
    fn new(app: &Entity<VoxidApp>, kind: AppRegionKind, cx: &mut Context<Self>) -> Self {
        Self {
            app: app.downgrade(),
            kind,
            _app_observer: cx.observe(app, |_, _, cx| cx.notify()),
            #[cfg(test)]
            render_count_for_test: Cell::new(0),
        }
    }
}

impl Render for AppRegion {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        self.render_count_for_test
            .set(self.render_count_for_test.get().saturating_add(1));
        let kind = self.kind;
        self.app
            .update(cx, |app, cx| app.render_region(kind, window, cx))
            .unwrap_or_else(|_| div().into_any_element())
    }
}

/// The five cached region entities owned by `VoxidApp` (root ADR 0222).
pub(crate) struct AppRegions {
    pub sidebar: Entity<AppRegion>,
    pub node_editor: Entity<AppRegion>,
    pub right_pane: Entity<AppRegion>,
    pub bottom_deck: Entity<AppRegion>,
    pub waveform_tracks: Entity<AppRegion>,
}

impl AppRegions {
    /// Creates all regions observing `app`; called from the first `VoxidApp::render`.
    pub(crate) fn new(app: &Entity<VoxidApp>, cx: &mut App) -> Self {
        let mut make = |kind| cx.new(|cx| AppRegion::new(app, kind, cx));
        Self {
            sidebar: make(AppRegionKind::Sidebar),
            node_editor: make(AppRegionKind::NodeEditor),
            right_pane: make(AppRegionKind::RightPane),
            bottom_deck: make(AppRegionKind::BottomDeck),
            waveform_tracks: make(AppRegionKind::WaveformTracks),
        }
    }
}

/// Wraps region content so it fills the cached bounds when laid out as a root.
pub(crate) fn region_frame(content: AnyElement) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(content)
        .into_any_element()
}
