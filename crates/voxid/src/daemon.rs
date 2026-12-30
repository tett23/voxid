//! Platform-independent user-level resident daemon service definitions,
//! privilege checks, and status reporting types (ADR 0162).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::driver::{EXIT_NOPERM, Platform, Privilege, systemd_user_unit_path};

/// Reverse-DNS label for the macOS user `LaunchAgent`.
pub const MACOS_LAUNCH_AGENT_LABEL: &str = "com.voxid.engine";

/// Filename of the macOS user `LaunchAgent` plist.
pub const MACOS_LAUNCH_AGENT_FILENAME: &str = "com.voxid.engine.plist";

/// Filename of the Linux `systemd --user` unit introduced by ADR 0162.
pub const LINUX_DAEMON_UNIT_FILENAME: &str = "voxid-engine.service";

/// Task Scheduler task name for Windows non-elevated user logon startup.
pub const WINDOWS_TASK_NAME: &str = "VoxidEngine";

/// Registry Run key used as fallback when Task Scheduler registration fails.
pub const WINDOWS_RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

/// Program that a service definition starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceRole {
    Daemon,
    /// The player of audio files (root ADR 0262).
    Player,
}

impl ServiceRole {
    pub const ALL: [Self; 2] = [Self::Daemon, Self::Player];

    /// Reverse-DNS label of the macOS `LaunchAgent`.
    #[must_use]
    pub const fn launch_agent_label(self) -> &'static str {
        match self {
            Self::Daemon => MACOS_LAUNCH_AGENT_LABEL,
            Self::Player => "com.voxid.player",
        }
    }

    /// Filename of the `systemd --user` unit.
    #[must_use]
    pub const fn systemd_unit(self) -> &'static str {
        match self {
            Self::Daemon => LINUX_DAEMON_UNIT_FILENAME,
            Self::Player => "voxid-player.service",
        }
    }

    /// Name of the Windows task and of the value of the Run key.
    #[must_use]
    pub const fn windows_task(self) -> &'static str {
        match self {
            Self::Daemon => WINDOWS_TASK_NAME,
            Self::Player => "VoxidPlayer",
        }
    }

    /// Arguments after `--config <path>`. A service waits while another process of its role runs
    /// (root ADR 0242).
    const fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::Daemon => &["run", "--foreground", "--wait-for-lock"],
            Self::Player => &["player", "run", "--wait"],
        }
    }

    /// File without which the program ends at once, so that the system must not start it.
    #[must_use]
    pub fn required_file(self, config_path: &Path) -> PathBuf {
        match self {
            Self::Daemon => config_path.to_path_buf(),
            Self::Player => config_path.with_file_name("player.toml"),
        }
    }

    const fn log_filename(self) -> &'static str {
        match self {
            Self::Daemon => crate::diagnostics::DAEMON_BOOTSTRAP_LOG_FILENAME,
            Self::Player => "player.log",
        }
    }

    const fn systemd_description(self) -> &'static str {
        match self {
            Self::Daemon => "voxid resident audio engine daemon",
            Self::Player => "voxid player of audio files",
        }
    }

    const fn windows_description(self) -> &'static str {
        match self {
            Self::Daemon => "voxid unprivileged user-level audio daemon",
            Self::Player => "voxid player of audio files",
        }
    }
}

/// OS-specific user-level background service mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DaemonServiceKind {
    MacOsLaunchAgent,
    LinuxSystemdUser,
    WindowsUserTask,
}

impl DaemonServiceKind {
    /// Returns the default service kind for `platform`.
    #[must_use]
    pub const fn for_platform(platform: Platform) -> Self {
        match platform {
            Platform::MacOs => Self::MacOsLaunchAgent,
            Platform::Linux | Platform::Other => Self::LinuxSystemdUser,
            Platform::Windows => Self::WindowsUserTask,
        }
    }

    /// Returns the compile-time target's default service kind.
    #[must_use]
    pub const fn current() -> Self {
        Self::for_platform(Platform::current())
    }

    /// Returns a stable lowercase identifier for text/JSON output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MacOsLaunchAgent => "macos_launch_agent",
            Self::LinuxSystemdUser => "linux_systemd_user",
            Self::WindowsUserTask => "windows_user_task",
        }
    }
}

/// Structured status snapshot returned by `voxid daemon status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStatusReport {
    pub service_kind: DaemonServiceKind,
    pub service_installed: bool,
    pub service_path: String,
    pub running: bool,
    pub pid: Option<u32>,
    pub ipc_protocol_version: Option<u32>,
    pub config_revision: Option<u64>,
    pub legacy_service_warning: Option<String>,
}

/// Rejects root execution on Unix for unprivileged daemon `install` / `start` (ADR 0162 `I1`).
pub const fn check_daemon_privilege(privilege: Privilege) -> Result<(), u8> {
    match privilege {
        Privilege::Root => Err(EXIT_NOPERM),
        Privilege::User => Ok(()),
    }
}

/// Escapes special XML characters for plist and Task Scheduler XML output.
#[must_use]
pub fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Resolves `~/Library/LaunchAgents/com.voxid.engine.plist` on macOS.
#[must_use]
pub fn macos_launch_agent_path(home: Option<&str>) -> Option<PathBuf> {
    launch_agent_path(ServiceRole::Daemon, home)
}

fn launch_agent_path(role: ServiceRole, home: Option<&str>) -> Option<PathBuf> {
    let home = home.filter(|h| !h.is_empty())?;
    Some(
        PathBuf::from(home)
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{}.plist", role.launch_agent_label())),
    )
}

/// Whether `service_path` is the `LaunchAgent` plist of the login user's own home (root ADR 0224 I5).
///
/// Both parent directories are canonicalized before the comparison; a side that cannot be
/// canonicalized is compared as given. `login_home = None` never matches.
#[must_use]
pub fn launch_agent_is_login_owned(service_path: &Path, login_home: Option<&Path>) -> bool {
    let Some((home, dir)) = login_home.zip(service_path.parent()) else {
        return false;
    };
    let resolve = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    service_path.file_name() == Some(MACOS_LAUNCH_AGENT_FILENAME.as_ref())
        && resolve(dir) == resolve(&home.join("Library").join("LaunchAgents"))
}

/// Renders the macOS user `LaunchAgent` plist (`KeepAlive.PathState` only; no `RunAtLoad` / `SuccessfulExit`, root ADR 0218).
#[must_use]
pub fn render_macos_launch_agent_plist(
    voxid_bin: &Path,
    config_path: &Path,
    runtime_dir: Option<&Path>,
) -> String {
    render_macos_launch_agent_plist_with_log_dir(voxid_bin, config_path, runtime_dir, None, None)
}

/// Renders the macOS user `LaunchAgent` plist with optional `VOXID_LOG_DIR` propagation
/// and `StandardOutPath` / `StandardErrorPath` directed to `daemon-bootstrap.log` (ADR 0182).
#[must_use]
pub fn render_macos_launch_agent_plist_with_log_dir(
    voxid_bin: &Path,
    config_path: &Path,
    runtime_dir: Option<&Path>,
    env_log_dir: Option<&Path>,
    bootstrap_log_dir: Option<&Path>,
) -> String {
    launch_agent_plist(
        ServiceRole::Daemon,
        voxid_bin,
        config_path,
        runtime_dir,
        env_log_dir,
        bootstrap_log_dir,
    )
}

fn launch_agent_plist(
    role: ServiceRole,
    voxid_bin: &Path,
    config_path: &Path,
    runtime_dir: Option<&Path>,
    env_log_dir: Option<&Path>,
    log_dir: Option<&Path>,
) -> String {
    let label = role.launch_agent_label();
    let required = xml_escape(&role.required_file(config_path).display().to_string());
    let arguments: String = role
        .arguments()
        .iter()
        .map(|argument| format!("    <string>{argument}</string>\n"))
        .collect();
    let bin = xml_escape(&voxid_bin.display().to_string());
    let cfg = xml_escape(&config_path.display().to_string());
    let mut env_entries = String::new();
    if let Some(dir) = runtime_dir {
        let dir_esc = xml_escape(&dir.display().to_string());
        env_entries.push_str(&format!(
            "    <key>VOXID_RUNTIME_DIR</key>\n    <string>{dir_esc}</string>\n"
        ));
    }
    if let Some(dir) = env_log_dir {
        let dir_esc = xml_escape(&dir.display().to_string());
        env_entries.push_str(&format!(
            "    <key>VOXID_LOG_DIR</key>\n    <string>{dir_esc}</string>\n"
        ));
    }
    let env_section = if env_entries.is_empty() {
        String::new()
    } else {
        format!("  <key>EnvironmentVariables</key>\n  <dict>\n{env_entries}  </dict>\n")
    };
    let stdio_section = match log_dir {
        Some(dir) => {
            let log_esc = xml_escape(&dir.join(role.log_filename()).display().to_string());
            format!(
                "  <key>StandardOutPath</key>\n  <string>{log_esc}</string>\n  <key>StandardErrorPath</key>\n  <string>{log_esc}</string>\n"
            )
        }
        None => String::new(),
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>Label</key>\n\
  <string>{label}</string>\n\
  <key>ProgramArguments</key>\n\
  <array>\n\
    <string>{bin}</string>\n\
    <string>--config</string>\n\
    <string>{cfg}</string>\n\
{arguments}\
  </array>\n\
{env_section}\
{stdio_section}\
  <key>KeepAlive</key>\n\
  <dict>\n\
    <key>PathState</key>\n\
    <dict>\n\
      <key>{required}</key>\n\
      <true/>\n\
    </dict>\n\
  </dict>\n\
</dict>\n\
</plist>\n"
    )
}

/// Resolves `$XDG_CONFIG_HOME/systemd/user/voxid-engine.service` on Linux.
#[must_use]
pub fn linux_daemon_unit_path(
    xdg_config_home: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    systemd_unit_path(ServiceRole::Daemon, xdg_config_home, home)
}

fn systemd_unit_path(
    role: ServiceRole,
    xdg_config_home: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    let base = match xdg_config_home {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(home.filter(|h| !h.is_empty())?).join(".config"),
    };
    Some(base.join("systemd").join("user").join(role.systemd_unit()))
}

/// Renders the Linux `systemd --user` unit (`voxid-engine.service`).
#[must_use]
pub fn render_linux_systemd_daemon_unit(
    voxid_bin: &Path,
    config_path: &Path,
    runtime_dir: Option<&Path>,
) -> String {
    render_linux_systemd_daemon_unit_with_log_dir(voxid_bin, config_path, runtime_dir, None, None)
}

/// Renders the Linux `systemd --user` unit with optional `VOXID_LOG_DIR` propagation
/// and `StandardOutput=append:` / `StandardError=append:` directed to `daemon-bootstrap.log` (ADR 0182).
#[must_use]
pub fn render_linux_systemd_daemon_unit_with_log_dir(
    voxid_bin: &Path,
    config_path: &Path,
    runtime_dir: Option<&Path>,
    env_log_dir: Option<&Path>,
    bootstrap_log_dir: Option<&Path>,
) -> String {
    systemd_unit(
        ServiceRole::Daemon,
        voxid_bin,
        config_path,
        runtime_dir,
        env_log_dir,
        bootstrap_log_dir,
    )
}

fn systemd_unit(
    role: ServiceRole,
    voxid_bin: &Path,
    config_path: &Path,
    runtime_dir: Option<&Path>,
    env_log_dir: Option<&Path>,
    log_dir: Option<&Path>,
) -> String {
    let mut env_lines = String::new();
    if let Some(d) = runtime_dir {
        env_lines.push_str(&format!(
            "Environment=\"VOXID_RUNTIME_DIR={}\"\n",
            d.display()
        ));
    }
    if let Some(d) = env_log_dir {
        env_lines.push_str(&format!("Environment=\"VOXID_LOG_DIR={}\"\n", d.display()));
    }
    let stdio_lines = match log_dir {
        Some(dir) => {
            let log_path = dir.join(role.log_filename());
            format!(
                "StandardOutput=append:{}\nStandardError=append:{}\n",
                log_path.display(),
                log_path.display()
            )
        }
        None => String::new(),
    };
    format!(
        "[Unit]\n\
Description={description}\n\
ConditionPathExists={required}\n\
{dependencies}\
\n\
[Service]\n\
Type=simple\n\
{env_lines}\
{stdio_lines}\
ExecStart={bin} --config {cfg} {arguments}\n\
Restart=on-failure\n\
RestartSec=2\n\
\n\
[Install]\n\
WantedBy=default.target\n",
        description = role.systemd_description(),
        required = role.required_file(config_path).display(),
        dependencies = match role {
            ServiceRole::Daemon => "Wants=pipewire.service\nAfter=pipewire.service\n",
            // It finds the daemon by itself, whichever starts first.
            ServiceRole::Player => "",
        },
        arguments = role.arguments().join(" "),
        bin = voxid_bin.display(),
        cfg = config_path.display()
    )
}

/// Returns a warning message when the legacy ADR 0008 `voxid.service` unit exists.
#[must_use]
pub fn check_legacy_linux_service_warning(
    xdg_config_home: Option<&str>,
    home: Option<&str>,
) -> Option<String> {
    let legacy = systemd_user_unit_path(xdg_config_home, home)?;
    if legacy.exists() {
        Some(format!(
            "legacy systemd unit {} exists; disable/remove it (`voxid service uninstall`) to avoid running two daemons alongside {LINUX_DAEMON_UNIT_FILENAME}",
            legacy.display()
        ))
    } else {
        None
    }
}

/// Resolves the Windows Task Scheduler XML staging path under `%APPDATA%\voxid\VoxidEngine.xml`.
#[must_use]
pub fn windows_task_xml_path(appdata: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    task_xml_path(ServiceRole::Daemon, appdata, home)
}

fn task_xml_path(role: ServiceRole, appdata: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    let base = match appdata {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(home.filter(|h| !h.is_empty())?)
            .join("AppData")
            .join("Roaming"),
    };
    Some(
        base.join("voxid")
            .join(format!("{}.xml", role.windows_task())),
    )
}

/// Renders a non-elevated Windows Task Scheduler XML definition (`LeastPrivilege`)
/// for user logon autostart and automatic restart on abnormal exit.
#[must_use]
pub fn render_windows_user_task_xml(voxid_bin: &Path, config_path: &Path) -> String {
    task_xml(ServiceRole::Daemon, voxid_bin, config_path)
}

fn task_xml(role: ServiceRole, voxid_bin: &Path, config_path: &Path) -> String {
    let description = role.windows_description();
    let bin = xml_escape(&voxid_bin.display().to_string());
    let args = xml_escape(&format!(
        "--config \"{}\" {}",
        config_path.display(),
        role.arguments().join(" ")
    ));
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
<Task version=\"1.4\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
  <RegistrationInfo>\n\
    <Description>{description}</Description>\n\
  </RegistrationInfo>\n\
  <Triggers>\n\
    <LogonTrigger>\n\
      <Enabled>true</Enabled>\n\
    </LogonTrigger>\n\
  </Triggers>\n\
  <Principals>\n\
    <Principal id=\"Author\">\n\
      <LogonType>InteractiveToken</LogonType>\n\
      <RunLevel>LeastPrivilege</RunLevel>\n\
    </Principal>\n\
  </Principals>\n\
  <Settings>\n\
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\n\
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\n\
    <RestartOnFailure>\n\
      <Interval>PT5S</Interval>\n\
      <Count>3</Count>\n\
    </RestartOnFailure>\n\
  </Settings>\n\
  <Actions Context=\"Author\">\n\
    <Exec>\n\
      <Command>{bin}</Command>\n\
      <Arguments>{args}</Arguments>\n\
    </Exec>\n\
  </Actions>\n\
</Task>\n"
    )
}

/// Returns `schtasks.exe` arguments to create/update the non-elevated `VoxidEngine` task.
#[must_use]
pub fn windows_schtasks_create_args(xml_path: &Path) -> Vec<String> {
    schtasks_create_args(ServiceRole::Daemon, xml_path)
}

/// Same as [`windows_schtasks_create_args`] for `role`.
#[must_use]
pub fn schtasks_create_args(role: ServiceRole, xml_path: &Path) -> Vec<String> {
    vec![
        "/Create".to_string(),
        "/TN".to_string(),
        role.windows_task().to_string(),
        "/XML".to_string(),
        xml_path.display().to_string(),
        "/F".to_string(),
    ]
}

/// Returns `reg.exe` fallback arguments adding `VoxidEngine` under `HKCU\...\Run`.
#[must_use]
pub fn windows_hkcu_run_fallback_args(voxid_bin: &Path, config_path: &Path) -> Vec<String> {
    run_key_args(ServiceRole::Daemon, voxid_bin, config_path)
}

/// Same as [`windows_hkcu_run_fallback_args`] for `role`.
#[must_use]
pub fn run_key_args(role: ServiceRole, voxid_bin: &Path, config_path: &Path) -> Vec<String> {
    let cmd = format!(
        "\"{}\" --config \"{}\" {}",
        voxid_bin.display(),
        config_path.display(),
        role.arguments().join(" ")
    );
    vec![
        "add".to_string(),
        WINDOWS_RUN_KEY.to_string(),
        "/v".to_string(),
        role.windows_task().to_string(),
        "/t".to_string(),
        "REG_SZ".to_string(),
        "/d".to_string(),
        cmd,
        "/f".to_string(),
    ]
}

/// Resolves the target service definition path for `kind`.
#[must_use]
pub fn daemon_service_path(
    kind: DaemonServiceKind,
    xdg_config_home: Option<&str>,
    home: Option<&str>,
    appdata: Option<&str>,
) -> Option<PathBuf> {
    service_path(ServiceRole::Daemon, kind, xdg_config_home, home, appdata)
}

/// Same as [`daemon_service_path`] for `role`.
#[must_use]
pub fn service_path(
    role: ServiceRole,
    kind: DaemonServiceKind,
    xdg_config_home: Option<&str>,
    home: Option<&str>,
    appdata: Option<&str>,
) -> Option<PathBuf> {
    match kind {
        DaemonServiceKind::MacOsLaunchAgent => launch_agent_path(role, home),
        DaemonServiceKind::LinuxSystemdUser => systemd_unit_path(role, xdg_config_home, home),
        DaemonServiceKind::WindowsUserTask => task_xml_path(role, appdata, home),
    }
}

/// Renders the OS-appropriate user-level daemon service definition.
#[must_use]
pub fn render_service_definition(
    kind: DaemonServiceKind,
    voxid_bin: &Path,
    config_path: &Path,
    runtime_dir: Option<&Path>,
) -> String {
    render_service_definition_with_log_dir(kind, voxid_bin, config_path, runtime_dir, None, None)
}

/// Renders the OS-appropriate user-level daemon service definition with optional
/// `env_log_dir` propagation and `bootstrap_log_dir` stdio redirection (ADR 0182).
#[must_use]
pub fn render_service_definition_with_log_dir(
    kind: DaemonServiceKind,
    voxid_bin: &Path,
    config_path: &Path,
    runtime_dir: Option<&Path>,
    env_log_dir: Option<&Path>,
    bootstrap_log_dir: Option<&Path>,
) -> String {
    render_service(
        ServiceRole::Daemon,
        kind,
        voxid_bin,
        config_path,
        runtime_dir,
        env_log_dir,
        bootstrap_log_dir,
    )
}

/// Same as [`render_service_definition_with_log_dir`] for `role`.
#[must_use]
pub fn render_service(
    role: ServiceRole,
    kind: DaemonServiceKind,
    voxid_bin: &Path,
    config_path: &Path,
    runtime_dir: Option<&Path>,
    env_log_dir: Option<&Path>,
    log_dir: Option<&Path>,
) -> String {
    let render = match kind {
        DaemonServiceKind::MacOsLaunchAgent => launch_agent_plist,
        DaemonServiceKind::LinuxSystemdUser => systemd_unit,
        DaemonServiceKind::WindowsUserTask => return task_xml(role, voxid_bin, config_path),
    };
    render(
        role,
        voxid_bin,
        config_path,
        runtime_dir,
        env_log_dir,
        log_dir,
    )
}

/// A single platform-independent step in a graceful daemon restart plan (ADR 0174).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonRestartStep {
    /// Wait while the running daemon is still starting. If it then answers, the restart is done
    /// and the other steps do not run (root ADR 0260).
    WaitForStartup,
    /// Send `IpcRequest::Shutdown` if the daemon IPC endpoint is reachable.
    SendIpcShutdown,
    /// Wait for lock/socket release or old daemon PID exit.
    WaitForExit,
    /// End the daemon without its cooperation if it did not exit. Only with `--force`
    /// (root ADR 0255).
    ForceStop,
    /// Execute a user-level service manager command (with optional fallback command).
    RunCommand {
        program: String,
        args: Vec<String>,
        fallback_command: Option<(String, Vec<String>)>,
    },
    /// Spawn `voxid --config <path> run --foreground` detached from the terminal.
    SpawnDetached {
        voxid_bin: PathBuf,
        config_path: PathBuf,
        /// Pass `--allow-missing-config` (root ADR 0244).
        allow_missing_config: bool,
    },
    /// Wait for IPC `Hello` readiness and verify `IPC_PROTOCOL_VERSION`.
    WaitForHello,
}

/// Builds the platform-specific graceful restart plan for `kind` using an explicit `uid` (ADR 0174).
///
/// The service definitions do not start a daemon without `config.toml`, so with `config_missing`
/// the plan starts a detached one instead of the service (root ADR 0244).
#[must_use]
pub fn plan_daemon_restart_for_uid(
    kind: DaemonServiceKind,
    service_installed: bool,
    service_path: &Path,
    voxid_bin: &Path,
    config_path: &Path,
    config_missing: bool,
    uid: u32,
) -> Vec<DaemonRestartStep> {
    let mut steps = vec![
        DaemonRestartStep::WaitForStartup,
        DaemonRestartStep::SendIpcShutdown,
        DaemonRestartStep::WaitForExit,
    ];
    if service_installed && kind == DaemonServiceKind::WindowsUserTask {
        steps.push(DaemonRestartStep::RunCommand {
            program: "schtasks".to_string(),
            args: vec![
                "/End".to_string(),
                "/TN".to_string(),
                WINDOWS_TASK_NAME.to_string(),
            ],
            fallback_command: None,
        });
    }
    if service_installed && !config_missing {
        match kind {
            DaemonServiceKind::MacOsLaunchAgent => {
                let domain = format!("gui/{uid}");
                let target = format!("{domain}/{MACOS_LAUNCH_AGENT_LABEL}");
                steps.push(DaemonRestartStep::RunCommand {
                    program: "launchctl".to_string(),
                    args: vec!["kickstart".to_string(), "-k".to_string(), target],
                    fallback_command: Some((
                        "launchctl".to_string(),
                        vec![
                            "bootstrap".to_string(),
                            domain,
                            service_path.display().to_string(),
                        ],
                    )),
                });
            }
            DaemonServiceKind::LinuxSystemdUser => {
                steps.push(DaemonRestartStep::RunCommand {
                    program: "systemctl".to_string(),
                    args: vec![
                        "--user".to_string(),
                        "restart".to_string(),
                        LINUX_DAEMON_UNIT_FILENAME.to_string(),
                    ],
                    fallback_command: None,
                });
            }
            DaemonServiceKind::WindowsUserTask => {
                steps.push(DaemonRestartStep::RunCommand {
                    program: "schtasks".to_string(),
                    args: vec![
                        "/Run".to_string(),
                        "/TN".to_string(),
                        WINDOWS_TASK_NAME.to_string(),
                    ],
                    fallback_command: None,
                });
            }
        }
    } else {
        steps.push(DaemonRestartStep::SpawnDetached {
            voxid_bin: voxid_bin.to_path_buf(),
            config_path: config_path.to_path_buf(),
            allow_missing_config: config_missing,
        });
    }
    steps.push(DaemonRestartStep::WaitForHello);
    steps
}

/// Builds the platform-specific graceful restart plan for `kind` (ADR 0174).
#[must_use]
pub fn plan_daemon_restart(
    kind: DaemonServiceKind,
    service_installed: bool,
    service_path: &Path,
    voxid_bin: &Path,
    config_path: &Path,
    config_missing: bool,
) -> Vec<DaemonRestartStep> {
    #[cfg(all(unix, feature = "fs"))]
    let uid = crate::engine::current_euid();
    #[cfg(all(unix, not(feature = "fs")))]
    // SAFETY: `geteuid` is thread-safe and has no preconditions.
    let uid = unsafe { libc::geteuid() };
    #[cfg(not(unix))]
    let uid = 0;
    plan_daemon_restart_for_uid(
        kind,
        service_installed,
        service_path,
        voxid_bin,
        config_path,
        config_missing,
        uid,
    )
}

/// Puts [`DaemonRestartStep::ForceStop`] just before the step that starts the daemon, for
/// `voxid daemon restart --force` (root ADR 0255).
#[must_use]
pub fn with_force_stop(steps: Vec<DaemonRestartStep>) -> Vec<DaemonRestartStep> {
    let start = steps
        .iter()
        .rposition(|step| {
            matches!(
                step,
                DaemonRestartStep::RunCommand { .. } | DaemonRestartStep::SpawnDetached { .. }
            )
        })
        .unwrap_or(steps.len());
    let mut steps = steps;
    steps.insert(start, DaemonRestartStep::ForceStop);
    steps
}

/// A process, told apart from a later one with the same PID by its start time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// In the unit of the OS. Only comparable for equality.
    pub started: u64,
}

/// The daemon that the user agreed to end, as it was when the prompt was shown (root ADR 0255).
/// `None` is one of which `engine.state` told nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpectedDaemon(pub Option<ProcessIdentity>);

impl std::fmt::Display for ExpectedDaemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(ProcessIdentity { pid, started }) => write!(f, "{pid}:{started}"),
            None => f.write_str("unknown"),
        }
    }
}

impl std::str::FromStr for ExpectedDaemon {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "unknown" {
            return Ok(Self(None));
        }
        let identity = text.split_once(':').and_then(|(pid, started)| {
            Some(ProcessIdentity {
                pid: pid.parse().ok()?,
                started: started.parse().ok()?,
            })
        });
        identity
            .map(|identity| Self(Some(identity)))
            .ok_or_else(|| "expected `<PID>:<START TIME>` or `unknown`".to_string())
    }
}

/// What the OS tells about a process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessFacts {
    /// In the same unit as [`ProcessIdentity::started`].
    pub started: u64,
    pub is_own_user: bool,
    /// Name of its executable, without `.exe`.
    pub name: String,
}

/// What must be known of a daemon before it is ended without its cooperation (root ADR 0255).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForceStopFacts {
    /// The holder of the lock before `Shutdown` was sent.
    pub remembered: ProcessIdentity,
    pub is_lock_held: bool,
    /// What `engine.state` says now.
    pub recorded: Option<ProcessIdentity>,
    /// Whether the holder is still starting (root ADR 0260).
    pub is_starting: bool,
    pub lock_pid: Option<u32>,
    /// `false` on Windows, where a held lock file cannot be read.
    pub is_lock_pid_readable: bool,
    /// The process that has the PID of `remembered` now.
    pub process: ProcessFacts,
}

/// Why a daemon was not ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForceStopRefusal {
    /// `engine.state` does not describe the holder of the lock.
    UnknownHolder,
    Starting,
    NotTheDaemon,
    /// The OS refused to tell the facts or to end it.
    Failed(String),
}

impl std::fmt::Display for ForceStopRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UnknownHolder => "`engine.state` of this runtime directory does not identify it",
            Self::Starting => "it is still starting",
            Self::NotTheDaemon => {
                "it does not look like the voxid daemon of this runtime directory"
            }
            Self::Failed(reason) => reason,
        })
    }
}

impl std::error::Error for ForceStopRefusal {}

/// Decides whether the process described by `facts` may be ended (root ADR 0255 section 3).
pub fn check_force_stop(facts: &ForceStopFacts) -> Result<(), ForceStopRefusal> {
    if facts.is_starting {
        return Err(ForceStopRefusal::Starting);
    }
    let is_lock_pid_right = if facts.is_lock_pid_readable {
        facts.lock_pid == Some(facts.remembered.pid)
    } else {
        true
    };
    let is_the_daemon = facts.is_lock_held
        && facts.recorded == Some(facts.remembered)
        && is_lock_pid_right
        && facts.process.started == facts.remembered.started
        && facts.process.is_own_user
        && facts.process.name == "voxid";
    if is_the_daemon {
        Ok(())
    } else {
        Err(ForceStopRefusal::NotTheDaemon)
    }
}

/// A single step of `voxid daemon stop` (root ADR 0242).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonStopStep {
    /// Stop the installed service through the OS service manager.
    StopService,
    /// Send `IpcRequest::Shutdown` to the running engine, whoever started it.
    SendIpcShutdown,
}

/// Orders the steps of `voxid daemon stop` so that a daemon of the service that waits for the
/// lock does not take over from the engine being stopped (root ADR 0242).
///
/// `schtasks /End` kills the process on Windows, so the engine is asked to shut down first there.
#[must_use]
pub fn plan_daemon_stop(kind: DaemonServiceKind, service_installed: bool) -> Vec<DaemonStopStep> {
    use DaemonStopStep::{SendIpcShutdown, StopService};

    match (service_installed, kind) {
        (false, _) => vec![SendIpcShutdown],
        (true, DaemonServiceKind::WindowsUserTask) => vec![SendIpcShutdown, StopService],
        (true, _) => vec![StopService, SendIpcShutdown],
    }
}

/// Formats a [`DaemonStatusReport`] as human-readable text.
#[must_use]
pub fn format_daemon_status_text(report: &DaemonStatusReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "service_kind: {}\nservice_installed: {}\nservice_path: {}\nrunning: {}\n",
        report.service_kind.as_str(),
        report.service_installed,
        report.service_path,
        report.running
    ));
    if let Some(pid) = report.pid {
        out.push_str(&format!("pid: {pid}\n"));
    }
    if let Some(ver) = report.ipc_protocol_version {
        out.push_str(&format!("ipc_protocol_version: {ver}\n"));
    }
    if let Some(rev) = report.config_revision {
        out.push_str(&format!("config_revision: {rev}\n"));
    }
    if let Some(warn) = &report.legacy_service_warning {
        out.push_str(&format!("warning: {warn}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0224_i5_launch_agent_ownership_by_login_home() {
        let owned = Path::new("/Users/u/Library/LaunchAgents/com.voxid.engine.plist");
        let home = Path::new("/Users/u");
        for (service_path, login_home, expected) in [
            (owned, None, false),
            (owned, Some(home), true),
            (
                Path::new("/tmp/h/Library/LaunchAgents/com.voxid.engine.plist"),
                Some(home),
                false,
            ),
            (
                Path::new("/Users/u/Library/LaunchAgents/other.plist"),
                Some(home),
                false,
            ),
        ] {
            assert_eq!(
                launch_agent_is_login_owned(service_path, login_home),
                expected,
                "service_path={} login_home={login_home:?}",
                service_path.display()
            );
        }

        #[cfg(unix)]
        {
            let dir = std::env::temp_dir().join(format!("voxid-adr0224-i5-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let real = dir.join("real");
            std::fs::create_dir_all(real.join("Library").join("LaunchAgents")).unwrap();
            let link = dir.join("link");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            let via_link = macos_launch_agent_path(link.to_str()).unwrap();
            assert!(launch_agent_is_login_owned(&via_link, Some(&real)));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[cfg(all(target_os = "macos", feature = "fs"))]
    #[test]
    fn adr0224_i5_login_home_dir_reads_the_password_database() {
        let home = crate::engine::login_home_dir().expect("pw_dir");
        assert!(home.is_dir(), "pw_dir={}", home.display());
    }

    #[test]
    fn adr0255_i3_only_the_confirmed_daemon_may_be_ended() {
        type Change = fn(&mut ForceStopFacts);

        let daemon = ProcessIdentity {
            pid: 10,
            started: 7,
        };
        let confirmed = ForceStopFacts {
            remembered: daemon,
            is_lock_held: true,
            recorded: Some(daemon),
            is_starting: false,
            lock_pid: Some(10),
            is_lock_pid_readable: true,
            process: ProcessFacts {
                started: 7,
                is_own_user: true,
                name: "voxid".to_string(),
            },
        };
        assert_eq!(check_force_stop(&confirmed), Ok(()));
        let unreadable_lock = ForceStopFacts {
            lock_pid: None,
            is_lock_pid_readable: false,
            ..confirmed.clone()
        };
        assert_eq!(check_force_stop(&unreadable_lock), Ok(()));

        let changes: [(&str, Change); 11] = [
            ("the lock is free", |f| f.is_lock_held = false),
            ("no engine.state", |f| f.recorded = None),
            ("another PID in engine.state", |f| {
                f.recorded = Some(ProcessIdentity {
                    pid: 11,
                    started: 7,
                });
            }),
            ("another start in engine.state", |f| {
                f.recorded = Some(ProcessIdentity {
                    pid: 10,
                    started: 8,
                });
            }),
            ("another PID in engine.lock", |f| f.lock_pid = Some(11)),
            ("no PID in engine.lock", |f| f.lock_pid = None),
            ("the process started later", |f| f.process.started = 8),
            ("the process started earlier", |f| f.process.started = 6),
            ("another user", |f| f.process.is_own_user = false),
            ("another name", |f| f.process.name = "sleep".to_string()),
            ("a longer name", |f| {
                f.process.name = "voxid-gui".to_string();
            }),
        ];
        for (what, change) in changes {
            let mut facts = confirmed.clone();
            change(&mut facts);
            assert_eq!(
                check_force_stop(&facts),
                Err(ForceStopRefusal::NotTheDaemon),
                "{what}"
            );
        }
        let starting = ForceStopFacts {
            is_starting: true,
            ..confirmed
        };
        assert_eq!(check_force_stop(&starting), Err(ForceStopRefusal::Starting));
    }

    #[test]
    fn adr0255_i1_force_stop_comes_just_before_the_start() {
        for kind in [
            DaemonServiceKind::MacOsLaunchAgent,
            DaemonServiceKind::LinuxSystemdUser,
            DaemonServiceKind::WindowsUserTask,
        ] {
            for service_installed in [false, true] {
                let plan = plan_daemon_restart_for_uid(
                    kind,
                    service_installed,
                    Path::new("service"),
                    Path::new("voxid"),
                    Path::new("config.toml"),
                    false,
                    501,
                );
                assert!(!plan.contains(&DaemonRestartStep::ForceStop));
                let forced = with_force_stop(plan.clone());
                let at = forced.len() - 3;
                assert_eq!(forced[at], DaemonRestartStep::ForceStop, "{kind:?}");
                assert_eq!(forced[..at], plan[..at]);
                assert_eq!(forced[at + 1..], plan[at..]);
                // `schtasks /End` comes first, and does not start anything.
                assert_eq!(
                    forced[..at]
                        .iter()
                        .any(|step| matches!(step, DaemonRestartStep::RunCommand { .. })),
                    service_installed && kind == DaemonServiceKind::WindowsUserTask
                );
            }
        }
    }
}
