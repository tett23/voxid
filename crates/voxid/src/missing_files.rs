//! Search for registered audio files that were moved (docs/adr/0261-relink-moved-audio-files.md).
//!
//! The GUI calls this on a thread of its own. The daemon never does.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::asset_catalog::resolve_asset_dir;
use crate::config::VoxidConfig;
use crate::engine::FaultedSourceKind;

/// Candidates listed in [`MissingFileResult::Ambiguous`].
const LISTED_CANDIDATES: usize = 3;

/// Registered audio files that are gone, and where files of the same name are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MissingFilesReport {
    /// A limit or an unreadable folder left a part unsearched.
    pub incomplete: bool,
    pub items: Vec<MissingFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingFile {
    /// BGM track, foley track, or SE button.
    pub source_kind: FaultedSourceKind,
    pub source_id: String,
    pub old_path: String,
    pub result: MissingFileResult,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissingFileResult {
    /// The only file of this name, which nothing else is registered to.
    Found {
        path: String,
    },
    /// Files of this name exist, but which one belongs here is for the user to tell. `paths` has
    /// at most three of them.
    Ambiguous {
        total: usize,
        paths: Vec<String>,
    },
    NotFound,
}

/// How far [`MissingFileSearch::run`] goes. Provisional values, not measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchLimits {
    /// Levels of folders below each place.
    pub depth: usize,
    /// Files and folders of all places together.
    pub entries: usize,
    pub time: Duration,
}

impl Default for SearchLimits {
    fn default() -> Self {
        Self {
            depth: 8,
            entries: 50_000,
            time: Duration::from_secs(10),
        }
    }
}

/// What to search for, and where.
#[derive(Debug, Clone, Default)]
pub struct MissingFileSearch {
    pub config: VoxidConfig,
    /// Directory that relative asset directories start from.
    pub base_dir: Option<PathBuf>,
    /// Neither the home directory nor one above it is searched as a former folder, except for the
    /// files directly in it.
    pub home_dir: Option<PathBuf>,
    /// Folders that are only searched when the search starts in them, see
    /// [`macos_guarded_dirs`].
    pub guarded_dirs: Vec<PathBuf>,
    pub limits: SearchLimits,
}

/// Folders for which macOS asks the user, or which lead to such folders. A search that comes
/// from outside must not bring up that question.
#[must_use]
pub fn macos_guarded_dirs(home_dir: Option<&Path>) -> Vec<PathBuf> {
    let in_home = ["Desktop", "Documents", "Downloads", "Library", "Pictures"];
    let in_home = home_dir.into_iter().flat_map(|home| {
        let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
        in_home.map(|name| home.join(name))
    });
    // The disk with the home directories is also mounted below `/System/Volumes`.
    let volumes = ["/Volumes", "/System/Volumes"].map(PathBuf::from);
    in_home.chain(volumes).collect()
}

impl MissingFilesReport {
    /// Splits off the found files that `config` cannot take any more: the old file is back, the
    /// found one is gone, or another track or pad uses it. Reads the file system.
    #[must_use]
    pub fn outdated(&self, config: &VoxidConfig) -> Vec<MissingFile> {
        let found = self.items.iter().filter(|item| {
            let MissingFileResult::Found { path } = &item.result else {
                return false;
            };
            let is_file = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file());
            let is_missing = matches!(Path::new(&item.old_path).try_exists(), Ok(false));
            let real = Path::new(path).canonicalize().ok();
            let is_used = sources(config).any(|source| {
                source.path == path
                    || (Path::new(source.path).is_absolute()
                        && real.is_some()
                        && Path::new(source.path).canonicalize().ok() == real)
            });
            !is_file || !is_missing || is_used
        });
        found.cloned().collect()
    }
}

impl MissingFileSearch {
    /// Reads folders and changes nothing. Ends early, with a report to throw away, once
    /// `is_cancelled` is set.
    #[must_use]
    pub fn run(&self, is_cancelled: &AtomicBool) -> MissingFilesReport {
        let mut missing = Vec::new();
        let mut present = HashSet::new();
        for source in sources(&self.config) {
            let path = Path::new(source.path);
            if !path.is_absolute() {
                continue;
            }
            match path.try_exists() {
                Ok(false) => missing.push(source),
                Ok(true) => {
                    present.extend(path.canonicalize());
                }
                Err(_) => {}
            }
        }
        if missing.is_empty() {
            return MissingFilesReport::default();
        }

        let mut walk = Walk {
            limits: self.limits,
            deadline: Instant::now() + self.limits.time,
            is_cancelled,
            guarded_dirs: &self.guarded_dirs,
            entries: 0,
            incomplete: false,
            candidates: missing
                .iter()
                .filter_map(|source| Some((file_name(source.path)?, Vec::new())))
                .collect(),
        };
        let places = self.places(&missing, &mut walk.incomplete);
        walk.run(places);

        let items = missing
            .iter()
            .map(|source| {
                let name = file_name(source.path);
                let candidates = name
                    .as_ref()
                    .and_then(|name| walk.candidates.get(name))
                    .map_or(&[][..], Vec::as_slice);
                let is_contested = missing.iter().any(|other| {
                    other.path != source.path && name.is_some() && file_name(other.path) == name
                });
                MissingFile {
                    source_kind: source.kind,
                    source_id: source.id.to_string(),
                    old_path: source.path.to_string(),
                    result: judge(candidates, is_contested, &present),
                }
            })
            .collect();
        MissingFilesReport {
            incomplete: walk.incomplete,
            items,
        }
    }

    /// Folders to start from.
    fn places(&self, missing: &[Source<'_>], incomplete: &mut bool) -> Vec<(PathBuf, Levels)> {
        let dirs = &self.config.assets.asset_dirs;
        let base_dir = self.base_dir.as_deref();
        let mut places: Vec<_> = [&dirs.bgm, &dirs.sfx, &dirs.recorded]
            .into_iter()
            .flatten()
            .filter_map(|dir| resolve_asset_dir(base_dir, dir))
            .filter_map(|dir| std::path::absolute(dir).ok())
            .map(|dir| (dir, Some(self.limits.depth)))
            .collect();
        let home = self
            .home_dir
            .as_ref()
            .and_then(|home| home.canonicalize().ok());
        for source in missing {
            let Some(folder) = Path::new(source.path).parent() else {
                continue;
            };
            // Only an asset directory may itself be a link.
            if folder.is_symlink() {
                *incomplete = true;
                continue;
            }
            let Ok(real) = folder.canonicalize() else {
                continue;
            };
            let is_broad = real.parent().is_none()
                || home.as_ref().is_some_and(|home| home.starts_with(&real));
            let levels = (!is_broad).then_some(self.limits.depth);
            places.push((folder.to_path_buf(), levels));
        }
        places
    }
}

/// Levels of folders to enter below a folder. With `None`, only its own files are wanted, and the
/// folders in it are left out on purpose instead of by the limit.
type Levels = Option<usize>;

#[derive(Clone, Copy)]
struct Source<'a> {
    kind: FaultedSourceKind,
    id: &'a str,
    path: &'a str,
}

fn sources(config: &VoxidConfig) -> impl Iterator<Item = Source<'_>> {
    let decks = [
        (FaultedSourceKind::BgmTrack, &config.bgm_deck.tracks),
        (FaultedSourceKind::FoleyTrack, &config.foley_loops.tracks),
    ];
    let tracks = decks.into_iter().flat_map(|(kind, tracks)| {
        tracks.iter().map(move |track| Source {
            kind,
            id: &track.id,
            path: &track.path,
        })
    });
    tracks.chain(config.se_buttons.iter().map(|button| Source {
        kind: FaultedSourceKind::SeButton,
        id: &button.id,
        path: &button.asset_path,
    }))
}

/// Name with its extension in NFC, because a folder lists names in the form in which they were
/// written.
fn file_name(path: &str) -> Option<String> {
    normalized(Path::new(path).file_name()?)
}

fn normalized(name: &OsStr) -> Option<String> {
    let nfc = icu_normalizer::ComposingNormalizerBorrowed::new_nfc();
    Some(nfc.normalize(name.to_str()?).into_owned())
}

struct Candidate {
    path: String,
    real: PathBuf,
}

fn judge(
    candidates: &[Candidate],
    is_contested: bool,
    present: &HashSet<PathBuf>,
) -> MissingFileResult {
    match candidates {
        [] => MissingFileResult::NotFound,
        [only] if !is_contested && !present.contains(&only.real) => MissingFileResult::Found {
            path: only.path.clone(),
        },
        _ => {
            let mut paths: Vec<_> = candidates.iter().map(|c| c.path.clone()).collect();
            paths.sort();
            paths.truncate(LISTED_CANDIDATES);
            MissingFileResult::Ambiguous {
                total: candidates.len(),
                paths,
            }
        }
    }
}

struct Walk<'a> {
    limits: SearchLimits,
    deadline: Instant,
    is_cancelled: &'a AtomicBool,
    guarded_dirs: &'a [PathBuf],
    entries: usize,
    incomplete: bool,
    /// By normalized name.
    candidates: HashMap<String, Vec<Candidate>>,
}

impl Walk<'_> {
    /// Visits the folders nearest to their place first.
    fn run(&mut self, places: Vec<(PathBuf, Levels)>) {
        let mut queue: VecDeque<_> = places.into();
        // Places can overlap.
        let mut seen: HashMap<PathBuf, Levels> = HashMap::new();
        while let Some((folder, levels)) = queue.pop_front() {
            let real = match folder.canonicalize() {
                Ok(real) => real,
                // Asset directories need not exist.
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    self.incomplete = true;
                    continue;
                }
            };
            if seen.get(&real).is_some_and(|before| *before >= levels) {
                continue;
            }
            seen.insert(real.clone(), levels);
            let Ok(entries) = std::fs::read_dir(&folder) else {
                self.incomplete = true;
                continue;
            };
            for entry in entries {
                if self.entries >= self.limits.entries
                    || Instant::now() >= self.deadline
                    || self.is_cancelled.load(Ordering::Relaxed)
                {
                    self.incomplete = true;
                    return;
                }
                self.entries += 1;
                let Ok((entry, kind)) = entry.and_then(|entry| {
                    let kind = entry.file_type()?;
                    Ok((entry, kind))
                }) else {
                    self.incomplete = true;
                    continue;
                };
                let name = entry.file_name();
                if name.as_encoded_bytes().starts_with(b".") {
                    continue;
                }
                if kind.is_file() {
                    self.take_file(&entry.path(), &name);
                } else if kind.is_dir() {
                    match levels {
                        Some(_) if self.guarded_dirs.contains(&real.join(&name)) => {
                            self.incomplete = true;
                        }
                        Some(0) => self.incomplete = true,
                        Some(levels) => queue.push_back((entry.path(), Some(levels - 1))),
                        None => {}
                    }
                }
            }
        }
    }

    fn take_file(&mut self, path: &Path, name: &OsStr) {
        if !crate::file_source::is_supported_audio_path(path) {
            return;
        }
        let Some(found) = normalized(name).and_then(|name| self.candidates.get_mut(&name)) else {
            return;
        };
        let (Some(path), Ok(real)) = (path.to_str(), path.canonicalize()) else {
            return;
        };
        if found.iter().all(|candidate| candidate.real != real) {
            found.push(Candidate {
                path: path.to_string(),
                real,
            });
        }
    }
}
