//! Edits that the daemon refuses while its audio devices recover. They stay on the screen, and are
//! sent again once when the devices are back
//! (docs/adr/0287-apply-changes-made-during-io-recovery.md, section 5).

use voxid::engine::IoState;

use super::*;

const RECOVERING_LABEL: &str = "Audio devices are recovering. Your changes take effect after this.";
const STALLED_LABEL: &str =
    "Audio devices are not responding. If audio does not come back, press Restart Daemon.";

const NOT_RECOVERED_MESSAGE: &str =
    "Audio devices have not recovered for over two minutes, so the change was undone.";

/// How long edits are kept while the daemon goes on reporting a recovery, counted from its start. A
/// lost device may take 3 s to be closed. Then the thread that opens the devices may take 60 s until
/// it counts as a standstill, and another one, when it fails, as long again (root ADR 0289). This is
/// asked for every second, so after that the daemon has told a standstill or an end, and one that
/// tells neither does not hold the edits forever.
const RECOVERY_WAIT_LIMIT_MS: u64 = 130_000;

/// How far the current [`Step::Rest`] is that was refused because of a recovery.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum RecoveryWait {
    #[default]
    None,
    /// The rest is not sent since `since_ms`. `io_state` is what the daemon has reported since then.
    Waiting {
        since_ms: u64,
        io_state: Option<IoState>,
    },
    /// It is on its way for the second time. Another refusal undoes the edits.
    Resent,
}

impl RecoveryWait {
    pub(super) const fn is_waiting(self) -> bool {
        matches!(self, Self::Waiting { .. })
    }

    /// Whether the devices are back, as far as is known.
    const fn is_over(self) -> bool {
        matches!(self, Self::Waiting { io_state: Some(state), .. }
            if !matches!(state, IoState::Recovering | IoState::Stalled))
    }

    /// Whether to give up. A standstill has no limit, as the user is told what to do then.
    fn is_too_long(self, now_ms: u64, recovering_since_ms: Option<u64>) -> bool {
        let Self::Waiting { since_ms, io_state } = self else {
            return false;
        };
        let since_ms = match io_state {
            None => since_ms,
            Some(IoState::Recovering) => {
                recovering_since_ms.map_or(since_ms, |at| at.min(since_ms))
            }
            Some(_) => return false,
        };
        now_ms.saturating_sub(since_ms) >= RECOVERY_WAIT_LIMIT_MS
    }

    pub(super) const fn label(self) -> Option<&'static str> {
        match self {
            Self::Waiting {
                io_state: Some(IoState::Recovering),
                ..
            } => Some(RECOVERING_LABEL),
            Self::Waiting {
                io_state: Some(IoState::Stalled),
                ..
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
    pub(super) fn waits_for_recovery(&mut self, code: Option<&str>, now_ms: u64) -> bool {
        if self.step != Step::Rest
            || !is_about_recovery(code)
            || self.recovery_wait == RecoveryWait::Resent
        {
            return false;
        }
        self.recovery_wait = RecoveryWait::Waiting {
            since_ms: now_ms,
            io_state: None,
        };
        // The daemon has turned off what the commit removes. Compared with what was sent, such an
        // input would be a new one of the daemon, and come back on the screen.
        self.sent_any = false;
        self.state = CommitState::Unknown {
            sent: self.settled.clone(),
        };
        true
    }

    pub(in crate::bridge) const fn note_io_state(&mut self, state: IoState) {
        if let RecoveryWait::Waiting { io_state, .. } = &mut self.recovery_wait {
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

    /// Sends the rest when the devices are back, and before that only what silences something. Undoes
    /// it when the recovery does not end.
    pub(super) fn go_on_with_recovery_wait(&mut self, news: &mut BackgroundCommitNews) {
        self.poll_io_diagnostics(false);
        let Some(commit) = &mut self.background_commit else {
            return;
        };
        let CommitState::Waiting { screen, .. } = &commit.state else {
            return;
        };
        let (now_ms, since_ms) = (self.poll.now_ms(), self.poll.recovering_since_ms);
        if commit.recovery_wait.is_too_long(now_ms, since_ms) {
            let settled = commit.settled.clone();
            news.refused = Some(NOT_RECOVERED_MESSAGE.to_string());
            self.take_back(&self.config.normalized(), settled, news);
            return;
        }
        if commit.recovery_wait.is_over() {
            commit.recovery_wait = RecoveryWait::Resent;
        } else if **screen == self.config {
            return;
        }
        let settled = commit.settled.clone();
        self.go_on_with(self.config.normalized(), settled, news);
    }
}
