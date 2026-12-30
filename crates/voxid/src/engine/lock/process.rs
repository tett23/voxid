//! Facts about a process, and its end, for the daemon that holds `engine.lock`
//! (root ADR 0260, root ADR 0255).

use std::io;

use crate::daemon::ProcessFacts;

/// A process to look at and to end.
///
/// On Linux and Windows it stays bound to the process that had the PID when it was opened, so the
/// end never reaches a later process with the same PID. macOS has no such handle.
pub(super) struct Process {
    #[cfg_attr(windows, allow(dead_code))]
    pid: u32,
    #[cfg(target_os = "linux")]
    pidfd: std::os::fd::OwnedFd,
    #[cfg(windows)]
    handle: crate::win32::HandleGuard,
}

/// Start time of the process `pid`, in the unit of the OS.
pub(super) fn process_started(pid: u32) -> io::Result<u64> {
    #[cfg(target_os = "macos")]
    {
        Ok(started(&bsd_info(pid)?))
    }
    #[cfg(target_os = "linux")]
    {
        Ok(Stat::read(pid)?.started)
    }
    #[cfg(windows)]
    {
        crate::win32::creation_time(&crate::win32::open_process(pid, 0)?)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = pid;
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

/// Whether the process `pid` runs, and started at `started` if that is given. A process that has
/// ended and waits for its parent does not run.
pub(super) fn is_running(pid: u32, started: Option<u64>) -> bool {
    if !process_started(pid).is_ok_and(|now| started.is_none_or(|started| started == now)) {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        const SZOMB: u32 = 5;
        bsd_info(pid).is_ok_and(|info| info.pbi_status != SZOMB)
    }
    #[cfg(target_os = "linux")]
    {
        Stat::read(pid).is_ok_and(|stat| !matches!(stat.state, 'Z' | 'X'))
    }
    #[cfg(windows)]
    {
        crate::win32::open_process(pid, 0)
            .and_then(|process| crate::win32::has_exited(&process))
            .is_ok_and(|exited| !exited)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        true
    }
}

#[cfg(target_os = "macos")]
fn bsd_info(pid: u32) -> io::Result<libc::proc_bsdinfo> {
    let pid = libc::c_int::try_from(pid).map_err(io::Error::other)?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is writable for `size` bytes, and all-zero bytes are a valid `proc_bsdinfo`.
    let (written, info) = unsafe {
        let written = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        );
        (written, info.assume_init())
    };
    if written != size {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

#[cfg(target_os = "macos")]
fn started(info: &libc::proc_bsdinfo) -> u64 {
    info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec
}

#[cfg(target_os = "macos")]
impl Process {
    pub(super) fn open(pid: u32) -> io::Result<Self> {
        Ok(Self { pid })
    }

    pub(super) fn facts(&self) -> io::Result<ProcessFacts> {
        let info = bsd_info(self.pid)?;
        let name: Vec<u8> = info
            .pbi_comm
            .iter()
            .map(|c| c.to_ne_bytes()[0])
            .take_while(|byte| *byte != 0)
            .collect();
        Ok(ProcessFacts {
            started: started(&info),
            is_own_user: info.pbi_uid == super::current_euid(),
            name: String::from_utf8_lossy(&name).into_owned(),
        })
    }

    pub(super) fn end(&self) -> io::Result<()> {
        let pid = libc::pid_t::try_from(self.pid).map_err(io::Error::other)?;
        // Zero and negative values name groups of processes.
        if pid <= 1 {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        // SAFETY: `kill` has no memory preconditions.
        if unsafe { libc::kill(pid, libc::SIGKILL) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

/// Fields of `/proc/<pid>/stat`.
#[cfg(target_os = "linux")]
struct Stat {
    state: char,
    started: u64,
}

#[cfg(target_os = "linux")]
impl Stat {
    fn read(pid: u32) -> io::Result<Self> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
        Self::parse(&stat).ok_or_else(|| io::Error::other("unexpected format of /proc/<pid>/stat"))
    }

    fn parse(stat: &str) -> Option<Self> {
        // The name in field 2 may contain spaces and parentheses. `state` is field 3 and
        // `starttime` is field 22.
        let (_, fields) = stat.rsplit_once(')')?;
        let mut fields = fields.split_whitespace();
        Some(Self {
            state: fields.next()?.chars().next()?,
            started: fields.nth(22 - 4)?.parse().ok()?,
        })
    }
}

#[cfg(target_os = "linux")]
impl Process {
    pub(super) fn open(pid: u32) -> io::Result<Self> {
        use std::os::fd::FromRawFd;

        let raw_pid = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
        // SAFETY: `pidfd_open` has no memory preconditions.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, raw_pid, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = std::os::fd::RawFd::try_from(fd).map_err(io::Error::other)?;
        // SAFETY: The call above returned this descriptor, and nothing else owns it.
        let pidfd = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
        Ok(Self { pid, pidfd })
    }

    pub(super) fn facts(&self) -> io::Result<ProcessFacts> {
        use std::os::unix::fs::MetadataExt;

        let dir = std::path::PathBuf::from(format!("/proc/{}", self.pid));
        Ok(ProcessFacts {
            started: process_started(self.pid)?,
            is_own_user: std::fs::metadata(&dir)?.uid() == super::current_euid(),
            name: std::fs::read_to_string(dir.join("comm"))?
                .trim_end()
                .to_string(),
        })
    }

    pub(super) fn end(&self) -> io::Result<()> {
        use std::os::fd::AsRawFd;

        // SAFETY: The descriptor is open, and a null `siginfo` is allowed.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.pidfd.as_raw_fd(),
                libc::SIGKILL,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(windows)]
impl Process {
    pub(super) fn open(pid: u32) -> io::Result<Self> {
        let handle = crate::win32::open_process(pid, crate::win32::PROCESS_TERMINATE)?;
        Ok(Self { pid, handle })
    }

    pub(super) fn facts(&self) -> io::Result<ProcessFacts> {
        let image = crate::win32::image_path(&self.handle)?.to_lowercase();
        let file = image.rsplit(['\\', '/']).next().unwrap_or(&image);
        Ok(ProcessFacts {
            started: crate::win32::creation_time(&self.handle)?,
            is_own_user: crate::win32::process_user_sid(self.handle.0)?
                == crate::win32::current_process_user_sid()?,
            name: file.strip_suffix(".exe").unwrap_or(file).to_string(),
        })
    }

    pub(super) fn end(&self) -> io::Result<()> {
        crate::win32::terminate(&self.handle)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
impl Process {
    pub(super) fn open(_pid: u32) -> io::Result<Self> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    pub(super) fn facts(&self) -> io::Result<ProcessFacts> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    pub(super) fn end(&self) -> io::Result<()> {
        let _ = self.pid;
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn adr0255_i3_stat_with_spaces_and_parentheses_in_the_name() {
        let fields: Vec<String> = (4..=52).map(|n| n.to_string()).collect();
        let stat = Stat::parse(&format!("10 (a) b (c) T {}", fields.join(" "))).unwrap();
        assert_eq!((stat.state, stat.started), ('T', 22));
        assert!(Stat::parse("10 (voxid) T 4 5").is_none());
    }
}
