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
        if wb.width >= 320.0
            && wb.height >= 240.0
            && let Some(bridge) = &mut this.bridge
        {
            let _ = bridge.set_window_bounds(wb);
            this.sync_desired_from_bridge();
        }
    })
    .detach();
}
