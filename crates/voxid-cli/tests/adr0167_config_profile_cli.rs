//! CLI tests for root ADR 0167: `voxid config-profile` subcommands.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{InputDevice, OutputDevice, VoxidConfig, WindowBoundsConfig};
use voxid::fs::save_config;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn voxid_bin() -> &'static str {
    env!("CARGO_BIN_EXE_voxid")
}

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0167-cli-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0167_i2_i5_a4_config_profile_cli_subcommands() {
    let dir = temp_dir("subcmds");
    let rt = dir.join("rt");
    let cfg_path = dir.join("config.toml");

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.window_bounds = Some(WindowBoundsConfig {
        x: 10.0,
        y: 20.0,
        width: 1024.0,
        height: 768.0,
        display_uuid: None,
    });
    save_config(&cfg_path, &cfg).unwrap();

    let run = |args: &[&str]| {
        Command::new(voxid_bin())
            .env_remove("VOXID_CONFIG")
            .env("VOXID_RUNTIME_DIR", &rt)
            .arg("--config")
            .arg(&cfg_path)
            .args(args)
            .output()
            .expect("run voxid")
    };

    // --help exposes all 7 subcommands.
    let help = Command::new(voxid_bin())
        .args(["config-profile", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let help_txt = String::from_utf8_lossy(&help.stdout);
    for sub in [
        "list", "save", "switch", "rename", "delete", "export", "import",
    ] {
        assert!(
            help_txt.contains(sub),
            "missing `{sub}` in help: {help_txt}"
        );
    }

    // save
    let out = run(&[
        "config-profile",
        "save",
        "chat",
        "--name",
        "Chat Mode",
        "--include-audio",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // invalid id rejected
    let bad = run(&["config-profile", "save", "../escape"]);
    assert!(!bad.status.success());

    // switch
    let out = run(&["config-profile", "switch", "chat", "--crossfade-ms", "30"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // list marks active
    let out = run(&["config-profile", "list"]);
    assert!(out.status.success());
    let list_txt = String::from_utf8_lossy(&out.stdout);
    assert!(list_txt.contains("* chat\tChat Mode"), "got: {list_txt}");

    // delete active without --fallback-inline fails non-destructively
    let del_fail = run(&["config-profile", "delete", "chat"]);
    assert!(!del_fail.status.success());
    assert!(dir.join("config-profiles/chat.toml").exists());

    // rename active updates config.toml
    let ren = run(&["config-profile", "rename", "chat", "talk", "--name", "Talk"]);
    assert!(
        ren.status.success(),
        "{}",
        String::from_utf8_lossy(&ren.stderr)
    );
    let loaded = voxid::fs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(loaded.active_config_profile.as_deref(), Some("talk"));
    assert_eq!(loaded.window_bounds, cfg.window_bounds);

    // export + import
    let export_path = dir.join("exported.toml");
    let exp = run(&[
        "config-profile",
        "export",
        "talk",
        "--output",
        export_path.to_str().unwrap(),
    ]);
    assert!(
        exp.status.success(),
        "{}",
        String::from_utf8_lossy(&exp.stderr)
    );
    let imp = run(&[
        "config-profile",
        "import",
        export_path.to_str().unwrap(),
        "--id",
        "talk-backup",
    ]);
    assert!(
        imp.status.success(),
        "{}",
        String::from_utf8_lossy(&imp.stderr)
    );

    // delete active with --fallback-inline succeeds
    let del_ok = run(&["config-profile", "delete", "talk", "--fallback-inline"]);
    assert!(
        del_ok.status.success(),
        "{}",
        String::from_utf8_lossy(&del_ok.stderr)
    );
    let loaded = voxid::fs::load_config(&cfg_path).unwrap().unwrap();
    assert!(loaded.active_config_profile.is_none());

    let _ = fs::remove_dir_all(&dir);
}
