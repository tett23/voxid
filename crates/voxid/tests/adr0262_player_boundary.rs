//! Root ADR 0262: until stage 2 switches the GUI and the CLI over at once, no product code may use
//! the player, because it would then write a second configuration file. The daemon never may.

// The sources are not reachable from WASI.
#![cfg(not(target_family = "wasm"))]

use std::path::{Path, PathBuf};

/// Files outside `src/player` that may name the player.
const ALLOWED: [&str; 5] = [
    "voxid/src/lib.rs",
    "voxid/src/engine/mod.rs",
    "voxid/src/daemon.rs",
    "voxid-cli/src/player_cmd.rs",
    "voxid-cli/src/daemon_cmd.rs",
];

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
fn adr0262_no_product_code_uses_the_player_yet() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for name in ["voxid", "voxid-cli", "voxid-gui"] {
        sources(&crates.join(name).join("src"), &mut files);
    }
    assert!(files.len() > 100, "only {} sources", files.len());
    for file in files {
        let name = file.strip_prefix(crates).unwrap();
        let name = name.to_str().unwrap().replace('\\', "/");
        if name.starts_with("voxid/src/player/") || ALLOWED.contains(&name.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        for word in ["player::", "mod player;", "player.toml"] {
            assert!(!text.contains(word), "{name} has `{word}`");
        }
    }
}
