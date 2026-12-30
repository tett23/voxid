//! Tests for root ADR 0250: decoded clips are locked in physical memory within a budget.
//!
//! A recording [`PageLocker`] stands in for the OS, so the tests hold on every platform and do not
//! depend on the memory state. Only the last test calls the real `mlock`.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use voxid::clip_lock::{
    CLIP_LOCK_BUDGET_BYTES, ClipLockCandidate, ClipLockReport, ClipLocks, ClipUnlockedReason,
    PageLocker,
};
use voxid::config::{
    AudioTrackConfig, BgmTransitionMode, InputDevice, InputSourceKind, MixerSend, OutputDevice,
    SeButtonConfig, SeQueueConfig, SendTap, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, EngineError, FaultedSourceKind, RuntimeMode,
};
use voxid::file_source::{AudioFileDecoder, AudioFormat, DecodedAudioClip};
use voxid::mixer::StereoFrame;

const PAGE: usize = 4096;
/// Every user-space address falls into the same page.
const ONE_PAGE_FOR_ALL: usize = 1 << 48;

type Frames = Arc<[StereoFrame]>;

#[derive(Default)]
struct Record {
    /// Successful locks and unlocks of each page.
    pages: BTreeMap<usize, (usize, usize)>,
    lock_calls: usize,
    unlock_calls: usize,
    peak_locked_pages: usize,
    fail: Failures,
}

#[derive(Default)]
enum Failures {
    #[default]
    Never,
    Always,
    /// The lock call with this number, counted from 1.
    Call(usize),
}

impl Record {
    fn locked_pages(&self) -> BTreeSet<usize> {
        self.pages
            .iter()
            .filter(|(_, (locks, unlocks))| locks != unlocks)
            .map(|(page, _)| *page)
            .collect()
    }

    fn calls(&self) -> (usize, usize) {
        (self.lock_calls, self.unlock_calls)
    }
}

#[derive(Clone)]
struct RecordingLocker {
    page_size: usize,
    record: Arc<Mutex<Record>>,
}

impl RecordingLocker {
    fn new(page_size: usize) -> Self {
        Self {
            page_size,
            record: Arc::default(),
        }
    }

    fn failing(page_size: usize, fail: Failures) -> Self {
        let locker = Self::new(page_size);
        locker.record().fail = fail;
        locker
    }

    fn record(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap()
    }

    fn locks(&self, budget_bytes: usize) -> ClipLocks {
        ClipLocks::new(Box::new(self.clone()), budget_bytes)
    }

    fn page_numbers(&self, pages: &Range<usize>) -> Range<usize> {
        assert!(pages.start < pages.end, "empty range {pages:?}");
        assert_eq!(pages.start % self.page_size, 0, "{pages:?}");
        assert_eq!(pages.end % self.page_size, 0, "{pages:?}");
        pages.start / self.page_size..pages.end / self.page_size
    }

    /// Asserts `I4` for the clips that must be locked now.
    fn assert_locked(&self, clips: &[&Frames]) {
        let expected: BTreeSet<usize> = clips
            .iter()
            .flat_map(|clip| touched(clip, self.page_size))
            .collect();
        let record = self.record();
        for (page, (locks, unlocks)) in &record.pages {
            assert_eq!(
                *locks,
                unlocks + usize::from(expected.contains(page)),
                "page {page}"
            );
        }
        assert_eq!(record.locked_pages(), expected);
    }
}

impl PageLocker for RecordingLocker {
    fn page_size(&self) -> usize {
        self.page_size
    }

    fn lock(&mut self, pages: Range<usize>) -> io::Result<()> {
        let numbers = self.page_numbers(&pages);
        let mut record = self.record();
        record.lock_calls += 1;
        let fails = match record.fail {
            Failures::Never => false,
            Failures::Always => true,
            Failures::Call(n) => record.lock_calls == n,
        };
        if fails {
            return Err(io::Error::other("no memory to lock"));
        }
        for page in numbers {
            record.pages.entry(page).or_default().0 += 1;
        }
        record.peak_locked_pages = record.peak_locked_pages.max(record.locked_pages().len());
        Ok(())
    }

    fn unlock(&mut self, pages: Range<usize>) -> io::Result<()> {
        let numbers = self.page_numbers(&pages);
        let mut record = self.record();
        record.unlock_calls += 1;
        for page in numbers {
            record.pages.entry(page).or_default().1 += 1;
        }
        Ok(())
    }
}

/// Numbers of the pages that `clip` touches.
fn touched(clip: &Frames, page_size: usize) -> Range<usize> {
    let bytes = clip.as_ptr_range();
    if clip.is_empty() {
        return 0..0;
    }
    bytes.start as usize / page_size..(bytes.end as usize - 1) / page_size + 1
}

fn size(clip: &Frames, page_size: usize) -> usize {
    touched(clip, page_size).len() * page_size
}

fn clip(frames: usize) -> Frames {
    vec![[0.25, -0.25]; frames].into()
}

fn clip_of_pages(pages: usize) -> Frames {
    clip(pages * PAGE / size_of::<StereoFrame>())
}

fn candidates(clips: &[&Frames]) -> Vec<ClipLockCandidate> {
    clips
        .iter()
        .enumerate()
        .map(|(idx, frames)| ClipLockCandidate {
            kind: FaultedSourceKind::BgmTrack,
            id: format!("clip-{idx}"),
            frames: Arc::clone(frames),
        })
        .collect()
}

fn unlocked_ids(report: &ClipLockReport) -> Vec<&str> {
    report.unlocked.iter().map(|u| u.id.as_str()).collect()
}

#[test]
fn adr0250_i2_no_candidate_locks_nothing() {
    let locker = RecordingLocker::new(PAGE);
    let report = locker.locks(PAGE).sync(&[]);
    assert_eq!(report, ClipLockReport::default());
    assert_eq!(locker.record().calls(), (0, 0));
}

#[test]
fn adr0250_i2_i4_empty_clip_counts_as_locked_without_a_call() {
    let locker = RecordingLocker::new(PAGE);
    let report = locker.locks(0).sync(&candidates(&[&clip(0)]));
    assert_eq!(report, ClipLockReport::default());
    assert_eq!(locker.record().calls(), (0, 0));
}

#[test]
fn adr0250_i2_i4_one_frame_locks_its_page() {
    let locker = RecordingLocker::new(PAGE);
    let mut locks = locker.locks(PAGE);
    let one = clip(1);
    let report = locks.sync(&candidates(&[&one]));
    assert_eq!(report.locked_bytes, PAGE);
    assert!(report.unlocked.is_empty());
    locker.assert_locked(&[&one]);
}

#[test]
fn adr0250_i1_i3_clips_that_fill_the_budget_exactly_are_all_locked() {
    let clips = [clip_of_pages(3), clip_of_pages(5), clip_of_pages(2)];
    let refs: Vec<&Frames> = clips.iter().collect();
    let total = clips.iter().map(|c| size(c, PAGE)).sum();
    let locker = RecordingLocker::new(PAGE);
    let mut locks = locker.locks(total);
    let report = locks.sync(&candidates(&refs));
    assert_eq!(report.locked_bytes, total);
    assert!(report.unlocked.is_empty());
    locker.assert_locked(&refs);
}

#[test]
fn adr0250_i1_i3_last_clip_one_page_over_the_budget_is_the_only_one_left_out() {
    let clips = [clip_of_pages(3), clip_of_pages(5), clip_of_pages(2)];
    let refs: Vec<&Frames> = clips.iter().collect();
    let total: usize = clips.iter().map(|c| size(c, PAGE)).sum();
    let locker = RecordingLocker::new(PAGE);
    let mut locks = locker.locks(total - PAGE);
    let report = locks.sync(&candidates(&refs));
    assert_eq!(unlocked_ids(&report), ["clip-2"]);
    assert_eq!(report.unlocked[0].reason, ClipUnlockedReason::OverBudget);
    assert_eq!(report.unlocked[0].bytes, size(&clips[2], PAGE));
    assert_eq!(report.locked_bytes, total - size(&clips[2], PAGE));
    locker.assert_locked(&refs[..2]);
}

#[test]
fn adr0250_i3_small_clip_after_a_large_one_that_does_not_fit_is_locked() {
    let (large, small) = (clip_of_pages(20), clip_of_pages(2));
    let locker = RecordingLocker::new(PAGE);
    let mut locks = locker.locks(8 * PAGE);
    let report = locks.sync(&candidates(&[&large, &small]));
    assert_eq!(unlocked_ids(&report), ["clip-0"]);
    locker.assert_locked(&[&small]);
}

#[test]
fn adr0250_i4_shared_page_stays_locked_until_its_last_clip_leaves() {
    let locker = RecordingLocker::new(ONE_PAGE_FOR_ALL);
    let mut locks = locker.locks(4 * ONE_PAGE_FOR_ALL);
    let (a, b, c) = (clip(4), clip(4), clip(4));
    locks.sync(&candidates(&[&a, &b, &c]));
    assert_eq!(locker.record().calls(), (1, 0));

    drop(a);
    locks.release_unused();
    assert_eq!(locker.record().calls(), (1, 0));
    locker.assert_locked(&[&b, &c]);

    // Both remaining clips leave at once; the page is unlocked once.
    drop((b, c));
    locks.release_unused();
    assert_eq!(locker.record().calls(), (1, 1));
    locker.assert_locked(&[]);
}

#[test]
fn adr0250_i1_i4_same_clip_twice_is_locked_and_counted_once() {
    let locker = RecordingLocker::new(PAGE);
    let shared = clip_of_pages(3);
    let mut locks = locker.locks(size(&shared, PAGE));
    let report = locks.sync(&candidates(&[&shared, &shared]));
    assert_eq!(report.locked_bytes, size(&shared, PAGE));
    assert!(report.unlocked.is_empty());
    assert_eq!(locker.record().calls(), (1, 0));

    // Both sources are named when their common clip does not fit.
    let report = locker.locks(PAGE).sync(&candidates(&[&shared, &shared]));
    assert_eq!(unlocked_ids(&report), ["clip-0", "clip-1"]);
}

#[test]
fn adr0250_i4_second_sync_with_the_same_candidates_makes_no_call() {
    let locker = RecordingLocker::new(PAGE);
    let mut locks = locker.locks(8 * PAGE);
    let (a, b) = (clip_of_pages(2), clip_of_pages(3));
    let first = locks.sync(&candidates(&[&a, &b]));
    let calls = locker.record().calls();
    assert_eq!(calls, (2, 0));
    assert_eq!(locks.sync(&candidates(&[&a, &b])), first);
    assert_eq!(locker.record().calls(), calls);
}

#[test]
fn adr0250_i2_failed_lock_is_reported_and_retried() {
    let locker = RecordingLocker::failing(PAGE, Failures::Call(2));
    let mut locks = locker.locks(CLIP_LOCK_BUDGET_BYTES);
    let (a, b, c) = (clip_of_pages(2), clip_of_pages(3), clip_of_pages(4));
    let report = locks.sync(&candidates(&[&a, &b, &c]));
    assert_eq!(unlocked_ids(&report), ["clip-1"]);
    assert_eq!(
        report.unlocked[0].reason,
        ClipUnlockedReason::LockFailed("no memory to lock".to_string())
    );
    assert_eq!(report.locked_bytes, size(&a, PAGE) + size(&c, PAGE));
    locker.assert_locked(&[&a, &c]);

    assert!(locks.sync(&candidates(&[&a, &b, &c])).unlocked.is_empty());
    locker.assert_locked(&[&a, &b, &c]);
}

#[test]
fn adr0250_i1_a_clip_gives_way_before_a_preferred_clip_is_locked() {
    let locker = RecordingLocker::new(PAGE);
    let (old, new) = (clip_of_pages(6), clip_of_pages(6));
    let budget = size(&old, PAGE).max(size(&new, PAGE));
    let mut locks = locker.locks(budget);
    locks.sync(&candidates(&[&old]));
    let report = locks.sync(&candidates(&[&new, &old]));
    assert_eq!(unlocked_ids(&report), ["clip-1"]);
    locker.assert_locked(&[&new]);
    assert!(locker.record().peak_locked_pages * PAGE <= budget);
}

#[test]
fn adr0250_i5_i6_clip_stays_locked_and_alive_until_its_last_reader_leaves() {
    let locker = RecordingLocker::new(PAGE);
    let clip = clip_of_pages(2);
    let weak = Arc::downgrade(&clip);
    let mut locks = locker.locks(size(&clip, PAGE));
    locks.sync(&candidates(&[&clip]));

    // No longer a candidate, but still read: it stays locked and uses the budget.
    let next = clip_of_pages(1);
    let report = locks.sync(&candidates(&[&next]));
    assert_eq!(report.locked_bytes, size(&clip, PAGE));
    assert_eq!(unlocked_ids(&report), ["clip-0"]);
    locks.release_unused();
    locker.assert_locked(&[&clip]);

    drop(clip);
    assert!(weak.upgrade().is_some(), "freed before unlock");
    assert_eq!(locker.record().unlock_calls, 0);
    locks.release_unused();
    assert_eq!(locker.record().unlock_calls, 1);
    assert!(weak.upgrade().is_none());

    assert!(locks.sync(&candidates(&[&next])).unlocked.is_empty());
    locker.assert_locked(&[&next]);
}

#[test]
fn adr0250_i4_dropping_the_locks_unlocks_every_page() {
    for page_size in [PAGE, ONE_PAGE_FOR_ALL] {
        let locker = RecordingLocker::new(page_size);
        let mut locks = locker.locks(8 * page_size);
        let (a, b) = (clip(4), clip(4));
        locks.sync(&candidates(&[&a, &b]));
        drop(locks);
        locker.assert_locked(&[]);
        assert!(locker.record().unlock_calls > 0);
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 16) % n as u64) as usize
    }
}

/// Clips come and go in random order while the audio thread keeps reading some of them.
#[test]
fn adr0250_i1_to_i6_hold_for_random_candidates() {
    for seed in 1..=60_u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let page_size = [16, 256, PAGE, ONE_PAGE_FOR_ALL][rng.below(4)];
        let budget = (1 + rng.below(40)) * page_size;
        let locker = RecordingLocker::new(page_size);
        let mut locks = locker.locks(budget);
        let mut cached: Vec<Frames> = Vec::new();
        let mut read: Vec<Frames> = Vec::new();
        let mut held: Vec<Frames> = Vec::new();

        for _ in 0..30 {
            match rng.below(4) {
                0 if !cached.is_empty() => {
                    let gone = cached.swap_remove(rng.below(cached.len()));
                    if rng.below(2) == 0 {
                        read.push(gone);
                    }
                }
                1 if !read.is_empty() => {
                    read.swap_remove(rng.below(read.len()));
                }
                _ => {
                    let new = clip(rng.below(700));
                    cached.insert(rng.below(cached.len() + 1), new);
                }
            }
            let is_in =
                |clips: &[Frames], clip: &Frames| clips.iter().any(|c| Arc::ptr_eq(c, clip));

            // First the model lets go of the clips that nothing else owns.
            held.retain(|c| is_in(&cached, c) || is_in(&read, c));
            locks.release_unused();
            locker.assert_locked(&held.iter().collect::<Vec<_>>());

            let report = locks.sync(&candidates(&cached.iter().collect::<Vec<_>>()));
            let orphans: Vec<Frames> = held
                .iter()
                .filter(|c| !is_in(&cached, c))
                .cloned()
                .collect();
            let mut left = budget - orphans.iter().map(|c| size(c, page_size)).sum::<usize>();
            held = orphans;
            for (idx, clip) in cached.iter().enumerate() {
                let bytes = size(clip, page_size);
                let refused = report
                    .unlocked
                    .iter()
                    .filter(|u| u.id == format!("clip-{idx}"))
                    .count();
                assert_eq!(refused, usize::from(bytes > left), "I2, I3 seed {seed}");
                if refused == 0 {
                    left -= bytes;
                    held.push(Arc::clone(clip));
                }
            }
            assert_eq!(report.locked_bytes, budget - left, "I1 seed {seed}");
            locker.assert_locked(&held.iter().collect::<Vec<_>>());
        }
        assert!(
            locker.record().peak_locked_pages * page_size <= budget,
            "I1"
        );
    }
}

// ---------------------------------------------------------------------------
// Runtime
// ---------------------------------------------------------------------------

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Assets(PathBuf);

impl Assets {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "v0250-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// Writes an asset that [`LengthDecoder`] decodes to `frames` frames.
    fn file(&self, name: &str, frames: usize) -> String {
        let path = self.0.join(name);
        fs::write(&path, frames.to_string()).unwrap();
        path.display().to_string()
    }
}

impl Drop for Assets {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Reads the number of frames from the file and fills them with a ramp.
struct LengthDecoder;

impl AudioFileDecoder for LengthDecoder {
    fn decode_stereo_48khz(&self, path: &Path) -> Result<DecodedAudioClip, EngineError> {
        let frames: usize = fs::read_to_string(path)
            .map_err(|e| EngineError::Ipc(e.to_string()))?
            .parse()
            .unwrap();
        Ok(DecodedAudioClip {
            sample_rate_hz: 48_000,
            frames: (0..frames)
                .map(|i| {
                    let x = 0.2 * (i as f32 + 1.0) / frames as f32;
                    [x, -x]
                })
                .collect(),
        })
    }

    fn decode_bytes(
        &self,
        _: &[u8],
        _: Option<AudioFormat>,
    ) -> Result<DecodedAudioClip, EngineError> {
        unreachable!()
    }
}

fn track(id: &str, path: String) -> AudioTrackConfig {
    AudioTrackConfig {
        playback_mode: Default::default(),
        id: id.to_string(),
        name: id.to_string(),
        path,
    }
}

fn deck_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    for (id, kind) in [
        ("bgm", InputSourceKind::BgmDeck),
        ("foley", InputSourceKind::FoleyLoops),
        ("se", InputSourceKind::SeQueue),
    ] {
        let mut input = InputDevice::new(id, id);
        input.source_kind = kind;
        cfg.inputs.push(input);
        cfg.sends.push(MixerSend {
            input_id: id.to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }
    cfg.se_queues.push(SeQueueConfig {
        id: "se".to_string(),
        name: "SE".to_string(),
        max_queue_len: 8,
    });
    cfg
}

fn add_pad(cfg: &mut VoxidConfig, id: &str, path: String) {
    cfg.se_buttons.push(SeButtonConfig {
        id: id.to_string(),
        label: id.to_string(),
        queue_id: "se".to_string(),
        asset_path: path,
        shortcut: None,
    });
}

fn runtime(cfg: VoxidConfig) -> AudioEngineRuntime {
    AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap()
}

/// Renders `blocks` blocks and returns the samples of the output bus.
fn render(rt: &mut AudioEngineRuntime, blocks: usize) -> Vec<StereoFrame> {
    const FRAMES: usize = 256;
    let silence = vec![[0.0; 2]; FRAMES];
    let inputs: Vec<&[StereoFrame]> = rt.config().inputs.iter().map(|_| &silence[..]).collect();
    let mut monitor = vec![[0.0; 2]; FRAMES];
    (0..blocks)
        .flat_map(|_| {
            let mut out = vec![[0.0; 2]; FRAMES];
            rt.process_block(&inputs, &mut [&mut out], &mut monitor, FRAMES);
            out
        })
        .collect()
}

#[test]
fn adr0250_runtime_prefers_se_then_foley_then_bgm_in_config_order() {
    let assets = Assets::new();
    let mut cfg = deck_config();
    cfg.bgm_deck.tracks = ["b1", "b0"]
        .map(|id| track(id, assets.file(id, 512)))
        .to_vec();
    cfg.foley_loops.tracks = ["f1", "f0"]
        .map(|id| track(id, assets.file(id, 512)))
        .to_vec();
    // Normalization sorts the pads by id; the tracks keep the order of the file.
    for id in ["s0", "s1"] {
        add_pad(&mut cfg, id, assets.file(id, 512));
    }
    let mut rt = runtime(cfg);
    rt.enable_clip_locks(RecordingLocker::new(PAGE).locks(0));
    assert!(rt.load_file_sources(&LengthDecoder).is_empty());

    let order: Vec<(FaultedSourceKind, &str)> = rt
        .clip_lock_report()
        .unwrap()
        .unlocked
        .iter()
        .map(|u| (u.kind, u.id.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            (FaultedSourceKind::SeButton, "s0"),
            (FaultedSourceKind::SeButton, "s1"),
            (FaultedSourceKind::FoleyTrack, "f1"),
            (FaultedSourceKind::FoleyTrack, "f0"),
            (FaultedSourceKind::BgmTrack, "b1"),
            (FaultedSourceKind::BgmTrack, "b0"),
        ]
    );
}

#[test]
fn adr0250_i5_i6_removed_track_stays_locked_until_the_audio_thread_returns_it() {
    let assets = Assets::new();
    let mut cfg = deck_config();
    add_pad(&mut cfg, "pad", assets.file("pad", 4096));
    let locker = RecordingLocker::new(PAGE);
    let mut rt = runtime(cfg.clone());
    rt.enable_clip_locks(locker.locks(CLIP_LOCK_BUDGET_BYTES));
    assert!(rt.load_file_sources(&LengthDecoder).is_empty());
    render(&mut rt, 1);
    let locked = rt.clip_lock_report().unwrap().locked_bytes;
    assert!(locked > 0);

    cfg.se_buttons.clear();
    rt.reload_config(cfg).unwrap();
    assert!(rt.load_file_sources(&LengthDecoder).is_empty());
    assert_eq!(rt.clip_lock_report().unwrap().locked_bytes, locked, "I6");
    assert_eq!(locker.record().unlock_calls, 0);

    // The audio thread clears the slot; the control thread takes the clip back.
    render(&mut rt, 1);
    assert_eq!(locker.record().unlock_calls, 0);
    assert_eq!(rt.drain_returned_clips(), 1);
    locker.assert_locked(&[]);
}

/// While the devices run, a removed track comes back inside the replaced list (root ADR 0252).
#[test]
fn adr0250_i5_i6_swapped_track_list_keeps_removed_clips_locked_until_returned() {
    let assets = Assets::new();
    let mut cfg = deck_config();
    cfg.bgm_deck.tracks = vec![
        track("b0", assets.file("b0", 4096)),
        track("b1", assets.file("b1", 8192)),
    ];
    let locker = RecordingLocker::new(PAGE);
    let mut rt = runtime(cfg.clone());
    rt.enable_clip_locks(locker.locks(CLIP_LOCK_BUDGET_BYTES));
    assert!(rt.load_file_sources(&LengthDecoder).is_empty());
    render(&mut rt, 1);
    let locked = rt.clip_lock_report().unwrap().locked_bytes;

    let graph = rt.take_graph().unwrap();
    cfg.bgm_deck.tracks.remove(0);
    rt.reload_config(cfg).unwrap();
    assert!(rt.load_file_sources(&LengthDecoder).is_empty());
    assert_eq!(rt.clip_lock_report().unwrap().locked_bytes, locked, "I6");
    assert_eq!(locker.record().unlock_calls, 0);

    rt.restore_graph(graph);
    render(&mut rt, 1);
    assert_eq!(locker.record().unlock_calls, 0);
    rt.drain_returned_clips();
    assert_eq!(locker.record().unlock_calls, 1);
    assert!(rt.load_file_sources(&LengthDecoder).is_empty());
    let left = rt.clip_lock_report().unwrap();
    assert!((1..locked).contains(&left.locked_bytes));
    assert!(left.unlocked.is_empty());
}

/// Plays a cross-fade, loop ends, and SE pads, and returns the load failures with the samples.
fn play_everything(assets: &Assets, locks: Option<ClipLocks>) -> (Vec<String>, Vec<StereoFrame>) {
    let mut cfg = deck_config();
    cfg.bgm_deck.tracks = vec![
        track("b0", assets.file("b0", 700)),
        track("b1", assets.file("b1", 900)),
        track("gone", assets.0.join("gone").display().to_string()),
    ];
    cfg.foley_loops.tracks = vec![track("f0", assets.file("f0", 333))];
    add_pad(&mut cfg, "s0", assets.file("s0", 600));
    let mut rt = runtime(cfg);
    if let Some(locks) = locks {
        rt.enable_clip_locks(locks);
    }
    let failures = rt
        .load_file_sources(&LengthDecoder)
        .into_iter()
        .map(|(id, err)| format!("{id}: {err}"))
        .collect();
    let fade_seconds = 0.05;
    let script = [
        EngineCommand::BgmPlay {
            track_idx: Some(0),
            mode: BgmTransitionMode::Fade,
            fade_seconds,
        },
        EngineCommand::FoleyLoopPlay {
            track_idx: 0,
            playing: true,
        },
        EngineCommand::SeEnqueue {
            queue_idx: 0,
            clip_idx: 0,
        },
        EngineCommand::BgmSwitch {
            track_idx: 1,
            mode: BgmTransitionMode::Fade,
            fade_seconds,
        },
        EngineCommand::BgmStop {
            mode: BgmTransitionMode::Fade,
            fade_seconds,
        },
    ];
    let samples = script
        .into_iter()
        .flat_map(|cmd| {
            rt.send_command(cmd).unwrap();
            render(&mut rt, 12)
        })
        .collect();
    (failures, samples)
}

#[test]
fn adr0250_i7_failing_locks_change_neither_failures_nor_samples() {
    let assets = Assets::new();
    let expected = play_everything(&assets, None);
    assert_eq!(expected.0.len(), 1, "{:?}", expected.0);
    assert!(expected.1.iter().any(|s| s[0].abs() > 0.01));

    for fail in [Failures::Always, Failures::Call(2), Failures::Never] {
        let locker = RecordingLocker::failing(PAGE, fail);
        let actual = play_everything(&assets, Some(locker.locks(CLIP_LOCK_BUDGET_BYTES)));
        assert!(locker.record().lock_calls > 0);
        assert_eq!(actual, expected);
    }
}

#[test]
fn adr0250_i8_process_block_never_calls_the_page_locker() {
    let assets = Assets::new();
    let mut cfg = deck_config();
    cfg.bgm_deck.tracks = vec![track("b0", assets.file("b0", 700))];
    let locker = RecordingLocker::new(PAGE);
    let mut rt = runtime(cfg);
    rt.enable_clip_locks(locker.locks(CLIP_LOCK_BUDGET_BYTES));
    rt.load_file_sources(&LengthDecoder);
    rt.send_command(EngineCommand::BgmPlay {
        track_idx: Some(0),
        mode: BgmTransitionMode::Instant,
        fade_seconds: 0.0,
    })
    .unwrap();
    // The replacement leaves the old clip to be returned during `process_block`.
    rt.load_file_sources_with_options(&LengthDecoder, true);
    let calls = locker.record().calls();
    assert!(calls.0 > 0);
    render(&mut rt, 8);
    assert_eq!(locker.record().calls(), calls);
}

#[test]
fn adr0250_i9_runtime_does_not_lock_by_default() {
    let assets = Assets::new();
    let mut cfg = deck_config();
    cfg.bgm_deck.tracks = vec![track("b0", assets.file("b0", 700))];
    let mut rt = runtime(cfg);
    rt.load_file_sources(&LengthDecoder);
    render(&mut rt, 2);
    // A page locker only exists inside `ClipLocks`, which the runtime does not make by itself.
    assert_eq!(rt.clip_lock_report(), None);
}

/// CI has no macOS job for this crate, so this runs on a developer's Mac.
#[cfg(target_os = "macos")]
#[test]
fn adr0250_macos_locks_and_unlocks_a_page() {
    use voxid::clip_lock::MacOsPageLocker;

    let mut locker = MacOsPageLocker;
    let page_size = locker.page_size();
    let clip = clip(page_size / size_of::<StereoFrame>());
    let pages = touched(&clip, page_size);
    let bytes = pages.start * page_size..pages.end * page_size;
    locker.lock(bytes.clone()).unwrap();
    locker.unlock(bytes).unwrap();

    let mut locks = ClipLocks::new(Box::new(MacOsPageLocker), CLIP_LOCK_BUDGET_BYTES);
    let report = locks.sync(&candidates(&[&clip]));
    assert_eq!(report.locked_bytes, size(&clip, page_size));
    assert!(report.unlocked.is_empty(), "{report:?}");
    drop(clip);
    locks.release_unused();
    assert_eq!(locks.sync(&[]).locked_bytes, 0);
}
