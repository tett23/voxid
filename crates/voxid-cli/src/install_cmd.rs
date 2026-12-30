//! `voxid install` and `voxid uninstall` CLI subcommands (root ADR 0202).

#[cfg(not(target_family = "wasm"))]
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;

use clap::{Args, Subcommand, ValueEnum};
#[cfg(not(target_family = "wasm"))]
use voxid::install::{
    UninstallDataPolicy, UninstallError, UninstallExecutor, build_default_uninstall_context,
    check_residuals_fs, execute_uninstall_plan, format_health_report_text,
    format_residual_report_text, format_uninstall_plan_text, inspect_current_installation,
    plan_uninstall,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Text,
    Json,
}

#[derive(Debug, Subcommand)]
pub enum InstallCommand {
    #[command(about = "Verify installation, virtual audio I/O readiness, and version alignment")]
    Verify {
        #[arg(long, value_enum, default_value_t = OutputFormat::Text, help = "Output format")]
        format: OutputFormat,
    },
}

#[derive(Debug, Args)]
#[command(
    about = "Uninstall Voxid, its virtual audio driver, and user-level daemon registration",
    long_about = "Uninstall Voxid, its virtual audio driver, and user-level daemon registration\n\nRemoves the application bundle/binaries, native virtual driver (if applicable),\nuser-level resident service, and temporary runtime/log files. By default, user\nconfiguration (config.toml, profiles/, snapshots/) and recordings are preserved."
)]
pub struct UninstallArgs {
    #[arg(
        long,
        help = "Print planned removal and preserved paths without changing anything"
    )]
    pub dry_run: bool,

    #[arg(long, help = "Proceed without interactive confirmation")]
    pub yes: bool,

    #[arg(
        long,
        help = "Also remove config.toml, profiles/, snapshots/, and managed assets"
    )]
    pub remove_user_data: bool,

    #[arg(
        long,
        help = "Finalize and stop an active recording before uninstalling"
    )]
    pub stop_recording: bool,

    #[arg(long, help = "Check for residual artifacts without modifying files")]
    pub verify_only: bool,
}

/// Runs `voxid install <command>`.
#[cfg(not(target_family = "wasm"))]
pub fn run_install(config_path: &Path, command: InstallCommand) -> ExitCode {
    match command {
        InstallCommand::Verify { format } => {
            let report = inspect_current_installation(config_path);
            match format {
                OutputFormat::Text => print!("{}", format_health_report_text(&report)),
                OutputFormat::Json => match serde_json::to_string_pretty(&report) {
                    Ok(json) => println!("{json}"),
                    Err(err) => {
                        eprintln!("voxid: error: failed to serialize health report: {err}");
                        return ExitCode::FAILURE;
                    }
                },
            }
            if report.has_failure() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
    }
}

/// Runs `voxid install <command>` (unavailable on wasm targets).
#[cfg(target_family = "wasm")]
pub fn run_install(_config_path: &Path, _command: InstallCommand) -> ExitCode {
    eprintln!("voxid: error: install verification is not supported on wasm targets");
    ExitCode::from(voxid::driver::EXIT_UNAVAILABLE)
}

#[cfg(not(target_family = "wasm"))]
struct HostUninstallExecutor;

#[cfg(not(target_family = "wasm"))]
impl UninstallExecutor for HostUninstallExecutor {
    fn stop_recording(&mut self) -> Result<(), String> {
        #[cfg(unix)]
        {
            use voxid::engine::IpcRequest;
            let _ = crate::engine_cmd::notify_live_engine(IpcRequest::StopRecording);
        }
        Ok(())
    }

    fn shutdown_daemon_ipc(&mut self) -> Result<(), String> {
        #[cfg(unix)]
        {
            use voxid::engine::IpcRequest;
            let _ = crate::engine_cmd::notify_live_engine(IpcRequest::Shutdown);
        }
        #[cfg(any(unix, windows))]
        crate::player_cmd::end_running_player();
        Ok(())
    }

    fn wait_daemon_exit(&mut self, timeout_ms: u64) -> Result<(), String> {
        #[cfg(unix)]
        {
            let rt = voxid::engine::lock::default_runtime_dir();
            let sock = voxid::engine::lock::socket_file_path(&rt);
            let deadline =
                std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.min(2_000));
            while sock.exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        #[cfg(not(unix))]
        let _ = timeout_ms;
        Ok(())
    }

    fn unregister_user_service(&mut self, path: &Path) -> Result<(), String> {
        if path.exists() {
            std::fs::remove_file(path)
                .map_err(|e| format!("remove service file {}: {e}", path.display()))?;
        }
        Ok(())
    }

    fn remove_native_driver(&mut self) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            let hal_dir = std::env::var("VOXID_HAL_DIR")
                .ok()
                .filter(|s| !s.is_empty())
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::path::PathBuf::from(voxid::driver::HAL_PLUGIN_DIR));
            let bundle = hal_dir.join(voxid::driver::DRIVER_BUNDLE_NAME);
            if bundle.exists() {
                std::fs::remove_dir_all(&bundle)
                    .map_err(|e| format!("remove driver bundle {}: {e}", bundle.display()))?;
            }
        }
        Ok(())
    }

    fn remove_path(&mut self, path: &Path) -> Result<(), String> {
        if !path.exists() {
            return Ok(());
        }
        let res = if path.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
        res.map_err(|e| format!("remove {}: {e}", path.display()))
    }
}

#[cfg(not(target_family = "wasm"))]
fn confirm_interactive(prompt: &str) -> bool {
    eprint!("{prompt} [y/N]: ");
    let _ = io::stderr().flush();
    let mut input = String::new();
    if io::stdin().read_line(&mut input).is_err() {
        return false;
    }
    matches!(input.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Runs `voxid uninstall [OPTIONS]`.
#[cfg(not(target_family = "wasm"))]
pub fn run_uninstall(config_path: &Path, args: UninstallArgs) -> ExitCode {
    let policy = UninstallDataPolicy {
        remove_user_data: args.remove_user_data,
    };
    let live_recording_active =
        crate::engine_cmd::query_live_status().is_some_and(|status| status.recording_active);
    let ctx = build_default_uninstall_context(config_path, policy, live_recording_active);

    if args.verify_only {
        let report = check_residuals_fs(&ctx, policy, 0);
        print!("{}", format_residual_report_text(&report));
        return if report.clean {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    let plan = plan_uninstall(&ctx, policy, live_recording_active);
    if args.dry_run {
        print!("{}", format_uninstall_plan_text(&plan));
        return ExitCode::SUCCESS;
    }

    if plan.recording_active && !args.stop_recording {
        eprintln!(
            "voxid: error: {}",
            UninstallError::RecordingActiveRequiresStopApproval
        );
        return ExitCode::FAILURE;
    }

    if !args.yes {
        if !io::stdin().is_terminal() {
            eprintln!(
                "voxid: error: refusing non-interactive uninstall without --yes (use --dry-run to preview)"
            );
            return ExitCode::FAILURE;
        }
        print!("{}", format_uninstall_plan_text(&plan));
        if !confirm_interactive("Proceed with uninstall?") {
            eprintln!("voxid: uninstall cancelled");
            return ExitCode::FAILURE;
        }
    }

    let mut executor = HostUninstallExecutor;
    if let Err(err) = execute_uninstall_plan(&plan, args.stop_recording, &mut executor) {
        eprintln!("voxid: error: {err}");
        return ExitCode::FAILURE;
    }

    let report = check_residuals_fs(&ctx, policy, 0);
    print!("{}", format_residual_report_text(&report));
    if report.clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Runs `voxid uninstall [OPTIONS]` (unavailable on wasm targets).
#[cfg(target_family = "wasm")]
pub fn run_uninstall(_config_path: &Path, _args: UninstallArgs) -> ExitCode {
    eprintln!("voxid: error: uninstall is not supported on wasm targets");
    ExitCode::from(voxid::driver::EXIT_UNAVAILABLE)
}
