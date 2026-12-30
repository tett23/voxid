//! root ADR 0262, root ADR 0202: the macOS package and its uninstaller handle the player like the
//! daemon. The scripts only print here what they would do.

#![cfg(all(unix, not(target_family = "wasm")))]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/macos")
        .join(name)
}

#[test]
fn adr0262_macos_uninstaller_removes_the_player() {
    let root = std::env::temp_dir().join(format!("vxpp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let agents = root.join("home/Library/LaunchAgents");
    fs::create_dir_all(&agents).unwrap();
    let agent = agents.join("com.voxid.player.plist");
    fs::write(&agent, "<plist/>").unwrap();
    let run = |option: &str| {
        let output = Command::new("sh")
            .arg(script("uninstall-voxid.sh"))
            .args([option, "--skip-pkgutil", "--skip-coreaudio"])
            .env("HOME", root.join("home"))
            .env("VOXID_APP_PATH", root.join("Voxid.app"))
            .env("VOXID_HAL_DIR", root.join("hal"))
            .env("VOXID_SHM_FALLBACK_PATH", root.join("shm"))
            .env("VOXID_RUNTIME_DIR", root.join("run"))
            .env("VOXID_LOG_DIR", root.join("log"))
            .output()
            .unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        )
    };
    let agent = agent.display();
    let (succeeded, text) = run("--dry-run");
    assert!(succeeded, "{text}");
    for step in [
        format!("remove: {agent}"),
        format!("remove: {}/run/player.sock", root.display()),
        format!("remove: {}/run/player.lock", root.display()),
    ] {
        assert!(text.contains(&step), "{step} is not in {text}");
    }
    assert!(
        text.lines()
            .any(|line| line.contains("launchctl bootout") && line.ends_with(&agent.to_string())),
        "{text}"
    );
    let (succeeded, text) = run("--verify-only");
    assert!(
        !succeeded && text.contains(&format!("residual: {agent}")),
        "{text}"
    );
    let _ = fs::remove_dir_all(&root);
}

/// The new program replaces the running one of the login user at an update.
#[test]
fn adr0262_macos_package_stops_the_player_before_the_update() {
    let text = fs::read_to_string(script("build-macos-pkg.sh")).unwrap();
    assert!(
        text.contains("for label in com.voxid.engine com.voxid.player; do"),
        "{text}"
    );
}
