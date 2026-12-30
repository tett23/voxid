//! root ADR 0261: registered audio files that were moved are found by their name.

#![cfg(not(target_family = "wasm"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use voxid::config::{AudioTrackConfig, SeButtonConfig};
use voxid::engine::FaultedSourceKind;
use voxid::missing_files::{
    MissingFile, MissingFileResult, MissingFileSearch, MissingFilesReport, SearchLimits,
    macos_guarded_dirs,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Directory whose files hold their own path, and a search that is limited to it.
struct Library {
    root: PathBuf,
    search: MissingFileSearch,
}

impl Library {
    /// `music` is the only asset directory.
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("voxid-0261-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("music")).unwrap();
        let root = root.canonicalize().unwrap();
        let mut search = MissingFileSearch {
            base_dir: Some(root.clone()),
            ..MissingFileSearch::default()
        };
        let dirs = &mut search.config.assets.asset_dirs;
        dirs.bgm = vec!["music".to_string()];
        dirs.sfx.clear();
        dirs.recorded.clear();
        Self { root, search }
    }

    fn path(&self, relative: &str) -> String {
        let mut path = self.root.clone();
        path.extend(relative.split('/'));
        path.to_str().unwrap().to_string()
    }

    fn file(&mut self, relative: &str) -> &mut Self {
        let path = PathBuf::from(self.path(relative));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, relative).unwrap();
        self
    }

    /// Registers a BGM track with `path` as it is.
    fn track(&mut self, id: &str, path: impl Into<String>) -> &mut Self {
        self.search.config.bgm_deck.tracks.push(AudioTrackConfig {
            id: id.to_string(),
            name: id.to_string(),
            path: path.into(),
            playback_mode: Default::default(),
        });
        self
    }

    /// Registers a BGM track with a file below the root.
    fn bgm(&mut self, id: &str, relative: &str) -> &mut Self {
        let path = self.path(relative);
        self.track(id, path)
    }

    fn run(&self) -> MissingFilesReport {
        self.search.run(&AtomicBool::new(false))
    }

    fn results(&self) -> Vec<(String, MissingFileResult)> {
        let report = self.run();
        assert!(!report.incomplete, "{report:?}");
        let items = report.items.into_iter();
        items.map(|item| (item.source_id, item.result)).collect()
    }

    fn found(&self, id: &str, relative: &str) -> (String, MissingFileResult) {
        let path = self.path(relative);
        (id.to_string(), MissingFileResult::Found { path })
    }

    fn ambiguous(&self, id: &str, relative: &[&str]) -> (String, MissingFileResult) {
        let paths = relative.iter().map(|path| self.path(path)).collect();
        let total = relative.len();
        (
            id.to_string(),
            MissingFileResult::Ambiguous { total, paths },
        )
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn not_found(id: &str) -> (String, MissingFileResult) {
    (id.to_string(), MissingFileResult::NotFound)
}

#[test]
fn adr0261_i2_moved_files_are_found_by_name() {
    let mut library = Library::new();
    library
        .file("music/bgm/one.mp3")
        .file("music/bgm/two.mp3")
        .file("music/bgm/pad.wav")
        .file("music/bgm/loop.mp3")
        .bgm("1", "music/one.mp3")
        .bgm("2", "music/two.mp3")
        .bgm("3", "music/loop.wav");
    let old_path = library.path("music/pad.wav");
    library.search.config.se_buttons.push(SeButtonConfig {
        id: "pad".to_string(),
        label: "Pad".to_string(),
        queue_id: "queue".to_string(),
        asset_path: old_path.clone(),
        shortcut: None,
    });
    assert_eq!(
        library.results(),
        [
            library.found("1", "music/bgm/one.mp3"),
            library.found("2", "music/bgm/two.mp3"),
            // Its extension differs.
            not_found("3"),
            library.found("pad", "music/bgm/pad.wav"),
        ]
    );
    assert_eq!(
        library.run().items.pop().unwrap(),
        MissingFile {
            source_kind: FaultedSourceKind::SeButton,
            source_id: "pad".to_string(),
            old_path,
            result: library.found("", "music/bgm/pad.wav").1,
        }
    );
}

#[test]
fn adr0261_i2_former_folder_is_searched_too() {
    let mut library = Library::new();
    library
        .file("elsewhere/new/one.mp3")
        .file("other/two.mp3")
        .bgm("1", "elsewhere/one.mp3")
        // This folder is gone.
        .bgm("2", "gone/two.mp3");
    assert_eq!(
        library.results(),
        [library.found("1", "elsewhere/new/one.mp3"), not_found("2")]
    );
}

#[test]
fn adr0261_i2_former_folder_that_is_home_or_above_is_not_entered() {
    let mut library = Library::new();
    library
        .file("home/me/new/one.mp3")
        .file("home/me/music/new/two.mp3")
        .bgm("1", "home/me/one.mp3")
        .bgm("2", "home/me/music/two.mp3")
        .bgm("3", "home/one.mp3");
    library.search.home_dir = Some(library.root.join("home/me"));
    assert_eq!(
        library.results(),
        [
            not_found("1"),
            library.found("2", "home/me/music/new/two.mp3"),
            not_found("3")
        ]
    );
}

#[test]
fn adr0261_i2_no_guess_between_files_or_tracks() {
    let mut library = Library::new();
    library
        .file("music/a/twice.wav")
        .file("music/b/twice.wav")
        .file("music/c/loop.wav")
        .file("music/d/used.wav")
        .file("music/e/same.wav")
        .bgm("twice", "music/twice.wav")
        .bgm("loop a", "music/a/loop.wav")
        .bgm("loop b", "music/b/loop.wav")
        .bgm("moved", "music/used.wav")
        .bgm("another track", "music/d/used.wav")
        .bgm("same 1", "music/same.wav")
        .bgm("same 2", "music/same.wav");
    assert_eq!(
        library.results(),
        [
            library.ambiguous("twice", &["music/a/twice.wav", "music/b/twice.wav"]),
            library.ambiguous("loop a", &["music/c/loop.wav"]),
            library.ambiguous("loop b", &["music/c/loop.wav"]),
            library.ambiguous("moved", &["music/d/used.wav"]),
            library.found("same 1", "music/e/same.wav"),
            library.found("same 2", "music/e/same.wav"),
        ]
    );

    library.file("music/f/twice.wav").file("music/g/twice.wav");
    let MissingFileResult::Ambiguous { total, paths } = library.run().items.remove(0).result else {
        panic!("one of four was chosen");
    };
    assert_eq!((total, paths.len()), (4, 3));
}

#[test]
fn adr0261_i2_name_is_compared_in_nfc_and_kept_as_it_is() {
    let mut library = Library::new();
    // "が" as one character, and as "か" with a combining mark.
    library
        .file("music/new/\u{304b}\u{3099}.wav")
        .file("music/new/Loop.wav")
        .bgm("ga", "music/\u{304c}.wav")
        .bgm("case", "music/loop.wav");
    assert_eq!(
        library.results()[0],
        library.found("ga", "music/new/\u{304b}\u{3099}.wav")
    );
    assert_eq!(library.results()[1], not_found("case"));
}

#[test]
fn adr0261_i2_hidden_and_unsupported_files_do_not_count() {
    let mut library = Library::new();
    library
        .file("music/.trash/one.wav")
        .file("music/new/one.txt")
        .bgm("1", "music/one.wav")
        .bgm("2", "music/one.txt");
    fs::create_dir_all(library.path("music/folder/one.wav")).unwrap();
    assert_eq!(library.results(), [not_found("1"), not_found("2")]);
}

#[test]
fn adr0261_i3_only_missing_files_are_listed() {
    let mut library = Library::new();
    // An asset directory that is a file would make a search incomplete.
    library.search.config.assets.asset_dirs.sfx = vec!["music/broken.wav".to_string()];
    library
        .file("music/broken.wav")
        .file("music/new/relative.wav")
        .bgm("1", "music/broken.wav")
        .track("2", "relative.wav");
    assert_eq!(library.run(), MissingFilesReport::default());
}

#[test]
fn adr0261_i4_entries_are_limited() {
    let mut library = Library::new();
    library.file("music/new/one.wav").bgm("1", "gone/one.wav");
    // `new` and the file in it.
    library.search.limits.entries = 2;
    assert_eq!(library.results(), [library.found("1", "music/new/one.wav")]);
    library.search.limits.entries = 1;
    let report = library.run();
    assert!(report.incomplete);
    assert_eq!(report.items[0].result, MissingFileResult::NotFound);
}

#[test]
fn adr0261_i4_depth_and_time_are_limited() {
    let mut library = Library::new();
    library.file("music/a/b/one.wav").bgm("1", "gone/one.wav");
    library.search.limits.depth = 2;
    assert_eq!(library.results(), [library.found("1", "music/a/b/one.wav")]);
    library.search.limits.depth = 1;
    let report = library.run();
    assert!(report.incomplete);
    assert_eq!(report.items[0].result, MissingFileResult::NotFound);

    library.search.limits = SearchLimits {
        time: Duration::ZERO,
        ..SearchLimits::default()
    };
    assert!(library.run().incomplete);
}

#[test]
fn adr0261_cancelled_search_reads_no_further() {
    let mut library = Library::new();
    library.file("music/new/one.wav").bgm("1", "gone/one.wav");
    let report = library.search.run(&AtomicBool::new(true));
    assert!(report.incomplete);
    assert_eq!(report.items[0].result, MissingFileResult::NotFound);
}

#[cfg(unix)]
#[test]
fn adr0261_i4_links_and_unreadable_folders_end() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let mut library = Library::new();
    library
        .file("disk/new/one.wav")
        .file("far/two.wav")
        .bgm("1", "gone/one.wav")
        .bgm("2", "gone/two.wav");
    // The asset directory itself may be a link. It is the same as `disk`.
    symlink(library.root.join("disk"), library.root.join("link")).unwrap();
    symlink(library.root.join("disk"), library.root.join("disk/loop")).unwrap();
    symlink(library.root.join("far"), library.root.join("disk/far")).unwrap();
    library.search.config.assets.asset_dirs.bgm = vec!["link".to_string(), "disk".to_string()];
    assert_eq!(
        library.results(),
        [library.found("1", "link/new/one.wav"), not_found("2")]
    );

    let locked = library.root.join("disk/locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    // Root can read it.
    let is_readable = fs::read_dir(&locked).is_ok();
    let report = library.run();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(report.incomplete, !is_readable);
    assert_eq!(report.items.len(), 2);
}

#[cfg(unix)]
#[test]
fn adr0261_i4_former_folder_that_is_a_link_is_reported_as_left_out() {
    let mut library = Library::new();
    library
        .file("disk/new/one.wav")
        .bgm("1", "link/one.wav")
        .bgm("2", "gone/two.wav");
    std::os::unix::fs::symlink(library.root.join("disk"), library.root.join("link")).unwrap();
    let report = library.run();
    assert!(report.incomplete, "{report:?}");
    assert_eq!(report.items[0].result, MissingFileResult::NotFound);
}

#[test]
fn adr0261_guarded_folder_is_only_searched_from_inside() {
    let mut library = Library::new();
    library
        .file("home/Documents/new/one.wav")
        .file("home/Documents/songs/new/two.wav")
        .file("home/music/three.wav")
        .bgm("1", "gone/one.wav")
        .bgm("3", "gone/three.wav");
    let home = library.root.join("home");
    library.search.guarded_dirs = macos_guarded_dirs(Some(&home));
    library.search.config.assets.asset_dirs.bgm = vec!["home".to_string()];
    let report = library.run();
    assert!(report.incomplete);
    let results: Vec<_> = report.items.iter().map(|item| &item.result).collect();
    let three = library.found("3", "home/music/three.wav").1;
    assert_eq!(results, [&MissingFileResult::NotFound, &three]);

    // The original folder is inside.
    library.bgm("2", "home/Documents/songs/two.wav");
    let report = library.run();
    let two = library.found("2", "home/Documents/songs/new/two.wav").1;
    assert_eq!(report.items[2].result, two);
    assert_eq!(report.items[0].result, MissingFileResult::NotFound);

    library.search.config.assets.asset_dirs.bgm = vec!["home/Documents".to_string()];
    let one = library.found("1", "home/Documents/new/one.wav").1;
    assert_eq!(library.run().items[0].result, one);
}
