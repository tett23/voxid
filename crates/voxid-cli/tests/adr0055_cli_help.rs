//! CLI integration tests for ADR 0055 (`voxid help` human and AI JSON output)
//! (docs/adr/0055-cli-help-human-and-ai-json.md).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_voxid");

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "voxid-adr0055-cli-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn voxid(work_dir: &Path, runtime_dir: &Path) -> Command {
    let mut command = Command::new(BIN);
    command.current_dir(work_dir);
    command.env_remove("VOXID_CONFIG");
    command.env("VOXID_RUNTIME_DIR", runtime_dir);
    command
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "command failed ({}):\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn adr0055_i1_help_defaults_to_human_and_rejects_conflicting_flags() {
    let tmp = TempDir::new("i1");
    let rt = tmp.path().join("rt");
    fs::create_dir_all(&rt).unwrap();

    let default_help = voxid(tmp.path(), &rt).args(["help"]).output().unwrap();
    assert_success(&default_help);

    let human_help = voxid(tmp.path(), &rt)
        .args(["help", "--human"])
        .output()
        .unwrap();
    assert_success(&human_help);

    assert_eq!(default_help.stdout, human_help.stdout);
    let stdout = String::from_utf8(default_help.stdout).unwrap();
    assert!(stdout.contains("Usage: voxid"));
    assert!(stdout.contains("voxid help [<SUBCOMMAND>...] --ai"));

    let conflict = voxid(tmp.path(), &rt)
        .args(["help", "--human", "--ai"])
        .output()
        .unwrap();
    assert!(
        !conflict.status.success(),
        "expected non-zero exit for --human --ai conflict"
    );
    assert!(conflict.stdout.is_empty());
    assert!(!conflict.stderr.is_empty());
}

#[test]
fn adr0055_no_args_outputs_human_help_with_ai_hint_and_exits_zero() {
    let tmp = TempDir::new("no-args");
    let rt = tmp.path().join("rt");
    fs::create_dir_all(&rt).unwrap();

    let no_args = voxid(tmp.path(), &rt).output().unwrap();
    assert_success(&no_args);

    let help_human = voxid(tmp.path(), &rt)
        .args(["help", "--human"])
        .output()
        .unwrap();
    assert_success(&help_human);

    assert_eq!(no_args.stdout, help_human.stdout);
    let stdout = String::from_utf8(no_args.stdout).unwrap();
    assert!(stdout.contains("voxid help [<SUBCOMMAND>...] --ai"));
}

#[test]
fn adr0055_i2_help_ai_outputs_valid_json_for_root_and_nested_subcommands() {
    let tmp = TempDir::new("i2");
    let rt = tmp.path().join("rt");
    fs::create_dir_all(&rt).unwrap();

    // Root `voxid help --ai`
    let root_out = voxid(tmp.path(), &rt)
        .args(["help", "--ai"])
        .output()
        .unwrap();
    assert_success(&root_out);
    assert!(root_out.stderr.is_empty());
    let root_json: serde_json::Value =
        serde_json::from_slice(&root_out.stdout).expect("root --ai must emit valid JSON");
    assert_eq!(root_json["schema_version"], "1");
    assert_eq!(root_json["command"], "voxid");
    assert_eq!(root_json["path"], serde_json::json!(["voxid"]));
    assert!(root_json["about"].is_string());
    assert!(root_json["usage"].is_string());
    assert!(root_json["args"].is_array());
    assert!(root_json["options"].is_array());
    assert!(root_json["examples"].is_array());
    let subcommands = root_json["subcommands"].as_array().unwrap();
    let sub_names: Vec<&str> = subcommands
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    for expected in ["status", "devices", "bgm", "perf", "help"] {
        assert!(
            sub_names.contains(&expected),
            "missing subcommand `{expected}` in {sub_names:?}"
        );
    }

    // Nested `voxid help bgm switch --ai`
    let bgm_out = voxid(tmp.path(), &rt)
        .args(["help", "bgm", "switch", "--ai"])
        .output()
        .unwrap();
    assert_success(&bgm_out);
    let bgm_json: serde_json::Value =
        serde_json::from_slice(&bgm_out.stdout).expect("bgm switch --ai must emit valid JSON");
    assert_eq!(bgm_json["schema_version"], "1");
    assert_eq!(bgm_json["command"], "switch");
    assert_eq!(
        bgm_json["path"],
        serde_json::json!(["voxid", "bgm", "switch"])
    );
    let bgm_args = bgm_json["args"].as_array().unwrap();
    assert!(bgm_args.iter().any(|a| a["name"] == "track_id"));
    let bgm_opts = bgm_json["options"].as_array().unwrap();
    assert!(bgm_opts.iter().any(|o| o["long"] == "mode"));
    assert!(bgm_opts.iter().any(|o| o["long"] == "fade-seconds"));
    assert!(!bgm_json["examples"].as_array().unwrap().is_empty());

    // Nested `voxid help devices gain --ai`
    let gain_out = voxid(tmp.path(), &rt)
        .args(["help", "devices", "gain", "--ai"])
        .output()
        .unwrap();
    assert_success(&gain_out);
    let gain_json: serde_json::Value =
        serde_json::from_slice(&gain_out.stdout).expect("devices gain --ai must emit valid JSON");
    assert_eq!(gain_json["schema_version"], "1");
    assert_eq!(gain_json["command"], "gain");
    assert_eq!(
        gain_json["path"],
        serde_json::json!(["voxid", "devices", "gain"])
    );
    let gain_opts = gain_json["options"].as_array().unwrap();
    for expected in ["id", "kind", "db"] {
        assert!(
            gain_opts.iter().any(|o| o["long"] == expected),
            "missing option `{expected}` in {gain_opts:?}"
        );
    }
    assert!(!gain_json["examples"].as_array().unwrap().is_empty());

    // Nested `voxid help perf report --ai`
    let perf_out = voxid(tmp.path(), &rt)
        .args(["help", "perf", "report", "--ai"])
        .output()
        .unwrap();
    assert_success(&perf_out);
    let perf_json: serde_json::Value =
        serde_json::from_slice(&perf_out.stdout).expect("perf report --ai must emit valid JSON");
    assert_eq!(perf_json["schema_version"], "1");
    assert_eq!(perf_json["command"], "report");
    assert_eq!(
        perf_json["path"],
        serde_json::json!(["voxid", "perf", "report"])
    );
    assert!(!perf_json["examples"].as_array().unwrap().is_empty());
}

#[test]
fn adr0055_i3_help_unknown_subcommand_fails_with_nonzero_exit() {
    let tmp = TempDir::new("i3");
    let rt = tmp.path().join("rt");
    fs::create_dir_all(&rt).unwrap();

    for args in [
        vec!["help", "unknown-cmd"],
        vec!["help", "unknown-cmd", "--ai"],
        vec!["help", "devices", "unknown-sub", "--ai"],
    ] {
        let out = voxid(tmp.path(), &rt).args(&args).output().unwrap();
        assert!(
            !out.status.success(),
            "expected non-zero exit for {args:?}, got {}",
            out.status
        );
        assert!(
            out.stdout.is_empty(),
            "expected empty stdout for {args:?}, got:\n{}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(
            !out.stderr.is_empty(),
            "expected non-empty stderr for {args:?}"
        );
    }
}
