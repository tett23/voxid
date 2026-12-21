//! `voxid driver` and `voxid service` subcommands
//! (docs/adr/0008-native-driver-install-and-permissions.md).

#[cfg(not(target_arch = "wasm32"))]
use std::env;
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
#[cfg(target_arch = "wasm32")]
use voxid::driver::EXIT_UNAVAILABLE;
#[cfg(not(target_arch = "wasm32"))]
use voxid::driver::inspect::{
    RealPrivilegedOps, SystemAudioPermissionDetector, SystemMicrophonePermissionProvider,
    collect_status, current_privilege, inspect_bundle, inspect_installed_bundle,
    inspect_pipewire_status,
};
#[cfg(not(target_arch = "wasm32"))]
use voxid::driver::{
    Compatibility, DriverInstallState, DriverStatus, EXIT_IOERR, EXIT_NOPERM, HAL_PLUGIN_DIR,
    PipeWireStatus, Platform, Privilege, execute, plan_install, plan_uninstall,
    render_systemd_unit, systemd_user_unit_path, validate_bundle_protocol,
};

#[cfg(not(target_arch = "wasm32"))]
use crate::daemon_cmd::{ServiceCommandMode, service_command_log, service_command_ok};

#[derive(Debug, Subcommand)]
#[command(
    about = "Install, update, and remove the native virtual audio driver",
    help_template = "{about}\n\nOn macOS, install and uninstall change /Library/Audio/Plug-Ins/HAL and\nrestart coreaudiod. They require administrator rights. voxid never runs\nsudo itself: run these commands with sudo yourself.\nOn Linux, no system driver is needed; virtual devices are PipeWire nodes\nowned by `voxid run`.\n\n{usage-heading} {usage}\n\n{all-args}{after-help}"
)]
pub enum DriverCommand {
    #[command(
        about = "Show driver, protocol, and microphone permission status",
        help_template = "{about}\n\nReads state only. Never changes files and never shows the microphone\npermission prompt.\n\n{usage-heading} {usage}\n\n{all-args}{after-help}"
    )]
    Status {
        #[arg(long, value_enum, default_value_t = OutputFormat::Text, value_name = "FORMAT", help = "Output format")]
        format: OutputFormat,
    },
    #[command(
        about = "Install or update the HAL driver bundle (macOS, requires sudo)",
        help_template = "{about}\n\nCopies the bundle to /Library/Audio/Plug-Ins/HAL/Voxid.driver, sets\nroot:wheel ownership, and restarts coreaudiod. Audio in all apps stops\nbriefly while coreaudiod restarts.\n\n{usage-heading} {usage}\n\n{all-args}{after-help}",
        after_help = "Exit status:\n  0   installed or updated (or nothing to do on Linux)\n  65  the bundle is not a valid Voxid driver bundle\n  66  the bundle path does not exist\n  69  not supported on this platform\n  74  a file operation failed; the previous driver was restored\n  76  the bundle's shared-memory protocol version differs from this voxid\n  77  administrator rights are required; nothing was changed"
    )]
    Install {
        #[arg(
            long,
            value_name = "PATH",
            help = "Path to the built Voxid.driver bundle"
        )]
        bundle: PathBuf,
        #[arg(long, help = "Print the steps without changing anything")]
        dry_run: bool,
        #[arg(long, help = "Do not restart coreaudiod (restart or reboot later)")]
        no_restart: bool,
    },
    #[command(
        about = "Remove the HAL driver bundle (macOS, requires sudo)",
        help_template = "{about}\n\nRemoves /Library/Audio/Plug-Ins/HAL/Voxid.driver and restarts coreaudiod.\nDoes nothing and exits 0 if the driver is not installed.\n\n{usage-heading} {usage}\n\n{all-args}{after-help}"
    )]
    Uninstall {
        #[arg(long, help = "Print the steps without changing anything")]
        dry_run: bool,
        #[arg(long, help = "Do not restart coreaudiod (restart or reboot later)")]
        no_restart: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum OutputFormat {
    Text,
    Json,
}

#[derive(Debug, Subcommand)]
#[command(
    about = "Manage the systemd user unit for `voxid run` (Linux)",
    help_template = "{about}\n\nWrites or removes $XDG_CONFIG_HOME/systemd/user/voxid.service and runs\n`systemctl --user daemon-reload`. Enabling and starting the unit is left\nto you: run `systemctl --user enable --now voxid.service`.\nDoes not require root and refuses to run as root.\n\n{usage-heading} {usage}\n\n{all-args}{after-help}"
)]
pub enum ServiceCommand {
    #[command(about = "Show whether the user unit file exists and is up to date")]
    Status,
    #[command(about = "Write the user unit file")]
    Install {
        #[arg(long, help = "Print the unit file without writing anything")]
        dry_run: bool,
    },
    #[command(about = "Remove the user unit file")]
    Uninstall {
        #[arg(long, help = "Print what would be removed without changing anything")]
        dry_run: bool,
    },
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_hal_dir() -> (PathBuf, bool) {
    match env::var_os("VOXID_HAL_DIR") {
        Some(val) if !val.is_empty() => (PathBuf::from(val), true),
        _ => (PathBuf::from(HAL_PLUGIN_DIR), false),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn current_exe_abs() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|p| fs::canonicalize(&p).ok().or(Some(p)))
        .unwrap_or_else(|| PathBuf::from("voxid"))
}

#[cfg(not(target_arch = "wasm32"))]
fn abs_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run_driver(command: DriverCommand) -> ExitCode {
    let (hal_dir, hal_overridden) = resolve_hal_dir();
    let platform = if hal_overridden {
        Platform::MacOs
    } else {
        Platform::current()
    };

    match command {
        DriverCommand::Status { format } => {
            let mic_provider = SystemMicrophonePermissionProvider;
            let sys_audio_provider = SystemAudioPermissionDetector;
            let pipewire = inspect_pipewire_status();
            let status = collect_status(
                platform,
                &hal_dir,
                &mic_provider,
                &sys_audio_provider,
                pipewire,
            );
            match format {
                OutputFormat::Text => print!("{}", render_status_text(&status)),
                OutputFormat::Json => print!("{}", render_status_json(&status)),
            }
            ExitCode::SUCCESS
        }
        DriverCommand::Install {
            bundle,
            dry_run,
            no_restart,
        } => {
            if platform != Platform::MacOs {
                println!(
                    "no system driver is needed on {}; virtual devices are PipeWire nodes owned by `voxid run`.",
                    platform.as_str()
                );
                return ExitCode::SUCCESS;
            }

            let bundle_info = match inspect_bundle(&bundle) {
                Ok(info) => info,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::from(err.exit_code());
                }
            };
            if let Err(err) = validate_bundle_protocol(&bundle_info) {
                eprintln!("error: {err}");
                return ExitCode::from(err.exit_code());
            }

            let installed = inspect_installed_bundle(&hal_dir);
            let plan = plan_install(&bundle_info, &hal_dir, &installed, !no_restart);
            if dry_run {
                for step in &plan.steps {
                    println!("{step}");
                }
                return ExitCode::SUCCESS;
            }

            let exe = current_exe_abs();
            let abs_bundle = abs_path(&bundle);
            let restart_flag = if no_restart { " --no-restart" } else { "" };
            let retry = format!(
                "sudo {} driver install --bundle {}{restart_flag}",
                exe.display(),
                abs_bundle.display()
            );

            let mut ops = RealPrivilegedOps;
            if let Err(err) = execute(&plan, current_privilege(), &mut ops, &retry) {
                eprintln!("error: {err}");
                return ExitCode::from(err.exit_code());
            }

            match installed {
                DriverInstallState::Installed(prev) => println!(
                    "updated Voxid.driver: {} -> {}",
                    prev.version, bundle_info.version
                ),
                _ => println!("installed Voxid.driver ({})", bundle_info.version),
            }
            if no_restart {
                eprintln!(
                    "note: coreaudiod was not restarted; restart coreaudiod or reboot your Mac before using the driver."
                );
            }
            ExitCode::SUCCESS
        }
        DriverCommand::Uninstall {
            dry_run,
            no_restart,
        } => {
            if platform != Platform::MacOs {
                println!(
                    "no system driver is needed on {}; nothing to remove.",
                    platform.as_str()
                );
                return ExitCode::SUCCESS;
            }

            let installed = inspect_installed_bundle(&hal_dir);
            let plan = plan_uninstall(&hal_dir, &installed, !no_restart);
            if plan.steps.is_empty() {
                println!("Voxid.driver is not installed.");
                return ExitCode::SUCCESS;
            }
            if dry_run {
                for step in &plan.steps {
                    println!("{step}");
                }
                return ExitCode::SUCCESS;
            }

            let exe = current_exe_abs();
            let restart_flag = if no_restart { " --no-restart" } else { "" };
            let retry = format!("sudo {} driver uninstall{restart_flag}", exe.display());

            let mut ops = RealPrivilegedOps;
            if let Err(err) = execute(&plan, current_privilege(), &mut ops, &retry) {
                eprintln!("error: {err}");
                return ExitCode::from(err.exit_code());
            }

            println!("removed Voxid.driver.");
            if no_restart {
                eprintln!(
                    "note: coreaudiod was not restarted; restart coreaudiod or reboot your Mac to finish removal."
                );
            }
            ExitCode::SUCCESS
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub fn run_driver(_command: DriverCommand) -> ExitCode {
    eprintln!("error: native driver management is not supported on WASI/wasm targets");
    ExitCode::from(EXIT_UNAVAILABLE)
}

#[cfg(target_arch = "wasm32")]
pub fn run_service(_config_path: &Path, _command: ServiceCommand) -> ExitCode {
    eprintln!("error: systemd service management is not supported on WASI/wasm targets");
    ExitCode::from(EXIT_UNAVAILABLE)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run_service(config_path: &Path, command: ServiceCommand) -> ExitCode {
    if current_privilege() == Privilege::Root {
        eprintln!("error: voxid service does not require root and refuses to run as root.");
        return ExitCode::from(EXIT_NOPERM);
    }

    let xdg = env::var("XDG_CONFIG_HOME").ok();
    let home = env::var("HOME").ok();
    let Some(unit_path) = systemd_user_unit_path(xdg.as_deref(), home.as_deref()) else {
        eprintln!("error: neither XDG_CONFIG_HOME nor HOME is set.");
        return ExitCode::from(EXIT_IOERR);
    };

    let exe = current_exe_abs();
    let abs_config = abs_path(config_path);
    let expected = render_systemd_unit(&exe, &abs_config);
    let service_log = service_command_log();
    let service_mode = ServiceCommandMode::new(service_log.as_deref());

    match command {
        ServiceCommand::Status => {
            if let Ok(existing) = fs::read_to_string(&unit_path) {
                let up_to_date = existing == expected;
                println!(
                    "unit: {}\ninstalled: true\nup_to_date: {up_to_date}",
                    unit_path.display()
                );
            } else {
                println!("unit: {}\ninstalled: false", unit_path.display());
            }
            ExitCode::SUCCESS
        }
        ServiceCommand::Install { dry_run } => {
            if dry_run {
                println!("# {}\n{expected}", unit_path.display());
                return ExitCode::SUCCESS;
            }
            if let Some(parent) = unit_path.parent()
                && let Err(err) = fs::create_dir_all(parent)
            {
                eprintln!("error: failed to create {}: {err}", parent.display());
                return ExitCode::from(EXIT_IOERR);
            }
            if let Err(err) = fs::write(&unit_path, &expected) {
                eprintln!("error: failed to write {}: {err}", unit_path.display());
                return ExitCode::from(EXIT_IOERR);
            }
            if let Err(code) =
                service_command_ok(service_mode, "systemctl", &["--user", "daemon-reload"])
            {
                return code;
            }
            println!(
                "wrote {}\nEnable and start with:\n  systemctl --user enable --now voxid.service",
                unit_path.display()
            );
            ExitCode::SUCCESS
        }
        ServiceCommand::Uninstall { dry_run } => {
            if dry_run {
                println!("remove {}", unit_path.display());
                return ExitCode::SUCCESS;
            }
            if unit_path.exists()
                && let Err(err) = fs::remove_file(&unit_path)
            {
                eprintln!("error: failed to remove {}: {err}", unit_path.display());
                return ExitCode::from(EXIT_IOERR);
            }
            if let Err(code) =
                service_command_ok(service_mode, "systemctl", &["--user", "daemon-reload"])
            {
                return code;
            }
            println!("removed {}", unit_path.display());
            ExitCode::SUCCESS
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn render_status_text(status: &DriverStatus) -> String {
    let install_line = match &status.install {
        DriverInstallState::NotInstalled => "not_installed".to_string(),
        DriverInstallState::NotApplicable => "not_applicable".to_string(),
        DriverInstallState::Installed(info) => {
            format!(
                "installed ({}, protocol {})",
                info.version, info.protocol_version
            )
        }
    };
    let compat_line = match status.compatibility {
        Compatibility::Compatible => "compatible".to_string(),
        Compatibility::ProtocolMismatch { driver, engine } => {
            format!("protocol_mismatch (driver={driver}, engine={engine})")
        }
        Compatibility::NotInstalled => "not_installed".to_string(),
        Compatibility::NotApplicable => "not_applicable".to_string(),
    };
    let mut out = format!(
        "platform: {}\ninstall: {install_line}\nengine_version: {}\nengine_protocol_version: {}\ncompatibility: {compat_line}\nmicrophone: {}\n",
        status.platform.as_str(),
        status.engine_version,
        status.engine_protocol_version,
        status.microphone.as_str()
    );
    if let Some(pw) = &status.pipewire {
        match pw {
            PipeWireStatus::Connected { server_version } => {
                out.push_str(&format!("pipewire: connected ({server_version})\n"));
            }
            PipeWireStatus::Unreachable { reason } => {
                out.push_str(&format!("pipewire: unreachable ({reason})\n"));
            }
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn render_status_json(status: &DriverStatus) -> String {
    let install = match &status.install {
        DriverInstallState::NotInstalled => "\"not_installed\"".to_string(),
        DriverInstallState::NotApplicable => "\"not_applicable\"".to_string(),
        DriverInstallState::Installed(info) => format!(
            "{{\"version\": \"{}\", \"protocol_version\": {}, \"bundle_id\": \"{}\"}}",
            json_escape(&info.version),
            info.protocol_version,
            json_escape(&info.bundle_id)
        ),
    };
    let compatibility = match status.compatibility {
        Compatibility::Compatible => "\"compatible\"".to_string(),
        Compatibility::ProtocolMismatch { driver, engine } => {
            format!("{{\"mismatch\": {{\"driver\": {driver}, \"engine\": {engine}}}}}")
        }
        Compatibility::NotInstalled => "\"not_installed\"".to_string(),
        Compatibility::NotApplicable => "\"not_applicable\"".to_string(),
    };
    let pipewire = match &status.pipewire {
        None => "null".to_string(),
        Some(PipeWireStatus::Connected { server_version }) => {
            format!("{{\"connected\": \"{}\"}}", json_escape(server_version))
        }
        Some(PipeWireStatus::Unreachable { reason }) => {
            format!("{{\"unreachable\": \"{}\"}}", json_escape(reason))
        }
    };
    format!(
        "{{\n  \"platform\": \"{}\",\n  \"install\": {install},\n  \"engine_version\": \"{}\",\n  \"engine_protocol_version\": {},\n  \"compatibility\": {compatibility},\n  \"microphone\": \"{}\",\n  \"pipewire\": {pipewire}\n}}\n",
        status.platform.as_str(),
        json_escape(&status.engine_version),
        status.engine_protocol_version,
        status.microphone.as_str(),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}
