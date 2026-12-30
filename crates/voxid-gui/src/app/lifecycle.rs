//! Window lifecycle callback registration extracted from `Render::render`
//! (root ADR 0178 Phase 4).

use std::time::Duration;

use gpui::{Context, Pixels, Size, Window, WindowBounds};
use voxid::config::WindowBoundsConfig;

use super::{VoxidApp, quit_controller};
use crate::quit_guard::QuitRequestSource;

/// Builds the window bounds to persist: the restorable position and the content size, which can
/// be passed back to `WindowOptions::window_bounds` as is (root ADR 0234).
///
/// Returns `None` while maximized or fullscreen, and for content smaller than 320x240.
#[must_use]
pub fn persisted_window_bounds(
    window_bounds: WindowBounds,
    content_size: Size<Pixels>,
    display_uuid: Option<String>,
) -> Option<WindowBoundsConfig> {
    let WindowBounds::Windowed(bounds) = window_bounds else {
        return None;
    };
    let width = f32::from(content_size.width);
    let height = f32::from(content_size.height);
    (width >= 320.0 && height >= 240.0).then(|| WindowBoundsConfig {
        x: bounds.origin.x.into(),
        y: bounds.origin.y.into(),
        width,
        height,
        display_uuid,
    })
}

/// Registers window-level lifecycle callbacks (`on_window_should_close`, activation, and bounds
/// observers) once per window attachment so `Render::render` stays free of inline wiring.
pub fn attach_window(app: &mut VoxidApp, window: &mut Window, cx: &mut Context<VoxidApp>) {
    if !app.resident.begin_window_attachment() {
        return;
    }
    window.set_window_title("Voxid");
    let weak_app = cx.entity().downgrade();
    window.on_window_should_close(cx, move |_window, cx| {
        let Some(app_entity) = weak_app.upgrade() else {
            return true;
        };
        app_entity.update(cx, |this, cx| {
            let outcome = this.request_quit(QuitRequestSource::WindowClose);
            let allow_close = quit_controller::handle_quit_request_outcome(
                outcome,
                this.resident.is_tray_active(),
                cx,
            );
            cx.notify();
            allow_close
        })
    });
    cx.observe_window_activation(window, |this, window, cx| {
        if window.is_window_active() {
            this.refresh_preflight();
            #[cfg(not(target_family = "wasm"))]
            if let Some(bridge) = &mut this.bridge {
                bridge.mark_catalog_outdated();
            }
            cx.notify();
        }
    })
    .detach();
    cx.observe_window_bounds(window, |this, window, cx| {
        let display_uuid = window
            .display(cx)
            .and_then(|d| d.uuid().ok())
            .map(|u| u.to_string());
        if let Some(wb) =
            persisted_window_bounds(window.window_bounds(), window.viewport_size(), display_uuid)
        {
            let _ = this.dispatch_effect(super::actions::BridgeEffect::SetWindowBounds(wb));
        }
    })
    .detach();
}

/// Period of the engine IO pump timer (root ADR 0228 `I4`). Kept separate from
/// `UI_TICK_INTERVAL_MS` so the pump does not follow the UI tick.
pub const ENGINE_IO_PUMP_INTERVAL_MS: u64 = 33;

impl VoxidApp {
    /// Starts the engine IO pump timer: every `ENGINE_IO_PUMP_INTERVAL_MS` it calls
    /// `pump_engine_io`, regardless of window visibility, without `cx.notify()` (root ADR 0228).
    /// UI-visible changes made by the pump are picked up by the next `tick_ui`.
    pub(crate) fn spawn_engine_io_pump(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(ENGINE_IO_PUMP_INTERVAL_MS))
                    .await;
                let updated = this.update(cx, |app, _| app.pump_engine_io());
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Pumps the engine-facing work that is not waveform rendering: OBS events, monitor
    /// switch, I/O stall recovery, and the preview (`poll_ipc`), then the debounced config save
    /// (root ADR 0178 `lifecycle.rs`, ADR 0072, ADR 0124, root ADR 0230). IPC requests are
    /// served only by the daemon (root ADR 0226).
    ///
    /// Only the `spawn_engine_io_pump` timer calls this outside tests (root ADR 0228 `I1`).
    /// Every call increments `engine_io_pump_count`, even without a bridge.
    pub fn pump_engine_io(&mut self) {
        self.engine_io_pump_count = self.engine_io_pump_count.saturating_add(1);
        if let Some(bridge) = &mut self.bridge {
            #[cfg(not(target_family = "wasm"))]
            bridge.poll_ipc();
            if let Err(err) = bridge.flush_debounced_save() {
                self.last_error = Some(err.to_string());
            }
        }
        self.apply_preview_events();
    }

    /// Number of `pump_engine_io` calls since the app was created (root ADR 0228).
    pub fn engine_io_pump_count(&self) -> u64 {
        self.engine_io_pump_count
    }
}
