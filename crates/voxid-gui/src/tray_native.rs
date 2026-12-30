//! OS-native menu bar / system tray adapter backed by `tray-icon` and `muda` (ADR 0164).
//!
//! Compiled only on non-wasm targets when the `system-tray` feature is enabled.

use tray_icon::menu::{
    CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::tray::{
    TRAY_LABEL_MASTER_BYPASS, TRAY_LABEL_OPEN_LOGS, TRAY_LABEL_OS_MUTE, TRAY_LABEL_QUIT_GUI,
    TRAY_LABEL_RESTART_GUI, TRAY_LABEL_STOP_ENGINE_AND_QUIT, TRAY_MENU_ID_DAEMON_STATUS_ROW,
    TRAY_MENU_ID_OPEN_LOGS, TRAY_MENU_ID_QUIT_GUI, TRAY_MENU_ID_RESTART_DAEMON,
    TRAY_MENU_ID_RESTART_GUI, TRAY_MENU_ID_STATUS_HEADER, TRAY_MENU_ID_STOP_ENGINE_AND_QUIT,
    TRAY_MENU_ID_TOGGLE_MASTER_BYPASS, TRAY_MENU_ID_TOGGLE_OS_MUTE, TRAY_MENU_ID_TOGGLE_WINDOW,
    TrayAction, TrayBackend, TrayIconState, TrayMenuSnapshot, escape_menu_text,
    map_menu_id_to_action, rasterize_tray_icon_rgba,
};

const TRAY_ICON_SIZE_PX: u32 = 32;

/// Native OS menu bar (macOS) / system tray (Windows, Linux `ksni`) backend.
pub struct NativeTrayBackend {
    tray_icon: TrayIcon,
    status_header: MenuItem,
    latency_submenu: Submenu,
    latency_rows: [MenuItem; 8],
    daemon_status_row: MenuItem,
    toggle_master_bypass: CheckMenuItem,
    toggle_window: MenuItem,
    toggle_os_mute: CheckMenuItem,
    restart_daemon: MenuItem,
    open_logs: MenuItem,
    restart_gui: MenuItem,
    quit_gui: MenuItem,
    _stop_engine_and_quit: MenuItem,
    last_snapshot: Option<TrayMenuSnapshot>,
    template_alpha_only: bool,
}

impl NativeTrayBackend {
    /// Creates and registers the OS tray icon and context menu from an initial snapshot.
    ///
    /// On macOS this must be called on the main thread after the AppKit event loop starts.
    pub fn new(initial: &TrayMenuSnapshot) -> Result<Self, String> {
        let template_alpha_only = cfg!(target_os = "macos");
        let status_header = MenuItem::with_id(
            MenuId::new(TRAY_MENU_ID_STATUS_HEADER),
            escape_menu_text(&initial.header_label),
            false,
            None,
        );
        let latency_submenu = Submenu::new(
            "Estimated latency breakdown",
            initial.latency_details.is_some(),
        );
        let latency_rows = std::array::from_fn(|index| {
            let text = initial
                .latency_details
                .as_ref()
                .map_or("", |rows| rows[index].as_str());
            MenuItem::new(escape_menu_text(text), false, None)
        });
        for row in &latency_rows {
            latency_submenu
                .append(row)
                .map_err(|err| format!("failed to append latency detail: {err}"))?;
        }
        let daemon_status_row = MenuItem::with_id(
            MenuId::new(TRAY_MENU_ID_DAEMON_STATUS_ROW),
            escape_menu_text(&initial.daemon_status_label),
            false,
            None,
        );
        let toggle_master_bypass = CheckMenuItem::with_id(
            MenuId::new(TRAY_MENU_ID_TOGGLE_MASTER_BYPASS),
            escape_menu_text(TRAY_LABEL_MASTER_BYPASS),
            true,
            initial.master_bypass_checked,
            None,
        );
        let toggle_window = MenuItem::with_id(
            MenuId::new(TRAY_MENU_ID_TOGGLE_WINDOW),
            escape_menu_text(initial.window_toggle_label),
            true,
            None,
        );
        let toggle_os_mute = CheckMenuItem::with_id(
            MenuId::new(TRAY_MENU_ID_TOGGLE_OS_MUTE),
            escape_menu_text(TRAY_LABEL_OS_MUTE),
            true,
            initial.os_mute_checked,
            None,
        );
        let restart_daemon = MenuItem::with_id(
            MenuId::new(TRAY_MENU_ID_RESTART_DAEMON),
            escape_menu_text(initial.restart_daemon_label),
            initial.restart_daemon_enabled,
            None,
        );
        let open_logs = MenuItem::with_id(
            MenuId::new(TRAY_MENU_ID_OPEN_LOGS),
            escape_menu_text(TRAY_LABEL_OPEN_LOGS),
            initial.open_logs_enabled,
            None,
        );
        let restart_gui = MenuItem::with_id(
            MenuId::new(TRAY_MENU_ID_RESTART_GUI),
            escape_menu_text(TRAY_LABEL_RESTART_GUI),
            initial.restart_gui_enabled,
            None,
        );
        let quit_gui = MenuItem::with_id(
            MenuId::new(TRAY_MENU_ID_QUIT_GUI),
            escape_menu_text(TRAY_LABEL_QUIT_GUI),
            initial.quit_gui_enabled,
            None,
        );
        let stop_engine_and_quit = MenuItem::with_id(
            MenuId::new(TRAY_MENU_ID_STOP_ENGINE_AND_QUIT),
            escape_menu_text(TRAY_LABEL_STOP_ENGINE_AND_QUIT),
            true,
            None,
        );
        let sep_top = PredefinedMenuItem::separator();
        let sep_bottom = PredefinedMenuItem::separator();

        let menu = Menu::new();
        menu.append(&status_header)
            .map_err(|err| format!("failed to append status header: {err}"))?;
        menu.append(&latency_submenu)
            .map_err(|err| format!("failed to append latency submenu: {err}"))?;
        menu.append(&daemon_status_row)
            .map_err(|err| format!("failed to append daemon status row: {err}"))?;
        menu.append(&sep_top)
            .map_err(|err| format!("failed to append top separator: {err}"))?;
        menu.append(&toggle_master_bypass)
            .map_err(|err| format!("failed to append master bypass item: {err}"))?;
        menu.append(&toggle_window)
            .map_err(|err| format!("failed to append window toggle item: {err}"))?;
        menu.append(&toggle_os_mute)
            .map_err(|err| format!("failed to append OS mute item: {err}"))?;
        menu.append(&sep_bottom)
            .map_err(|err| format!("failed to append bottom separator: {err}"))?;
        menu.append(&restart_daemon)
            .map_err(|err| format!("failed to append restart daemon item: {err}"))?;
        menu.append(&open_logs)
            .map_err(|err| format!("failed to append open logs item: {err}"))?;
        menu.append(&restart_gui)
            .map_err(|err| format!("failed to append restart GUI item: {err}"))?;
        menu.append(&quit_gui)
            .map_err(|err| format!("failed to append quit GUI item: {err}"))?;
        menu.append(&stop_engine_and_quit)
            .map_err(|err| format!("failed to append stop engine item: {err}"))?;

        let icon = build_tray_icon(initial.icon_state, template_alpha_only)?;
        let builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(&initial.header_label);
        #[cfg(target_os = "macos")]
        let builder = if template_alpha_only {
            builder.with_icon_templated(icon)
        } else {
            builder.with_icon(icon)
        };
        #[cfg(not(target_os = "macos"))]
        let builder = {
            let _ = template_alpha_only;
            builder.with_icon(icon)
        };
        let tray_icon = builder
            .build()
            .map_err(|err| format!("failed to build system tray icon: {err}"))?;

        Ok(Self {
            tray_icon,
            status_header,
            latency_submenu,
            latency_rows,
            daemon_status_row,
            toggle_master_bypass,
            toggle_window,
            toggle_os_mute,
            restart_daemon,
            open_logs,
            restart_gui,
            quit_gui,
            _stop_engine_and_quit: stop_engine_and_quit,
            last_snapshot: Some(initial.clone()),
            template_alpha_only,
        })
    }
}

impl TrayBackend for NativeTrayBackend {
    fn apply_snapshot(&mut self, snapshot: &TrayMenuSnapshot) {
        if self.last_snapshot.as_ref() == Some(snapshot) {
            return;
        }
        let prev = self.last_snapshot.as_ref();
        if prev.is_none_or(|p| p.icon_state != snapshot.icon_state)
            && let Ok(icon) = build_tray_icon(snapshot.icon_state, self.template_alpha_only)
        {
            #[cfg(target_os = "macos")]
            if self.template_alpha_only {
                let _ = self.tray_icon.set_icon_templated(Some(icon));
            } else {
                let _ = self.tray_icon.set_icon(Some(icon));
            }
            #[cfg(not(target_os = "macos"))]
            let _ = self.tray_icon.set_icon(Some(icon));
        }
        if prev.is_none_or(|p| p.header_label != snapshot.header_label) {
            self.status_header
                .set_text(escape_menu_text(&snapshot.header_label));
            let _ = self.tray_icon.set_tooltip(Some(&snapshot.header_label));
        }
        if prev.is_none_or(|p| p.latency_details != snapshot.latency_details) {
            for (index, item) in self.latency_rows.iter().enumerate() {
                let text = snapshot
                    .latency_details
                    .as_ref()
                    .map_or("", |rows| rows[index].as_str());
                item.set_text(escape_menu_text(text));
            }
            self.latency_submenu
                .set_enabled(snapshot.latency_details.is_some());
        }
        if prev.is_none_or(|p| p.daemon_status_label != snapshot.daemon_status_label) {
            self.daemon_status_row
                .set_text(escape_menu_text(&snapshot.daemon_status_label));
        }
        if prev.is_none_or(|p| p.master_bypass_checked != snapshot.master_bypass_checked) {
            self.toggle_master_bypass
                .set_checked(snapshot.master_bypass_checked);
        }
        if prev.is_none_or(|p| p.window_toggle_label != snapshot.window_toggle_label) {
            self.toggle_window
                .set_text(escape_menu_text(snapshot.window_toggle_label));
        }
        if prev.is_none_or(|p| p.os_mute_checked != snapshot.os_mute_checked) {
            self.toggle_os_mute.set_checked(snapshot.os_mute_checked);
        }
        if prev.is_none_or(|p| p.restart_daemon_label != snapshot.restart_daemon_label) {
            self.restart_daemon
                .set_text(escape_menu_text(snapshot.restart_daemon_label));
        }
        if prev.is_none_or(|p| p.restart_daemon_enabled != snapshot.restart_daemon_enabled) {
            self.restart_daemon
                .set_enabled(snapshot.restart_daemon_enabled);
        }
        if prev.is_none_or(|p| p.open_logs_enabled != snapshot.open_logs_enabled) {
            self.open_logs.set_enabled(snapshot.open_logs_enabled);
        }
        if prev.is_none_or(|p| p.restart_gui_enabled != snapshot.restart_gui_enabled) {
            self.restart_gui.set_enabled(snapshot.restart_gui_enabled);
        }
        if prev.is_none_or(|p| p.quit_gui_enabled != snapshot.quit_gui_enabled) {
            self.quit_gui.set_enabled(snapshot.quit_gui_enabled);
        }
        self.last_snapshot = Some(snapshot.clone());
    }

    fn try_recv_action(&mut self) -> Option<TrayAction> {
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if let Some(action) = map_menu_id_to_action(event.id.as_ref()) {
                return Some(action);
            }
        }
        None
    }
}

fn build_tray_icon(state: TrayIconState, template_alpha_only: bool) -> Result<Icon, String> {
    let rgba = rasterize_tray_icon_rgba(state, TRAY_ICON_SIZE_PX, template_alpha_only)?;
    Icon::from_rgba(rgba, TRAY_ICON_SIZE_PX, TRAY_ICON_SIZE_PX)
        .map_err(|err| format!("failed to construct tray Icon: {err}"))
}
