//! Window lifecycle callback registration extracted from `Render::render`
//! (root ADR 0178 Phase 4).

use gpui::{Context, Window};

use super::{VoxidApp, quit_controller};
use crate::quit_guard::QuitRequestSource;

/// Registers window-level lifecycle callbacks (`on_window_should_close`, activation, and bounds
/// observers) once per window attachment so `Render::render` stays free of inline wiring.
pub fn attach_window(app: &mut VoxidApp, window: &mut Window, cx: &mut Context<VoxidApp>) {
    if app.window_activation_observed {
        return;
    }
    app.window_activation_observed = true;
    window.set_window_title("Voxid");
    let weak_app = cx.entity().downgrade();
    window.on_window_should_close(cx, move |_window, cx| {
        let Some(app_entity) = weak_app.upgrade() else {
            return true;
        };
        app_entity.update(cx, |this, cx| {
            let outcome = this.request_quit(QuitRequestSource::WindowClose);
            let allow_close =
                quit_controller::handle_quit_request_outcome(outcome, this.tray_active, cx);
            cx.notify();
            allow_close
        })
    });
    cx.observe_window_activation(window, |this, window, cx| {
        if window.is_window_active() {
            this.refresh_preflight();
            cx.notify();
        }
    })
    .detach();
    cx.observe_window_bounds(window, |this, window, cx| {
        let b = window.bounds();
        let display_uuid = window
            .display(cx)
            .and_then(|d| d.uuid().ok())
            .map(|u| u.to_string());
        let wb = voxid::config::WindowBoundsConfig {
            x: b.origin.x.into(),
            y: b.origin.y.into(),
            width: b.size.width.into(),
            height: b.size.height.into(),
            display_uuid,
        };
        if wb.width >= 320.0 && wb.height >= 240.0 {
            let _ = this.dispatch_effect(super::actions::BridgeEffect::SetWindowBounds(wb));
        }
    })
    .detach();
}

impl VoxidApp {
    /// Pumps the engine-facing work that is not waveform rendering: OBS events, monitor
    /// switch, and I/O stall recovery (`poll_ipc`), then the debounced config save (root ADR
    /// 0178 `lifecycle.rs`, ADR 0072, ADR 0124). IPC requests are served only by the daemon
    /// (root ADR 0226).
    ///
    /// `tick_waveform` still calls this first, so the pump keeps the same cadence and order.
    pub(crate) fn pump_engine_io(&mut self) {
        if let Some(bridge) = &mut self.bridge {
            #[cfg(not(target_family = "wasm"))]
            bridge.poll_ipc();
            if let Err(err) = bridge.flush_debounced_save() {
                self.last_error = Some(err.to_string());
            }
        }
    }
}
