//! Process tests for root ADR 0247: `voxid` commands that change `config.toml` at the same time.

#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use voxid::config::{ConfigProfile, InputDevice, VoxidConfig};
use voxid::fs::{ConfigLock, load_config, save_config};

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

#[cfg(unix)]
mod refused {
    use voxid::engine::{IpcRequest, IpcResponse, IpcServer, engine_endpoint, ensure_private_dir};

    use super::*;

    /// Runs `args` against a daemon that refuses the change after `before_refusal`.
    fn run_refused(case: &Case, args: &[&str], before_refusal: impl FnOnce(&Path)) -> Output {
        let runtime_dir = case.dir.join("rt");
        ensure_private_dir(&runtime_dir).unwrap();
        let server = IpcServer::bind(engine_endpoint(&runtime_dir)).unwrap();
        let mut child = case
            .voxid(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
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
                        code: "refused".to_string(),
                        message: "refused by the test".to_string(),
                    }
                }
            });
            std::thread::sleep(std::time::Duration::from_millis(2));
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
