//! CLI integration tests for root ADR 0233 (`voxid record repair`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::recording::write_wav_header_bytes;

const BIN: &str = env!("CARGO_BIN_EXE_voxid");

fn temp_dir(label: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx233-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Builds a command that reaches only a daemon started in `dir`.
fn voxid(dir: &Path) -> Command {
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let mut cmd = Command::new(BIN);
    cmd.current_dir(dir)
        .env_remove("VOXID_CONFIG")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("LOCALAPPDATA", home.join("AppData").join("Local"))
        .env("VOXID_LOG_DIR", dir.join("logs"))
        .env("VOXID_RUNTIME_DIR", dir.join("rt"))
        .env(
            "VOXID_TELEMETRY_SHM_NAME",
            format!("file:{}", dir.join("telemetry.shm").display()),
        )
        .env("VOXID_TEST_SHM_FILE", dir.join("audio.shm"));
    cmd
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

/// A recording of `frames` silent frames whose header says that it is empty.
fn broken_wav(frames: usize) -> Vec<u8> {
    [&write_wav_header_bytes(0)[..], &vec![0u8; frames * 8][..]].concat()
}

#[test]
fn adr0233_repair_help_matches_the_adr() {
    let dir = temp_dir("help");
    let out = voxid(&dir)
        .args(["record", "repair", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        stdout(&out),
        "Recover the length of recordings left unfinished by a crash

Usage: voxid record repair [OPTIONS] <FILE>...

Arguments:
  <FILE>...  Recording WAV files to check

Options:
      --write  Update the WAV header in place (default: only report)
  -h, --help   Print help
"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0233_i7_a2_repair_reports_by_default_and_writes_on_request() {
    let dir = temp_dir("report");
    let take = dir.join("take.wav");
    let before = broken_wav(168_192);
    fs::write(&take, &before).unwrap();

    let out = voxid(&dir)
        .args(["record", "repair", "take.wav"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        stdout(&out),
        "take.wav: repairable (0.000 s -> 3.504 s); run again with --write to update the header\n"
    );
    assert_eq!(fs::read(&take).unwrap(), before);

    // Files that cannot be handled do not keep the others from being repaired.
    fs::write(dir.join("other.wav"), b"RIFF").unwrap();
    let out = voxid(&dir)
        .args([
            "record",
            "repair",
            "--write",
            "other.wav",
            "missing.wav",
            "take.wav",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = stdout(&out);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert_eq!(
        lines[0],
        "other.wav: not repairable (not a voxid recording)"
    );
    assert!(lines[1].starts_with("missing.wav: error: "), "{text}");
    assert_eq!(lines[2], "take.wav: repaired (0.000 s -> 3.504 s)");
    let after = fs::read(&take).unwrap();
    assert_eq!(after[..44], write_wav_header_bytes(168_192 * 8));
    assert!(after[44..] == before[44..]);

    let out = voxid(&dir)
        .args(["record", "repair", "--write", "take.wav"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(stdout(&out), "take.wav: ok\n");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
mod with_daemon {
    use std::process::{Child, Stdio};
    use std::time::{Duration, Instant};

    use voxid::config::VoxidConfig;
    use voxid::engine::{IpcRequest, IpcResponse, engine_endpoint, send_ipc_request};
    use voxid::file_source::{AudioFileDecoder, SymphoniaAudioDecoder};
    use voxid::telemetry::AudioEngineStatus;

    use super::*;

    /// Isolated daemon killed on drop.
    struct Daemon {
        child: Child,
        dir: PathBuf,
    }

    impl Daemon {
        fn start(dir: &Path) -> Self {
            let mut config = VoxidConfig::default();
            config.recording.output_dir = Some(dir.join("rec").display().to_string());
            let config_path = dir.join("config.toml");
            voxid::fs::save_config(&config_path, &config).unwrap();
            let child = voxid(dir)
                .arg("--config")
                .arg(&config_path)
                .args(["run", "--foreground"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let daemon = Self {
                child,
                dir: dir.to_path_buf(),
            };
            let deadline = Instant::now() + Duration::from_secs(15);
            while daemon.status().is_none() {
                assert!(Instant::now() < deadline, "daemon did not start");
                std::thread::sleep(Duration::from_millis(50));
            }
            daemon
        }

        fn status(&self) -> Option<AudioEngineStatus> {
            let endpoint = engine_endpoint(&self.dir.join("rt"));
            match send_ipc_request(&endpoint, &IpcRequest::Status) {
                Ok(IpcResponse::Status(status)) => Some(status),
                _ => None,
            }
        }

        /// Starts a recording with the CLI and waits until `frames` frames are in the file.
        fn record(&self, frames: u64) -> PathBuf {
            let out = voxid(&self.dir).args(["record", "start"]).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            let path = PathBuf::from(self.status().unwrap().recording_output_path.unwrap());
            let deadline = Instant::now() + Duration::from_secs(30);
            while fs::metadata(&path).unwrap().len() < 44 + frames * 8 {
                assert!(Instant::now() < deadline, "no audio was recorded");
                std::thread::sleep(Duration::from_millis(20));
            }
            path
        }
    }

    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[test]
    fn adr0233_i10_repair_refuses_active_recording() {
        let dir = temp_dir("active");
        let daemon = Daemon::start(&dir);
        let path = daemon.record(1_000);
        let link = dir.join("link.wav");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        let relative = Path::new("rec").join(path.file_name().unwrap());

        for file in [path.as_path(), relative.as_path(), link.as_path()] {
            for args in [&["record", "repair"][..], &["record", "repair", "--write"]] {
                let out = voxid(&dir).args(args).arg(file).output().unwrap();
                assert_eq!(out.status.code(), Some(1), "{file:?}");
                assert_eq!(
                    stdout(&out),
                    format!(
                        "{}: being recorded; stop the recording first\n",
                        file.display()
                    )
                );
            }
        }

        let out = voxid(&dir).args(["record", "stop"]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let out = voxid(&dir)
            .args(["record", "repair", "--write"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(stdout(&out), format!("{}: ok\n", path.display()));
        drop(daemon);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0233_a1_a2_killed_daemon_leaves_a_repairable_recording() {
        let dir = temp_dir("killed");
        let daemon = Daemon::start(&dir);
        let path = daemon.record(150_000);
        // Sends SIGKILL.
        drop(daemon);

        let frames_in_file = (fs::metadata(&path).unwrap().len() - 44) / 8;
        let frames = SymphoniaAudioDecoder
            .decode_stereo_48khz(&path)
            .unwrap()
            .frames
            .len() as u64;
        assert!(
            frames <= frames_in_file && frames + 52_095 >= frames_in_file,
            "{frames} of {frames_in_file} frames are readable"
        );

        // The daemon is gone, so the repair goes on without asking it.
        let out = voxid(&dir)
            .args(["record", "repair", "--write"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let clip = SymphoniaAudioDecoder.decode_stereo_48khz(&path).unwrap();
        assert_eq!(clip.frames.len() as u64, frames_in_file);
        let _ = fs::remove_dir_all(&dir);
    }
}
