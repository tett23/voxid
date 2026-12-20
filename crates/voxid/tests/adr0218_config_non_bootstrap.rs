#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use voxid::config::VoxidConfig;
use voxid::daemon::{
    render_linux_systemd_daemon_unit_with_log_dir, render_macos_launch_agent_plist_with_log_dir,
};
use voxid::fs::{load_config, save_config};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from("/tmp").join(format!("vx218-{label}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0218_i2_a1_daemon_definitions_guard_missing_config() {
    let bin = Path::new("/usr/local/bin/voxid");
    let cfg = Path::new("/Users/alice/Library/Application Support/voxid/config.toml");
    let rt = Path::new("/tmp/voxid-501");

    let plist = render_macos_launch_agent_plist_with_log_dir(bin, cfg, Some(rt), None, None);
    assert!(
        plist.contains("<key>PathState</key>"),
        "macOS plist must guard startup with PathState:\n{plist}"
    );
    let path_state_needle = format!(
        "<key>PathState</key>\n<dict>\n<key>{}</key>\n<true/>",
        cfg.display()
    );
    assert!(
        plist.contains(&path_state_needle),
        "macOS plist PathState must require config_path == true:\n{plist}"
    );
    assert!(
        !plist.contains("<key>RunAtLoad</key>"),
        "macOS plist must not contain RunAtLoad:\n{plist}"
    );
    assert!(
        !plist.contains("<key>SuccessfulExit</key>"),
        "macOS plist must not contain SuccessfulExit (KeepAlive keys are ORed):\n{plist}"
    );

    let unit = render_linux_systemd_daemon_unit_with_log_dir(bin, cfg, Some(rt), None, None);
    assert!(
        unit.contains(&format!("ConditionPathExists={}", cfg.display())),
        "Linux systemd unit must contain ConditionPathExists=<config_path>:\n{unit}"
    );
}

#[test]
fn adr0218_i4_a1_save_config_creates_missing_parent_only_on_explicit_save() {
    let root = temp_dir("explicit-save");
    let missing_parent = root.join("nested").join("voxid");
    let cfg_path = missing_parent.join("config.toml");

    assert!(!missing_parent.exists());
    assert_eq!(load_config(&cfg_path).expect("load missing config"), None);
    assert!(
        !missing_parent.exists() && !cfg_path.exists(),
        "load_config must never create missing directories or config.toml"
    );

    let cfg = VoxidConfig::default().normalized();
    save_config(&cfg_path, &cfg).expect("explicit save_config creates parent");
    assert!(
        cfg_path.exists(),
        "explicit save_config must create config.toml"
    );
    let reloaded = load_config(&cfg_path)
        .expect("reload saved config")
        .expect("saved config must exist");
    assert_eq!(reloaded.schema_version, cfg.schema_version);

    let _ = fs::remove_dir_all(&root);
}
