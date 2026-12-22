//! Window visibility, tray residency, and the commitment to exit (root ADR 0240).

use super::TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS;

/// Whether the window is shown, whether the app lives on in the tray, and how it exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResidentWindow {
    window_visible: bool,
    tray_resident: bool,
    tray_active: bool,
    last_hidden_status_poll_ms: Option<u64>,
    stop_engine_on_exit: bool,
    quit_committed: bool,
    window_activation_observed: bool,
}

impl Default for ResidentWindow {
    fn default() -> Self {
        Self {
            window_visible: true,
            tray_resident: false,
            tray_active: false,
            last_hidden_status_poll_ms: None,
            stop_engine_on_exit: false,
            quit_committed: false,
            window_activation_observed: false,
        }
    }
}

impl ResidentWindow {
    #[must_use]
    pub const fn is_visible(&self) -> bool {
        self.window_visible
    }

    /// Whether the window was closed into the tray (ADR 0185).
    #[must_use]
    pub const fn is_tray_resident(&self) -> bool {
        self.tray_resident
    }

    /// Whether a tray icon is running, so closing the window can keep the app resident.
    #[must_use]
    pub const fn is_tray_active(&self) -> bool {
        self.tray_active
    }

    /// Whether the exit in progress stops the engine (ADR 0175).
    #[must_use]
    pub const fn stops_engine_on_exit(&self) -> bool {
        self.stop_engine_on_exit
    }

    /// Whether the process has committed to exit (ADR 0175, root ADR 0227).
    #[must_use]
    pub const fn is_quit_committed(&self) -> bool {
        self.quit_committed
    }

    /// Records that the tray icon is running.
    pub fn activate_tray(&mut self) {
        self.tray_active = true;
    }

    /// Hides the window without entering tray residency.
    pub fn hide(&mut self) {
        self.window_visible = false;
        self.tray_resident = false;
        self.last_hidden_status_poll_ms = None;
    }

    /// Closes the window into the tray (ADR 0185).
    pub fn enter_tray_resident(&mut self) {
        self.window_visible = false;
        self.tray_resident = true;
        self.last_hidden_status_poll_ms = None;
    }

    /// Shows the window. Returns `true` when it was hidden or tray-resident.
    pub fn show(&mut self) -> bool {
        let was_hidden = !self.window_visible || self.tray_resident;
        self.window_visible = true;
        self.tray_resident = false;
        self.last_hidden_status_poll_ms = None;
        was_hidden
    }

    /// Returns `true` and starts a new interval when the hidden window is due a daemon status
    /// probe (ADR 0185). Always `false` while the window is visible.
    pub fn begin_hidden_status_poll(&mut self, now_ms: u64) -> bool {
        let due = !self.window_visible
            && self.last_hidden_status_poll_ms.is_none_or(|last| {
                now_ms.saturating_sub(last) >= TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS
            });
        if due {
            self.last_hidden_status_poll_ms = Some(now_ms);
        }
        due
    }

    /// Starts an exit that stops the engine, or leaves the daemon running.
    pub fn begin_exit(&mut self, stop_engine: bool) {
        self.stop_engine_on_exit = stop_engine;
    }

    /// Commits the process to the exit started by [`Self::begin_exit`].
    pub fn commit_quit(&mut self) {
        self.quit_committed = true;
    }

    /// Returns `true` only the first time, when the window callbacks must be registered.
    pub fn begin_window_attachment(&mut self) -> bool {
        !std::mem::replace(&mut self.window_activation_observed, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0240_a4_show_reports_whether_the_window_was_hidden() {
        let mut window = ResidentWindow::default();
        assert!(!window.show());

        window.hide();
        assert!(!window.is_visible() && !window.is_tray_resident());
        assert!(window.show());

        window.enter_tray_resident();
        assert!(!window.is_visible() && window.is_tray_resident());
        assert!(window.show());
        assert_eq!(window, ResidentWindow::default());
    }

    #[test]
    fn adr0240_a4_hidden_status_poll_waits_for_the_interval() {
        let mut window = ResidentWindow::default();
        assert!(!window.begin_hidden_status_poll(0), "visible");

        window.hide();
        assert!(window.begin_hidden_status_poll(5));
        assert!(!window.begin_hidden_status_poll(4 + TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS));
        assert!(window.begin_hidden_status_poll(5 + TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS));

        window.enter_tray_resident();
        assert!(
            window.begin_hidden_status_poll(6 + TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS),
            "hiding again probes at once"
        );
    }

    #[test]
    fn adr0240_a4_exit_is_committed_after_it_begins() {
        let mut window = ResidentWindow::default();
        window.begin_exit(true);
        assert!(window.stops_engine_on_exit() && !window.is_quit_committed());
        window.commit_quit();
        assert!(window.is_quit_committed());
    }

    #[test]
    fn adr0240_a4_window_is_attached_once() {
        let mut window = ResidentWindow::default();
        assert!(window.begin_window_attachment());
        assert!(!window.begin_window_attachment());
    }
}
