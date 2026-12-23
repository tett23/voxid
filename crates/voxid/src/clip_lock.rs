//! Keeps decoded audio clips in physical memory (root ADR 0250).
//!
//! The audio thread reads clips directly, so a page that the OS moved out of physical memory makes
//! it wait. [`ClipLocks`] locks whole clips within a budget. Only the control thread uses it.

use std::ops::Range;
use std::sync::Arc;

use crate::engine::FaultedSourceKind;
use crate::mixer::StereoFrame;

type Frames = Arc<[StereoFrame]>;

/// Upper limit of the total size of the locked clips (512 MiB).
pub const CLIP_LOCK_BUDGET_BYTES: usize = 512 * 1024 * 1024;

/// Asks the OS to lock pages. Tests replace it with a recording implementation.
pub trait PageLocker: Send {
    fn page_size(&self) -> usize;
    /// `pages` is a non-empty address range aligned to page boundaries.
    fn lock(&mut self, pages: Range<usize>) -> std::io::Result<()>;
    fn unlock(&mut self, pages: Range<usize>) -> std::io::Result<()>;
}

/// A clip that may be locked. Candidates are passed in order of preference.
#[derive(Debug, Clone)]
pub struct ClipLockCandidate {
    /// `id` is unique only within its kind.
    pub kind: FaultedSourceKind,
    pub id: String,
    pub frames: Arc<[StereoFrame]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipUnlockedReason {
    OverBudget,
    /// Message of the error that the OS returned.
    LockFailed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlockedClip {
    pub kind: FaultedSourceKind,
    pub id: String,
    /// Total size of the pages that the clip touches.
    pub bytes: usize,
    pub reason: ClipUnlockedReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClipLockReport {
    /// Includes the clips that are no longer candidates but are still in use.
    pub locked_bytes: usize,
    pub unlocked: Vec<UnlockedClip>,
}

/// The clips that are locked now.
pub struct ClipLocks {
    locker: Box<dyn PageLocker>,
    budget_bytes: usize,
    /// Keeps each locked clip alive, so its memory is never freed while it is locked.
    held: Vec<Frames>,
}

impl ClipLocks {
    #[must_use]
    pub fn new(locker: Box<dyn PageLocker>, budget_bytes: usize) -> Self {
        Self {
            locker,
            budget_bytes,
            held: Vec::new(),
        }
    }

    /// Locks the candidates that fit in the budget as a whole, in order, and unlocks the others.
    ///
    /// A locked clip that is no longer a candidate stays locked, and uses the budget, while it has
    /// another owner.
    pub fn sync(&mut self, candidates: &[ClipLockCandidate]) -> ClipLockReport {
        self.release_unused();

        let clips = candidates.iter().fold(Vec::new(), |mut clips, candidate| {
            if !contains(&clips, &candidate.frames) {
                clips.push(Arc::clone(&candidate.frames));
            }
            clips
        });
        let leaving_bytes: usize = self
            .held
            .iter()
            .filter(|clip| !contains(&clips, clip))
            .map(|clip| self.locked_size(clip))
            .sum();
        let mut left = self.budget_bytes.saturating_sub(leaving_bytes);
        let (selected, over_budget): (Vec<Frames>, Vec<Frames>) =
            clips.into_iter().partition(|clip| {
                let bytes = self.locked_size(clip);
                let fits = bytes <= left;
                if fits {
                    left -= bytes;
                }
                fits
            });

        // Unlocking first keeps the total within the budget at every moment.
        self.unlock_where(|clip| contains(&over_budget, clip));
        let mut failed = Vec::new();
        for clip in selected {
            if !contains(&self.held, &clip)
                && let Err(err) = self.lock(&clip)
            {
                failed.push((clip, err.to_string()));
            }
        }

        let reason = |clip: &Frames| {
            failed
                .iter()
                .find(|(failed, _)| Arc::ptr_eq(failed, clip))
                .map_or(ClipUnlockedReason::OverBudget, |(_, message)| {
                    ClipUnlockedReason::LockFailed(message.clone())
                })
        };
        ClipLockReport {
            locked_bytes: self.held.iter().map(|clip| self.locked_size(clip)).sum(),
            unlocked: candidates
                .iter()
                .filter(|candidate| !contains(&self.held, &candidate.frames))
                .map(|candidate| UnlockedClip {
                    kind: candidate.kind,
                    id: candidate.id.clone(),
                    bytes: self.locked_size(&candidate.frames),
                    reason: reason(&candidate.frames),
                })
                .collect(),
        }
    }

    /// Unlocks and drops the clips that have no other owner.
    pub fn release_unused(&mut self) {
        // No other owner is left to clone the clip, so a count of one cannot grow again.
        self.unlock_where(|clip| Arc::strong_count(clip) == 1);
    }

    fn lock(&mut self, clip: &Frames) -> std::io::Result<()> {
        let pages = self.pages_without_other_clips(clip);
        if !pages.is_empty() {
            self.locker.lock(pages)?;
        }
        self.held.push(Arc::clone(clip));
        Ok(())
    }

    /// Clips leave one at a time, so a page that two of them share is unlocked with the last one.
    fn unlock_where(&mut self, leaves: impl Fn(&Frames) -> bool) {
        while let Some(idx) = self.held.iter().position(&leaves) {
            let clip = self.held.swap_remove(idx);
            let pages = self.pages_without_other_clips(&clip);
            if !pages.is_empty() {
                // The range was locked and is still allocated, so there is no error to recover from.
                let _ = self.locker.unlock(pages);
            }
        }
    }

    fn locked_size(&self, clip: &Frames) -> usize {
        touched_pages(clip, self.locker.page_size()).len()
    }

    /// Pages of `clip` that no held clip touches. Clips do not overlap, so only the first and the
    /// last page can be shared, and the rest stays one range.
    fn pages_without_other_clips(&self, clip: &Frames) -> Range<usize> {
        let page_size = self.locker.page_size();
        self.held
            .iter()
            .map(|other| touched_pages(other, page_size))
            .fold(touched_pages(clip, page_size), |own, other| {
                if own.is_empty() || other.end <= own.start || own.end <= other.start {
                    own
                } else if other.start <= own.start {
                    other.end.min(own.end)..own.end
                } else {
                    own.start..other.start
                }
            })
    }
}

impl Drop for ClipLocks {
    fn drop(&mut self) {
        self.unlock_where(|_| true);
    }
}

fn contains(clips: &[Frames], clip: &Frames) -> bool {
    clips.iter().any(|other| Arc::ptr_eq(other, clip))
}

/// Address range of the pages that `clip` touches.
fn touched_pages(clip: &Frames, page_size: usize) -> Range<usize> {
    if clip.is_empty() {
        return 0..0;
    }
    let bytes = clip.as_ptr_range();
    let start = bytes.start as usize / page_size * page_size;
    start..(bytes.end as usize).next_multiple_of(page_size)
}

/// Locks pages with `mlock(2)`.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, Default)]
pub struct MacOsPageLocker;

#[cfg(target_os = "macos")]
impl PageLocker for MacOsPageLocker {
    fn page_size(&self) -> usize {
        // SAFETY: `sysconf` has no preconditions.
        let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        usize::try_from(size).expect("the page size is positive")
    }

    fn lock(&mut self, pages: Range<usize>) -> std::io::Result<()> {
        // SAFETY: `mlock` does not access the memory; it rejects ranges that are not mapped.
        check(unsafe { libc::mlock(pages.start as *const libc::c_void, pages.len()) })
    }

    fn unlock(&mut self, pages: Range<usize>) -> std::io::Result<()> {
        // SAFETY: as for `mlock`.
        check(unsafe { libc::munlock(pages.start as *const libc::c_void, pages.len()) })
    }
}

#[cfg(target_os = "macos")]
fn check(result: libc::c_int) -> std::io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
