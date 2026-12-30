//! Process tests for root ADR 0262: the commands change the decks through the player, which they
//! start when it does not run. No service is registered, and no daemon runs.

#![cfg(any(unix, windows))]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use voxid::config::{AudioTrackConfig, ConfigProfile, InputSourceKind, VoxidConfig};
use voxid::edit::{self, TrackDeck};
use voxid::fs::{CONFIG_LOCK_WAIT, ConfigLock, save_config, save_config_profile};
use voxid::player::config::{DeckSet, PlayerConfig, load_player_config, save_player_config};
use voxid::player::service::is_running;

/// Ends the player of the test, which is not a child of the test.
struct Case {
    dir: PathBuf,
}

impl Case {
    fn new(label: &str) -> Self {
        // Unix socket paths have a short limit, which the macOS temporary directory uses up.
        let base = if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!("vx262-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    /// With the files of an older version: two tracks and a profile that is not in use.
    fn of_older_version(label: &str) -> Self {
        let case = Self::new(label);
        let mut config = VoxidConfig::default();
        for name in ["one", "two"] {
            config = edit::add_track(&config, TrackDeck::Bgm, name, &format!("/{name}.wav"))
                .unwrap()
                .0;
        }
        save_config(&case.path(), &config).unwrap();
        let lock = ConfigLock::acquire(&case.path(), CONFIG_LOCK_WAIT).unwrap();
        let profile = ConfigProfile::from_config("live", "Live", None, false, &config);
        save_config_profile(&lock, &profile).unwrap();
        case
    }

    fn path(&self) -> PathBuf {
        self.dir.join("config.toml")
    }

    fn run(&self, args: &[&str]) -> Output {
        common::isolated_voxid(&self.dir)
            .current_dir(&self.dir)
            .arg("--config")
            .arg(self.path())
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> (String, String) {
        let out = self.run(args);
        let text = |bytes| String::from_utf8(bytes).unwrap();
        let (stdout, stderr) = (text(out.stdout), text(out.stderr));
        assert!(out.status.success(), "{args:?}: {stderr}");
        (stdout, stderr)
    }

    fn err(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(!out.status.success(), "{args:?} succeeds");
        String::from_utf8(out.stderr).unwrap()
    }

    fn config(&self) -> VoxidConfig {
        voxid::fs::load_config(&self.path()).unwrap().unwrap()
    }

    fn player(&self) -> PlayerConfig {
        load_player_config(&self.path()).unwrap().unwrap()
    }

    fn is_player_running(&self) -> bool {
        is_running(&self.dir.join("rt"))
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        let stopped = self.run(&["player", "stop"]);
        if !std::thread::panicking() {
            assert!(stopped.status.success(), "{stopped:?}");
            assert!(!self.is_player_running());
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn names(tracks: &[AudioTrackConfig]) -> Vec<&str> {
    tracks.iter().map(|track| track.name.as_str()).collect()
}

#[test]
fn adr0262_track_commands_start_the_player_and_change_its_file() {
    let case = Case::new("tracks");
    assert!(!case.is_player_running());
    let (id, _) = case.ok(&["bgm", "add-track", "--file", "a.mp3"]);
    assert_eq!(id.trim(), "bgm-1");
    assert!(case.is_player_running());
    case.ok(&["bgm", "add-track", "--file", "b.mp3", "--name", "Ending"]);
    case.ok(&["foley", "add", "--file", "rain.wav"]);

    let (config, player) = (case.config(), case.player());
    assert_eq!(names(&player.decks.bgm_deck.tracks), ["a", "Ending"]);
    assert_eq!(names(&player.decks.foley_loops.tracks), ["rain"]);
    assert!(Path::new(&player.decks.bgm_deck.tracks[0].path).is_absolute());
    // The inputs stay with the daemon.
    let kinds: Vec<_> = config.inputs.iter().map(|d| d.source_kind).collect();
    assert_eq!(
        kinds,
        [InputSourceKind::BgmDeck, InputSourceKind::FoleyLoops]
    );
    assert_eq!(DeckSet::from_config(&config), DeckSet::default());

    case.ok(&["bgm", "remove-track", "bgm-1"]);
    case.ok(&["foley", "remove", "foley-1"]);
    let player = case.player();
    assert_eq!(names(&player.decks.bgm_deck.tracks), ["Ending"]);
    assert!(player.decks.foley_loops.tracks.is_empty());
    case.err(&["bgm", "remove-track", "bgm-1"]);

    case.ok(&["bgm", "fade", "2.5"]);
    assert!((case.player().decks.bgm_deck.fade_seconds - 2.5).abs() < f32::EPSILON);
}

/// Every command that writes moves the items first, and says so once.
#[test]
fn adr0262_a_command_that_writes_moves_the_items() {
    let case = Case::of_older_version("moves");
    let before = fs::read(case.path()).unwrap();
    case.ok(&["devices", "list"]);
    assert_eq!(
        fs::read(case.path()).unwrap(),
        before,
        "reading moves nothing"
    );

    let (_, first) = case.ok(&["devices", "disable", "--id", "bgm-deck"]);
    assert!(first.contains("player.toml"), "{first}");
    assert_eq!(names(&case.player().decks.bgm_deck.tracks), ["one", "two"]);
    assert!(case.player().decks_of(Some("live")).is_some());
    let config = case.config();
    assert_eq!(DeckSet::from_config(&config), DeckSet::default());
    assert!(!config.inputs[0].enabled);
    assert_eq!(
        fs::read(case.dir.join("config.toml.pre-adr0262.bak")).unwrap(),
        before
    );
    let (_, second) = case.ok(&["devices", "enable", "--id", "bgm-deck"]);
    assert!(!second.contains("player.toml"), "{second}");

    // An older version writes the file as it knows it.
    fs::write(case.path(), &before).unwrap();
    case.ok(&["bgm", "remove-track", "bgm-1"]);
    assert_eq!(names(&case.player().decks.bgm_deck.tracks), ["two"]);
    fs::write(case.path(), &before).unwrap();
    let (_, again) = case.ok(&["devices", "disable", "--id", "bgm-deck"]);
    assert!(again.contains("older version"), "{again}");
    assert_eq!(names(&case.player().decks.bgm_deck.tracks), ["two"]);
    assert_eq!(DeckSet::from_config(&case.config()), DeckSet::default());
}

#[test]
fn adr0262_profile_commands_change_both_files() {
    let case = Case::of_older_version("profiles");
    let has = |id: &str| case.player().decks_of(Some(id)).is_some();
    case.ok(&["config-profile", "save", "new"]);
    assert_eq!(
        names(&case.player().decks_of(Some("new")).unwrap().bgm_deck.tracks),
        ["one", "two"]
    );
    case.ok(&["config-profile", "rename", "new", "renamed"]);
    assert!(has("renamed") && !has("new"));
    case.ok(&["config-profile", "switch", "renamed"]);
    case.ok(&["bgm", "add-track", "--file", "c.mp3"]);
    let player = case.player();
    let decks = player.decks_of(Some("renamed")).unwrap();
    assert_eq!(names(&decks.bgm_deck.tracks), ["one", "two", "c"]);
    assert_eq!(names(&player.decks.bgm_deck.tracks), ["one", "two"]);

    // The file for others holds the tracks, and taking it in brings them back.
    let out = case.dir.join("shared.toml");
    let out = out.to_str().unwrap();
    case.ok(&["config-profile", "export", "renamed", "--output", out]);
    case.ok(&["config-profile", "import", out, "--id", "copy"]);
    let player = case.player();
    assert_eq!(
        names(&player.decks_of(Some("copy")).unwrap().bgm_deck.tracks),
        ["one", "two", "c"]
    );

    case.ok(&["config-profile", "delete", "live"]);
    assert!(!has("live"));
}

/// The files are renamed before the player hears of it. When it does not, the same command goes on.
#[test]
fn adr0262_a_rename_that_stopped_halfway_goes_on() {
    let tracks = |case: &Case, id: &str| {
        let player = case.player();
        let decks = player.decks_of(Some(id))?;
        Some(names(&decks.bgm_deck.tracks).join(" "))
    };
    let rename = ["config-profile", "rename", "live", "show"];
    for copied in [false, true] {
        let case = Case::of_older_version(if copied { "copied" } else { "renamed" });
        case.ok(&["devices", "disable", "--id", "bgm-deck"]);
        let lock = ConfigLock::acquire(&case.path(), CONFIG_LOCK_WAIT).unwrap();
        voxid::fs::rename_config_profile(&lock, "live", "show", Some("Show")).unwrap();
        drop(lock);
        if copied {
            let mut player = case.player();
            let mut copy = player.profiles[0].clone();
            copy.id = "show".to_string();
            player.profiles.push(copy);
            save_player_config(&case.path(), &player).unwrap();
        }
        case.ok(&rename);
        assert_eq!(tracks(&case, "show").as_deref(), Some("one two"));
        assert_eq!(tracks(&case, "live"), None);
        case.err(&rename);
    }

    // Another profile of the new name has items of its own, which stay.
    let case = Case::of_older_version("other");
    case.ok(&["config-profile", "save", "show"]);
    case.ok(&["bgm", "remove-track", "bgm-1"]);
    case.ok(&["config-profile", "save", "show", "--force"]);
    fs::remove_file(case.dir.join("config-profiles/live.toml")).unwrap();
    case.err(&rename);
    assert_eq!(tracks(&case, "show").as_deref(), Some("two"));
}

#[test]
fn adr0262_playback_commands_ask_the_player() {
    let case = Case::of_older_version("playback");
    // Nobody can hear it without the daemon, and the reason says so.
    let refused = case.err(&["foley", "play", "foley-1", "on"]);
    assert!(refused.contains("daemon is not running"), "{refused}");
    assert!(case.is_player_running(), "a playback command starts it");
    let (queues, _) = case.ok(&["se", "status"]);
    assert_eq!(queues, "");
}

/// The port for playback has its own token, which only this command shows.
#[test]
fn adr0262_status_shows_the_port_and_its_token() {
    let case = Case::new("status");
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    fs::write(
        case.dir.join("player.toml"),
        format!("schema_version = 1\n\n[http]\nenabled = true\nport = {port}\n"),
    )
    .unwrap();
    let (stopped, _) = case.ok(&["player", "status"]);
    assert!(stopped.contains("not running"), "{stopped}");
    assert!(!case.is_player_running(), "looking starts nothing");

    case.ok(&["bgm", "add-track", "--file", "a.mp3"]);
    let (hidden, _) = case.ok(&["player", "status"]);
    let (text, _) = case.ok(&["player", "status", "--show-token"]);
    let value = |name: &str| {
        let mut lines = text.lines();
        let line = lines.find_map(|line| line.strip_prefix(name));
        line.unwrap_or_else(|| panic!("no {name} in {text}"))
            .trim()
            .to_string()
    };
    assert_eq!(value("daemon:"), "not running");
    assert_eq!(value("http:"), format!("127.0.0.1:{port}"));
    let token = value("http token:");
    assert!(token.len() >= 16, "{text}");
    assert!(!hidden.contains(&token), "{hidden}");
    assert!(hidden.contains("--show-token"), "{hidden}");
}
