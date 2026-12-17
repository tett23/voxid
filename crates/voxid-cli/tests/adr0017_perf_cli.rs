//! CLI integration tests for ADR 0017 `voxid perf`
//! (docs/adr/0017-embedded-profiler-and-telemetry.md).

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
            "voxid-adr0017-cli-{label}-{}-{n}",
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

fn voxid(runtime_dir: &Path) -> Command {
    let mut command = Command::new(BIN);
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
fn adr0017_a3_a4_cli_perf_report_and_bench_workflow() {
    let tmp = TempDir::new("perf");
    let runtime_dir = tmp.path().join("runtime");
    fs::create_dir_all(&runtime_dir).unwrap();

    // `voxid perf --help`
    let help = voxid(&runtime_dir)
        .args(["perf", "--help"])
        .output()
        .unwrap();
    assert_success(&help);
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("status"));
    assert!(help_text.contains("bench"));
    assert!(help_text.contains("report"));

    // `voxid perf bench --blocks 64 --format text`
    let bench_text = voxid(&runtime_dir)
        .args(["perf", "bench", "--blocks", "64", "--format", "text"])
        .output()
        .unwrap();
    assert_success(&bench_text);
    let bench_stdout = String::from_utf8_lossy(&bench_text.stdout);
    assert!(bench_stdout.contains("64") || bench_stdout.contains("blocks"));

    // `voxid perf bench --blocks 64 --format json`
    let bench_json = voxid(&runtime_dir)
        .args(["perf", "bench", "--blocks", "64", "--format", "json"])
        .output()
        .unwrap();
    assert_success(&bench_json);
    let json_stdout = String::from_utf8_lossy(&bench_json.stdout);
    let parsed: serde_json::Value =
        serde_json::from_str(json_stdout.trim()).expect("bench json output must be valid JSON");
    assert_eq!(parsed["block_histogram"]["total_blocks"], 64);

    // `voxid perf bench --blocks 32 --format chrome-trace --out <tmp>/trace.json`
    let trace_path = tmp.path().join("trace.json");
    let bench_trace = voxid(&runtime_dir)
        .args([
            "perf",
            "bench",
            "--blocks",
            "32",
            "--format",
            "chrome-trace",
            "--out",
            trace_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_success(&bench_trace);
    let trace_contents = fs::read_to_string(&trace_path).expect("trace.json must exist");
    let trace_json: serde_json::Value =
        serde_json::from_str(&trace_contents).expect("chrome-trace must be valid JSON");
    assert!(trace_json["traceEvents"].is_array());

    // `voxid perf bench --blocks 32 --format json --snapshot --snapshot-dir <tmp>/snapshots`
    let snap_dir = tmp.path().join("snapshots");
    let bench_snap = voxid(&runtime_dir)
        .args([
            "perf",
            "bench",
            "--blocks",
            "32",
            "--format",
            "json",
            "--snapshot",
            "--snapshot-dir",
            snap_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_success(&bench_snap);
    let entries: Vec<_> = fs::read_dir(&snap_dir)
        .expect("snapshot dir created")
        .filter_map(Result::ok)
        .collect();
    assert_eq!(entries.len(), 1, "snapshot file must be written");
}
