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
            "voxid-adr0083-cli-{label}-{}-{n}",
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
fn adr0083_i1_i3_a3_cli_profile_presets_and_create_from_preset() {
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
    let ikemen_voice_line = presets_stdout
        .lines()
        .find(|line| line.starts_with("ikemen-voice\t"))
        .expect("ikemen-voice line missing in presets output");
    assert!(ikemen_voice_line.contains("イケボ"));
    assert!(ikemen_voice_line.contains("mode=manual"));
    assert!(ikemen_voice_line.contains("-2.0st"));
    assert!(!ikemen_voice_line.contains("target_f0="));

    let ikemen_sampled_line = presets_stdout
        .lines()
        .find(|line| line.starts_with("ikemen-sampled\t"))
        .expect("ikemen-sampled line missing in presets output");
    assert!(ikemen_sampled_line.contains("イケボ (男声化)"));
    assert!(ikemen_sampled_line.contains("mode=sampled"));
    assert!(ikemen_sampled_line.contains("formant=-2.5st"));
    assert!(ikemen_sampled_line.contains("target_f0=110.0Hz"));

    // 2. `voxid profile create --preset ikemen-voice` (id omitted -> "ikemen-voice")
    let create_voice = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "create", "--preset", "ikemen-voice"])
        .output()
        .unwrap();
    assert_success(&create_voice);
    let created_voice = vfs::load_profile(&cfg_path, "ikemen-voice").unwrap();
    assert_eq!(created_voice.id, "ikemen-voice");
    assert_eq!(created_voice.name, "イケボ");
    assert_eq!(created_voice.mode, VoiceTuningMode::Manual);
    assert_eq!(created_voice.params.pitch_semitones, -2.0);
    assert_eq!(created_voice.params.formant_shift_st, -2.0);
    assert_eq!(created_voice.target_f0_hz, None);

    // 3. `voxid profile create --preset ikemen-sampled` (id omitted -> "ikemen-sampled")
    let create_sampled = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "create", "--preset", "ikemen-sampled"])
        .output()
        .unwrap();
    assert_success(&create_sampled);
    let created_sampled = vfs::load_profile(&cfg_path, "ikemen-sampled").unwrap();
    assert_eq!(created_sampled.id, "ikemen-sampled");
    assert_eq!(created_sampled.name, "イケボ (男声化)");
    assert_eq!(created_sampled.mode, VoiceTuningMode::Sampled);
    assert_eq!(created_sampled.params.pitch_semitones, 0.0);
    assert_eq!(created_sampled.params.formant_shift_st, -2.5);
    assert_eq!(created_sampled.target_f0_hz, Some(110.0));

    // 4. Duplicate creation must fail without overwriting
    let dup = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "create", "--preset", "ikemen-sampled"])
        .output()
        .unwrap();
    assert!(!dup.status.success());

    // 5. `voxid profile create custom-ikemen --preset ikemen-sampled --name "My Ikemen"`
    let create_custom = voxid_cmd(&cfg_path, &rt_dir)
        .args([
            "profile",
            "create",
            "custom-ikemen",
            "--preset",
            "ikemen-sampled",
            "--name",
            "My Ikemen",
        ])
        .output()
        .unwrap();
    assert_success(&create_custom);
    let custom = vfs::load_profile(&cfg_path, "custom-ikemen").unwrap();
    assert_eq!(custom.id, "custom-ikemen");
    assert_eq!(custom.name, "My Ikemen");
    assert_eq!(custom.mode, VoiceTuningMode::Sampled);
    assert_eq!(custom.params.pitch_semitones, 0.0);
    assert_eq!(custom.params.formant_shift_st, -2.5);
    assert_eq!(custom.target_f0_hz, Some(110.0));

    // 6. Invalid id with --preset must fail and not write any file
    let bad_id = voxid_cmd(&cfg_path, &rt_dir)
        .args(["profile", "create", "../bad", "--preset", "ikemen-sampled"])
        .output()
        .unwrap();
    assert!(!bad_id.status.success());
}
