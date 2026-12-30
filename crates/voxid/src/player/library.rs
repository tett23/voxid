//! Reads the audio files of the player on a thread of its own (root ADR 0262). A file is read again
//! only when its size or time changed (ADR 0210).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

use crate::clip_lock::{ClipLockCandidate, ClipLockReport, ClipLocks};
use crate::engine::EngineError;
use crate::file_source::{AudioFileDecoder, DecodedAudioClip};

/// Identifies the content of a file without reading it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileKey {
    path: PathBuf,
    size: u64,
    modified: std::time::SystemTime,
}

impl FileKey {
    fn of(path: &Path) -> Option<Self> {
        let path = std::fs::canonicalize(path).ok()?;
        let metadata = std::fs::metadata(&path).ok()?;
        Some(Self {
            path,
            size: metadata.len(),
            modified: metadata.modified().ok()?,
        })
    }
}

enum Job {
    Read {
        path: String,
        known: Option<FileKey>,
    },
    Lock(Vec<ClipLockCandidate>),
}

enum Done {
    Unchanged {
        path: String,
    },
    Read {
        path: String,
        result: Result<(Option<FileKey>, DecodedAudioClip), String>,
    },
    Locked(ClipLockReport),
}

#[derive(Default)]
struct Entry {
    clip: Option<(Option<FileKey>, DecodedAudioClip)>,
    error: Option<String>,
    is_reading: bool,
}

/// State of one file.
#[derive(Debug, Clone, PartialEq)]
pub enum FileState {
    Loading,
    Ready(DecodedAudioClip),
    Failed(String),
}

pub struct Library {
    jobs: Sender<Job>,
    done: Receiver<Done>,
    wanted: Arc<Mutex<BTreeSet<String>>>,
    files: BTreeMap<String, Entry>,
    lock_report: ClipLockReport,
}

impl Library {
    /// `locks` holds clips in physical memory where the system allows it (root ADR 0250).
    pub fn spawn(
        decoder: Arc<dyn AudioFileDecoder>,
        mut locks: Option<ClipLocks>,
    ) -> Result<Self, EngineError> {
        let (jobs, job_rx) = channel::<Job>();
        let (done_tx, done) = channel();
        let wanted = Arc::new(Mutex::new(BTreeSet::<String>::new()));
        let still_wanted = Arc::clone(&wanted);
        std::thread::Builder::new()
            .name("voxid-player-files".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let done = match job {
                        Job::Read { path, known } => {
                            let is_wanted = still_wanted
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .contains(&path);
                            // Taken before the read, so that a change during it is noticed later.
                            let key = FileKey::of(Path::new(&path));
                            if !is_wanted || (known.is_some() && known == key) {
                                Done::Unchanged { path }
                            } else {
                                let clip = decoder.decode_stereo_48khz(Path::new(&path));
                                Done::Read {
                                    path,
                                    result: clip.map(|clip| (key, clip)).map_err(|err| match err {
                                        EngineError::InvalidConfig(message) => message,
                                        other => other.to_string(),
                                    }),
                                }
                            }
                        }
                        Job::Lock(candidates) => match &mut locks {
                            Some(locks) => Done::Locked(locks.sync(&candidates)),
                            None => continue,
                        },
                    };
                    if done_tx.send(done).is_err() {
                        return;
                    }
                }
            })
            .map_err(|err| EngineError::Ipc(format!("start the file reader: {err}")))?;
        Ok(Self {
            jobs,
            done,
            wanted,
            files: BTreeMap::new(),
            lock_report: ClipLockReport::default(),
        })
    }

    /// Reads `paths` in this order where needed, and forgets every other file.
    pub fn want<'a>(&mut self, paths: impl Iterator<Item = &'a str>) {
        let mut seen = BTreeSet::new();
        let paths: Vec<&str> = paths.filter(|path| seen.insert(*path)).collect();
        *self.wanted.lock().unwrap_or_else(PoisonError::into_inner) =
            paths.iter().map(|path| (*path).to_string()).collect();
        self.files.retain(|path, _| seen.contains(path.as_str()));
        for path in paths {
            let entry = self.files.entry(path.to_string()).or_default();
            if entry.is_reading {
                continue;
            }
            entry.is_reading = true;
            let _ = self.jobs.send(Job::Read {
                path: path.to_string(),
                known: entry.clip.as_ref().and_then(|(key, _)| key.clone()),
            });
        }
    }

    /// Takes the results of the thread. Returns whether the state of a file changed.
    pub fn poll(&mut self) -> bool {
        let mut is_changed = false;
        while let Ok(done) = self.done.try_recv() {
            let (path, result) = match done {
                Done::Locked(report) => {
                    self.lock_report = report;
                    continue;
                }
                Done::Unchanged { path } => (path, None),
                Done::Read { path, result } => (path, Some(result)),
            };
            let Some(entry) = self.files.get_mut(&path) else {
                continue;
            };
            entry.is_reading = false;
            match result {
                Some(Ok(clip)) => {
                    entry.clip = Some(clip);
                    entry.error = None;
                }
                Some(Err(error)) => {
                    entry.clip = None;
                    entry.error = Some(error);
                }
                // It was dropped and wanted again while the thread looked.
                None if entry.clip.is_none() => {
                    entry.is_reading = true;
                    let _ = self.jobs.send(Job::Read { path, known: None });
                    continue;
                }
                None => {}
            }
            is_changed = true;
        }
        is_changed
    }

    /// A file that is only checked for changes counts as ready.
    #[must_use]
    pub fn state(&self, path: &str) -> FileState {
        match self.files.get(path) {
            Some(Entry {
                clip: Some((_, clip)),
                ..
            }) => FileState::Ready(clip.clone()),
            Some(Entry {
                error: Some(error), ..
            }) => FileState::Failed(error.clone()),
            _ => FileState::Loading,
        }
    }

    /// Holds the clips in physical memory, the first ones first.
    pub fn lock(&self, candidates: Vec<ClipLockCandidate>) {
        let _ = self.jobs.send(Job::Lock(candidates));
    }

    #[must_use]
    pub const fn lock_report(&self) -> &ClipLockReport {
        &self.lock_report
    }
}
