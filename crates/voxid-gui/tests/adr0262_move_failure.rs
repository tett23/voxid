//! root ADR 0262, section 7: while the items of the decks cannot be moved to `player.toml`, the GUI
//! writes neither `config.toml` nor a configuration profile, which still hold the only ones.

#![cfg(not(target_arch = "wasm32"))]

mod deck_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use voxid::config::{ConfigProfile, VoxidConfig};
use voxid::engine::RuntimeLock;
use voxid::fs::{ConfigLock, load_config, save_config, save_config_profile};
use voxid::player::config::{DeckSet, load_player_config};
use voxid_gui::bridge::{GuiEngineBridge, SAVE_DEBOUNCE};

const PROFILE: &str = "stream";

/// The files of an older version, and a player that never answers.
struct Installation {
    dir: PathBuf,
    config: VoxidConfig,
    _player: RuntimeLock,
}

impl Installation {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        // Unix socket paths have a short limit.
        let base = if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!("vx262m-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("rt")).unwrap();
        let mut config = VoxidConfig::default();
        deck_support::add_bgm_track(&mut config, "opening", "Opening", "/opening.wav");
        deck_support::add_foley_track(&mut config, "rain", "Rain", "/rain.wav");
        config.assets.asset_dirs.bgm = vec!["/music".to_string()];
        config.active_config_profile = Some(PROFILE.to_string());
        config.ui_layout.show_bottom_deck = true;
        let config = config.normalized();
        let player = RuntimeLock::acquire_player(&dir.join("rt")).unwrap();
        let made = Self {
            dir,
            config,
            _player: player,
        };
        save_config(&made.path(), &made.config).unwrap();
        let profile = ConfigProfile::from_config(PROFILE, "Stream", None, false, &made.config);
        save_config_profile(&made.lock(), &profile).unwrap();
        made
    }

    fn path(&self) -> PathBuf {
        self.dir.join("config.toml")
    }

    fn profile_path(&self) -> PathBuf {
        self.dir.join("config-profiles/stream.toml")
    }

    fn lock(&self) -> ConfigLock {
        ConfigLock::acquire(&self.path(), Duration::from_secs(30)).unwrap()
    }

    /// `config.toml` and the profile in use.
    fn files(&self) -> [Vec<u8>; 2] {
        [self.path(), self.profile_path()].map(|path| fs::read(path).unwrap())
    }

    /// A directory in the place of the copy makes every move fail.
    fn blocker(&self) -> PathBuf {
        self.dir.join("config.toml.pre-adr0262.bak")
    }

    fn block(&self) {
        fs::create_dir(self.blocker()).unwrap();
    }

    fn unblock(&self) {
        fs::remove_dir(self.blocker()).unwrap();
    }

    fn bridge(&self) -> GuiEngineBridge {
        let runtime = self.dir.join("rt");
        let mut bridge = GuiEngineBridge::startup_for_test(self.path(), runtime).unwrap();
        let (_, no_events) = mpsc::channel();
        bridge.inject_config_watch_rx_for_test(no_events);
        bridge
    }

    /// Everything has moved, `before` is in the copies, and the edit of the GUI is saved.
    fn assert_moved_and_saved(&self, before: &[Vec<u8>; 2]) {
        let player = load_player_config(&self.path()).unwrap().unwrap();
        assert_eq!(
            player.decks_of(Some(PROFILE)),
            Some(&DeckSet::from_config(&self.config))
        );
        assert_eq!(player.assets, self.config.assets);
        let copies = [
            self.blocker(),
            self.dir.join("config-profiles.pre-adr0262.bak/stream.toml"),
        ];
        assert_eq!(&copies.map(|path| fs::read(path).unwrap()), before);
        let saved = load_config(&self.path()).unwrap().unwrap();
        assert_eq!(DeckSet::from_config(&saved), DeckSet::default());
        assert!(!saved.ui_layout.show_bottom_deck, "the edit is lost");
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn hide_deck(bridge: &mut GuiEngineBridge) {
    let mut layout = bridge.config().ui_layout.clone();
    layout.show_bottom_deck = false;
    bridge.set_ui_layout(layout);
    assert!(bridge.pending_save());
}

#[test]
fn adr0262_i10_a_save_moves_what_the_start_could_not() {
    let files = Installation::new();
    let before = files.files();
    files.block();
    let mut bridge = files.bridge();
    // The decks are shown all the same.
    assert_eq!(bridge.config().bgm_deck, files.config.bgm_deck);
    files.unblock();
    hide_deck(&mut bridge);
    bridge.flush_pending_save().unwrap();
    files.assert_moved_and_saved(&before);
}

#[test]
fn adr0262_i10_nothing_is_written_while_the_move_fails() {
    let files = Installation::new();
    let before = files.files();
    files.block();
    let mut bridge = files.bridge();
    hide_deck(&mut bridge);

    let error = bridge.flush_pending_save().unwrap_err().to_string();
    assert!(error.contains("player.toml"), "{error}");
    assert_eq!(files.files(), before);
    let error = bridge.save_config_now().unwrap_err().to_string();
    assert!(error.contains("player.toml"), "{error}");
    let saved = bridge.save_config_profile_as(PROFILE, "Stream", None, false, false, true);
    assert!(saved.is_err());
    assert_eq!(files.files(), before);

    // The debounced save says it, keeps the edit, and does not try again at every tick.
    assert!(bridge.pending_save());
    bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
    let error = bridge.flush_debounced_save().unwrap_err().to_string();
    assert!(error.contains("player.toml"), "{error}");
    bridge.flush_debounced_save().unwrap();
    assert!(bridge.pending_save());
    assert_eq!(files.files(), before);

    // It goes on when it can.
    files.unblock();
    bridge.backdate_dirty_for_test(SAVE_DEBOUNCE);
    bridge.flush_debounced_save().unwrap();
    files.assert_moved_and_saved(&before);
}

#[test]
fn adr0262_i10_the_last_save_moves_first() {
    for succeeds in [false, true] {
        let files = Installation::new();
        let before = files.files();
        files.block();
        let mut bridge = files.bridge();
        hide_deck(&mut bridge);
        if succeeds {
            files.unblock();
        }
        assert_eq!(bridge.shutdown().is_ok(), succeeds);
        drop(bridge);
        if succeeds {
            files.assert_moved_and_saved(&before);
        } else {
            assert_eq!(files.files(), before);
        }
    }
}

/// The last save goes on without the lock, but the move must not.
#[test]
fn adr0262_i10_the_last_save_without_the_lock_moves_nothing() {
    let files = Installation::new();
    let before = files.files();
    files.block();
    let mut bridge = files.bridge();
    files.unblock();
    hide_deck(&mut bridge);
    let lock = files.lock();
    assert!(bridge.shutdown().is_err());
    drop(bridge);
    assert_eq!(files.files(), before);
    assert!(load_player_config(&files.path()).unwrap().is_none());
    drop(lock);
}

/// A profile that cannot be read was not moved, so a save leaves it alone.
#[test]
fn adr0262_i10_an_unreadable_profile_in_use_is_left_alone() {
    let files = Installation::new();
    fs::write(files.profile_path(), "id = \"stream\"\nname = ").unwrap();
    let [_, before] = files.files();
    let mut bridge = files.bridge();
    hide_deck(&mut bridge);
    bridge.flush_pending_save().unwrap();
    let saved = load_config(&files.path()).unwrap().unwrap();
    assert!(!saved.ui_layout.show_bottom_deck);
    let [_, after] = files.files();
    assert_eq!(after, before);
}
