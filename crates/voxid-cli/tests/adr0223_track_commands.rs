//! CLI tests for root ADR 0223: `voxid bgm add-track` / `remove-track` and `voxid foley`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use voxid::config::{InputSourceKind, VoxidConfig};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vx-adr0223-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn voxid(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_voxid"))
        .env_remove("VOXID_CONFIG")
        .env("VOXID_RUNTIME_DIR", dir.join("rt"))
        .current_dir(dir)
        .arg("--config")
        .arg(dir.join("config.toml"))
        .args(args)
        .output()
        .unwrap()
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = voxid(dir, args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn config(dir: &Path) -> VoxidConfig {
    let text = std::fs::read_to_string(dir.join("config.toml")).unwrap();
    VoxidConfig::from_toml_str(&text).unwrap()
}

#[test]
fn adr0223_cli_adds_and_removes_tracks_without_file_inputs() {
    let dir = temp_dir("tracks");
    assert_eq!(
        ok(&dir, &["bgm", "add-track", "--file", "a.mp3"]).trim(),
        "bgm-1"
    );
    let args = ["bgm", "add-track", "--file", "b.mp3", "--name", "Ending"];
    assert_eq!(ok(&dir, &args).trim(), "bgm-2");
    assert_eq!(
        ok(&dir, &["foley", "add", "--file", "rain.wav"]).trim(),
        "foley-1"
    );

    let cfg = config(&dir);
    let kinds: Vec<_> = cfg.inputs.iter().map(|d| d.source_kind).collect();
    assert_eq!(
        kinds,
        [InputSourceKind::BgmDeck, InputSourceKind::FoleyLoops],
        "one input per deck"
    );
    let names: Vec<_> = cfg.bgm_deck.tracks.iter().map(|t| &*t.name).collect();
    assert_eq!(names, ["a", "Ending"]);
    assert!(
        Path::new(&cfg.bgm_deck.tracks[0].path).is_absolute(),
        "the engine has another working directory"
    );

    ok(&dir, &["bgm", "remove-track", "bgm-1"]);
    ok(&dir, &["foley", "remove", "foley-1"]);
    let cfg = config(&dir);
    assert_eq!(cfg.bgm_deck.tracks.len(), 1);
    assert!(cfg.foley_loops.tracks.is_empty());
    assert_eq!(cfg.inputs.len(), 2);
    assert!(
        !voxid(&dir, &["bgm", "remove-track", "bgm-1"])
            .status
            .success()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0223_cli_rejects_removed_kinds_and_a_second_deck_input() {
    let dir = temp_dir("kinds");
    for kind in ["loop_audio", "one_shot_audio"] {
        let args = ["devices", "add", "--kind", kind, "--id", "x"];
        assert!(!voxid(&dir, &args).status.success(), "{kind}");
    }
    for removed in ["trigger", "stop", "play"] {
        let args = ["devices", removed, "--id", "x"];
        assert!(!voxid(&dir, &args).status.success(), "{removed}");
    }
    ok(&dir, &["devices", "add", "--kind", "bgm_deck", "--id", "a"]);
    let again = voxid(&dir, &["devices", "add", "--kind", "bgm_deck", "--id", "b"]);
    assert!(!again.status.success());
    ok(
        &dir,
        &["devices", "add", "--kind", "foley_loops", "--id", "f"],
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0223_cli_bgm_edits_need_an_enabled_deck_input() {
    let dir = temp_dir("gate");
    ok(&dir, &["bgm", "add-track", "--file", "a.mp3"]);
    ok(&dir, &["devices", "disable", "--id", "bgm-deck"]);
    let before = std::fs::read(dir.join("config.toml")).unwrap();
    for args in [&["bgm", "switch", "bgm-1"][..], &["bgm", "fade", "1.0"]] {
        let out = voxid(&dir, args);
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(err.contains("no enabled BGM Deck input"), "{err}");
    }
    assert_eq!(std::fs::read(dir.join("config.toml")).unwrap(), before);
    let _ = std::fs::remove_dir_all(&dir);
}
