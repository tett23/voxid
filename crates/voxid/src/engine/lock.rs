//! Single-instance runtime directory, advisory file lock (`engine.lock`),
//! and Unix domain socket path (`engine.sock`). The lock and the runtime
//! directory are shared by Unix and Windows (root ADR 0226 section 5).

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::EngineError;

const LOCK_FILENAME: &str = "engine.lock";
const SOCKET_FILENAME: &str = "engine.sock";

/// Returns the effective UID of the current process (`geteuid(2)`).
#[cfg(unix)]
#[must_use]
pub fn current_euid() -> u32 {
    // SAFETY: `geteuid` is thread-safe and has no preconditions.
    unsafe { libc::geteuid() }
}

/// Returns `pw_dir` of `getpwuid_r(geteuid())`, or `None` on failure.
///
/// Unlike `$HOME`, this names the login user's home regardless of the environment
/// (root ADR 0224).
#[cfg(unix)]
#[must_use]
pub fn login_home_dir() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;

    const MAX_BUF_BYTES: usize = 1 << 20;
    let mut buf: Vec<libc::c_char> = vec![0; 4096];
    loop {
        // SAFETY: `passwd` is a plain C struct for which all-zero bytes are valid.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: Every pointer refers to a live local, and `buf.len()` is the buffer length.
        let rc = unsafe {
            libc::getpwuid_r(
                current_euid(),
                &raw mut entry,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut found,
            )
        };
        if rc == libc::ERANGE && buf.len() < MAX_BUF_BYTES {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || found.is_null() || entry.pw_dir.is_null() {
            return None;
        }
        // SAFETY: On success `pw_dir` points to a NUL-terminated string inside `buf`.
        let dir = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
        return (!dir.is_empty())
            .then(|| PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes())));
    }
}

/// Creates `dir` (and parents) if missing and, on Unix, enforces mode `0o700`.
///
/// On Windows the default directory sits under the per-user `%LOCALAPPDATA%`,
/// whose ACL already restricts access to the user.
pub fn ensure_private_dir(dir: &Path) -> Result<(), EngineError> {
    fs::create_dir_all(dir).map_err(|e| EngineError::Ipc(format!("create runtime dir: {e}")))?;
    #[cfg(unix)]
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .map_err(|e| EngineError::Ipc(format!("chmod 0700 {}: {e}", dir.display())))?;
    Ok(())
}

/// Resolves the per-user runtime directory for `engine.lock` and `engine.sock`.
///
/// Order: `VOXID_RUNTIME_DIR`, then `$XDG_RUNTIME_DIR/voxid` on Linux,
/// `$TMPDIR/voxid-<euid>` on macOS/other Unix, or `%LOCALAPPDATA%\voxid\run`
/// on Windows (root ADR 0226 section 5).
#[must_use]
pub fn default_runtime_dir() -> PathBuf {
    if let Ok(explicit) = std::env::var("VOXID_RUNTIME_DIR")
        && !explicit.is_empty()
    {
        return PathBuf::from(explicit);
    }

    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map_or_else(
                || std::env::temp_dir().join("voxid").join("run"),
                |local| PathBuf::from(local).join("voxid").join("run"),
            )
    }

    #[cfg(not(windows))]
    {
        default_unix_runtime_dir()
    }
}

#[cfg(not(windows))]
fn default_unix_runtime_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("voxid");
    }

    let tmp = std::env::temp_dir();
    let uid = current_euid();
    tmp.join(format!("voxid-{uid}"))
}

/// Returns `<runtime_dir>/engine.lock`.
#[must_use]
pub fn lock_file_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(LOCK_FILENAME)
}

/// Returns `<runtime_dir>/engine.sock`.
#[must_use]
pub fn socket_file_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(SOCKET_FILENAME)
}

/// Returns `true` when another process currently holds `<runtime_dir>/engine.lock`
/// without creating or modifying the lock file (root ADR 0220).
#[must_use]
pub fn is_runtime_lock_held(runtime_dir: &Path) -> bool {
    let lock_path = lock_file_path(runtime_dir);
    let Ok(file) = OpenOptions::new().read(true).create(false).open(&lock_path) else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

/// Exclusive advisory lock ensuring at most one active `AudioEngineRuntime` per user.
#[derive(Debug)]
pub struct RuntimeLock {
    _file: File,
    lock_path: PathBuf,
}

impl RuntimeLock {
    /// Acquires `engine.lock` inside `runtime_dir` without blocking.
    ///
    /// Returns [`EngineError::AlreadyRunning`] if another instance holds the lock.
    pub fn acquire(runtime_dir: &Path) -> Result<Self, EngineError> {
        ensure_private_dir(runtime_dir)?;
        let lock_path = lock_file_path(runtime_dir);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| EngineError::Ipc(format!("open lock file: {e}")))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600));

        match file.try_lock() {
            Ok(()) => {
                let _ = file.set_len(0);
                let _ = writeln!(file, "{}", std::process::id());
                let _ = file.flush();
                Ok(Self {
                    _file: file,
                    lock_path,
                })
            }
            Err(TryLockError::WouldBlock) => Err(EngineError::AlreadyRunning),
            Err(TryLockError::Error(e)) => Err(EngineError::Ipc(format!("lock error: {e}"))),
        }
    }

    /// Returns the path of the held lock file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.lock_path
    }
}

impl Drop for RuntimeLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}
