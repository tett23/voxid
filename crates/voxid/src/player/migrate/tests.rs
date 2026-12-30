//! Tests for root ADR 0262 `I10` and `A9`: the move may stop anywhere, and nothing is lost.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use super::*;
use crate::config::{
    AudioTrackConfig, FoleyPlaybackMode, InputDevice, InputSourceKind, OutputDevice,
    SeButtonConfig, SeQueueConfig,
};
use crate::fs::{config_profile_path, load_config, save_config};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("voxid-adr0262-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn config(&self) -> PathBuf {
        self.0.join("config.toml")
    }

    fn lock(&self) -> ConfigLock {
        ConfigLock::acquire(&self.config(), Duration::from_secs(5)).unwrap()
    }

    fn migrate(&self) -> PlayerMigration {
        migrate(&self.lock()).unwrap()
    }

    /// Stops after `count` steps. Returns the step, or `None` when the move ended before.
    fn stop_after(&self, count: usize) -> Option<Step> {
        let (mut done, mut last) = (0, None);
        let result = migrate_until(&self.lock(), |step| {
            done += 1;
            if done < count {
                return Ok(());
            }
            last = Some(step);
            Err(FsError::Io {
                path: self.config(),
                source: io::Error::other("stopped by the test"),
            })
        });
        assert_eq!(result.is_err(), last.is_some());
        last
    }

    /// Everything the user has, without the lock file.
    fn files(&self) -> BTreeMap<String, Vec<u8>> {
        let mut files = read_files(&self.0).unwrap().unwrap();
        let profiles = read_files(&profiles_dir(&self.config())).unwrap();
        files.extend(
            profiles
                .unwrap_or_default()
                .into_iter()
                .map(|(name, bytes)| (format!("{PROFILES_DIR}/{name}"), bytes)),
        );
        files.retain(|name, _| !name.ends_with(".lock"));
        files
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn track(id: &str) -> AudioTrackConfig {
    AudioTrackConfig {
        id: id.to_string(),
        name: format!("Track {id}"),
        path: format!("/music/{id}.wav"),
        playback_mode: FoleyPlaybackMode::OneShot,
    }
}

/// A configuration whose items carry `tag`.
fn full_config(tag: &str) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    for (id, kind) in [
        ("bgm", InputSourceKind::BgmDeck),
        ("foley", InputSourceKind::FoleyLoops),
        ("pads", InputSourceKind::SeQueue),
    ] {
        let mut input = InputDevice::new(id, id);
        input.source_kind = kind;
        input.gain_db = -3.0;
        cfg.inputs.push(input);
    }
    cfg.outputs.push(OutputDevice::new("out", "Output"));
    cfg.bgm_deck.tracks = vec![track(&format!("{tag}-2")), track(&format!("{tag}-1"))];
    cfg.bgm_deck.active_track_id = Some(format!("{tag}-1"));
    cfg.bgm_deck.fade_seconds = 4.5;
    cfg.foley_loops.tracks = vec![track(&format!("{tag}-rain"))];
    cfg.se_queues.push(SeQueueConfig {
        id: "pads".to_string(),
        name: "Pads".to_string(),
        max_queue_len: 7,
    });
    cfg.se_buttons.push(SeButtonConfig {
        id: format!("{tag}-pad"),
        label: "Pad".to_string(),
        queue_id: "pads".to_string(),
        asset_path: "/se/pad.wav".to_string(),
        shortcut: Some("1".to_string()),
    });
    cfg.assets.asset_dirs.bgm = vec!["/music".to_string()];
    cfg.local_bridge.enabled = true;
    cfg.local_bridge.auth_token = Some("secret".to_string());
    cfg
}

fn decks(tag: &str) -> DeckSet {
    DeckSet::from_config(&full_config(tag))
}

fn save_profile_file(dir: &TempDir, id: &str, tag: &str) {
    let profile = ConfigProfile::from_config(id, id, None, true, &full_config(tag));
    save_config_profile(&dir.lock(), &profile).unwrap();
}

/// `config.toml` with the active profile `live`, whose file is older, and another profile.
fn installed() -> TempDir {
    let dir = TempDir::new();
    let mut cfg = full_config("now");
    cfg.active_config_profile = Some("live".to_string());
    save_config(&dir.config(), &cfg).unwrap();
    save_profile_file(&dir, "live", "before");
    save_profile_file(&dir, "other", "other");
    dir
}

fn assert_moved(dir: &TempDir, player: &PlayerConfig) {
    assert_eq!(
        load_player_config(&dir.config()).unwrap().as_ref(),
        Some(player)
    );
    let mut expected = full_config("now");
    expected.active_config_profile = Some("live".to_string());
    let expected = expected.without_items();
    let left = load_config(&dir.config()).unwrap().unwrap();
    assert_eq!(left, expected.normalized(), "only the items leave the file");
    for id in ["live", "other"] {
        let profile = load_config_profile(&dir.config(), id).unwrap();
        assert_eq!(DeckSet::from_config_profile(&profile), DeckSet::default());
        assert_eq!(profile.inputs.len(), 3);
    }
}

#[test]
fn adr0262_i10_moves_items_assets_and_http_once() {
    let dir = installed();
    let result = dir.migrate();
    assert!(result.is_first);
    assert!(result.added_profiles.is_empty() && result.discarded_from.is_empty());
    let player = result.player;
    assert_eq!(player.decks, decks("now"));
    assert_eq!(player.decks_of(Some("live")), Some(&decks("now")));
    assert_eq!(player.decks_of(Some("other")), Some(&decks("other")));
    assert_eq!(player.assets.asset_dirs.bgm, ["/music"]);
    assert!(player.http.enabled);
    assert_eq!(player.http.auth_token.as_deref(), Some("secret"));
    assert_ne!(player.http.port, full_config("now").local_bridge.port);
    assert_moved(&dir, &player);

    // The next run changes no byte.
    let files = dir.files();
    let again = dir.migrate();
    assert_eq!(again.player, player);
    assert!(!again.is_first && again.discarded_from.is_empty());
    assert_eq!(dir.files(), files);
}

#[test]
fn adr0262_i10_goes_on_after_a_stop_at_any_step() {
    let whole = installed();
    let expected = whole.migrate().player;
    let mut steps = Vec::new();
    for count in 1.. {
        let dir = installed();
        let before = dir.files();
        let Some(step) = dir.stop_after(count) else {
            break;
        };
        // Stops once more on the way.
        dir.stop_after(1);
        assert_eq!(dir.migrate().player, expected, "after {step:?}");
        assert_moved(&dir, &expected);
        let backup = fs::read(backup_path(&dir.config())).unwrap();
        assert_eq!(backup, before["config.toml"], "after {step:?}");
        let mut files = whole.files();
        files.retain(|name, _| !name.contains(".pre-adr0262"));
        let mut resumed = dir.files();
        resumed.retain(|name, _| !name.contains(".pre-adr0262"));
        assert_eq!(resumed, files, "after {step:?}");
        steps.push(step);
    }
    assert_eq!(
        steps,
        [
            Step::ConfigBackedUp,
            Step::ProfilesBackedUp,
            Step::PlayerWritten,
            Step::ConfigStripped,
            Step::ProfileStripped,
            Step::ProfileStripped,
        ]
    );
}

#[test]
fn adr0262_i10_older_version_writes_between_any_two_steps() {
    for count in 1..=6 {
        let dir = installed();
        let step = dir.stop_after(count).unwrap();
        // An older version saves everything with one more track, and so does its profile.
        let mut cfg = full_config("old");
        cfg.active_config_profile = Some("live".to_string());
        save_config(&dir.config(), &cfg).unwrap();
        save_profile_file(&dir, "live", "old");

        let result = dir.migrate();
        let is_player_written = count >= 3;
        let wins = if is_player_written { "now" } else { "old" };
        assert_eq!(
            result.player.decks_of(Some("live")),
            Some(&decks(wins)),
            "after {step:?}"
        );
        assert_eq!(result.player.decks_of(Some("other")), Some(&decks("other")));
        assert_eq!(result.is_first, !is_player_written);
        let live = config_profile_path(&dir.config(), "live").unwrap();
        let expected = if is_player_written {
            vec![dir.config(), live]
        } else {
            Vec::new()
        };
        assert_eq!(result.discarded_from, expected, "after {step:?}");
        let left = load_config(&dir.config()).unwrap().unwrap();
        assert_eq!(DeckSet::from_config(&left), DeckSet::default());
        // It is told once.
        assert!(dir.migrate().discarded_from.is_empty());
    }
}

/// What an older version wrote after the move is not used, but it can be looked at.
#[test]
fn adr0262_what_an_older_version_wrote_is_kept_aside() {
    let dir = installed();
    dir.migrate();
    let files = [
        dir.config(),
        config_profile_path(&dir.config(), "live").unwrap(),
    ];
    let aside = |path: &Path, end: &str| {
        let mut name = path.file_name().unwrap().to_os_string();
        name.push(format!(".older-version.bak{end}"));
        path.with_file_name(name)
    };
    for path in &files {
        assert!(
            !aside(path, "").exists(),
            "the first move has its own copies"
        );
    }
    let mut written = Vec::new();
    for tag in ["first", "second"] {
        let mut cfg = full_config(tag);
        cfg.active_config_profile = Some("live".to_string());
        save_config(&dir.config(), &cfg).unwrap();
        save_profile_file(&dir, "live", tag);
        written.push(files.clone().map(|path| fs::read(path).unwrap()));
        let notices = dir.migrate().notices().concat();
        assert!(notices.contains(".older-version.bak"), "{notices}");
    }
    for (end, written) in [(".1", &written[0]), ("", &written[1])] {
        let kept = files
            .clone()
            .map(|path| fs::read(aside(&path, end)).unwrap());
        assert_eq!(&kept, written);
    }
}

#[test]
fn adr0262_i10_later_edits_of_the_player_stay() {
    let dir = installed();
    let mut player = dir.migrate().player;
    player.profiles[0].decks.bgm_deck.tracks.push(track("new"));
    player.assets.asset_dirs.sfx = vec!["/se".to_string()];
    save_player_config(&dir.config(), &player).unwrap();

    // An older version writes its items back and makes a profile.
    let mut cfg = full_config("back");
    cfg.active_config_profile = Some("made".to_string());
    save_config(&dir.config(), &cfg).unwrap();
    save_profile_file(&dir, "made", "stale");
    save_profile_file(&dir, "other", "back");

    let result = dir.migrate();
    assert_eq!(result.added_profiles, ["made"]);
    assert_eq!(result.player.decks_of(Some("made")), Some(&decks("back")));
    let mut without_new = result.player.clone();
    without_new.profiles.retain(|profile| profile.id != "made");
    assert_eq!(without_new, player.normalized());
}

#[test]
fn adr0262_i10_older_backup_is_kept() {
    let dir = installed();
    let config_backup = backup_path(&dir.config());
    let profiles_backup = backup_path(&profiles_dir(&dir.config()));
    fs::write(&config_backup, "older config").unwrap();
    fs::create_dir(&profiles_backup).unwrap();
    fs::write(profiles_backup.join("gone.toml"), "older profile").unwrap();
    let before = dir.files();
    dir.migrate();

    let aside = |path: &Path| with_suffix(path, ".1");
    assert_eq!(
        fs::read_to_string(aside(&config_backup)).unwrap(),
        "older config"
    );
    assert_eq!(
        fs::read_to_string(aside(&profiles_backup).join("gone.toml")).unwrap(),
        "older profile"
    );
    assert_eq!(fs::read(&config_backup).unwrap(), before["config.toml"]);
    let profiles = read_files(&profiles_backup).unwrap().unwrap();
    assert_eq!(
        profiles.keys().collect::<Vec<_>>(),
        ["live.toml", "other.toml"]
    );
    assert_eq!(
        profiles["live.toml"],
        before[&format!("{PROFILES_DIR}/live.toml")]
    );
}

#[test]
fn adr0262_i10_unreadable_files_are_left_alone() {
    // Without these two, nothing is known about what to move or what was moved.
    for name in ["config.toml", "player.toml"] {
        for text in ["bgm_deck = 3", "schema_version = 99", "[[["] {
            let dir = installed();
            fs::write(dir.0.join(name), text).unwrap();
            let before = dir.files();
            assert!(migrate(&dir.lock()).is_err(), "{name}: {text}");
            assert_eq!(dir.files(), before, "{name}: {text}");
        }
    }

    // One bad profile does not hold up the others, and comes along once it is repaired.
    let dir = installed();
    let path = config_profile_path(&dir.config(), "other").unwrap();
    let good = fs::read_to_string(&path).unwrap();
    let bad = good.replace("/music/other-1.wav", "");
    assert_ne!(good, bad);
    fs::write(&path, &bad).unwrap();
    let result = dir.migrate();
    assert_eq!(result.unread_profiles.len(), 1);
    assert_eq!(result.player.decks_of(Some("other")), None);
    assert_eq!(result.player.decks_of(Some("live")), Some(&decks("now")));
    assert_eq!(fs::read_to_string(&path).unwrap(), bad);
    fs::write(&path, &good).unwrap();
    let result = dir.migrate();
    assert_eq!(result.added_profiles, ["other"]);
    assert_eq!(result.player.decks_of(Some("other")), Some(&decks("other")));
    assert!(result.unread_profiles.is_empty() && result.discarded_from.is_empty());
}

#[test]
fn adr0262_i10_works_without_files_and_without_profiles() {
    let dir = TempDir::new();
    let result = dir.migrate();
    assert_eq!(result.player, PlayerConfig::default());
    assert!(!dir.config().exists() && !backup_path(&dir.config()).exists());

    let dir = TempDir::new();
    save_config(&dir.config(), &full_config("now")).unwrap();
    let result = dir.migrate();
    assert_eq!(result.player.decks_of(None), Some(&decks("now")));
    assert!(result.player.profiles.is_empty());
}

#[test]
fn adr0262_a9_backups_bring_the_older_version_back() {
    let dir = installed();
    let before = dir.files();
    dir.migrate();
    let profiles = profiles_dir(&dir.config());
    fs::rename(backup_path(&dir.config()), dir.config()).unwrap();
    fs::remove_dir_all(&profiles).unwrap();
    fs::rename(backup_path(&profiles), &profiles).unwrap();
    fs::remove_file(player_config_path(&dir.config())).unwrap();
    assert_eq!(dir.files(), before);
}

#[cfg(unix)]
#[test]
fn adr0262_only_the_user_can_read_player_toml() {
    use std::os::unix::fs::PermissionsExt;
    let dir = installed();
    fs::set_permissions(dir.config(), fs::Permissions::from_mode(0o640)).unwrap();
    dir.migrate();
    let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(player_config_path(&dir.config())), 0o600);
    assert_eq!(mode(backup_path(&dir.config())), 0o640);
}
