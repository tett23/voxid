//! Diagnostic logger of the engine host: writes `daemon.log` with secret
//! redaction and rotation, falling back to stderr (ADR 0182).

use std::io::{IsTerminal, Write};

use crate::config::VoxidConfig;

/// Diagnostic log sink of the engine host.
pub struct DaemonLogger {
    writer: Option<crate::diagnostics::DiagnosticLogWriter>,
    generated_bridge_token: Option<String>,
}

impl DaemonLogger {
    /// Opens the log in `log_dir` when given, otherwise in the directory that
    /// `VOXID_LOG_DIR`, `[logging] dir`, or the platform default names.
    pub fn open(config: &VoxidConfig, log_dir: Option<&std::path::Path>) -> Self {
        let mirror_stderr = std::io::stderr().is_terminal();
        let secrets = crate::diagnostics::collect_config_secrets(config, None);
        let policy = crate::diagnostics::LogRotationPolicy::from(&config.logging);
        let paths = match log_dir {
            Some(dir) => Some(crate::diagnostics::DaemonLogPaths::from_dir(
                dir.to_path_buf(),
            )),
            None => crate::diagnostics::default_daemon_log_paths(Some(&config.logging)),
        };
        let Some(paths) = paths else {
            eprintln!("voxid: warning: diagnostic log disabled (could not resolve log directory)");
            return Self {
                writer: None,
                generated_bridge_token: None,
            };
        };
        match crate::diagnostics::DiagnosticLogWriter::open(paths, policy, secrets, mirror_stderr) {
            Ok(writer) => Self {
                writer: Some(writer),
                generated_bridge_token: None,
            },
            Err(err) => {
                eprintln!(
                    "voxid: warning: failed to initialize diagnostic log writer: {err}; falling back to stderr"
                );
                Self {
                    writer: None,
                    generated_bridge_token: None,
                }
            }
        }
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    pub fn rotate_bootstrap_if_needed(&mut self) {
        let Some(writer) = self.writer.as_ref() else {
            return;
        };
        match writer.rotate_bootstrap_if_needed() {
            Ok(Some(rot)) => {
                self.info(
                    "bootstrap",
                    &format!(
                        "rotated daemon-bootstrap.log to {} (stdout_redir={}, stderr_redir={})",
                        rot.backup_path.display(),
                        rot.redirected_stdout,
                        rot.redirected_stderr
                    ),
                );
            }
            Ok(None) => {}
            Err(err) => {
                self.warn(
                    "bootstrap",
                    &format!("failed to rotate daemon-bootstrap.log: {err}"),
                );
            }
        }
    }

    pub fn set_generated_bridge_token(&mut self, token: String, config: &VoxidConfig) {
        self.generated_bridge_token = Some(token);
        self.sync_from_config(config);
    }

    pub fn sync_from_config(&mut self, config: &VoxidConfig) {
        let secrets = crate::diagnostics::collect_config_secrets(
            config,
            self.generated_bridge_token.as_deref(),
        );
        let policy = crate::diagnostics::LogRotationPolicy::from(&config.logging);
        if let Some(writer) = self.writer.as_mut() {
            writer.set_secrets(secrets);
            writer.set_policy(policy);
        }
    }

    pub fn log(&mut self, level: crate::diagnostics::DiagLogLevel, component: &str, message: &str) {
        if let Some(writer) = self.writer.as_mut() {
            if let Err(err) = writer.write_record(level, component, message) {
                let mut stderr = std::io::stderr().lock();
                let _ = writeln!(stderr, "voxid: warning: diagnostic log write failed: {err}");
                let _ = writeln!(stderr, "voxid: {component}: {message}");
            }
        } else {
            let mut stderr = std::io::stderr().lock();
            let _ = match level {
                crate::diagnostics::DiagLogLevel::Info => {
                    writeln!(stderr, "voxid: {message}")
                }
                crate::diagnostics::DiagLogLevel::Warn => {
                    writeln!(stderr, "voxid: warning: {message}")
                }
                crate::diagnostics::DiagLogLevel::Error => {
                    writeln!(stderr, "voxid: error: {message}")
                }
            };
        }
    }

    pub fn info(&mut self, component: &str, message: &str) {
        self.log(crate::diagnostics::DiagLogLevel::Info, component, message);
    }

    pub fn warn(&mut self, component: &str, message: &str) {
        self.log(crate::diagnostics::DiagLogLevel::Warn, component, message);
    }

    pub fn log_path_display(&self) -> String {
        self.writer.as_ref().map_or_else(
            || "<disabled>".to_string(),
            |w| w.paths().main_log.display().to_string(),
        )
    }
}
