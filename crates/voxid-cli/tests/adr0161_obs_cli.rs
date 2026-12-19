//! CLI tests for ADR 0161: `voxid obs` subcommands and secret masking.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0161-cli-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn voxid_bin() -> &'static str {
    env!("CARGO_BIN_EXE_voxid")
}

#[test]
fn adr0161_i2_a4_obs_cli_status_masks_secret_and_manages_bindings() {
    let dir = temp_dir("cli");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.obs_websocket.password = Some("inline-secret-value".to_string());
    save_config(&cfg_path, &cfg).unwrap();

    // --password flag must not exist on `voxid obs set`.
    let reject_pwd_flag = Command::new(voxid_bin())
        .args([
            "--config",
            cfg_path.to_str().unwrap(),
            "obs",
            "set",
            "--password",
            "nope",
        ])
        .output()
        .unwrap();
    assert!(!reject_pwd_flag.status.success());

    // Reject insecure non-loopback ws:// unless allow_insecure_remote = true.
    let reject_remote = Command::new(voxid_bin())
        .args([
            "--config",
            cfg_path.to_str().unwrap(),
            "obs",
            "set",
            "--url",
            "ws://192.0.2.10:4455",
        ])
        .output()
        .unwrap();
    assert!(!reject_remote.status.success());

    // Configure password_env and crossfade_ms cleanly.
    let set_out = Command::new(voxid_bin())
        .args([
            "--config",
            cfg_path.to_str().unwrap(),
            "obs",
            "set",
            "--enabled",
            "false",
            "--url",
            "ws://127.0.0.1:4455",
            "--password-env",
            "VOXID_TEST_OBS_CLI_SECRET",
            "--crossfade-ms",
            "45",
            "--on-disconnect",
            "keep-current",
        ])
        .output()
        .unwrap();
    assert!(
        set_out.status.success(),
        "{}",
        String::from_utf8_lossy(&set_out.stderr)
    );

    // Bind scene -> snapshot + profile.
    let bind_out = Command::new(voxid_bin())
        .args([
            "--config",
            cfg_path.to_str().unwrap(),
            "obs",
            "bind",
            "--scene",
            "Chat",
            "--snapshot",
            "talk",
            "--profile",
            "moe-voice",
        ])
        .output()
        .unwrap();
    assert!(
        bind_out.status.success(),
        "{}",
        String::from_utf8_lossy(&bind_out.stderr)
    );

    // List bindings.
    let list_out = Command::new(voxid_bin())
        .args([
            "--config",
            cfg_path.to_str().unwrap(),
            "obs",
            "list-bindings",
        ])
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let list_txt = String::from_utf8_lossy(&list_out.stdout);
    assert!(list_txt.contains("Chat"));
    assert!(list_txt.contains("snapshot=talk"));
    assert!(list_txt.contains("profile=moe-voice"));

    // Status output must mask both env secret and inline password.
    let env_secret = "cli-env-secret-999";
    let status_out = Command::new(voxid_bin())
        .env("VOXID_TEST_OBS_CLI_SECRET", env_secret)
        .args(["--config", cfg_path.to_str().unwrap(), "obs", "status"])
        .output()
        .unwrap();
    assert!(status_out.status.success());
    let status_txt = String::from_utf8_lossy(&status_out.stdout);
    assert!(status_txt.contains("VOXID_TEST_OBS_CLI_SECRET (set)"));
    assert!(status_txt.contains("[REDACTED]"));
    assert!(status_txt.contains("scene_bindings: 1"));
    assert!(!status_txt.contains(env_secret));
    assert!(!status_txt.contains("inline-secret-value"));

    // Unbind removes the entry.
    let unbind_out = Command::new(voxid_bin())
        .args([
            "--config",
            cfg_path.to_str().unwrap(),
            "obs",
            "unbind",
            "--scene",
            "Chat",
        ])
        .output()
        .unwrap();
    assert!(unbind_out.status.success());

    let list_after = Command::new(voxid_bin())
        .args([
            "--config",
            cfg_path.to_str().unwrap(),
            "obs",
            "list-bindings",
        ])
        .output()
        .unwrap();
    assert!(list_after.status.success());
    assert!(
        String::from_utf8_lossy(&list_after.stdout)
            .trim()
            .is_empty()
    );

    // Help output exposes expected subcommands.
    let help_out = Command::new(voxid_bin())
        .args(["obs", "--help"])
        .output()
        .unwrap();
    assert!(help_out.status.success());
    let help_txt = String::from_utf8_lossy(&help_out.stdout);
    for sub in ["status", "set", "bind", "unbind", "list-bindings"] {
        assert!(
            help_txt.contains(sub),
            "missing `{sub}` in help: {help_txt}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
