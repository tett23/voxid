//! Edits that the daemon refuses while its audio devices recover. They stay on the screen, and are
//! sent again once when the devices are back
//! (docs/adr/0287-apply-changes-made-during-io-recovery.md, section 5).

use voxid::engine::IoState;

use super::*;

const RECOVERING_LABEL: &str = "Audio devices are recovering. Your changes take effect after this.";
const STALLED_LABEL: &str =
    "Audio devices are not responding. If audio does not come back, press Restart Daemon.";

/// How far the current [`Step::Rest`] is that was refused because of a recovery.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum RecoveryWait {
    #[default]
    None,
    /// The rest is not sent. `io_state` is what the daemon has reported since the refusal.
    Waiting { io_state: Option<IoState> },
    /// It is on its way for the second time. Another refusal undoes the edits.
    Resent,
}

impl RecoveryWait {
    pub(super) const fn is_waiting(self) -> bool {
        matches!(self, Self::Waiting { .. })
    }

    /// Whether the devices are back, as far as is known.
    const fn is_over(self) -> bool {
        matches!(self, Self::Waiting { io_state: Some(state) }
            if !matches!(state, IoState::Recovering | IoState::Stalled))
    }

    pub(super) const fn label(self) -> Option<&'static str> {
        match self {
            Self::Waiting {
                io_state: Some(IoState::Recovering),
            } => Some(RECOVERING_LABEL),
            Self::Waiting {
                io_state: Some(IoState::Stalled),
            } => Some(STALLED_LABEL),
            _ => None,
        }
    }
}

/// Whether a commit that was refused with `code` may be accepted after the recovery.
fn is_about_recovery(code: Option<&str>) -> bool {
    matches!(
        code,
        Some("io_recovering" | "io_recovery_stalled" | "only_stops_applied")
    )
}

impl BackgroundCommit {
    /// Keeps the edits after a refusal with `code`, and returns whether it does.
    pub(super) fn waits_for_recovery(&mut self, code: Option<&str>) -> bool {
        if self.step != Step::Rest
            || !is_about_recovery(code)
            || self.recovery_wait == RecoveryWait::Resent
        {
            return false;
        }
        self.recovery_wait = RecoveryWait::Waiting { io_state: None };
        // The daemon has turned off what the commit removes. Compared with what was sent, such an
        // input would be a new one of the daemon, and come back on the screen.
        self.sent_any = false;
        self.state = CommitState::Unknown {
            sent: self.settled.clone(),
        };
        true
    }

    pub(in crate::bridge) const fn note_io_state(&mut self, state: IoState) {
        if let RecoveryWait::Waiting { io_state } = &mut self.recovery_wait {
            *io_state = Some(state);
        }
    }
}

impl GuiEngineBridge {
    /// Asks for what the daemon runs now, and whether its devices are back.
    pub(super) fn begin_recovery_wait(&mut self) {
        self.poll.forget(PollKind::IoDiagnostics);
        self.ask_daemon(PollKind::IoDiagnostics, IpcRequest::IoDiagnostics);
        self.read_config_for_background_commit();
    }

    /// Sends the rest when the devices are back, and before that only what silences something.
    pub(super) fn go_on_with_recovery_wait(&mut self, news: &mut BackgroundCommitNews) {
        self.poll_io_diagnostics(false);
        let Some(commit) = &mut self.background_commit else {
            return;
        };
        let CommitState::Waiting { screen, .. } = &commit.state else {
            return;
        };
        if commit.recovery_wait.is_over() {
            commit.recovery_wait = RecoveryWait::Resent;
        } else if **screen == self.config {
            return;
        }
        let settled = commit.settled.clone();
        self.go_on_with(self.config.normalized(), settled, news);
    }
}
