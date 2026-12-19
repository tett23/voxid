//! CLI tests for root ADR 0170: `voxid chain` export/import subcommands.

#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::chain::{FORBIDDEN_KEYS, MAX_CHAIN_BYTES};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig, WindowBoundsConfig,
};
use voxid::fs::save_config;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn voxid_bin() -> &'static str {
    env!("CARGO_BIN_EXE_voxid")
}

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0170-cli-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0170_i1_i2_i4_a4_chain_cli_export_import_stdin_and_dry_run() {
    let dir = temp_dir("chain");
    let rt = dir.join("rt");
    let src_cfg_path = dir.join("sender.toml");
    let dst_cfg_path = dir.join("receiver.toml");
    let export_path = dir.join("streamer-mic.voxid-chain.toml");

    // Verify exact `voxid chain --help` output from ADR 0170.
    let help = Command::new(voxid_bin())
        .args(["chain", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let help_txt = String::from_utf8_lossy(&help.stdout).replace("voxid.exe", "voxid");
    assert_eq!(
        help_txt,
        "\
Export and import hardware-independent portable DSP chain presets (*.voxid-chain.toml)

Usage: voxid chain <COMMAND>

Commands:
  export  Export the current DSP chain without hardware UIDs, local paths, or secrets
  import  Validate, map slots, and import a portable DSP chain preset from a file or stdin

Options:
  -h, --help  Print help
"
    );

    // Build sender config with secrets and DSP graph (NoiseGate -> Reverb).
    let mut sender = VoxidConfig::default();
    let mut s_mic = InputDevice::new("sender-mic", "Sender Mic");
    s_mic.driver_device = Some("UID-SENDER-MIC".to_string());
    sender.inputs.push(s_mic);
    let mut s_out = OutputDevice::new("sender-out", "Sender Out");
    s_out.driver_device = Some("UID-SENDER-OUT".to_string());
    sender.outputs.push(s_out);
    sender.local_bridge.auth_token = Some("sender-secret-token".to_string());
    sender.obs_websocket.password = Some("sender-obs-password".to_string());
    sender.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "in-s".to_string(),
                kind: GraphNodeKind::Input,
                label: Some("UID-SENDER-MIC".to_string()),
                device_id: Some("sender-mic".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "gate-1".to_string(),
                kind: GraphNodeKind::NoiseGate,
                label: Some("Gate".to_string()),
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 200.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "reverb-1".to_string(),
                kind: GraphNodeKind::Reverb,
                label: Some("Room".to_string()),
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 360.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "out-s".to_string(),
                kind: GraphNodeKind::Output,
                label: Some("UID-SENDER-OUT".to_string()),
                device_id: Some("sender-out".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 520.0, y: 80.0 },
                params: BTreeMap::new(),
            },
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "in-s".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "gate-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "gate-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "reverb-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "reverb-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "out-s".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: Vec::new(),
    });
    save_config(&src_cfg_path, &sender).unwrap();

    // 1. Export
    let exp = Command::new(voxid_bin())
        .env_remove("VOXID_CONFIG")
        .env("VOXID_RUNTIME_DIR", &rt)
        .arg("--config")
        .arg(&src_cfg_path)
        .args([
            "chain",
            "export",
            "--out",
            export_path.to_str().unwrap(),
            "--name",
            "Streamer Clean Mic",
            "--author",
            "Audio Team",
            "--include-howling-guard",
        ])
        .output()
        .unwrap();
    assert!(
        exp.status.success(),
        "{}",
        String::from_utf8_lossy(&exp.stderr)
    );
    let exported_toml = fs::read_to_string(&export_path).unwrap();
    for key in FORBIDDEN_KEYS {
        assert!(!exported_toml.contains(key), "leaked `{key}`");
    }
    assert!(!exported_toml.contains("UID-SENDER-MIC"));
    assert!(!exported_toml.contains("sender-secret-token"));

    // Prepare receiver config.
    let mut receiver = VoxidConfig::default();
    receiver.inputs.push(InputDevice::new("usb-mic", "USB Mic"));
    receiver
        .outputs
        .push(OutputDevice::new("stream-bus", "Stream Bus"));
    receiver.window_bounds = Some(WindowBoundsConfig {
        x: 10.0,
        y: 20.0,
        width: 1280.0,
        height: 720.0,
        display_uuid: None,
    });
    receiver.local_bridge.auth_token = Some("receiver-token".to_string());
    save_config(&dst_cfg_path, &receiver).unwrap();
    let before_dst_toml = fs::read_to_string(&dst_cfg_path).unwrap();

    // 2. --dry-run without --map succeeds and leaves config untouched.
    let dry = Command::new(voxid_bin())
        .env_remove("VOXID_CONFIG")
        .env("VOXID_RUNTIME_DIR", &rt)
        .arg("--config")
        .arg(&dst_cfg_path)
        .args([
            "chain",
            "import",
            export_path.to_str().unwrap(),
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert!(
        dry.status.success(),
        "{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_out = String::from_utf8_lossy(&dry.stdout);
    assert!(dry_out.contains("Streamer Clean Mic"), "{dry_out}");
    assert!(dry_out.contains("Noise Gate"), "{dry_out}");
    assert!(dry_out.contains("Reverb"), "{dry_out}");
    assert!(dry_out.contains("mic-1"), "{dry_out}");
    assert!(dry_out.contains("out-1"), "{dry_out}");
    assert_eq!(fs::read_to_string(&dst_cfg_path).unwrap(), before_dst_toml);

    // 3. Invalid stdin (> MAX_CHAIN_BYTES) fails with plain error.
    let mut child = Command::new(voxid_bin())
        .env_remove("VOXID_CONFIG")
        .env("VOXID_RUNTIME_DIR", &rt)
        .arg("--config")
        .arg(&dst_cfg_path)
        .args(["chain", "import", "-", "--dry-run"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&vec![b' '; MAX_CHAIN_BYTES + 1])
        .unwrap();
    let oversized = child.wait_with_output().unwrap();
    assert!(!oversized.status.success());
    let oversized_err = String::from_utf8_lossy(&oversized.stderr);
    assert!(oversized_err.contains("256 KiB"), "{oversized_err}");
    assert!(!oversized_err.contains("serde"), "{oversized_err}");

    // 4. Forbidden key fails non-destructively with plain error.
    let bad_file = dir.join("bad.voxid-chain.toml");
    fs::write(
        &bad_file,
        "format_version = 1\nauth_token = \"oops\"\n[metadata]\nname = \"Bad\"\n",
    )
    .unwrap();
    let bad = Command::new(voxid_bin())
        .env_remove("VOXID_CONFIG")
        .env("VOXID_RUNTIME_DIR", &rt)
        .arg("--config")
        .arg(&dst_cfg_path)
        .args(["chain", "import", bad_file.to_str().unwrap(), "--dry-run"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let bad_err = String::from_utf8_lossy(&bad.stderr);
    assert!(bad_err.contains("auth_token"), "{bad_err}");
    assert!(!bad_err.contains("serde"), "{bad_err}");
    assert_eq!(fs::read_to_string(&dst_cfg_path).unwrap(), before_dst_toml);

    // 5. Missing --map fails non-destructively.
    let missing_map = Command::new(voxid_bin())
        .env_remove("VOXID_CONFIG")
        .env("VOXID_RUNTIME_DIR", &rt)
        .arg("--config")
        .arg(&dst_cfg_path)
        .args([
            "chain",
            "import",
            export_path.to_str().unwrap(),
            "--map",
            "mic-1=usb-mic",
        ])
        .output()
        .unwrap();
    assert!(!missing_map.status.success());
    assert_eq!(fs::read_to_string(&dst_cfg_path).unwrap(), before_dst_toml);

    // 6. Import from stdin with --as-config-profile succeeds and preserves machine-local settings.
    let mut child = Command::new(voxid_bin())
        .env_remove("VOXID_CONFIG")
        .env("VOXID_RUNTIME_DIR", &rt)
        .arg("--config")
        .arg(&dst_cfg_path)
        .args([
            "chain",
            "import",
            "-",
            "--map",
            "mic-1=usb-mic",
            "--map",
            "out-1=stream-bus",
            "--as-config-profile",
            "agency-mic",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(exported_toml.as_bytes())
        .unwrap();
    let imp = child.wait_with_output().unwrap();
    assert!(
        imp.status.success(),
        "{}",
        String::from_utf8_lossy(&imp.stderr)
    );

    let loaded = voxid::fs::load_config(&dst_cfg_path).unwrap().unwrap();
    assert_eq!(loaded.active_config_profile.as_deref(), Some("agency-mic"));
    assert_eq!(loaded.window_bounds, receiver.window_bounds);
    assert_eq!(
        loaded.local_bridge.auth_token.as_deref(),
        Some("receiver-token")
    );
    let profile_path = dir.join("config-profiles/agency-mic.toml");
    assert!(profile_path.exists());
    let profile_raw = fs::read_to_string(&profile_path).unwrap();
    assert!(!profile_raw.contains("window_bounds"));
    assert!(!profile_raw.contains("auth_token"));
    assert!(!profile_raw.contains("receiver-token"));

    let _ = fs::remove_dir_all(&dir);
}
