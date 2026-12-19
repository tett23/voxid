//! `voxid daemon` CLI subcommand for managing the unprivileged user-level
//! resident audio engine daemon service (ADR 0162).

use std::path::Path;
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};

#[cfg(not(target_arch = "wasm32"))]
use voxid::daemon::{
    DaemonRestartStep, DaemonServiceKind, DaemonStatusReport, check_daemon_privilege,
    check_legacy_linux_service_warning, daemon_service_path, format_daemon_status_text,
    plan_daemon_restart, render_service_definition,
};
#[cfg(target_arch = "wasm32")]
use voxid::driver::EXIT_UNAVAILABLE;
#[cfg(not(target_arch = "wasm32"))]
use voxid::driver::{EXIT_IOERR, EXIT_NOPERM, EXIT_PROTOCOL, Privilege};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum DaemonOutputFormat {
    Text,
    Json,
}

#[derive(Debug, Subcommand)]
pub enum DaemonCommand {
    #[command(about = "Install the user-level daemon service definition")]
    Install {
        #[arg(long, help = "Print the service definition without writing files")]
        dry_run: bool,
        #[arg(long, help = "Write the service definition without starting it")]
        no_start: bool,
    },
    #[command(about = "Stop and remove the user-level daemon service definition")]
    Uninstall {
        #[arg(long, help = "Print what would be removed without changing anything")]
        dry_run: bool,
    },
    #[command(about = "Start the resident audio daemon")]
    Start,
    #[command(about = "Stop the resident audio daemon")]
    Stop,
    #[command(
        about = "Restart the resident audio daemon",
        long_about = "Restart the resident audio daemon\n\nGracefully shuts down the running daemon if reachable, waits for lock/socket release, starts it via the installed user-level service manager (or detached process if no service is installed), and waits for IPC Hello readiness. Refuses to run as root on Unix (exit 77)."
    )]
    Restart,
    #[command(about = "Show service installation, process, and IPC protocol status")]
    Status {
        #[arg(long, value_enum, default_value_t = DaemonOutputFormat::Text)]
        format: DaemonOutputFormat,
    },
}

#[derive(Debug, Subcommand)]
pub enum EngineCommand {
    #[command(about = "Run the resident audio engine daemon (alias of `voxid run --foreground`)")]
    Serve {
        #[arg(
            long,
            default_value_t = true,
            help = "Keep the audio engine attached to the foreground terminal"
        )]
        foreground: bool,
    },
}

#[cfg(target_arch = "wasm32")]
pub fn run_daemon_cli(_config_path: &Path, _command: DaemonCommand) -> ExitCode {
    eprintln!("error: daemon service management is not supported on WASI/wasm targets");
    ExitCode::from(EXIT_UNAVAILABLE)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run_daemon_cli(config_path: &Path, command: DaemonCommand) -> ExitCode {
    let privilege = voxid::driver::inspect::current_privilege();
    run_daemon_command(config_path, command, privilege)
}

#[cfg(not(target_arch = "wasm32"))]
fn current_exe_abs() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::canonicalize(&p).ok().or(Some(p)))
        .unwrap_or_else(|| std::path::PathBuf::from("voxid"))
}

#[cfg(not(target_arch = "wasm32"))]
fn abs_path(path: &Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run_daemon_command(
    config_path: &Path,
    command: DaemonCommand,
    privilege: Privilege,
) -> ExitCode {
    // Reject root execution for install, start, and restart before touching files or spawning processes (ADR 0162 I1, ADR 0174 I6).
    if matches!(
        command,
        DaemonCommand::Install { .. } | DaemonCommand::Start | DaemonCommand::Restart
    ) && let Err(code) = check_daemon_privilege(privilege)
    {
        eprintln!(
            "error: voxid daemon does not require root and refuses to run install/start/restart as root (exit {EXIT_NOPERM})."
        );
        return ExitCode::from(code);
    }

    let kind = DaemonServiceKind::current();
    let xdg = std::env::var("XDG_CONFIG_HOME").ok();
    let home = std::env::var("HOME").ok();
    let appdata = std::env::var("APPDATA").ok();
    let Some(service_path) =
        daemon_service_path(kind, xdg.as_deref(), home.as_deref(), appdata.as_deref())
    else {
        eprintln!(
            "error: could not determine user service directory (HOME / XDG_CONFIG_HOME / APPDATA unset)"
        );
        return ExitCode::from(EXIT_IOERR);
    };

    let exe = current_exe_abs();
    let abs_cfg = abs_path(config_path);
    let runtime_dir = std::env::var_os("VOXID_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from);
    let legacy_warning = if kind == DaemonServiceKind::LinuxSystemdUser {
        check_legacy_linux_service_warning(xdg.as_deref(), home.as_deref())
    } else {
        None
    };

    match command {
        DaemonCommand::Install { dry_run, no_start } => {
            if let Some(warn) = &legacy_warning {
                eprintln!("warning: {warn}");
            }
            let content = render_service_definition(kind, &exe, &abs_cfg, runtime_dir.as_deref());
            if dry_run {
                println!("# {}\n{content}", service_path.display());
                return ExitCode::SUCCESS;
            }
            if let Some(parent) = service_path.parent()
                && let Err(err) = std::fs::create_dir_all(parent)
            {
                eprintln!("error: failed to create {}: {err}", parent.display());
                return ExitCode::from(EXIT_IOERR);
            }
            if let Err(err) = std::fs::write(&service_path, &content) {
                eprintln!("error: failed to write {}: {err}", service_path.display());
                return ExitCode::from(EXIT_IOERR);
            }
            register_service(kind, &service_path, &exe, &abs_cfg, !no_start);
            println!("installed {}", service_path.display());
            ExitCode::SUCCESS
        }
        DaemonCommand::Uninstall { dry_run } => {
            if dry_run {
                println!("remove {}", service_path.display());
                return ExitCode::SUCCESS;
            }
            unregister_service(kind, &service_path);
            if service_path.exists()
                && let Err(err) = std::fs::remove_file(&service_path)
            {
                eprintln!("error: failed to remove {}: {err}", service_path.display());
                return ExitCode::from(EXIT_IOERR);
            }
            println!("removed {}", service_path.display());
            ExitCode::SUCCESS
        }
        DaemonCommand::Start => {
            if service_path.exists() && start_installed_service(kind, &service_path) {
                println!("started {}", service_path.display());
                return ExitCode::SUCCESS;
            }
            match spawn_detached_daemon(&exe, &abs_cfg, runtime_dir.as_deref()) {
                Ok(pid) => {
                    println!("started daemon (pid {pid})");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: failed to start daemon: {err}");
                    ExitCode::from(EXIT_IOERR)
                }
            }
        }
        DaemonCommand::Stop => {
            let mut stopped = false;
            #[cfg(unix)]
            {
                let rt = voxid::engine::default_runtime_dir();
                let sock = voxid::engine::socket_file_path(&rt);
                if matches!(
                    voxid::engine::send_ipc_request(&sock, &voxid::engine::IpcRequest::Shutdown),
                    Ok(voxid::engine::IpcResponse::Ok)
                ) {
                    stopped = true;
                }
            }
            if service_path.exists() {
                let _ = stop_installed_service(kind, &service_path);
                stopped = true;
            }
            if stopped {
                println!("stopped");
            } else {
                println!("not running");
            }
            ExitCode::SUCCESS
        }
        DaemonCommand::Restart => {
            let steps =
                plan_daemon_restart(kind, service_path.exists(), &service_path, &exe, &abs_cfg);
            execute_restart_plan(&steps, kind, runtime_dir.as_deref())
        }
        DaemonCommand::Status { format } => {
            let report = collect_daemon_status(kind, &service_path, legacy_warning);
            match format {
                DaemonOutputFormat::Text => print!("{}", format_daemon_status_text(&report)),
                DaemonOutputFormat::Json => match serde_json::to_string_pretty(&report) {
                    Ok(json) => println!("{json}"),
                    Err(err) => {
                        eprintln!("error: failed to encode status JSON: {err}");
                        return ExitCode::from(EXIT_IOERR);
                    }
                },
            }
            ExitCode::SUCCESS
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn execute_restart_plan(
    steps: &[DaemonRestartStep],
    kind: DaemonServiceKind,
    runtime_dir: Option<&Path>,
) -> ExitCode {
    const EXIT_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
    const HELLO_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
    const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(25);

    #[cfg(unix)]
    let rt = runtime_dir
        .map(std::path::PathBuf::from)
        .unwrap_or_else(voxid::engine::default_runtime_dir);
    #[cfg(unix)]
    let sock = voxid::engine::socket_file_path(&rt);
    #[cfg(unix)]
    let lock_path = voxid::engine::lock_file_path(&rt);

    for step in steps {
        match step {
            DaemonRestartStep::SendIpcShutdown => {
                #[cfg(unix)]
                {
                    let _ = voxid::engine::send_ipc_request(
                        &sock,
                        &voxid::engine::IpcRequest::Shutdown,
                    );
                }
            }
            DaemonRestartStep::WaitForExit => {
                #[cfg(unix)]
                {
                    let old_pid = std::fs::read_to_string(&lock_path)
                        .ok()
                        .and_then(|s| s.trim().parse::<i32>().ok());
                    let deadline = std::time::Instant::now() + EXIT_WAIT_TIMEOUT;
                    while std::time::Instant::now() < deadline {
                        let done = match old_pid {
                            Some(pid) => !unix_pid_alive(pid) && !sock.exists(),
                            None => !sock.exists() && !lock_path.exists(),
                        };
                        if done {
                            break;
                        }
                        if let Some(pid) = old_pid
                            && !unix_pid_alive(pid)
                        {
                            // Dead process may leave a stale socket/lock file; let startup clean it up.
                            break;
                        }
                        std::thread::sleep(POLL_INTERVAL);
                    }
                }
            }
            DaemonRestartStep::RunCommand {
                program,
                args,
                fallback_command,
            } => {
                let is_windows_end = kind == DaemonServiceKind::WindowsUserTask
                    && args.first().map(String::as_str) == Some("/End");
                let primary_ok = matches!(
                    std::process::Command::new(program).args(args).status(),
                    Ok(s) if s.success()
                );
                if !primary_ok && !is_windows_end {
                    let fallback_ok =
                        fallback_command.as_ref().is_some_and(|(fb_prog, fb_args)| {
                            matches!(
                                std::process::Command::new(fb_prog).args(fb_args).status(),
                                Ok(s) if s.success()
                            )
                        });
                    if !fallback_ok {
                        eprintln!(
                            "error: failed to restart daemon via `{program} {}`",
                            args.join(" ")
                        );
                        return ExitCode::from(EXIT_IOERR);
                    }
                }
            }
            DaemonRestartStep::SpawnDetached {
                voxid_bin,
                config_path,
            } => {
                if let Err(err) = spawn_detached_daemon(voxid_bin, config_path, runtime_dir) {
                    eprintln!("error: failed to spawn detached daemon: {err}");
                    return ExitCode::from(EXIT_IOERR);
                }
            }
            DaemonRestartStep::WaitForHello => {
                #[cfg(unix)]
                {
                    let deadline = std::time::Instant::now() + HELLO_WAIT_TIMEOUT;
                    let mut ready = false;
                    while std::time::Instant::now() < deadline {
                        match voxid::engine::send_ipc_request(
                            &sock,
                            &voxid::engine::IpcRequest::Hello {
                                protocol_version: voxid::engine::IPC_PROTOCOL_VERSION,
                            },
                        ) {
                            Ok(voxid::engine::IpcResponse::Hello {
                                protocol_version, ..
                            }) => {
                                if protocol_version != voxid::engine::IPC_PROTOCOL_VERSION {
                                    eprintln!(
                                        "error: protocol_mismatch: expected {}, got {protocol_version}",
                                        voxid::engine::IPC_PROTOCOL_VERSION
                                    );
                                    return ExitCode::from(EXIT_PROTOCOL);
                                }
                                ready = true;
                                break;
                            }
                            Ok(voxid::engine::IpcResponse::Error { code, message })
                                if code == "protocol_mismatch" =>
                            {
                                eprintln!("error: protocol_mismatch: {message}");
                                return ExitCode::from(EXIT_PROTOCOL);
                            }
                            _ => std::thread::sleep(POLL_INTERVAL),
                        }
                    }
                    if !ready {
                        eprintln!(
                            "error: daemon did not respond to IPC Hello within {}s",
                            HELLO_WAIT_TIMEOUT.as_secs()
                        );
                        return ExitCode::from(EXIT_IOERR);
                    }
                }
            }
        }
    }
    println!("restarted");
    ExitCode::SUCCESS
}

#[cfg(unix)]
fn unix_pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    // SAFETY: Signal 0 only probes process existence without sending a signal.
    let rc = unsafe { kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().kind() == std::io::ErrorKind::PermissionDenied
}

#[cfg(not(target_arch = "wasm32"))]
fn collect_daemon_status(
    kind: DaemonServiceKind,
    service_path: &Path,
    legacy_service_warning: Option<String>,
) -> DaemonStatusReport {
    let service_installed = service_path.exists();
    #[cfg(unix)]
    let (running, pid, ipc_protocol_version, config_revision) = {
        let rt = voxid::engine::default_runtime_dir();
        let sock = voxid::engine::socket_file_path(&rt);
        let lock_pid = std::fs::read_to_string(voxid::engine::lock_file_path(&rt))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok());
        match voxid::engine::send_ipc_request(
            &sock,
            &voxid::engine::IpcRequest::Hello {
                protocol_version: voxid::engine::IPC_PROTOCOL_VERSION,
            },
        ) {
            Ok(voxid::engine::IpcResponse::Hello {
                protocol_version,
                config_revision,
                ..
            }) => (
                true,
                lock_pid,
                Some(protocol_version),
                Some(config_revision),
            ),
            _ => match voxid::engine::send_ipc_request(&sock, &voxid::engine::IpcRequest::Status) {
                Ok(voxid::engine::IpcResponse::Status(st)) => {
                    (st.running, lock_pid, None, Some(st.config_revision))
                }
                _ => (false, None, None, None),
            },
        }
    };
    #[cfg(not(unix))]
    let (running, pid, ipc_protocol_version, config_revision) = (false, None, None, None);

    DaemonStatusReport {
        service_kind: kind,
        service_installed,
        service_path: service_path.display().to_string(),
        running,
        pid,
        ipc_protocol_version,
        config_revision,
        legacy_service_warning,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn register_service(
    kind: DaemonServiceKind,
    service_path: &Path,
    voxid_bin: &Path,
    config_path: &Path,
    start_now: bool,
) {
    match kind {
        DaemonServiceKind::MacOsLaunchAgent => {
            #[cfg(target_os = "macos")]
            {
                let uid = voxid::engine::current_euid();
                let domain = format!("gui/{uid}");
                let _ = std::process::Command::new("launchctl")
                    .args(["bootout", &domain, &service_path.display().to_string()])
                    .status();
                if start_now {
                    let _ = std::process::Command::new("launchctl")
                        .args(["bootstrap", &domain, &service_path.display().to_string()])
                        .status();
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (service_path, voxid_bin, config_path, start_now);
        }
        DaemonServiceKind::LinuxSystemdUser => {
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status();
            let args = if start_now {
                vec![
                    "--user",
                    "enable",
                    "--now",
                    voxid::daemon::LINUX_DAEMON_UNIT_FILENAME,
                ]
            } else {
                vec![
                    "--user",
                    "enable",
                    voxid::daemon::LINUX_DAEMON_UNIT_FILENAME,
                ]
            };
            let _ = std::process::Command::new("systemctl").args(args).status();
        }
        DaemonServiceKind::WindowsUserTask => {
            let schtasks = std::process::Command::new("schtasks")
                .args(voxid::daemon::windows_schtasks_create_args(service_path))
                .status();
            if !matches!(schtasks, Ok(s) if s.success()) {
                let _ = std::process::Command::new("reg")
                    .args(voxid::daemon::windows_hkcu_run_fallback_args(
                        voxid_bin,
                        config_path,
                    ))
                    .status();
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn unregister_service(kind: DaemonServiceKind, service_path: &Path) {
    match kind {
        DaemonServiceKind::MacOsLaunchAgent => {
            #[cfg(target_os = "macos")]
            {
                let uid = voxid::engine::current_euid();
                let domain = format!("gui/{uid}");
                let _ = std::process::Command::new("launchctl")
                    .args(["bootout", &domain, &service_path.display().to_string()])
                    .status();
            }
            #[cfg(not(target_os = "macos"))]
            let _ = service_path;
        }
        DaemonServiceKind::LinuxSystemdUser => {
            let _ = std::process::Command::new("systemctl")
                .args([
                    "--user",
                    "disable",
                    "--now",
                    voxid::daemon::LINUX_DAEMON_UNIT_FILENAME,
                ])
                .status();
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status();
        }
        DaemonServiceKind::WindowsUserTask => {
            let _ = std::process::Command::new("schtasks")
                .args(["/Delete", "/TN", voxid::daemon::WINDOWS_TASK_NAME, "/F"])
                .status();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn start_installed_service(kind: DaemonServiceKind, service_path: &Path) -> bool {
    match kind {
        DaemonServiceKind::MacOsLaunchAgent => {
            #[cfg(target_os = "macos")]
            {
                let uid = voxid::engine::current_euid();
                let domain = format!("gui/{uid}");
                let target = format!("{domain}/{}", voxid::daemon::MACOS_LAUNCH_AGENT_LABEL);
                let status = std::process::Command::new("launchctl")
                    .args(["kickstart", "-k", &target])
                    .status();
                if matches!(status, Ok(s) if s.success()) {
                    return true;
                }
                let boot = std::process::Command::new("launchctl")
                    .args(["bootstrap", &domain, &service_path.display().to_string()])
                    .status();
                matches!(boot, Ok(s) if s.success())
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = service_path;
                false
            }
        }
        DaemonServiceKind::LinuxSystemdUser => {
            let _ = service_path;
            matches!(
                std::process::Command::new("systemctl")
                    .args(["--user", "start", voxid::daemon::LINUX_DAEMON_UNIT_FILENAME])
                    .status(),
                Ok(s) if s.success()
            )
        }
        DaemonServiceKind::WindowsUserTask => {
            let _ = service_path;
            matches!(
                std::process::Command::new("schtasks")
                    .args(["/Run", "/TN", voxid::daemon::WINDOWS_TASK_NAME])
                    .status(),
                Ok(s) if s.success()
            )
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn stop_installed_service(kind: DaemonServiceKind, service_path: &Path) -> bool {
    match kind {
        DaemonServiceKind::MacOsLaunchAgent => {
            #[cfg(target_os = "macos")]
            {
                let uid = voxid::engine::current_euid();
                let domain = format!("gui/{uid}");
                matches!(
                    std::process::Command::new("launchctl")
                        .args(["bootout", &domain, &service_path.display().to_string()])
                        .status(),
                    Ok(s) if s.success()
                )
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = service_path;
                false
            }
        }
        DaemonServiceKind::LinuxSystemdUser => {
            let _ = service_path;
            matches!(
                std::process::Command::new("systemctl")
                    .args(["--user", "stop", voxid::daemon::LINUX_DAEMON_UNIT_FILENAME])
                    .status(),
                Ok(s) if s.success()
            )
        }
        DaemonServiceKind::WindowsUserTask => {
            let _ = service_path;
            matches!(
                std::process::Command::new("schtasks")
                    .args(["/End", "/TN", voxid::daemon::WINDOWS_TASK_NAME])
                    .status(),
                Ok(s) if s.success()
            )
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_detached_daemon(
    exe: &Path,
    config_path: &Path,
    runtime_dir: Option<&Path>,
) -> Result<u32, String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--config")
        .arg(config_path)
        .arg("run")
        .arg("--foreground")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Some(dir) = runtime_dir {
        cmd.env("VOXID_RUNTIME_DIR", dir);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe extern "C" {
            fn setsid() -> i32;
        }
        // SAFETY: `setsid` is async-signal-safe and detaches the child daemon from the terminal.
        unsafe {
            cmd.pre_exec(|| {
                let _ = setsid();
                Ok(())
            });
        }
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    Ok(child.id())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn adr0162_i1_a1_daemon_install_and_start_refuse_root() {
        let dir =
            std::env::temp_dir().join(format!("voxid-adr0162-root-unit-{}", std::process::id()));
        let cfg = dir.join("config.toml");

        let install_code = run_daemon_command(
            &cfg,
            DaemonCommand::Install {
                dry_run: false,
                no_start: true,
            },
            Privilege::Root,
        );
        assert_eq!(install_code, ExitCode::from(EXIT_NOPERM));
        assert!(!dir.exists(), "root install must not create any files");

        let start_code = run_daemon_command(&cfg, DaemonCommand::Start, Privilege::Root);
        assert_eq!(start_code, ExitCode::from(EXIT_NOPERM));

        let restart_code = run_daemon_command(&cfg, DaemonCommand::Restart, Privilege::Root);
        assert_eq!(restart_code, ExitCode::from(EXIT_NOPERM));
        assert!(!dir.exists(), "root restart must not create any files");
    }

    #[test]
    fn adr0174_i6_a3_daemon_restart_refuses_root() {
        let dir =
            std::env::temp_dir().join(format!("voxid-adr0174-root-unit-{}", std::process::id()));
        let cfg = dir.join("config.toml");

        let restart_code = run_daemon_command(&cfg, DaemonCommand::Restart, Privilege::Root);
        assert_eq!(restart_code, ExitCode::from(EXIT_NOPERM));
        assert!(!dir.exists(), "root restart must not create any files");
    }
}
