//! Single-instance runtime directory, advisory file lock (`engine.lock`),
//! and Unix domain socket path (`engine.sock`).

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::EngineError;

const LOCK_FILENAME: &str = "engine.lock";
const SOCKET_FILENAME: &str = "engine.sock";

/// Resolves the per-user runtime directory for `engine.lock` and `engine.sock`.
///
/// Order: `VOXID_RUNTIME_DIR`, then `$XDG_RUNTIME_DIR/voxid` on Linux or
/// `$TMPDIR/voxid-<uid>` on macOS/other Unix.
#[must_use]
pub fn default_runtime_dir() -> PathBuf {
    if let Ok(explicit) = std::env::var("VOXID_RUNTIME_DIR")
        && !explicit.is_empty()
    {
        return PathBuf::from(explicit);
    }

    #[cfg(target_os = "linux")]
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("voxid");
    }

    let tmp = std::env::temp_dir();
    let uid = fs::metadata(&tmp).map(|m| m.uid()).unwrap_or(0);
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
        fs::create_dir_all(runtime_dir)
            .map_err(|e| EngineError::Ipc(format!("create runtime dir: {e}")))?;
        let lock_path = lock_file_path(runtime_dir);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| EngineError::Ipc(format!("open lock file: {e}")))?;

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
