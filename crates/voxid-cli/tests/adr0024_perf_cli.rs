//! CLI integration tests for ADR 0024 `voxid perf` p99_upper_ns and rt_schedule output
//! (docs/adr/0024-audio-workgroup-and-rt-scheduling.md).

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
            "voxid-adr0024-cli-{label}-{}-{n}",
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
fn adr0024_a3_cli_perf_includes_p99_upper_ns_and_rt_schedule() {
    let tmp = TempDir::new("perf");
    let runtime_dir = tmp.path().join("runtime");
    fs::create_dir_all(&runtime_dir).unwrap();

    let bench_text = voxid(&runtime_dir)
        .args([
            "perf", "bench", "--blocks", "64", "--frames", "64", "--format", "text",
        ])
        .output()
        .unwrap();
    assert_success(&bench_text);
    let text_stdout = String::from_utf8_lossy(&bench_text.stdout);
    assert!(
        text_stdout.contains("p99_upper="),
        "text output must include p99_upper: {text_stdout}"
    );
    assert!(
        text_stdout.contains("RtSchedule:"),
        "text output must include RtSchedule: {text_stdout}"
    );

    let bench_json = voxid(&runtime_dir)
        .args([
            "perf", "bench", "--blocks", "64", "--frames", "64", "--format", "json",
        ])
        .output()
        .unwrap();
    assert_success(&bench_json);
    let json_stdout = String::from_utf8_lossy(&bench_json.stdout);
    let parsed: serde_json::Value =
        serde_json::from_str(json_stdout.trim()).expect("bench json output must be valid JSON");
    assert!(
        parsed["block_histogram"]["p99_upper_ns"].is_u64(),
        "json output must include block_histogram.p99_upper_ns: {parsed}"
    );
    assert!(
        parsed.get("rt_schedule").is_some(),
        "json output must include rt_schedule key: {parsed}"
    );
}
