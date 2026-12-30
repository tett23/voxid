//! Single-instance runtime directory, advisory file lock (`engine.lock`),
//! and Unix domain socket path (`engine.sock`). The lock and the runtime
//! directory are shared by Unix and Windows (root ADR 0226 section 5).

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::EngineError;

#[cfg(feature = "ipc")]
mod daemon_phase;
#[cfg(feature = "ipc")]
pub use daemon_phase::{
    DaemonPhase, EnginePhase, EngineState, EngineStateFile, STARTUP_GRACE, daemon_phase,
    engine_state_path, settled_daemon_phase, starting_daemon_pid,
};
#[cfg(feature = "ipc")]
mod holder;
#[cfg(feature = "ipc")]
pub use holder::{LockHolder, end_daemon};
#[cfg(feature = "ipc")]
mod process;

/// Name of the executable of the process `pid`, if it runs and belongs to this user.
#[cfg(all(unix, feature = "ipc"))]
pub(crate) fn name_of_own_process(pid: u32) -> Option<String> {
    let facts = process::Process::open(pid).ok()?.facts().ok()?;
    (facts.is_own_user && process::is_running(pid, Some(facts.started))).then_some(facts.name)
}

const LOCK_FILENAME: &str = "engine.lock";
const SOCKET_FILENAME: &str = "engine.sock";
const PLAYER_LOCK_FILENAME: &str = "player.lock";
#[cfg(unix)]
const PLAYER_SOCKET_FILENAME: &str = "player.sock";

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
    platform_runtime_dir()
}

/// Runtime directory of a daemon that the OS service starts in the login session, or `None`
/// when it is unknown (root ADR 0242).
///
/// It ignores `VOXID_RUNTIME_DIR` and, on macOS, a replaced `TMPDIR`: a process with either of
/// them runs an engine of its own, not the one of the service.
#[must_use]
pub fn service_runtime_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;

        let mut buf = [0_u8; libc::PATH_MAX as usize];
        // SAFETY: `buf` is writable for the given length, and `confstr` NUL-terminates it.
        let len = unsafe {
            libc::confstr(
                libc::_CS_DARWIN_USER_TEMP_DIR,
                buf.as_mut_ptr().cast(),
                buf.len(),
            )
        };
        let tmp = buf.get(..len.checked_sub(1)?)?;
        Some(Path::new(std::ffi::OsStr::from_bytes(tmp)).join(format!("voxid-{}", current_euid())))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Some(platform_runtime_dir())
    }
}

fn platform_runtime_dir() -> PathBuf {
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

/// Returns `<runtime_dir>/player.lock` (root ADR 0262).
#[must_use]
pub fn player_lock_file_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(PLAYER_LOCK_FILENAME)
}

/// Returns `<runtime_dir>/player.sock` (root ADR 0262).
#[cfg(unix)]
#[must_use]
pub fn player_socket_file_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(PLAYER_SOCKET_FILENAME)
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
    is_lock_file_held(&lock_file_path(runtime_dir))
}

/// Whether another process holds the lock file at `lock_path`. Neither creates nor changes it.
#[must_use]
pub fn is_lock_file_held(lock_path: &Path) -> bool {
    let Ok(file) = OpenOptions::new().read(true).create(false).open(lock_path) else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

/// Whether `path` still names the open `file`.
fn is_file_at_path(file: &File, path: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    let identity = |file: &File| {
        use std::os::unix::fs::MetadataExt;
        file.metadata().map(|m| (m.dev(), m.ino()))
    };
    #[cfg(windows)]
    let identity = crate::win32::file_identity;

    match File::open(path) {
        Ok(current) => Ok(identity(file)? == identity(&current)?),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// Exclusive advisory lock ensuring at most one active `AudioEngineRuntime`, or one player, per
/// user.
#[derive(Debug)]
pub struct RuntimeLock {
    _file: File,
    lock_path: PathBuf,
}

/// How often [`RuntimeLock::acquire_or_wait`] tries a lock that another process holds.
const LOCK_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// How often [`RuntimeLock::acquire_or_wait`] looks at its stop flag between two tries.
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(100);

enum AcquireError {
    Held,
    Open(io::Error),
    Other(EngineError),
}

impl AcquireError {
    /// Whether the lock may become available. Windows reports `PermissionDenied` for a file
    /// whose deletion by the previous holder has not finished.
    fn is_transient(&self) -> bool {
        match self {
            Self::Held => true,
            Self::Open(err) => cfg!(windows) && err.kind() == io::ErrorKind::PermissionDenied,
            Self::Other(_) => false,
        }
    }
}

impl From<AcquireError> for EngineError {
    fn from(err: AcquireError) -> Self {
        match err {
            AcquireError::Held => Self::AlreadyRunning,
            AcquireError::Open(err) => Self::Ipc(format!("open lock file: {err}")),
            AcquireError::Other(err) => err,
        }
    }
}

impl RuntimeLock {
    /// Acquires `engine.lock` inside `runtime_dir` without blocking.
    ///
    /// Returns [`EngineError::AlreadyRunning`] if another instance holds the lock.
    pub fn acquire(runtime_dir: &Path) -> Result<Self, EngineError> {
        Ok(Self::try_acquire(&lock_file_path(runtime_dir), || {})?)
    }

    /// Same as [`Self::acquire`] for the lock of the player (root ADR 0262).
    pub fn acquire_player(runtime_dir: &Path) -> Result<Self, EngineError> {
        Ok(Self::try_acquire(
            &player_lock_file_path(runtime_dir),
            || {},
        )?)
    }

    /// Acquires `engine.lock` inside `runtime_dir`, waiting while another process holds it
    /// (root ADR 0242). `on_wait` runs once, when the wait begins.
    ///
    /// Returns `None` when `stop_flag` is set before the lock is acquired.
    pub fn acquire_or_wait(
        runtime_dir: &Path,
        stop_flag: &AtomicBool,
        on_wait: impl FnOnce(),
    ) -> Result<Option<Self>, EngineError> {
        Self::acquire_file_or_wait(&lock_file_path(runtime_dir), stop_flag, on_wait)
    }

    /// Same as [`Self::acquire_or_wait`] for the lock of the player (root ADR 0262).
    pub fn acquire_player_or_wait(
        runtime_dir: &Path,
        stop_flag: &AtomicBool,
        on_wait: impl FnOnce(),
    ) -> Result<Option<Self>, EngineError> {
        Self::acquire_file_or_wait(&player_lock_file_path(runtime_dir), stop_flag, on_wait)
    }

    fn acquire_file_or_wait(
        lock_path: &Path,
        stop_flag: &AtomicBool,
        on_wait: impl FnOnce(),
    ) -> Result<Option<Self>, EngineError> {
        let mut on_wait = Some(on_wait);
        loop {
            if stop_flag.load(Ordering::SeqCst) {
                return Ok(None);
            }
            match Self::try_acquire(lock_path, || {}) {
                Ok(lock) => return Ok(Some(lock)),
                Err(err) if err.is_transient() => {}
                Err(err) => return Err(err.into()),
            }
            if let Some(on_wait) = on_wait.take() {
                on_wait();
            }
            let next_try = Instant::now() + LOCK_POLL_INTERVAL;
            while Instant::now() < next_try && !stop_flag.load(Ordering::SeqCst) {
                std::thread::sleep(STOP_POLL_INTERVAL);
            }
        }
    }

    /// `before_lock` runs between opening and locking the file.
    fn try_acquire(lock_path: &Path, mut before_lock: impl FnMut()) -> Result<Self, AcquireError> {
        ensure_private_dir(lock_path.parent().unwrap_or(lock_path)).map_err(AcquireError::Other)?;
        loop {
            let mut file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(lock_path)
                .map_err(AcquireError::Open)?;
            #[cfg(unix)]
            let _ = fs::set_permissions(lock_path, fs::Permissions::from_mode(0o600));

            before_lock();
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Err(AcquireError::Held),
                Err(TryLockError::Error(e)) => {
                    return Err(AcquireError::Other(EngineError::Ipc(format!(
                        "lock error: {e}"
                    ))));
                }
            }
            // The holder deletes the file before it releases the lock, so this may be the lock of
            // a deleted file while another process locks a new one (root ADR 0242 I3).
            if !is_file_at_path(&file, lock_path).map_err(AcquireError::Open)? {
                continue;
            }
            let _ = file.set_len(0);
            let _ = writeln!(file, "{}", std::process::id());
            let _ = file.flush();
            return Ok(Self {
                _file: file,
                lock_path: lock_path.to_path_buf(),
            });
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::*;

    fn temp_runtime_dir(label: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("vx242-{label}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Runs `action` only the first time the returned hook is called.
    fn once(action: impl FnOnce()) -> impl FnMut() {
        let mut action = Some(action);
        move || {
            if let Some(action) = action.take() {
                action();
            }
        }
    }

    #[test]
    fn adr0242_i3_lock_file_deleted_before_locking_is_reopened() {
        let dir = temp_runtime_dir("deleted");
        let path = lock_file_path(&dir);
        let lock = RuntimeLock::try_acquire(&path, once(|| fs::remove_file(&path).unwrap()))
            .unwrap_or_else(|err| panic!("{}", EngineError::from(err)));
        assert!(path.exists(), "the held lock is the file at the path");
        assert!(matches!(
            RuntimeLock::acquire(&dir),
            Err(EngineError::AlreadyRunning)
        ));
        drop(lock);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0242_i3_lock_file_recreated_and_held_before_locking_is_already_running() {
        let dir = temp_runtime_dir("recreated");
        let path = lock_file_path(&dir);
        let mut other = None;
        let result = RuntimeLock::try_acquire(
            &path,
            once(|| {
                fs::remove_file(&path).unwrap();
                other = Some(RuntimeLock::acquire(&dir).unwrap());
            }),
        );
        assert!(
            matches!(result, Err(AcquireError::Held)),
            "two locks at once"
        );
        drop(result);
        assert!(is_runtime_lock_held(&dir), "the other lock is untouched");
        drop(other);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0242_i2_wait_ends_with_the_lock_or_the_stop_flag() {
        let dir = temp_runtime_dir("wait");
        let stop = AtomicBool::new(false);
        let held = RuntimeLock::acquire(&dir).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| {
                RuntimeLock::acquire_or_wait(&dir, &stop, || tx.send(()).unwrap()).unwrap()
            });
            rx.recv().unwrap();
            assert!(!waiting.is_finished());
            drop(held);
            let lock = waiting.join().unwrap().expect("the released lock");
            assert!(is_runtime_lock_held(&dir));

            let stopped = scope.spawn(|| {
                RuntimeLock::acquire_or_wait(&dir, &stop, || tx.send(()).unwrap()).unwrap()
            });
            rx.recv().unwrap();
            stop.store(true, Ordering::SeqCst);
            assert!(stopped.join().unwrap().is_none());
            drop(lock);
        });
        assert!(LOCK_POLL_INTERVAL + STOP_POLL_INTERVAL < Duration::from_secs(2));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0242_i5_service_runtime_dir_ignores_the_environment() {
        let dir = service_runtime_dir().unwrap();
        assert!(dir.is_absolute());
        assert_eq!(
            dir.file_name().unwrap().to_str().unwrap(),
            format!("voxid-{}", current_euid())
        );
        assert!(dir.starts_with("/var/folders"), "{}", dir.display());
    }
}
