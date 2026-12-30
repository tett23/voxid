//! Root ADR 0262: the daemon knows nothing of the player, which has the audio files of the decks.

// The sources are not reachable from WASI.
#![cfg(not(target_family = "wasm"))]

use std::path::{Path, PathBuf};

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn adr0262_i1_the_daemon_does_not_use_the_player() {
    let host = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/host");
    let mut files = Vec::new();
    sources(&host, &mut files);
    assert!(files.len() > 5, "only {} sources", files.len());
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for word in ["player::", "player.toml", "PlayerConfig"] {
            assert!(!text.contains(word), "{} has `{word}`", file.display());
        }
    }
}
