//! Integration tests for ADR 0085 CLI profile expression parameters
//! (`--breathiness`, `--tilt`, `presets`, and `--help`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use voxid::fs as vfs;

const BIN: &str = env!("CARGO_BIN_EXE_voxid");

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "voxid-adr0085-cli-{label}-{}-{n}",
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

fn voxid_cmd(cfg_path: &Path, rt_dir: &Path) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.env("VOXID_CONFIG", cfg_path);
    cmd.env("VOXID_RUNTIME_DIR", rt_dir);
    cmd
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
fn adr0085_i3_a4_cli_profile_set_breathiness_and_tilt() {
    let tmp = TempDir::new("vc-expr");
    let cfg_path = tmp.path().join("config.toml");
    let rt_dir = tmp.path().join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    // 1. `voxid profile set --help` lists --breathiness and --tilt
    let help_out = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "set", "--help"])
        .output()
        .unwrap();
    assert_success(&help_out);
    let help_stdout = String::from_utf8_lossy(&help_out.stdout);
    assert!(help_stdout.contains("--breathiness <PCT>"));
    assert!(help_stdout.contains("--tilt <DB>"));

    // 2. `voxid profile presets` shows updated MoeVoice defaults
    let presets_out = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "presets"])
        .output()
        .unwrap();
    assert_success(&presets_out);
    let presets_stdout = String::from_utf8_lossy(&presets_out.stdout);
    assert!(presets_stdout.contains("moe-voice"));
    assert!(presets_stdout.contains("breath=18%"));
    assert!(presets_stdout.contains("tilt=+3.0dB"));

    // 3. Create profile from preset and update with --breathiness and --tilt (including negative value)
    let create_out = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "create", "my-moe", "--preset", "moe-voice"])
        .output()
        .unwrap();
    assert_success(&create_out);

    let set_out = voxid_cmd(&cfg_path, &rt_dir)
        .args([
            "profile",
            "set",
            "my-moe",
            "--breathiness",
            "12",
            "--tilt",
            "-2.5",
        ])
        .output()
        .unwrap();
    assert_success(&set_out);
    let set_stdout = String::from_utf8_lossy(&set_out.stdout);
    assert!(set_stdout.contains("breath=12%"));
    assert!(set_stdout.contains("tilt=-2.5dB"));

    let loaded = vfs::load_profile(&cfg_path, "my-moe").unwrap();
    assert_eq!(loaded.params.breathiness_pct, 12.0);
    assert_eq!(loaded.params.spectral_tilt_db, -2.5);
    assert_eq!(loaded.params.pitch_semitones, 8.5);

    // 4. Out-of-range values fail without mutating the saved profile
    let bad_breath = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "set", "my-moe", "--breathiness", "120"])
        .output()
        .unwrap();
    assert!(!bad_breath.status.success());

    let bad_tilt = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "set", "my-moe", "--tilt", "-8.0"])
        .output()
        .unwrap();
    assert!(!bad_tilt.status.success());

    let after_err = vfs::load_profile(&cfg_path, "my-moe").unwrap();
    assert_eq!(after_err.params.breathiness_pct, 12.0);
    assert_eq!(after_err.params.spectral_tilt_db, -2.5);
}
