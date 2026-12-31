//! Process tests for root ADR 0247: `voxid` commands that change `config.toml` at the same time.

#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use voxid::config::{
    AudioGraphConfig, ConfigProfile, GraphNodeConfig, GraphNodeKind, InputDevice, NodePosition,
    VoiceProfileConfig, VoiceTuningMode, VoxidConfig,
};
use voxid::edit;
use voxid::fs::{ConfigLock, load_config, load_profile, save_config, save_profile};

use common::isolated_voxid;

struct Case {
    dir: PathBuf,
    path: PathBuf,
}

impl Case {
    fn new(label: &str) -> Self {
        // Unix socket paths have a short limit, which the macOS temporary directory uses up.
        let base = if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!("vx247-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("conf")).unwrap();
        let path = dir.join("conf/config.toml");
        Self { dir, path }
    }

    fn with_config(label: &str) -> Self {
        let case = Self::new(label);
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
        cfg.inputs.push(InputDevice::new("mic-2", "Mic 2"));
        save_config(&case.path, &cfg).unwrap();
        case
    }

    fn voxid(&self, args: &[&str]) -> Command {
        let mut command = isolated_voxid(&self.dir);
        command.arg("--config").arg(&self.path).args(args);
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.voxid(args).output().unwrap()
    }

    fn config(&self) -> VoxidConfig {
        load_config(&self.path).unwrap().unwrap()
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Changes the gain of `mic-1` as another program does. It does not wait, so it fails if the
/// command keeps the lock during its request (`I3`).
#[cfg(unix)]
fn other_writer_sets_gain(path: &Path) {
    let lock = ConfigLock::acquire(path, Duration::ZERO).unwrap();
    let mut cfg = lock.load_config().unwrap().unwrap();
    cfg.inputs[0].gain_db = -6.0;
    lock.save_config(&cfg).unwrap();
}

#[test]
fn adr0247_i7_reading_commands_neither_wait_nor_create_the_lock_file() {
    let case = Case::with_config("read");
    let lock_file = case.dir.join("conf/.config.toml.lock");
    let commands: [&[&str]; 4] = [
        &["devices", "list"],
        &["group", "list"],
        &["config-profile", "list"],
        &["record", "dir"],
    ];
    fs::remove_file(&lock_file).unwrap();
    for args in commands {
        assert!(case.run(args).status.success(), "{args:?}");
        assert!(!lock_file.exists(), "{args:?}");
    }
    let _held = ConfigLock::acquire(&case.path, Duration::ZERO).unwrap();
    for args in commands {
        assert!(case.run(args).status.success(), "{args:?}");
    }
}

#[test]
fn adr0247_i4_command_gives_up_on_a_held_lock_and_changes_nothing() {
    let case = Case::with_config("held");
    let before = fs::read(&case.path).unwrap();
    let _held = ConfigLock::acquire(&case.path, Duration::ZERO).unwrap();
    let out = case.run(&["devices", "mute", "--id", "mic-2"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim_end(),
        format!(
            "voxid: error: `{}` is being changed by another program (waited 5 s); nothing was changed",
            case.path.display()
        )
    );
    assert_eq!(fs::read(&case.path).unwrap(), before);
}

/// Two series of commands start from no file and add devices at the same time.
#[test]
fn adr0247_a2_i1_concurrent_commands_keep_every_added_input() {
    const PER_SERIES: usize = 12;
    let case = Case::new("add");
    std::thread::scope(|scope| {
        for series in ["a", "b"] {
            let case = &case;
            scope.spawn(move || {
                for i in 0..PER_SERIES {
                    let id = format!("{series}-{i}");
                    let out = case.run(&["devices", "add", "--kind", "virtual", "--id", &id]);
                    assert!(out.status.success(), "{out:?}");
                }
            });
        }
    });
    assert_eq!(case.config().inputs.len(), 2 * PER_SERIES);
}

fn case_with_voice_profile(label: &str) -> Case {
    let case = Case::with_config(label);
    let profile = edit::create_voice_profile("warm", None, VoiceTuningMode::Manual).unwrap();
    save_profile(&case.path, &profile).unwrap();
    case
}

fn write_voice_profile(path: &Path, profile: &VoiceProfileConfig) {
    let file = voxid::fs::profile_path(path, &profile.id).unwrap();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, profile.to_toml_string().unwrap()).unwrap();
}

/// Runs `args` while another program holds the lock. `other_write` ends the change of that program
/// after a command that does not wait would have finished.
fn run_during_other_change(case: &Case, args: &[&str], other_write: impl FnOnce()) -> Output {
    let held = ConfigLock::acquire(&case.path, Duration::ZERO).unwrap();
    let mut child = case
        .voxid(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() && started.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(10));
    }
    other_write();
    drop(held);
    child.wait_with_output().unwrap()
}

#[test]
fn adr0247_i1_voice_profile_change_keeps_the_change_of_another_writer() {
    let commands: [(&str, &[&str]); 2] = [
        ("vp-set", &["profile", "set", "warm", "--pitch", "3"]),
        (
            "vp-calibrate",
            &["profile", "calibrate", "warm", "--input", "mic-1"],
        ),
    ];
    for (label, args) in commands {
        let case = case_with_voice_profile(label);
        let mut other = load_profile(&case.path, "warm").unwrap();
        other.name = "Renamed".to_string();
        let out = run_during_other_change(&case, args, || write_voice_profile(&case.path, &other));
        assert!(out.status.success(), "{args:?}: {out:?}");
        let profile = load_profile(&case.path, "warm").unwrap();
        assert_eq!(profile.name, "Renamed", "{args:?}");
        assert!(
            profile.params.pitch_semitones == 3.0 || profile.baseline.is_some(),
            "{args:?}"
        );
    }
}

#[test]
fn adr0247_i1_changing_the_active_voice_profile_updates_both_files() {
    let case = case_with_voice_profile("vp-active");
    let mut other = case.config();
    other.active_profile = Some("warm".to_string());
    other.inputs[0].gain_db = -6.0;
    other.graph = Some(AudioGraphConfig {
        nodes: vec![GraphNodeConfig {
            id: "vc-1".to_string(),
            kind: GraphNodeKind::VoiceConversion,
            label: None,
            device_id: None,
            enabled: true,
            bypass: false,
            position: NodePosition { x: 0.0, y: 0.0 },
            params: BTreeMap::new(),
        }],
        edges: Vec::new(),
        node_groups: Vec::new(),
    });
    let other = other.to_toml_string().unwrap();

    let out = run_during_other_change(&case, &["profile", "set", "warm", "--pitch", "3"], || {
        fs::write(&case.path, &other).unwrap()
    });

    assert!(out.status.success(), "{out:?}");
    let profile = load_profile(&case.path, "warm").unwrap();
    assert_eq!(profile.params.pitch_semitones, 3.0);
    let cfg = case.config();
    assert_eq!(cfg.active_profile.as_deref(), Some("warm"));
    assert_eq!(cfg.inputs[0].gain_db, -6.0);
    let node = &cfg.graph.unwrap().nodes[0];
    assert_eq!(node.params["pitch_semitones"].as_float(), Some(3.0));
}

#[test]
fn adr0247_i1_voice_profile_create_does_not_replace_a_new_file() {
    let case = Case::with_config("vp-create");
    let other =
        edit::create_voice_profile("warm", Some("Other"), VoiceTuningMode::Sampled).unwrap();
    let out = run_during_other_change(&case, &["profile", "create", "warm"], || {
        write_voice_profile(&case.path, &other);
    });
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(load_profile(&case.path, "warm").unwrap().name, "Other");
}

#[test]
fn adr0247_i1_voice_profile_that_became_active_is_not_deleted() {
    let case = case_with_voice_profile("vp-delete");
    let mut other = case.config();
    other.active_profile = Some("warm".to_string());
    let other = other.to_toml_string().unwrap();
    let out = run_during_other_change(&case, &["profile", "delete", "warm"], || {
        fs::write(&case.path, &other).unwrap();
    });
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(load_profile(&case.path, "warm").is_ok());
}

#[test]
fn adr0247_i4_voice_profile_command_gives_up_on_a_held_lock_and_changes_nothing() {
    let case = case_with_voice_profile("vp-held");
    let file = voxid::fs::profile_path(&case.path, "warm").unwrap();
    let before = fs::read(&file).unwrap();
    let _held = ConfigLock::acquire(&case.path, Duration::ZERO).unwrap();
    let out = case.run(&["profile", "set", "warm", "--pitch", "3"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(fs::read(&file).unwrap(), before);
}

#[cfg(unix)]
mod refused {
    use voxid::engine::{IpcRequest, IpcResponse, IpcServer, engine_endpoint, ensure_private_dir};

    use super::*;

    /// Runs `args` against a daemon that refuses the change after `before_refusal`.
    fn run_refused(case: &Case, args: &[&str], before_refusal: impl FnOnce(&Path)) -> Output {
        run_refused_with("refused", case, args, before_refusal)
    }

    fn run_refused_with(
        code: &str,
        case: &Case,
        args: &[&str],
        before_refusal: impl FnOnce(&Path),
    ) -> Output {
        let runtime_dir = case.dir.join("rt");
        ensure_private_dir(&runtime_dir).unwrap();
        let server = IpcServer::bind(engine_endpoint(&runtime_dir)).unwrap();
        let mut child = case
            .voxid(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut before_refusal = Some(before_refusal);
        while child.try_wait().unwrap().is_none() {
            let _ = server.poll(|req| match req {
                IpcRequest::Hello { .. } => IpcResponse::Ok,
                _ => {
                    if let Some(before_refusal) = before_refusal.take() {
                        before_refusal(&case.path);
                    }
                    IpcResponse::Error {
                        code: code.to_string(),
                        message: "refused by the test".to_string(),
                    }
                }
            });
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(before_refusal.is_none(), "the command sent no request");
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("refused by the test"));
        out
    }

    #[test]
    fn adr0247_i2_i3_refused_change_is_undone_and_the_other_change_stays() {
        let case = Case::with_config("undo");
        run_refused(
            &case,
            &["devices", "mute", "--id", "mic-2"],
            other_writer_sets_gain,
        );
        let cfg = case.config();
        assert_eq!(cfg.inputs[0].gain_db, -6.0);
        assert!(!cfg.inputs[1].mute);
    }

    #[test]
    fn adr0300_i1_undo_keeps_the_stops_that_the_daemon_applied() {
        for has_other_writer in [false, true] {
            let case = Case::with_config("stops");
            let mut show = case.config();
            show.inputs[0].enabled = false;
            show.inputs[1].mute = true;
            show.inputs[1].gain_db = -3.0;
            fs::create_dir_all(case.dir.join("conf/config-profiles")).unwrap();
            fs::write(
                case.dir.join("conf/config-profiles/show.toml"),
                ConfigProfile::from_config("show", "Show", None, false, &show)
                    .to_toml_string()
                    .unwrap(),
            )
            .unwrap();
            run_refused_with(
                "only_stops_applied",
                &case,
                &["config-profile", "switch", "show"],
                |path| {
                    if has_other_writer {
                        other_writer_sets_gain(path);
                    }
                },
            );
            let cfg = case.config();
            assert_eq!(cfg.active_config_profile, None);
            assert!(!cfg.inputs[0].enabled);
            assert!(cfg.inputs[1].mute);
            assert_eq!(cfg.inputs[1].gain_db, 0.0);
            let gain = if has_other_writer { -6.0 } else { 0.0 };
            assert_eq!(cfg.inputs[0].gain_db, gain);
        }
    }

    #[test]
    fn adr0247_i2_i3_refused_profile_switch_keeps_the_other_change() {
        let case = Case::with_config("switch");
        let mut show = case.config();
        show.inputs[1].mute = true;
        fs::create_dir_all(case.dir.join("conf/config-profiles")).unwrap();
        fs::write(
            case.dir.join("conf/config-profiles/show.toml"),
            ConfigProfile::from_config("show", "Show", None, false, &show)
                .to_toml_string()
                .unwrap(),
        )
        .unwrap();
        run_refused(
            &case,
            &["config-profile", "switch", "show"],
            other_writer_sets_gain,
        );
        let cfg = case.config();
        assert_eq!(cfg.active_config_profile, None);
        assert_eq!(cfg.inputs[0].gain_db, -6.0);
        assert!(!cfg.inputs[1].mute);
    }

    /// The other writer gets the lock while the command waits for the daemon.
    #[test]
    fn adr0247_i2_i3_refused_voice_profile_change_keeps_the_other_change() {
        let case = case_with_voice_profile("vp-undo");
        assert!(case.run(&["profile", "use", "warm"]).status.success());
        run_refused(&case, &["profile", "set", "warm", "--pitch", "3"], |path| {
            other_writer_sets_gain(path);
            let mut profile = load_profile(path, "warm").unwrap();
            profile.name = "Renamed".to_string();
            write_voice_profile(path, &profile);
        });
        assert_eq!(case.config().inputs[0].gain_db, -6.0);
        let profile = load_profile(&case.path, "warm").unwrap();
        assert_eq!(profile.name, "Renamed");
        // Only `config.toml` is undone.
        assert_eq!(profile.params.pitch_semitones, 3.0);
    }

    #[test]
    fn adr0247_i2_change_that_cannot_be_undone_is_reported() {
        let case = Case::with_config("stuck");
        let out = run_refused(&case, &["devices", "mute", "--id", "mic-2"], |path| {
            fs::write(path, "inputs = [").unwrap();
        });
        let stderr = String::from_utf8_lossy(&out.stderr);
        let warning = format!(
            "voxid: warning: could not undo the change in `{}`",
            case.path.display()
        );
        assert!(stderr.starts_with(&warning), "{stderr}");
        assert_eq!(fs::read_to_string(&case.path).unwrap(), "inputs = [");
    }

    #[test]
    fn adr0247_i2_refused_change_alone_restores_the_original_bytes() {
        let case = Case::with_config("bytes");
        let original = format!("# note\n{}", fs::read_to_string(&case.path).unwrap());
        fs::write(&case.path, &original).unwrap();
        run_refused(&case, &["devices", "mute", "--id", "mic-2"], |_| {});
        assert_eq!(fs::read_to_string(&case.path).unwrap(), original);
    }

    #[test]
    fn adr0247_i2_refused_first_change_leaves_no_file() {
        let case = Case::new("first");
        run_refused(
            &case,
            &["devices", "add", "--kind", "virtual", "--id", "mic-1"],
            |_| {},
        );
        assert!(!case.path.exists());
    }
}
