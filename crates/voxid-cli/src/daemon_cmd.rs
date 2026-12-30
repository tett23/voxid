//! `voxid daemon` CLI subcommand for managing the unprivileged user-level
//! resident audio engine daemon service (ADR 0162).

use std::path::Path;
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use voxid::daemon::ExpectedDaemon;

#[cfg(not(target_arch = "wasm32"))]
use voxid::daemon::{
    DaemonRestartStep, DaemonServiceKind, DaemonStatusReport, DaemonStopStep, ServiceRole,
    check_daemon_privilege, check_legacy_linux_service_warning, format_daemon_status_text,
    plan_daemon_restart, plan_daemon_stop, render_service, service_path, with_force_stop,
};
#[cfg(not(target_arch = "wasm32"))]
use voxid::diagnostics::{
    DAEMON_BOOTSTRAP_LOG_FILENAME, default_daemon_log_paths, ensure_private_log_dir,
    open_private_append_file,
};
#[cfg(target_arch = "wasm32")]
use voxid::driver::EXIT_UNAVAILABLE;
#[cfg(not(target_arch = "wasm32"))]
use voxid::driver::{EXIT_IOERR, EXIT_NOPERM, EXIT_PROTOCOL, EXIT_TEMPFAIL, Privilege};
#[cfg(not(target_arch = "wasm32"))]
use voxid::engine::LockHolder;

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
        long_about = "Restart the resident audio daemon\n\nGracefully shuts down the running daemon if reachable, waits for lock/socket release, starts it via the installed user-level service manager (or detached process if no service is installed), and waits for IPC Hello readiness. Fails with exit 75 if the running daemon does not exit. Refuses to run as root on Unix (exit 77)."
    )]
    Restart {
        #[arg(
            long,
            help = "Start with the default configuration in memory when config.toml is missing (the file is not created)"
        )]
        allow_missing_config: bool,
        #[arg(
            long,
            help = "End the running daemon if it does not exit when asked; a running recording can lose up to about 5 seconds at its end"
        )]
        force: bool,
        /// The GUI passes the daemon that its prompt has shown, as `<PID>:<START TIME>`.
        #[arg(long, hide = true, requires = "force", value_name = "DAEMON")]
        expect_daemon: Option<ExpectedDaemon>,
    },
    #[command(about = "Show service installation, process, and IPC protocol status")]
    Status {
        #[arg(long, value_enum, default_value_t = DaemonOutputFormat::Text)]
        format: DaemonOutputFormat,
    },
    #[command(about = "Show resident daemon diagnostic logs")]
    Logs {
        #[arg(
            short = 'n',
            long = "lines",
            alias = "tail",
            default_value_t = 100,
            help = "Number of trailing lines to show"
        )]
        lines: usize,
        #[arg(
            short = 'f',
            long = "follow",
            help = "Wait for appended log lines and follow rotation"
        )]
        follow: bool,
        #[arg(
            long = "bootstrap",
            help = "Read daemon-bootstrap.log instead of daemon.log"
        )]
        bootstrap: bool,
        #[arg(long = "path", help = "Print the resolved log file path and exit")]
        path: bool,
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
        #[arg(
            long,
            help = "Start with the default configuration in memory when config.toml is missing (the file is not created)"
        )]
        allow_missing_config: bool,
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
    // Handle `daemon logs` before service path resolution or privilege checks (ADR 0182 I8).
    if let DaemonCommand::Logs {
        lines,
        follow,
        bootstrap,
        path,
    } = command
    {
        return run_daemon_logs_command(config_path, lines, follow, bootstrap, path);
    }

    // Reject root execution for install, start, and restart before touching files or spawning processes (ADR 0162 I1, ADR 0174 I6).
    if matches!(
        command,
        DaemonCommand::Install { .. } | DaemonCommand::Start | DaemonCommand::Restart { .. }
    ) && let Err(code) = check_daemon_privilege(privilege)
    {
        eprintln!(
            "error: voxid daemon does not require root and refuses to run install/start/restart as root (exit {EXIT_NOPERM})."
        );
        return ExitCode::from(code);
    }

    let place = match ServicePlace::resolve(ServiceRole::Daemon, config_path) {
        Ok(place) => place,
        Err(code) => return code,
    };
    let player = match ServicePlace::resolve(ServiceRole::Player, config_path) {
        Ok(player) => player,
        Err(code) => return code,
    };
    let ServicePlace {
        kind,
        ref service_path,
        ref exe,
        config_path: ref abs_cfg,
        ref runtime_dir,
        ref env_log_dir,
        log_dir: ref bootstrap_log_dir,
        ..
    } = place;
    let legacy_warning = if kind == DaemonServiceKind::LinuxSystemdUser {
        let variable = |name| std::env::var(name).ok();
        check_legacy_linux_service_warning(
            variable("XDG_CONFIG_HOME").as_deref(),
            variable("HOME").as_deref(),
        )
    } else {
        None
    };

    let service_log = service_command_log();
    let mode = ServiceCommandMode::new(service_log.as_deref());

    match command {
        DaemonCommand::Install { dry_run, no_start } => {
            if let Some(warn) = &legacy_warning {
                eprintln!("warning: {warn}");
            }
            place.install(mode, dry_run, !no_start)
        }
        DaemonCommand::Uninstall { dry_run } => {
            // The player is of no use without the daemon (root ADR 0262).
            if player.service_path.exists() {
                let code = player.uninstall(mode, dry_run);
                if code != ExitCode::SUCCESS {
                    return code;
                }
            }
            place.uninstall(mode, dry_run)
        }
        DaemonCommand::Start => {
            if !abs_cfg.exists() {
                eprintln!("error: config file {} does not exist", abs_cfg.display());
                return ExitCode::from(EXIT_IOERR);
            }
            if service_path.exists() && service_manager_applies(kind, service_path) {
                match start_installed_service(mode, ServiceRole::Daemon, kind, service_path) {
                    Ok(true) => {
                        println!("started {}", service_path.display());
                        return ExitCode::SUCCESS;
                    }
                    Ok(false) => {}
                    Err(code) => return code,
                }
            }
            match spawn_detached_daemon(
                exe,
                abs_cfg,
                false,
                runtime_dir.as_deref(),
                env_log_dir.as_deref(),
                bootstrap_log_dir.as_deref(),
            ) {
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
            let service_installed =
                service_path.exists() && service_manager_applies(kind, service_path);
            let mut stopped = service_installed;
            for step in plan_daemon_stop(kind, service_installed) {
                match step {
                    DaemonStopStep::SendIpcShutdown => stopped |= shut_engine_down(kind),
                    DaemonStopStep::StopService => {
                        if let Err(code) =
                            stop_installed_service(mode, ServiceRole::Daemon, kind, service_path)
                        {
                            return code;
                        }
                    }
                }
            }
            match player.stop(mode) {
                Ok(is_player_stopped) => stopped |= is_player_stopped,
                Err(code) => return code,
            }
            if stopped {
                println!("stopped");
            } else {
                println!("not running");
            }
            ExitCode::SUCCESS
        }
        DaemonCommand::Restart {
            allow_missing_config,
            force,
            expect_daemon,
        } => {
            // Checked before anything stops, so a restart that cannot start a daemon again keeps
            // the running one (root ADR 0244).
            let config_missing = match abs_cfg.try_exists() {
                Ok(exists) => !exists,
                Err(err) => {
                    eprintln!(
                        "error: cannot check config file {}: {err}",
                        abs_cfg.display()
                    );
                    return ExitCode::from(EXIT_IOERR);
                }
            };
            if config_missing && !allow_missing_config {
                eprintln!("error: config file {} does not exist", abs_cfg.display());
                return ExitCode::from(EXIT_IOERR);
            }
            let service_installed =
                service_path.exists() && service_manager_applies(kind, service_path);
            let steps = plan_daemon_restart(
                kind,
                service_installed,
                service_path,
                exe,
                abs_cfg,
                config_missing,
            );
            let steps = if force { with_force_stop(steps) } else { steps };
            execute_restart_plan(
                mode,
                &steps,
                kind,
                expect_daemon,
                runtime_dir.as_deref(),
                env_log_dir.as_deref(),
                bootstrap_log_dir.as_deref(),
            )
        }
        DaemonCommand::Status { format } => {
            let report = collect_daemon_status(kind, service_path, legacy_warning);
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
        DaemonCommand::Logs { .. } => unreachable!("handled before service path resolution"),
    }
}

/// Where the service of a role is, and what it starts.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct ServicePlace {
    role: ServiceRole,
    kind: DaemonServiceKind,
    service_path: std::path::PathBuf,
    exe: std::path::PathBuf,
    config_path: std::path::PathBuf,
    runtime_dir: Option<std::path::PathBuf>,
    env_log_dir: Option<std::path::PathBuf>,
    log_dir: Option<std::path::PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ServicePlace {
    pub(crate) fn resolve(role: ServiceRole, config_path: &Path) -> Result<Self, ExitCode> {
        let kind = DaemonServiceKind::current();
        let variable = |name| std::env::var(name).ok();
        let Some(service_path) = service_path(
            role,
            kind,
            variable("XDG_CONFIG_HOME").as_deref(),
            variable("HOME").as_deref(),
            variable("APPDATA").as_deref(),
        ) else {
            eprintln!(
                "error: could not determine user service directory (HOME / XDG_CONFIG_HOME / APPDATA unset)"
            );
            return Err(ExitCode::from(EXIT_IOERR));
        };
        let (env_log_dir, log_dir) = resolve_daemon_log_dirs(config_path);
        Ok(Self {
            role,
            kind,
            service_path,
            exe: current_exe_abs(),
            config_path: abs_path(config_path),
            runtime_dir: std::env::var_os("VOXID_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from),
            env_log_dir,
            log_dir,
        })
    }

    /// Writes the definition and registers it. The program starts now only when it has its file.
    pub(crate) fn install(
        &self,
        mode: ServiceCommandMode<'_>,
        dry_run: bool,
        start_now: bool,
    ) -> ExitCode {
        let path = &self.service_path;
        let content = render_service(
            self.role,
            self.kind,
            &self.exe,
            &self.config_path,
            self.runtime_dir.as_deref(),
            self.env_log_dir.as_deref(),
            self.log_dir.as_deref(),
        );
        if dry_run {
            println!("# {}\n{content}", path.display());
            return ExitCode::SUCCESS;
        }
        #[cfg(unix)]
        if let Some(log_dir) = &self.log_dir
            && let Err(err) = ensure_private_log_dir(log_dir)
        {
            eprintln!(
                "error: failed to create log dir {}: {err}",
                log_dir.display()
            );
            return ExitCode::from(EXIT_IOERR);
        }
        if let Some(parent) = path.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            eprintln!("error: failed to create {}: {err}", parent.display());
            return ExitCode::from(EXIT_IOERR);
        }
        if let Err(err) = std::fs::write(path, &content) {
            eprintln!("error: failed to write {}: {err}", path.display());
            return ExitCode::from(EXIT_IOERR);
        }
        if service_manager_applies(self.kind, path) {
            let has_file = self.role.required_file(&self.config_path).exists();
            if let Err(code) = register_service(
                mode,
                self.role,
                self.kind,
                path,
                &self.exe,
                &self.config_path,
                start_now && has_file,
            ) {
                return code;
            }
        } else {
            warn_foreign_launch_agent(path);
        }
        println!("installed {}", path.display());
        ExitCode::SUCCESS
    }

    pub(crate) fn uninstall(&self, mode: ServiceCommandMode<'_>, dry_run: bool) -> ExitCode {
        let path = &self.service_path;
        if dry_run {
            println!("remove {}", path.display());
            return ExitCode::SUCCESS;
        }
        if service_manager_applies(self.kind, path) {
            if let Err(code) = unregister_service(mode, self.role, self.kind, path) {
                return code;
            }
        } else {
            warn_foreign_launch_agent(path);
        }
        if path.exists()
            && let Err(err) = std::fs::remove_file(path)
        {
            eprintln!("error: failed to remove {}: {err}", path.display());
            return ExitCode::from(EXIT_IOERR);
        }
        println!("removed {}", path.display());
        ExitCode::SUCCESS
    }

    /// Stops the player, whether a service started it or not. Returns whether there was one.
    pub(crate) fn stop(&self, mode: ServiceCommandMode<'_>) -> Result<bool, ExitCode> {
        let runtime_dir = voxid::engine::default_runtime_dir();
        let is_running = voxid::player::service::is_running(&runtime_dir);
        // The service manager first, so that it does not start the player again.
        let is_installed =
            self.service_path.exists() && service_manager_applies(self.kind, &self.service_path);
        if is_installed {
            stop_installed_service(mode, self.role, self.kind, &self.service_path)?;
        }
        voxid::player::service::end_running(&runtime_dir);
        Ok(is_running)
    }
}

/// Waits until no engine holds the lock of `runtime_dir`, and returns whether that happened.
#[cfg(not(target_arch = "wasm32"))]
fn wait_for_lock_release(runtime_dir: &Path, timeout: std::time::Duration) -> bool {
    wait_until(timeout, || {
        !voxid::engine::is_runtime_lock_held(runtime_dir)
    })
}

/// Asks every 25 ms whether `done`, and returns whether that happened within `timeout`.
#[cfg(not(target_arch = "wasm32"))]
fn wait_until(timeout: std::time::Duration, done: impl Fn() -> bool) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while !done() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    true
}

/// Sends `IpcRequest::Shutdown` and returns whether an engine accepted it.
///
/// On Windows it also gives the engine time to exit, because `schtasks /End` may follow.
#[cfg(not(target_arch = "wasm32"))]
fn shut_engine_down(kind: DaemonServiceKind) -> bool {
    const EXIT_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

    let runtime_dir = voxid::engine::default_runtime_dir();
    let accepted = matches!(
        voxid::engine::send_ipc_request(
            voxid::engine::engine_endpoint(&runtime_dir),
            &voxid::engine::IpcRequest::Shutdown
        ),
        Ok(voxid::engine::IpcResponse::Ok)
    );
    if accepted && kind == DaemonServiceKind::WindowsUserTask {
        wait_for_lock_release(&runtime_dir, EXIT_WAIT_TIMEOUT);
    }
    accepted
}

/// How long a daemon that is not starting may take to answer a `Hello`.
#[cfg(not(target_arch = "wasm32"))]
const HELLO_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(not(target_arch = "wasm32"))]
const ENDLESS_START: &str =
    "the daemon keeps starting anew without becoming ready; see `voxid daemon logs`";

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupWait {
    Ready,
    /// None is starting, and none has become ready.
    Ended,
    /// Daemons go on starting, one after another.
    NeverEnds,
}

/// Waits while the daemon of `runtime_dir` is starting, and returns whether it has finished.
/// Waits no longer than `limit`, also when one daemon after another starts (root ADR 0260).
#[cfg(not(target_arch = "wasm32"))]
fn wait_for_startup(runtime_dir: &Path, limit: std::time::Duration) -> StartupWait {
    use voxid::engine::DaemonPhase;

    if voxid::engine::settled_daemon_phase(runtime_dir) != DaemonPhase::Starting {
        return StartupWait::Ended;
    }
    if let Some(pid) = voxid::engine::starting_daemon_pid(runtime_dir) {
        eprintln!("voxid: the daemon (PID {pid}) is still starting; waiting for it");
    }
    let deadline = std::time::Instant::now() + limit;
    while voxid::engine::starting_daemon_pid(runtime_dir).is_some() {
        if std::time::Instant::now() >= deadline {
            return StartupWait::NeverEnds;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if voxid::engine::daemon_phase(runtime_dir) == DaemonPhase::Ready {
        StartupWait::Ready
    } else {
        StartupWait::Ended
    }
}

/// Waits until a daemon of `runtime_dir` answers a `Hello` with the protocol of this version.
/// The time in which a daemon is starting does not count towards `timeout`, but adds no more than
/// `start_limit` (root ADR 0260).
#[cfg(not(target_arch = "wasm32"))]
fn wait_for_hello(
    runtime_dir: &Path,
    timeout: std::time::Duration,
    start_limit: std::time::Duration,
) -> Result<(), (String, u8)> {
    use voxid::engine::{IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse};

    const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(25);

    let endpoint = voxid::engine::engine_endpoint(runtime_dir);
    let hello = IpcRequest::Hello {
        protocol_version: IPC_PROTOCOL_VERSION,
    };
    let mismatch = |detail: String| Err((format!("protocol_mismatch: {detail}"), EXIT_PROTOCOL));
    let last_deadline = std::time::Instant::now() + timeout + start_limit;
    let mut deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if voxid::engine::starting_daemon_pid(runtime_dir).is_some() {
            if std::time::Instant::now() >= last_deadline {
                return Err((ENDLESS_START.to_string(), EXIT_IOERR));
            }
            deadline = std::time::Instant::now() + timeout;
            std::thread::sleep(POLL_INTERVAL);
            continue;
        }
        match voxid::engine::send_ipc_request(&endpoint, &hello) {
            Ok(IpcResponse::Hello {
                protocol_version: IPC_PROTOCOL_VERSION,
                ..
            }) => return Ok(()),
            Ok(IpcResponse::Hello {
                protocol_version, ..
            }) => {
                return mismatch(format!(
                    "expected {IPC_PROTOCOL_VERSION}, got {protocol_version}"
                ));
            }
            Ok(IpcResponse::Error { code, message }) if code == "protocol_mismatch" => {
                return mismatch(message);
            }
            _ => std::thread::sleep(POLL_INTERVAL),
        }
    }
    Err((
        format!(
            "daemon did not respond to IPC Hello within {}s",
            timeout.as_secs()
        ),
        EXIT_IOERR,
    ))
}

#[cfg(not(target_arch = "wasm32"))]
fn execute_restart_plan(
    mode: ServiceCommandMode<'_>,
    steps: &[DaemonRestartStep],
    kind: DaemonServiceKind,
    expected: Option<ExpectedDaemon>,
    runtime_dir: Option<&Path>,
    env_log_dir: Option<&Path>,
    bootstrap_log_dir: Option<&Path>,
) -> ExitCode {
    let rt = runtime_dir
        .map(std::path::PathBuf::from)
        .unwrap_or_else(voxid::engine::default_runtime_dir);
    let endpoint = voxid::engine::engine_endpoint(&rt);
    // launchd starts a job at most every 10 s (`ThrottleInterval` in launchd.plist(5)).
    let hello_timeout = if kind == DaemonServiceKind::MacOsLaunchAgent
        && steps
            .iter()
            .any(|step| matches!(step, DaemonRestartStep::RunCommand { .. }))
    {
        std::time::Duration::from_secs(15)
    } else {
        HELLO_WAIT_TIMEOUT
    };

    let mut old_daemon = OldDaemon::default();
    for step in steps {
        let is_windows_end = kind == DaemonServiceKind::WindowsUserTask
            && matches!(step, DaemonRestartStep::RunCommand { args, .. }
                if args.first().map(String::as_str) == Some("/End"));
        // A daemon that did not exit would answer the `Hello` below in place of the new one.
        // `/End` may still stop it, so this check comes after that step.
        let starts_daemon = matches!(
            step,
            DaemonRestartStep::RunCommand { .. } | DaemonRestartStep::SpawnDetached { .. }
        ) && !is_windows_end;
        // `launchctl` and `systemctl` can still stop it, so only the `Hello` tells there.
        if starts_daemon
            && (kind == DaemonServiceKind::WindowsUserTask
                || matches!(step, DaemonRestartStep::SpawnDetached { .. }))
            && let Some(old) = old_daemon.remaining(&rt)
        {
            return did_not_exit(&old);
        }
        if kind == DaemonServiceKind::WindowsUserTask
            && starts_daemon
            && voxid::engine::is_runtime_lock_held(&rt)
        {
            eprintln!("error: the running daemon did not exit");
            return ExitCode::from(EXIT_IOERR);
        }
        match step {
            DaemonRestartStep::WaitForStartup => {
                let waited = wait_for_startup(&rt, voxid::engine::STARTUP_GRACE);
                if waited == StartupWait::Ready
                    && wait_for_hello(&rt, HELLO_WAIT_TIMEOUT, voxid::engine::STARTUP_GRACE).is_ok()
                {
                    println!("already started; not restarted");
                    return ExitCode::SUCCESS;
                }
                // The steps below must not reach a daemon that is starting.
                if waited == StartupWait::NeverEnds {
                    eprintln!("error: {ENDLESS_START}");
                    return ExitCode::from(EXIT_IOERR);
                }
            }
            DaemonRestartStep::SendIpcShutdown => {
                old_daemon.holder = LockHolder::find(&rt);
                if let Some(expected) = expected {
                    let Some(now) = old_daemon.holder else {
                        // It has exited. One that starts just now must not get the `Shutdown`.
                        continue;
                    };
                    if now.identity != expected.0 {
                        eprintln!(
                            "error: another daemon{} runs than the one to end; it was left alone",
                            pid_suffix(&now)
                        );
                        return ExitCode::from(EXIT_IOERR);
                    }
                }
                old_daemon.accepted_shutdown = matches!(
                    voxid::engine::send_ipc_request(
                        &endpoint,
                        &voxid::engine::IpcRequest::Shutdown,
                    ),
                    Ok(voxid::engine::IpcResponse::Ok)
                );
            }
            DaemonRestartStep::WaitForExit => {
                let is_forced = steps.contains(&DaemonRestartStep::ForceStop);
                old_daemon.wait_for_end(
                    &rt,
                    if is_forced && old_daemon.accepted_shutdown {
                        ACCEPTED_EXIT_WAIT_TIMEOUT
                    } else {
                        EXIT_WAIT_TIMEOUT
                    },
                );
            }
            DaemonRestartStep::ForceStop => {
                if let Err(code) = old_daemon.end_if_remaining(&rt) {
                    return code;
                }
            }
            DaemonRestartStep::RunCommand {
                program,
                args,
                fallback_command,
            } => {
                // `kickstart -k` would stop the daemon of the service that has just taken over.
                if kind == DaemonServiceKind::MacOsLaunchAgent
                    && old_daemon.was_ended
                    && wait_until(EXIT_WAIT_TIMEOUT, || old_daemon.has_successor(&rt))
                {
                    continue;
                }
                let primary_ok = match service_command_ok(mode, program, args) {
                    Ok(ok) => ok,
                    Err(code) => return code,
                };
                if !primary_ok && !is_windows_end {
                    let fallback_ok = match fallback_command {
                        Some((fb_prog, fb_args)) => {
                            match service_command_ok(mode, fb_prog, fb_args) {
                                Ok(ok) => ok,
                                Err(code) => return code,
                            }
                        }
                        None => false,
                    };
                    if !fallback_ok {
                        eprintln!(
                            "error: failed to restart daemon via `{program} {}`",
                            args.join(" ")
                        );
                        return ExitCode::from(EXIT_IOERR);
                    }
                }
                if is_windows_end {
                    wait_for_lock_release(&rt, EXIT_WAIT_TIMEOUT);
                }
            }
            DaemonRestartStep::SpawnDetached {
                voxid_bin,
                config_path,
                allow_missing_config,
            } => {
                if let Err(err) = spawn_detached_daemon(
                    voxid_bin,
                    config_path,
                    *allow_missing_config,
                    runtime_dir,
                    env_log_dir,
                    bootstrap_log_dir,
                ) {
                    eprintln!("error: failed to spawn detached daemon: {err}");
                    return ExitCode::from(EXIT_IOERR);
                }
            }
            DaemonRestartStep::WaitForHello => {
                if let Err((message, code)) =
                    wait_for_hello(&rt, hello_timeout, voxid::engine::STARTUP_GRACE)
                {
                    if let Some(old) = old_daemon.remaining(&rt) {
                        return did_not_exit(&old);
                    }
                    eprintln!("error: {message}");
                    return ExitCode::from(code);
                }
            }
        }
    }
    println!("restarted");
    ExitCode::SUCCESS
}

/// How long the old daemon may take to exit, and a waiting one to take its place.
#[cfg(not(target_arch = "wasm32"))]
const EXIT_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// How long a daemon that accepted `Shutdown` may take to close a recording before `--force` ends
/// it (root ADR 0255).
#[cfg(not(target_arch = "wasm32"))]
const ACCEPTED_EXIT_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The daemon that a restart replaces (root ADR 0255).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct OldDaemon {
    /// Who held the lock before `Shutdown` was sent.
    holder: Option<LockHolder>,
    accepted_shutdown: bool,
    /// Whether `--force` had to end it.
    was_ended: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl OldDaemon {
    /// The daemon, if it still holds the lock.
    fn remaining(&self, runtime_dir: &Path) -> Option<LockHolder> {
        self.holder.filter(|old| old.still_holds(runtime_dir))
    }

    /// Whether another daemon, known by its `engine.state`, holds the lock.
    fn has_successor(&self, runtime_dir: &Path) -> bool {
        let old = self.holder.and_then(|old| old.identity);
        LockHolder::find(runtime_dir)
            .is_some_and(|now| now.identity.is_some() && now.identity != old)
    }

    fn wait_for_end(&self, runtime_dir: &Path, timeout: std::time::Duration) -> bool {
        self.holder
            .is_none_or(|old| wait_until(timeout, || old.has_ended(runtime_dir)))
    }

    /// Ends the daemon if it did not exit, or fails without starting another one.
    fn end_if_remaining(&mut self, runtime_dir: &Path) -> Result<(), ExitCode> {
        let Some(old) = self.remaining(runtime_dir) else {
            return Ok(());
        };
        if let Err(refusal) = voxid::engine::end_daemon(runtime_dir, &old) {
            // It may have exited while it was looked at.
            if self.remaining(runtime_dir).is_none() {
                return Ok(());
            }
            let process = old.pid.map_or_else(
                || "the running daemon".to_string(),
                |pid| format!("process {pid}"),
            );
            eprintln!("error: did not end {process}: {refusal}");
            return Err(ExitCode::from(EXIT_IOERR));
        }
        self.was_ended = true;
        let pid = pid_suffix(&old);
        eprintln!("voxid: the daemon{pid} did not exit; ending it");
        if self.wait_for_end(runtime_dir, EXIT_WAIT_TIMEOUT) {
            return Ok(());
        }
        eprintln!(
            "error: the daemon{pid} still runs {} s after it was ended",
            EXIT_WAIT_TIMEOUT.as_secs()
        );
        Err(ExitCode::from(EXIT_TEMPFAIL))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn pid_suffix(daemon: &LockHolder) -> String {
    daemon
        .pid
        .map_or_else(String::new, |pid| format!(" (PID {pid})"))
}

/// Reports a daemon that was asked to exit and still runs (root ADR 0255 section 1).
#[cfg(not(target_arch = "wasm32"))]
fn did_not_exit(daemon: &LockHolder) -> ExitCode {
    eprintln!(
        "error: the running daemon{} did not exit; run `voxid daemon restart --force` to end it (a running recording can lose up to about 5 seconds at its end)",
        pid_suffix(daemon)
    );
    ExitCode::from(EXIT_TEMPFAIL)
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

/// How service manager commands (`launchctl`, `systemctl`, `schtasks`, `reg`) are handled
/// (root ADR 0224).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy)]
pub(crate) enum ServiceCommandMode<'a> {
    /// Spawn the command.
    Execute,
    /// Append the argv to this file and report success without spawning anything.
    Record(&'a Path),
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> ServiceCommandMode<'a> {
    pub(crate) fn new(log: Option<&'a Path>) -> Self {
        log.map_or(Self::Execute, Self::Record)
    }
}

/// Reads `VOXID_SERVICE_COMMAND_LOG`; an empty value counts as unset (root ADR 0224).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn service_command_log() -> Option<std::path::PathBuf> {
    std::env::var_os("VOXID_SERVICE_COMMAND_LOG")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
}

/// The single entry point for service manager commands (root ADR 0224 I1, I2).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn run_service_command(
    mode: ServiceCommandMode<'_>,
    program: &str,
    args: &[String],
) -> std::io::Result<std::process::ExitStatus> {
    match mode {
        ServiceCommandMode::Execute => std::process::Command::new(program).args(args).status(),
        ServiceCommandMode::Record(path) => {
            use std::io::Write;

            let line = std::iter::once(program)
                .chain(args.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" ");
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?
                .write_all(format!("{line}\n").as_bytes())?;
            Ok(std::process::ExitStatus::default())
        }
    }
}

/// Runs a service manager command and returns whether it succeeded.
///
/// A command that cannot be spawned counts as failed, while a command that cannot be
/// recorded ends `voxid` with `EXIT_IOERR` (root ADR 0224 I2).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn service_command_ok<S: AsRef<str>>(
    mode: ServiceCommandMode<'_>,
    program: &str,
    args: &[S],
) -> Result<bool, ExitCode> {
    let args: Vec<String> = args.iter().map(|a| a.as_ref().to_string()).collect();
    match (run_service_command(mode, program, &args), mode) {
        (Ok(status), _) => Ok(status.success()),
        (Err(_), ServiceCommandMode::Execute) => Ok(false),
        (Err(err), ServiceCommandMode::Record(path)) => {
            eprintln!(
                "error: failed to record service command to {}: {err}",
                path.display()
            );
            Err(ExitCode::from(EXIT_IOERR))
        }
    }
}

/// Whether the OS service manager may be used for the definition at `service_path`.
///
/// `launchctl bootout` and `kickstart` address the service by its label, so a `LaunchAgent`
/// outside the login user's home would stop the real one (root ADR 0224 I5).
#[cfg(not(target_arch = "wasm32"))]
fn service_manager_applies(kind: DaemonServiceKind, service_path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        kind != DaemonServiceKind::MacOsLaunchAgent
            || voxid::daemon::launch_agent_is_login_owned(
                service_path,
                voxid::engine::login_home_dir().as_deref(),
            )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (kind, service_path);
        true
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn warn_foreign_launch_agent(service_path: &Path) {
    #[cfg(target_os = "macos")]
    let login_dir = voxid::engine::login_home_dir().map_or_else(
        || "unknown".to_string(),
        |home| {
            home.join("Library")
                .join("LaunchAgents")
                .display()
                .to_string()
        },
    );
    #[cfg(not(target_os = "macos"))]
    let login_dir = "unknown";
    eprintln!(
        "warning: {} is outside the login user's LaunchAgents ({login_dir}); skipping launchctl",
        service_path.display()
    );
}

/// `gui/<uid>`, the launchd domain of the login session.
#[cfg(target_os = "macos")]
fn launchd_domain() -> String {
    format!("gui/{}", voxid::engine::current_euid())
}

#[cfg(not(target_arch = "wasm32"))]
fn register_service(
    mode: ServiceCommandMode<'_>,
    role: ServiceRole,
    kind: DaemonServiceKind,
    service_path: &Path,
    voxid_bin: &Path,
    config_path: &Path,
    start_now: bool,
) -> Result<(), ExitCode> {
    match kind {
        DaemonServiceKind::MacOsLaunchAgent => {
            #[cfg(target_os = "macos")]
            {
                let domain = launchd_domain();
                let path = service_path.display().to_string();
                service_command_ok(mode, "launchctl", &["bootout", &domain, &path])?;
                if start_now {
                    service_command_ok(mode, "launchctl", &["bootstrap", &domain, &path])?;
                }
            }
        }
        DaemonServiceKind::LinuxSystemdUser => {
            service_command_ok(mode, "systemctl", &["--user", "daemon-reload"])?;
            let unit = role.systemd_unit();
            let args: &[&str] = if start_now {
                &["--user", "enable", "--now", unit]
            } else {
                &["--user", "enable", unit]
            };
            service_command_ok(mode, "systemctl", args)?;
        }
        DaemonServiceKind::WindowsUserTask => {
            let create_args = voxid::daemon::schtasks_create_args(role, service_path);
            if !service_command_ok(mode, "schtasks", &create_args)? {
                let run_args = voxid::daemon::run_key_args(role, voxid_bin, config_path);
                service_command_ok(mode, "reg", &run_args)?;
            }
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn unregister_service(
    mode: ServiceCommandMode<'_>,
    role: ServiceRole,
    kind: DaemonServiceKind,
    service_path: &Path,
) -> Result<(), ExitCode> {
    match kind {
        DaemonServiceKind::MacOsLaunchAgent => {
            stop_installed_service(mode, role, kind, service_path)?;
        }
        DaemonServiceKind::LinuxSystemdUser => {
            let unit = role.systemd_unit();
            service_command_ok(mode, "systemctl", &["--user", "disable", "--now", unit])?;
            service_command_ok(mode, "systemctl", &["--user", "daemon-reload"])?;
        }
        DaemonServiceKind::WindowsUserTask => {
            let task = role.windows_task();
            service_command_ok(mode, "schtasks", &["/Delete", "/TN", task, "/F"])?;
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn start_installed_service(
    mode: ServiceCommandMode<'_>,
    role: ServiceRole,
    kind: DaemonServiceKind,
    service_path: &Path,
) -> Result<bool, ExitCode> {
    match kind {
        DaemonServiceKind::MacOsLaunchAgent => {
            #[cfg(target_os = "macos")]
            {
                let domain = launchd_domain();
                let target = format!("{domain}/{}", role.launch_agent_label());
                if service_command_ok(mode, "launchctl", &["kickstart", "-k", &target])? {
                    return Ok(true);
                }
                let path = service_path.display().to_string();
                service_command_ok(mode, "launchctl", &["bootstrap", &domain, &path])
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = service_path;
                Ok(false)
            }
        }
        DaemonServiceKind::LinuxSystemdUser => {
            service_command_ok(mode, "systemctl", &["--user", "start", role.systemd_unit()])
        }
        DaemonServiceKind::WindowsUserTask => {
            service_command_ok(mode, "schtasks", &["/Run", "/TN", role.windows_task()])
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn stop_installed_service(
    mode: ServiceCommandMode<'_>,
    role: ServiceRole,
    kind: DaemonServiceKind,
    service_path: &Path,
) -> Result<bool, ExitCode> {
    match kind {
        DaemonServiceKind::MacOsLaunchAgent => {
            #[cfg(target_os = "macos")]
            {
                let path = service_path.display().to_string();
                service_command_ok(mode, "launchctl", &["bootout", &launchd_domain(), &path])
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = service_path;
                Ok(false)
            }
        }
        DaemonServiceKind::LinuxSystemdUser => {
            service_command_ok(mode, "systemctl", &["--user", "stop", role.systemd_unit()])
        }
        DaemonServiceKind::WindowsUserTask => {
            service_command_ok(mode, "schtasks", &["/End", "/TN", role.windows_task()])
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn load_config_tolerantly(
    config_path: &Path,
    warn_on_error: bool,
) -> Option<voxid::config::VoxidConfig> {
    match voxid::fs::load_config(config_path) {
        Ok(cfg) => cfg,
        Err(err) => {
            if warn_on_error {
                eprintln!(
                    "voxid: warning: ignoring config `{}` for log path resolution: {err}",
                    config_path.display()
                );
            }
            None
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_daemon_log_dirs(
    config_path: &Path,
) -> (Option<std::path::PathBuf>, Option<std::path::PathBuf>) {
    let env_log_dir = std::env::var("VOXID_LOG_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);
    let cfg = load_config_tolerantly(config_path, false);
    let bootstrap_log_dir =
        default_daemon_log_paths(cfg.as_ref().map(|c| &c.logging)).map(|p| p.dir);
    (env_log_dir, bootstrap_log_dir)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_daemon_logs_command(
    config_path: &Path,
    lines: usize,
    follow: bool,
    bootstrap: bool,
    print_path: bool,
) -> ExitCode {
    let cfg = load_config_tolerantly(config_path, true);
    let Some(paths) = default_daemon_log_paths(cfg.as_ref().map(|c| &c.logging)) else {
        eprintln!(
            "error: could not determine daemon log directory (VOXID_LOG_DIR / HOME / XDG_STATE_HOME / LOCALAPPDATA unset)"
        );
        return ExitCode::from(EXIT_IOERR);
    };
    let target = if bootstrap {
        paths.bootstrap_log
    } else {
        paths.main_log
    };
    if print_path {
        println!("{}", target.display());
        return ExitCode::SUCCESS;
    }

    let meta = match std::fs::metadata(&target) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("voxid: log file does not exist: {}", target.display());
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!(
                "error: failed to access log file {}: {err}",
                target.display()
            );
            return ExitCode::from(EXIT_IOERR);
        }
    };
    if !meta.is_file() {
        eprintln!(
            "error: log path is not a regular file: {}",
            target.display()
        );
        return ExitCode::from(EXIT_IOERR);
    }

    let mut file = match std::fs::File::open(&target) {
        Ok(f) => f,
        Err(err) => {
            eprintln!("error: failed to open log file {}: {err}", target.display());
            return ExitCode::from(EXIT_IOERR);
        }
    };

    if let Err(err) = write_tail_lines(&mut file, lines, &mut std::io::stdout().lock()) {
        eprintln!("error: failed to read log file {}: {err}", target.display());
        return ExitCode::from(EXIT_IOERR);
    }
    if !follow {
        return ExitCode::SUCCESS;
    }

    if let Err(err) = follow_log_file(&target, file) {
        eprintln!(
            "error: failed to follow log file {}: {err}",
            target.display()
        );
        return ExitCode::from(EXIT_IOERR);
    }
    ExitCode::SUCCESS
}

#[cfg(not(target_arch = "wasm32"))]
fn write_tail_lines(
    file: &mut std::fs::File,
    max_lines: usize,
    out: &mut dyn std::io::Write,
) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};

    let file_len = file.metadata()?.len();
    if max_lines == 0 || file_len == 0 {
        return Ok(());
    }

    const CHUNK_SIZE: u64 = 8192;
    let mut scan_end = file_len;
    let mut last_byte = [0u8; 1];
    file.seek(SeekFrom::Start(file_len - 1))?;
    file.read_exact(&mut last_byte)?;
    if last_byte[0] == b'\n' {
        scan_end = file_len - 1;
    }

    let mut remaining = max_lines;
    let mut pos = scan_end;
    let mut start_offset = 0u64;
    let mut buf = vec![0u8; CHUNK_SIZE as usize];
    let mut found = false;

    while pos > 0 && !found {
        let to_read = pos.min(CHUNK_SIZE);
        let chunk_start = pos - to_read;
        file.seek(SeekFrom::Start(chunk_start))?;
        file.read_exact(&mut buf[..to_read as usize])?;
        for idx in (0..to_read as usize).rev() {
            if buf[idx] == b'\n' {
                remaining -= 1;
                if remaining == 0 {
                    start_offset = chunk_start + (idx as u64) + 1;
                    found = true;
                    break;
                }
            }
        }
        pos = chunk_start;
    }

    file.seek(SeekFrom::Start(start_offset))?;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
    }
    out.flush()
}

#[cfg(not(target_arch = "wasm32"))]
fn drain_from_offset(
    file: &mut std::fs::File,
    offset: &mut u64,
    out: &mut dyn std::io::Write,
) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};

    file.seek(SeekFrom::Start(*offset))?;
    let mut buf = [0u8; 8192];
    let mut wrote = false;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        *offset += n as u64;
        wrote = true;
    }
    if wrote {
        out.flush()?;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn follow_log_file(path: &Path, mut file: std::fs::File) -> std::io::Result<()> {
    const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

    let meta = file.metadata()?;
    let mut offset = meta.len();
    #[cfg(unix)]
    let mut current_id = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let mut current_created = meta.created().ok();

    loop {
        {
            let mut out = std::io::stdout().lock();
            if let Err(err) = drain_from_offset(&mut file, &mut offset, &mut out) {
                if err.kind() == std::io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(err);
            }
        }

        std::thread::sleep(POLL_INTERVAL);

        let path_meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };

        #[cfg(unix)]
        let rotated = {
            use std::os::unix::fs::MetadataExt;
            (path_meta.dev(), path_meta.ino()) != current_id
        };
        #[cfg(not(unix))]
        let rotated = {
            let created_changed = matches!(
                (path_meta.created().ok(), current_created),
                (Some(next), Some(prev)) if next != prev
            );
            created_changed || path_meta.len() < offset
        };

        if rotated {
            // Drain any remaining lines written to the old inode before switching.
            let mut out = std::io::stdout().lock();
            if let Err(err) = drain_from_offset(&mut file, &mut offset, &mut out)
                && err.kind() == std::io::ErrorKind::BrokenPipe
            {
                return Ok(());
            }
            drop(out);
            if let Ok(next_file) = std::fs::File::open(path) {
                if let Ok(next_meta) = next_file.metadata() {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt;
                        current_id = (next_meta.dev(), next_meta.ino());
                    }
                    #[cfg(not(unix))]
                    {
                        current_created = next_meta.created().ok();
                    }
                }
                file = next_file;
                offset = 0;
            }
        } else if path_meta.len() < offset {
            // Handle in-place truncation (`max_files == 1`).
            offset = 0;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_detached_daemon(
    exe: &Path,
    config_path: &Path,
    allow_missing_config: bool,
    runtime_dir: Option<&Path>,
    env_log_dir: Option<&Path>,
    bootstrap_log_dir: Option<&Path>,
) -> Result<u32, String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--config")
        .arg(config_path)
        .arg("run")
        .arg("--foreground")
        .args(allow_missing_config.then_some("--allow-missing-config"))
        .stdin(std::process::Stdio::null());
    #[cfg(unix)]
    {
        if let Some(log_dir) = bootstrap_log_dir {
            ensure_private_log_dir(log_dir)
                .map_err(|e| format!("failed to prepare log dir {}: {e}", log_dir.display()))?;
            let bootstrap_path = log_dir.join(DAEMON_BOOTSTRAP_LOG_FILENAME);
            let stdout_file = open_private_append_file(&bootstrap_path).map_err(|e| {
                format!(
                    "failed to open bootstrap log {}: {e}",
                    bootstrap_path.display()
                )
            })?;
            let stderr_file = stdout_file
                .try_clone()
                .map_err(|e| format!("failed to clone bootstrap log fd: {e}"))?;
            cmd.stdout(std::process::Stdio::from(stdout_file))
                .stderr(std::process::Stdio::from(stderr_file));
        } else {
            cmd.stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
        }
    }
    #[cfg(not(unix))]
    {
        let _ = bootstrap_log_dir;
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
    }
    if let Some(dir) = runtime_dir {
        cmd.env("VOXID_RUNTIME_DIR", dir);
    }
    if let Some(dir) = env_log_dir {
        cmd.env("VOXID_LOG_DIR", dir);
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
        keep_std_handles_from_children();
    }
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    Ok(child.id())
}

/// Stops children from inheriting the standard handles of this process.
///
/// `CreateProcessW` passes on every inheritable handle, not only the ones chosen for the child.
/// A detached daemon would keep the output pipe of this process open, and a caller that reads
/// it to the end, as the GUI does, would wait until the daemon exits.
#[cfg(target_os = "windows")]
fn keep_std_handles_from_children() {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetHandleInformation(object: RawHandle, mask: u32, flags: u32) -> i32;
    }
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        // SAFETY: The call only clears a flag; a missing or console handle makes it fail harmlessly.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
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

        let restart_code = run_daemon_command(
            &cfg,
            DaemonCommand::Restart {
                allow_missing_config: true,
                force: false,
                expect_daemon: None,
            },
            Privilege::Root,
        );
        assert_eq!(restart_code, ExitCode::from(EXIT_NOPERM));
        assert!(!dir.exists(), "root restart must not create any files");
    }

    #[test]
    fn adr0174_i6_a3_daemon_restart_refuses_root() {
        let dir =
            std::env::temp_dir().join(format!("voxid-adr0174-root-unit-{}", std::process::id()));
        let cfg = dir.join("config.toml");

        let restart_code = run_daemon_command(
            &cfg,
            DaemonCommand::Restart {
                allow_missing_config: true,
                force: false,
                expect_daemon: None,
            },
            Privilege::Root,
        );
        assert_eq!(restart_code, ExitCode::from(EXIT_NOPERM));
        assert!(!dir.exists(), "root restart must not create any files");
    }

    fn argv(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_string()).collect()
    }

    #[test]
    fn adr0224_i1_record_mode_appends_argv_without_spawning() {
        const MISSING: &str = "voxid-adr0224-no-such-program";
        let dir = std::env::temp_dir().join(format!("voxid-adr0224-i1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("service-commands.log");
        let mode = ServiceCommandMode::new(Some(&log));

        for args in [argv(&["--user", "daemon-reload"]), argv(&["second"])] {
            let status = run_service_command(mode, MISSING, &args).expect("record");
            assert!(status.success());
        }
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            format!("{MISSING} --user daemon-reload\n{MISSING} second\n")
        );
        assert!(matches!(
            ServiceCommandMode::new(None),
            ServiceCommandMode::Execute
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0224_i2_record_mode_fails_closed_when_log_unwritable() {
        let log = std::env::temp_dir()
            .join(format!("voxid-adr0224-i2-missing-{}", std::process::id()))
            .join("service-commands.log");
        let mode = ServiceCommandMode::Record(&log);

        assert!(run_service_command(mode, "voxid-adr0224-no-such-program", &[]).is_err());
        assert_eq!(
            service_command_ok(mode, "voxid-adr0224-no-such-program", &argv(&["x"])),
            Err(ExitCode::from(EXIT_IOERR))
        );
        assert!(!log.exists());
    }

    #[cfg(unix)]
    #[test]
    fn adr0182_i2_i3_a2_spawn_detached_daemon_writes_bootstrap_log() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "voxid-adr0182-spawn-detached-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let log_dir = dir.join("logs");
        let script = dir.join("fake-voxid.sh");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &script,
            "#!/bin/sh\necho \"out-env=${VOXID_LOG_DIR:-UNSET}\"\necho \"err-line\" >&2\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cfg = dir.join("config.toml");
        std::fs::write(&cfg, "schema_version = 1\n").unwrap();

        // Case 1: env_log_dir = Some -> VOXID_LOG_DIR propagated, bootstrap dir 0o700, log 0o600.
        let _pid =
            spawn_detached_daemon(&script, &cfg, false, None, Some(&log_dir), Some(&log_dir))
                .expect("spawn fake daemon with env_log_dir");
        let bootstrap = log_dir.join(DAEMON_BOOTSTRAP_LOG_FILENAME);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if let Ok(text) = std::fs::read_to_string(&bootstrap)
                && text.contains("err-line")
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mode_dir = std::fs::metadata(&log_dir).unwrap().permissions().mode() & 0o777;
        let mode_file = std::fs::metadata(&bootstrap).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode_dir, 0o700);
        assert_eq!(mode_file, 0o600);
        let text = std::fs::read_to_string(&bootstrap).unwrap();
        assert!(
            text.contains(&format!("out-env={}", log_dir.display())),
            "text={text}"
        );
        assert!(text.contains("err-line"), "text={text}");

        // Case 2: env_log_dir = None -> VOXID_LOG_DIR not injected, still appends to bootstrap log.
        let log_dir2 = dir.join("logs2");
        let _pid2 = spawn_detached_daemon(&script, &cfg, false, None, None, Some(&log_dir2))
            .expect("spawn fake daemon without env_log_dir");
        let bootstrap2 = log_dir2.join(DAEMON_BOOTSTRAP_LOG_FILENAME);
        let deadline2 = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < deadline2 {
            if let Ok(text2) = std::fs::read_to_string(&bootstrap2)
                && text2.contains("err-line")
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let text2 = std::fs::read_to_string(&bootstrap2).unwrap();
        assert!(
            text2.contains("out-env=UNSET") || !text2.contains(&log_dir2.display().to_string()),
            "text2={text2}"
        );
        assert!(text2.contains("err-line"), "text2={text2}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Root of a hung daemon: a copy of this test binary named `voxid`, which the test starts and
    /// which holds the lock without answering.
    #[cfg(unix)]
    struct HungDaemon {
        dir: std::path::PathBuf,
        child: std::process::Child,
    }

    #[cfg(unix)]
    const HUNG_DAEMON_DIR: &str = "VOXID_ADR0255_HUNG_DAEMON_DIR";

    #[cfg(unix)]
    impl HungDaemon {
        fn start(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("vx255-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let bin = dir.join("voxid");
            std::fs::copy(std::env::current_exe().unwrap(), &bin).unwrap();
            let child = std::process::Command::new(&bin)
                .args(["--exact", "daemon_cmd::tests::hold_the_lock_for_adr0255"])
                .env(HUNG_DAEMON_DIR, &dir)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let daemon = Self { dir, child };
            assert!(
                wait_until(std::time::Duration::from_secs(60), || {
                    voxid::engine::daemon_phase(&daemon.dir) == voxid::engine::DaemonPhase::Ready
                }),
                "the copy does not take the lock"
            );
            daemon
        }
    }

    #[cfg(unix)]
    impl Drop for HungDaemon {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Does nothing unless [`HungDaemon`] runs it.
    #[cfg(unix)]
    #[test]
    fn hold_the_lock_for_adr0255() {
        let Some(dir) = std::env::var_os(HUNG_DAEMON_DIR) else {
            return;
        };
        let dir = Path::new(&dir);
        let _lock = voxid::engine::RuntimeLock::acquire(dir).unwrap();
        let state = voxid::engine::EngineStateFile::starting(dir);
        state.mark_ready();
        std::thread::sleep(std::time::Duration::from_secs(300));
    }

    #[cfg(unix)]
    #[test]
    fn adr0255_i7_launchctl_is_not_called_for_a_daemon_that_took_over() {
        // Who holds a lock without `engine.state` is not known.
        for new in ["service", "unknown", "nobody"] {
            let takes_over = new == "service";
            let mut daemon = HungDaemon::start(new);
            let log = daemon.dir.join("service-commands.log");
            let steps = [
                DaemonRestartStep::SendIpcShutdown,
                DaemonRestartStep::ForceStop,
                DaemonRestartStep::RunCommand {
                    program: "launchctl".to_string(),
                    args: vec!["kickstart".to_string()],
                    fallback_command: None,
                },
            ];
            let dir = daemon.dir.clone();
            std::thread::scope(|scope| {
                let restart = scope.spawn(|| {
                    execute_restart_plan(
                        ServiceCommandMode::Record(&log),
                        &steps,
                        DaemonServiceKind::MacOsLaunchAgent,
                        None,
                        Some(&dir),
                        None,
                        None,
                    )
                });
                daemon.child.wait().unwrap();
                // The daemon of the service tries the lock every second.
                let new = (new != "nobody").then(|| {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    let lock = voxid::engine::RuntimeLock::acquire(&dir).unwrap();
                    let state = takes_over.then(|| {
                        let state = voxid::engine::EngineStateFile::starting(&dir);
                        state.mark_ready();
                        state
                    });
                    (lock, state)
                });
                assert_eq!(restart.join().unwrap(), ExitCode::SUCCESS);
                assert_eq!(log.exists(), !takes_over);
                drop(new);
            });
        }
    }

    #[cfg(unix)]
    #[test]
    fn adr0255_i2_force_leaves_a_daemon_that_has_taken_over() {
        let mut old = HungDaemon::start("taken-over");
        let dir = old.dir.clone();
        let remembered = LockHolder::find(&dir).unwrap();
        old.child.kill().unwrap();
        old.child.wait().unwrap();

        let child = std::process::Command::new(dir.join("voxid"))
            .args(["--exact", "daemon_cmd::tests::hold_the_lock_for_adr0255"])
            .env(HUNG_DAEMON_DIR, &dir)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut successor = HungDaemon { dir, child };
        assert!(
            wait_until(std::time::Duration::from_secs(60), || {
                LockHolder::find(&successor.dir).and_then(|holder| holder.pid)
                    == Some(successor.child.id())
            }),
            "the successor did not take the lock"
        );

        let mut restart = OldDaemon {
            holder: Some(remembered),
            ..OldDaemon::default()
        };
        assert_eq!(restart.end_if_remaining(&successor.dir), Ok(()));
        assert!(successor.child.try_wait().unwrap().is_none());
        assert_eq!(
            LockHolder::find(&successor.dir).and_then(|holder| holder.pid),
            Some(successor.child.id())
        );
    }
}

#[cfg(all(test, unix))]
mod endless_start_tests {
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    use voxid::engine::{EngineStateFile, RuntimeLock};

    use super::*;

    const LIMIT: Duration = Duration::from_millis(500);

    /// Runs `wait` for a runtime directory whose daemons always start anew.
    fn wait_for_endless_start<T: Send + 'static>(
        name: &str,
        wait: impl FnOnce(&Path) -> T + Send + 'static,
    ) -> Option<T> {
        let dir = std::env::temp_dir().join(format!("vx260u-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _lock = RuntimeLock::acquire(&dir).unwrap();
        let mut state = EngineStateFile::starting(&dir);
        let (done, result): (_, Receiver<T>) = channel();
        std::thread::spawn({
            let dir = dir.clone();
            move || done.send(wait(&dir))
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut ended = None;
        while ended.is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            // The next start replaces the file before the old one is gone.
            std::mem::forget(std::mem::replace(
                &mut state,
                EngineStateFile::starting(&dir),
            ));
            ended = result.try_recv().ok();
        }
        drop(state);
        let _ = std::fs::remove_dir_all(&dir);
        ended
    }

    #[test]
    fn adr0260_wait_for_an_endless_start_ends() {
        let waited = wait_for_endless_start("startup", |dir| wait_for_startup(dir, LIMIT));
        assert_eq!(waited, Some(StartupWait::NeverEnds));
    }

    #[test]
    fn adr0260_wait_for_the_answer_of_an_endless_start_ends() {
        let waited = wait_for_endless_start("hello", |dir| wait_for_hello(dir, LIMIT, LIMIT));
        let (message, code) = waited.expect("the wait never ends").unwrap_err();
        assert!(message.contains("keeps starting anew"), "{message}");
        assert_eq!(code, EXIT_IOERR);
    }
}
