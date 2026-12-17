use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use voxid::config::VoiceTuningMode;
use voxid::fs as vfs;

const BIN: &str = env!("CARGO_BIN_EXE_voxid");

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "voxid-adr0069-cli-{label}-{}-{n}",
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
fn adr0069_i1_i3_a3_cli_profile_presets_and_create_from_preset() {
    let tmp = TempDir::new("presets");
    let cfg_path = tmp.path().join("config.toml");
    let rt_dir = tmp.path().join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    // 1. `voxid profile presets`
    let presets_out = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "presets"])
        .output()
        .unwrap();
    assert_success(&presets_out);
    let presets_stdout = String::from_utf8_lossy(&presets_out.stdout);
    assert!(presets_stdout.contains("moe-voice"));
    assert!(presets_stdout.contains("萌え声"));
    assert!(presets_stdout.contains("manual"));
    assert!(presets_stdout.contains("+5.0"));
    assert!(presets_stdout.contains("+3.5"));

    // 2. `voxid profile create --preset moe-voice` (id omitted -> "moe-voice")
    let create_default = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "create", "--preset", "moe-voice"])
        .output()
        .unwrap();
    assert_success(&create_default);
    let created = vfs::load_profile(&cfg_path, "moe-voice").unwrap();
    assert_eq!(created.id, "moe-voice");
    assert_eq!(created.name, "萌え声");
    assert_eq!(created.mode, VoiceTuningMode::Manual);
    assert_eq!(created.params.pitch_semitones, 5.0);
    assert_eq!(created.params.formant_shift_st, 3.5);

    // 3. Duplicate creation must fail without overwriting
    let dup = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "create", "--preset", "moe-voice"])
        .output()
        .unwrap();
    assert!(!dup.status.success());

    // 4. `voxid profile create custom-moe --preset moe-voice --name "My Moe"`
    let create_custom = voxid_cmd(&cfg_path, &rt_dir)
        .args([
            "profile",
            "create",
            "custom-moe",
            "--preset",
            "moe-voice",
            "--name",
            "My Moe",
        ])
        .output()
        .unwrap();
    assert_success(&create_custom);
    let custom = vfs::load_profile(&cfg_path, "custom-moe").unwrap();
    assert_eq!(custom.id, "custom-moe");
    assert_eq!(custom.name, "My Moe");
    assert_eq!(custom.params.pitch_semitones, 5.0);
    assert_eq!(custom.params.formant_shift_st, 3.5);

    // 5. Invalid id with --preset must fail and not write any file
    let bad_id = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "create", "../bad", "--preset", "moe-voice"])
        .output()
        .unwrap();
    assert!(!bad_id.status.success());

    // 6. Missing both ID and --preset must fail
    let missing_both = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "create"])
        .output()
        .unwrap();
    assert!(!missing_both.status.success());
}
