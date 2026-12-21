//! Replacing the GUI process from the tray menu (root ADR 0227).

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::time::Duration;

/// Environment variable carrying the PID of the GUI being replaced.
pub const GUI_RESTART_WAIT_PID_ENV: &str = "VOXID_GUI_RESTART_WAIT_PID";
/// Interval between liveness checks of the previous GUI on Unix.
pub const GUI_RESTART_WAIT_POLL_MS: u64 = 50;
/// Upper bound on waiting for the previous GUI to finish.
pub const GUI_RESTART_WAIT_TIMEOUT_MS: u64 = 10_000;

/// Launch plan of the replacement GUI process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuiRestartCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// `(GUI_RESTART_WAIT_PID_ENV, decimal PID of the previous GUI)`.
    pub env: Vec<(OsString, OsString)>,
}

/// Builds the launch plan for the replacement GUI.
#[must_use]
pub fn plan_gui_restart_command(exe: PathBuf, args: Vec<OsString>, pid: u32) -> GuiRestartCommand {
    GuiRestartCommand {
        program: exe,
        args,
        env: vec![(
            OsString::from(GUI_RESTART_WAIT_PID_ENV),
            OsString::from(pid.to_string()),
        )],
    }
}

/// Returns `Some` only for a decimal integer from 1 to `i32::MAX`.
#[must_use]
pub fn parse_wait_pid(value: Option<&OsStr>) -> Option<u32> {
    let text = value?.to_str()?;
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let pid = text.parse::<u32>().ok()?;
    (1..=i32::MAX.unsigned_abs()).contains(&pid).then_some(pid)
}

/// Returns `true` once the process `pid` is seen to have exited, `false` on timeout.
#[must_use]
pub fn wait_for_pid_exit(pid: u32, timeout: Duration) -> bool {
    wait_for_pid_exit_os(pid, timeout)
}

#[cfg(unix)]
fn wait_for_pid_exit_os(pid: u32, timeout: Duration) -> bool {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return true;
    };
    if raw_pid <= 0 {
        return true;
    }
    let deadline = std::time::Instant::now() + timeout;
    loop {
        // SAFETY: signal 0 only checks whether `raw_pid` (a positive PID) exists.
        let rc = unsafe { libc::kill(raw_pid, 0) };
        if rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return true;
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return false;
        }
        let poll = Duration::from_millis(GUI_RESTART_WAIT_POLL_MS);
        std::thread::sleep(poll.min(deadline - now));
    }
}

#[cfg(windows)]
fn wait_for_pid_exit_os(pid: u32, timeout: Duration) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    let timeout_ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: plain Win32 calls; the handle is closed before returning.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return true;
        }
        let result = WaitForSingleObject(handle, timeout_ms);
        CloseHandle(handle);
        result == WAIT_OBJECT_0
    }
}

#[cfg(not(any(unix, windows)))]
fn wait_for_pid_exit_os(_pid: u32, _timeout: Duration) -> bool {
    true
}

/// Starts the replacement GUI process.
pub trait GuiRestartLauncher {
    /// Starts the child process, returning the reason on failure.
    fn launch(&mut self, command: &GuiRestartCommand) -> Result<(), String>;
}

/// Production launcher backed by [`std::process::Command`].
pub struct OsGuiRestartLauncher;

impl GuiRestartLauncher for OsGuiRestartLauncher {
    fn launch(&mut self, command: &GuiRestartCommand) -> Result<(), String> {
        std::process::Command::new(&command.program)
            .args(&command.args)
            .envs(command.env.iter().map(|(k, v)| (k, v)))
            .spawn()
            .map(drop)
            .map_err(|err| format!("{}: {err}", command.program.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_pid_env(pid: &str) -> Vec<(OsString, OsString)> {
        vec![(
            OsString::from(GUI_RESTART_WAIT_PID_ENV),
            OsString::from(pid),
        )]
    }

    #[test]
    fn root_adr0227_i3_empty_args_stay_empty() {
        let plan = plan_gui_restart_command(PathBuf::from("/opt/voxid-gui"), Vec::new(), 1234);
        assert_eq!(plan.program, PathBuf::from("/opt/voxid-gui"));
        assert!(plan.args.is_empty());
        assert_eq!(plan.env, wait_pid_env("1234"));
    }

    #[test]
    fn root_adr0227_i3_single_arg_is_kept() {
        let args = vec![OsString::from("--config=/tmp/a.toml")];
        let plan = plan_gui_restart_command(PathBuf::from("voxid-gui"), args.clone(), 7);
        assert_eq!(plan.args, args);
        assert_eq!(plan.env, wait_pid_env("7"));
    }

    #[test]
    fn root_adr0227_i3_config_path_with_space_keeps_order() {
        let args = vec![
            OsString::from("-c"),
            OsString::from("/Users/a b/voxid config.toml"),
        ];
        let exe = PathBuf::from("/Applications/Voxid.app/Contents/MacOS/voxid-gui");
        let plan = plan_gui_restart_command(exe.clone(), args.clone(), u32::MAX);
        assert_eq!(plan.program, exe);
        assert_eq!(plan.args, args);
        assert_eq!(plan.env, wait_pid_env("4294967295"));
    }

    #[cfg(unix)]
    #[test]
    fn root_adr0227_i3_non_utf8_arg_is_kept_verbatim() {
        use std::os::unix::ffi::OsStringExt;
        let raw = OsString::from_vec(vec![b'/', 0xff, 0xfe, b'x']);
        let args = vec![OsString::from("--config"), raw];
        let plan = plan_gui_restart_command(PathBuf::from("voxid-gui"), args.clone(), 99);
        assert_eq!(plan.args, args);
    }

    #[cfg(windows)]
    #[test]
    fn root_adr0227_i3_non_utf8_arg_is_kept_verbatim() {
        use std::os::windows::ffi::OsStringExt;
        let raw = OsString::from_wide(&[0x0041, 0xD800, 0x0042]);
        let args = vec![OsString::from("--config"), raw];
        let plan = plan_gui_restart_command(PathBuf::from("voxid-gui"), args.clone(), 99);
        assert_eq!(plan.args, args);
    }

    #[test]
    fn root_adr0227_i7_rejects_missing_and_out_of_range_values() {
        assert_eq!(parse_wait_pid(None), None);
        for value in [
            "",
            "0",
            "-1",
            "abc",
            "2147483648",
            "4294967296",
            " 12",
            "+12",
        ] {
            assert_eq!(parse_wait_pid(Some(OsStr::new(value))), None, "{value:?}");
        }
    }

    #[test]
    fn root_adr0227_i7_accepts_one_to_i32_max() {
        assert_eq!(parse_wait_pid(Some(OsStr::new("1"))), Some(1));
        assert_eq!(
            parse_wait_pid(Some(OsStr::new("2147483647"))),
            Some(2_147_483_647)
        );
        assert_eq!(parse_wait_pid(Some(OsStr::new("4321"))), Some(4321));
    }
}
