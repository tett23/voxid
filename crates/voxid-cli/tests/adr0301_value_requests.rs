//! Process tests for root ADR 0301: `devices enable`, `devices disable`, and `send set` name the
//! changed value to the daemon.

#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::{load_config, save_config};

use common::isolated_voxid;

struct Case {
    dir: PathBuf,
    path: PathBuf,
}

impl Case {
    /// `mic` is ON and `line` is OFF. There is no send.
    fn new(label: &str) -> Self {
        // Unix socket paths have a short limit, which the macOS temporary directory uses up.
        let base = if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!("vx301-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("conf")).unwrap();
        let path = dir.join("conf/config.toml");
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic", "Mic"));
        cfg.inputs.push(InputDevice::new("line", "Line"));
        cfg.inputs[1].enabled = false;
        cfg.outputs.push(OutputDevice::new("main", "Main"));
        save_config(&path, &cfg).unwrap();
        Self { dir, path }
    }

    fn voxid(&self, args: &[&str]) -> Command {
        let mut command = isolated_voxid(&self.dir);
        command.arg("--config").arg(&self.path).args(args);
        command
    }

    fn config(&self) -> VoxidConfig {
        load_config(&self.path).unwrap().unwrap()
    }

    fn is_on(&self, id: &str) -> bool {
        let cfg = self.config();
        cfg.inputs
            .iter()
            .any(|input| input.id == id && input.enabled)
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

const DISABLE: &[&str] = &["devices", "disable", "--id", "mic"];
const ENABLE: &[&str] = &["devices", "enable", "--id", "line", "--kind", "input"];
const SEND: &[&str] = &[
    "send", "set", "--input", "mic", "--output", "main", "--db", "-6",
];

#[test]
fn adr0301_i5_commands_work_without_a_daemon() {
    let case = Case::new("alone");
    for args in [DISABLE, ENABLE, SEND] {
        let out: Output = case.voxid(args).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
    }
    assert!(!case.is_on("mic"));
    assert!(case.is_on("line"));
    let sends = case.config().sends;
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].level_db, -6.0);
}

#[cfg(unix)]
mod with_daemon {
    use std::process::Stdio;
    use std::time::Duration;

    use voxid::engine::{IpcRequest, IpcResponse, IpcServer, engine_endpoint, ensure_private_dir};

    use super::*;

    /// Runs `args` against a daemon that answers the requests with an error of each code in turn,
    /// where `None` is success. Returns the requests.
    fn run_against(
        case: &Case,
        args: &[&str],
        answers: &[Option<&str>],
    ) -> (Output, Vec<IpcRequest>) {
        let runtime_dir = case.dir.join("rt");
        ensure_private_dir(&runtime_dir).unwrap();
        let server = IpcServer::bind(engine_endpoint(&runtime_dir)).unwrap();
        let mut child = case
            .voxid(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut requests = Vec::new();
        while child.try_wait().unwrap().is_none() {
            let _ = server.poll(|request| {
                if matches!(request, IpcRequest::Hello { .. }) {
                    return IpcResponse::Ok;
                }
                let answer = answers.get(requests.len()).copied();
                requests.push(request);
                match answer {
                    Some(None) => IpcResponse::Ok,
                    code => IpcResponse::Error {
                        code: code.flatten().unwrap_or("too_many_requests").to_string(),
                        message: "refused by the test".to_string(),
                    },
                }
            });
            std::thread::sleep(Duration::from_millis(2));
        }
        (child.wait_with_output().unwrap(), requests)
    }

    fn enabled(id: &str, kind: Option<&str>, enabled: bool) -> IpcRequest {
        IpcRequest::DevicesEnabled {
            id: id.to_string(),
            kind: kind.map(str::to_string),
            enabled,
        }
    }

    #[test]
    fn adr0301_i4_older_daemon_gets_a_reload() {
        for (args, request) in [
            (DISABLE, enabled("mic", None, false)),
            (ENABLE, enabled("line", Some("input"), true)),
        ] {
            // A daemon of today gets the value alone.
            let case = Case::new("today");
            let (out, requests) = run_against(&case, args, &[None]);
            assert!(out.status.success(), "{out:?}");
            assert_eq!(requests, std::slice::from_ref(&request));

            let case = Case::new("older");
            let (out, requests) = run_against(&case, args, &[Some("invalid_request"), None]);
            assert!(out.status.success(), "{out:?}");
            assert_eq!(requests, [request.clone(), IpcRequest::ReloadConfig]);
            assert_eq!((case.is_on("mic"), case.is_on("line")), {
                let is_enable = args == ENABLE;
                (is_enable, is_enable)
            });

            // The reload is asked for once, and its answer is final.
            for code in ["invalid_request", "reload_failed"] {
                let case = Case::new("older-refuses");
                let before = fs::read(&case.path).unwrap();
                let answers = [Some("invalid_request"), Some(code)];
                let (out, requests) = run_against(&case, args, &answers);
                assert_eq!(out.status.code(), Some(1), "{out:?}");
                assert_eq!(requests, [request.clone(), IpcRequest::ReloadConfig]);
                assert_eq!(fs::read(&case.path).unwrap(), before);
            }

            let case = Case::new("refuses");
            let before = fs::read(&case.path).unwrap();
            let (out, requests) = run_against(&case, args, &[Some("engine_error")]);
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            assert_eq!(requests, [request]);
            assert_eq!(fs::read(&case.path).unwrap(), before);
        }
    }

    /// Every daemon knows `SendSet`, so its refusal is final.
    #[test]
    fn adr0301_i4_only_the_new_request_is_followed_by_a_reload() {
        let mute: &[&str] = &["devices", "mute", "--id", "mic"];
        for args in [SEND, mute] {
            let case = Case::new("known");
            let before = fs::read(&case.path).unwrap();
            let (out, requests) = run_against(&case, args, &[Some("invalid_request")]);
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            assert_eq!(requests.len(), 1);
            assert_eq!(fs::read(&case.path).unwrap(), before);
        }
    }
}
