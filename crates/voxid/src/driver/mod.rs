//! Platform-independent driver installation planning, status, and
//! compatibility types (docs/adr/0008-native-driver-install-and-permissions.md).

#[cfg(not(target_arch = "wasm32"))]
pub mod inspect;
#[cfg(test)]
mod tests;

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::backend::{DeviceLifecycleState, SharedRing};
use crate::config::{InputSourceKind, VoxidConfig};

/// Shared-memory protocol version written into `ShmArenaHeader::protocol_version` (ADR 0002 / ADR 0050 / ADR 0106).
pub const SHM_PROTOCOL_VERSION: u32 = 3;

/// Expected `CFBundleIdentifier` for the macOS HAL driver bundle.
pub const DRIVER_BUNDLE_ID: &str = "com.github.tett23.voxid.driver";

/// Installed bundle directory name under `HAL_PLUGIN_DIR`.
pub const DRIVER_BUNDLE_NAME: &str = "Voxid.driver";

/// Staging directory name (must not end with `.driver`).
pub const STAGING_BUNDLE_NAME: &str = ".Voxid.driver.staging";

/// Backup directory name used during atomic replacement (must not end with `.driver`).
pub const PREVIOUS_BUNDLE_NAME: &str = ".Voxid.driver.previous";

/// Standard macOS HAL plugin directory.
pub const HAL_PLUGIN_DIR: &str = "/Library/Audio/Plug-Ins/HAL";

/// Preferred signed Windows installer package filename (ADR 0191).
pub const WINDOWS_INSTALLER_MSI_NAME: &str = "VoxidSetup.msi";

/// Fallback signed Windows GUI driver helper executable filename (ADR 0191).
pub const WINDOWS_DRIVER_HELPER_NAME: &str = "voxid-driver-helper.exe";

/// Exit code for invalid bundle data (`EX_DATAERR`).
pub const EXIT_DATAERR: u8 = 65;

/// Exit code for missing bundle path (`EX_NOINPUT`).
pub const EXIT_NOINPUT: u8 = 66;

/// Exit code for unavailable driver or unsupported platform (`EX_UNAVAILABLE`).
pub const EXIT_UNAVAILABLE: u8 = 69;

/// Exit code for I/O failure during install/uninstall (`EX_IOERR`).
pub const EXIT_IOERR: u8 = 74;

/// Exit code for shared-memory protocol version mismatch (`EX_PROTOCOL`).
pub const EXIT_PROTOCOL: u8 = 76;

/// Exit code for missing administrator privileges (`EX_NOPERM`).
pub const EXIT_NOPERM: u8 = 77;

/// Target operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    MacOs,
    Linux,
    Windows,
    /// Wasm, WASI, or other platforms where no system driver is installed.
    Other,
}

impl Platform {
    /// Returns the compile-time target platform.
    #[must_use]
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "linux")]
        {
            Self::Linux
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            Self::Other
        }
    }

    /// Returns a stable lowercase identifier for text/JSON output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MacOs => "macos",
            Self::Linux => "linux",
            Self::Windows => "windows",
            Self::Other => "other",
        }
    }
}

/// Metadata parsed from a `.driver` bundle's `Contents/Info.plist`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverBundleInfo {
    pub path: PathBuf,
    pub bundle_id: String,
    /// `CFBundleShortVersionString`.
    pub version: String,
    /// `VoxidShmProtocolVersion`.
    pub protocol_version: u32,
}

/// Current installation state of the native driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverInstallState {
    NotInstalled,
    Installed(DriverBundleInfo),
    /// Linux or other targets where no system driver is installed.
    NotApplicable,
}

/// Compatibility between the installed driver and this engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compatibility {
    Compatible,
    ProtocolMismatch { driver: u32, engine: u32 },
    NotInstalled,
    NotApplicable,
}

/// Microphone authorization status corresponding to `AVAuthorizationStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicrophonePermission {
    NotDetermined,
    Restricted,
    Denied,
    Authorized,
    /// Non-macOS targets without TCC.
    NotApplicable,
}

impl MicrophonePermission {
    /// Returns a stable string representation for status output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotDetermined => "not_determined",
            Self::Restricted => "restricted",
            Self::Denied => "denied",
            Self::Authorized => "authorized",
            Self::NotApplicable => "not_applicable",
        }
    }
}

/// System audio recording permission status (macOS 14.2+ TCC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemAudioPermission {
    NotDetermined,
    Denied,
    Authorized,
    NotApplicable,
}

impl SystemAudioPermission {
    /// Returns a stable string representation for status output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotDetermined => "not_determined",
            Self::Denied => "denied",
            Self::Authorized => "authorized",
            Self::NotApplicable => "not_applicable",
        }
    }
}

/// PipeWire server status (Linux only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipeWireStatus {
    Connected { server_version: String },
    Unreachable { reason: String },
}

/// Aggregated status returned by `voxid driver status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverStatus {
    pub platform: Platform,
    pub install: DriverInstallState,
    pub engine_version: String,
    pub engine_protocol_version: u32,
    pub compatibility: Compatibility,
    pub microphone: MicrophonePermission,
    pub system_audio: SystemAudioPermission,
    pub pipewire: Option<PipeWireStatus>,
}

/// Effective privilege level of the current process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Privilege {
    /// Effective UID is 0 (invoked by the user via `sudo`).
    Root,
    User,
}

/// A single step in an installation or removal plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallStep {
    EnsureDir {
        path: PathBuf,
        mode: u32,
    },
    CopyTree {
        from: PathBuf,
        to: PathBuf,
    },
    /// Sets ownership to `root:wheel`, directories to `755`, files to `644`,
    /// and files under `Contents/MacOS` to `755`.
    NormalizeOwnershipAndModes {
        path: PathBuf,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    RemoveTree {
        path: PathBuf,
    },
    RestartCoreAudio,
}

impl fmt::Display for InstallStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EnsureDir { path, mode } => {
                write!(f, "ensure directory {} (mode {:o})", path.display(), mode)
            }
            Self::CopyTree { from, to } => {
                write!(f, "copy {} -> {}", from.display(), to.display())
            }
            Self::NormalizeOwnershipAndModes { path } => {
                write!(
                    f,
                    "set root:wheel ownership and modes on {}",
                    path.display()
                )
            }
            Self::Rename { from, to } => {
                write!(f, "rename {} -> {}", from.display(), to.display())
            }
            Self::RemoveTree { path } => write!(f, "remove {}", path.display()),
            Self::RestartCoreAudio => write!(f, "killall coreaudiod"),
        }
    }
}

/// Plan generated prior to execution. `--dry-run` prints this without executing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPlan {
    pub steps: Vec<InstallStep>,
}

/// Errors produced during driver inspection, planning, or execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverError {
    /// Exit code 66.
    BundleNotFound(PathBuf),
    /// Exit code 65.
    InvalidBundle { path: PathBuf, reason: String },
    /// Exit code 76.
    ProtocolMismatch { bundle: u32, engine: u32 },
    /// Exit code 77. `command` is the exact command for the user to run.
    PermissionRequired { command: String },
    /// Exit code 69.
    Unavailable(String),
    /// Exit code 74. `failed` is the step that failed.
    Io {
        failed: InstallStep,
        message: String,
    },
}

impl DriverError {
    /// Maps the error to its `sysexits.h` exit code.
    #[must_use]
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::InvalidBundle { .. } => EXIT_DATAERR,
            Self::BundleNotFound(_) => EXIT_NOINPUT,
            Self::Unavailable(_) => EXIT_UNAVAILABLE,
            Self::Io { .. } => EXIT_IOERR,
            Self::ProtocolMismatch { .. } => EXIT_PROTOCOL,
            Self::PermissionRequired { .. } => EXIT_NOPERM,
        }
    }
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BundleNotFound(path) => {
                write!(f, "driver bundle not found: {}", path.display())
            }
            Self::InvalidBundle { path, reason } => {
                write!(f, "invalid driver bundle {}: {reason}", path.display())
            }
            Self::ProtocolMismatch { bundle, engine } => write!(
                f,
                "driver shared-memory protocol version {bundle} does not match this voxid ({engine}).\nBuild Voxid.driver from the same voxid version and install it again.\nNothing was changed."
            ),
            Self::PermissionRequired { command } => write!(
                f,
                "installing the HAL driver requires administrator rights.\nvoxid never runs sudo itself. Nothing was changed.\nRun this command yourself:\n\n  {command}"
            ),
            Self::Unavailable(msg) => write!(f, "driver unavailable: {msg}"),
            Self::Io { failed, message } => {
                write!(f, "I/O error during {failed}: {message}")
            }
        }
    }
}

impl std::error::Error for DriverError {}

/// Executes privileged filesystem and daemon-restart steps.
pub trait PrivilegedOps {
    fn apply(&mut self, step: &InstallStep) -> Result<(), DriverError>;
}

/// Reads and optionally requests macOS microphone authorization.
pub trait MicrophonePermissionProvider {
    fn authorization_status(&self) -> MicrophonePermission;
    fn request_access(&mut self) -> MicrophonePermission;
}

/// Reads and optionally requests macOS system audio recording authorization.
pub trait SystemAudioPermissionProvider {
    fn authorization_status(&self) -> SystemAudioPermission;
    fn request_access(&mut self) -> SystemAudioPermission;
}

/// Result of automatic `Voxid.driver` bundle discovery (ADR 0014).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverBundleResolution {
    Found(PathBuf),
    NotFound { searched_paths: Vec<PathBuf> },
}

/// Search roots used to locate `Voxid.driver` (ADR 0014).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BundleSearchContext {
    pub env_override: Option<PathBuf>,
    pub exe_path: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
}

/// Outcome of a GUI-initiated privileged driver installation (ADR 0014).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuiDriverInstallOutcome {
    Installed(PathBuf),
    Cancelled,
    BundleMissing { searched_paths: Vec<PathBuf> },
    Failed(String),
}

/// Outcome of a GUI-initiated privileged driver uninstallation (ADR 0189).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuiDriverUninstallOutcome {
    Uninstalled,
    NotInstalled,
    BundleMissing { searched_paths: Vec<PathBuf> },
    Cancelled,
    Failed(String),
}

/// Abstracts privileged driver installation and removal from the GUI (production vs. mock).
pub trait GuiDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome;

    /// バックグラウンドスレッドで導入処理を起動できる場合は結果受信チャネルを返す。
    /// `None` を返す場合は呼び出し元が同期の `install_driver` にフォールバックする。
    #[cfg(not(target_family = "wasm"))]
    fn spawn_install(&mut self) -> Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>> {
        None
    }

    /// Removes the installed native driver bundle (ADR 0189).
    fn uninstall_driver(&mut self) -> GuiDriverUninstallOutcome {
        GuiDriverUninstallOutcome::Failed("driver uninstallation is not implemented".to_string())
    }

    /// Spawns driver uninstallation on a background thread when supported (ADR 0189).
    #[cfg(not(target_family = "wasm"))]
    fn spawn_uninstall(&mut self) -> Option<std::sync::mpsc::Receiver<GuiDriverUninstallOutcome>> {
        None
    }
}

/// Target macOS System Settings privacy pane (ADR 0014).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemSettingsPane {
    Microphone,
    ScreenAndSystemAudio,
}

impl SystemSettingsPane {
    /// Returns the `x-apple.systempreferences:` URL for this privacy pane.
    #[must_use]
    pub const fn url(self) -> &'static str {
        match self {
            Self::Microphone => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
            }
            Self::ScreenAndSystemAudio => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
        }
    }
}

/// Abstracts opening macOS System Settings privacy panes (production vs. mock).
pub trait SystemSettingsOpener {
    fn open_pane(&mut self, pane: SystemSettingsPane) -> Result<(), String>;
    fn is_supported(&self) -> bool {
        false
    }
}

/// Read-only probe for the Windows virtual audio driver installation state (ADR 0191).
pub trait WindowsDriverProbe: Send + Sync {
    fn probe_install_state(&self) -> DriverInstallState;
}

/// Production Windows driver probe that queries the control device interface when present.
pub struct Win32WindowsDriverProbe;

impl WindowsDriverProbe for Win32WindowsDriverProbe {
    fn probe_install_state(&self) -> DriverInstallState {
        #[cfg(target_os = "windows")]
        {
            // Phase 1: kernel driver (VoxidAudio.sys) is Phase 2; report NotInstalled until
            // the control device interface responds to IOCTL_VOXID_GET_VERSION.
            driver_install_state_from_version(None)
        }
        #[cfg(not(target_os = "windows"))]
        {
            DriverInstallState::NotApplicable
        }
    }
}

/// Deterministic mock [`WindowsDriverProbe`] for automated tests and CI.
pub struct MockWindowsDriverProbe {
    pub state: DriverInstallState,
}

impl WindowsDriverProbe for MockWindowsDriverProbe {
    fn probe_install_state(&self) -> DriverInstallState {
        self.state.clone()
    }
}

/// Maps a Windows driver `IOCTL_VOXID_GET_VERSION` response into [`DriverInstallState`] (ADR 0191).
#[cfg(target_os = "windows")]
#[must_use]
pub fn driver_install_state_from_version(
    info: Option<&crate::backend::windows::VoxidDriverVersionInfo>,
) -> DriverInstallState {
    match info {
        Some(v) => DriverInstallState::Installed(DriverBundleInfo {
            path: PathBuf::from(WINDOWS_INSTALLER_MSI_NAME),
            bundle_id: "com.github.tett23.voxid.windows-driver".to_string(),
            version: format!("{}.{}.{}", v.driver_major, v.driver_minor, v.driver_patch),
            protocol_version: v.protocol_version,
        }),
        None => DriverInstallState::NotInstalled,
    }
}

/// Action requested through Windows UAC elevation (ADR 0191, root ADR 0202).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElevationAction {
    Install,
    Update,
    /// Uninstalls only the virtual audio driver feature (`REMOVE=DriverFeature`) while keeping the app.
    Uninstall,
    /// Uninstalls the entire Voxid product (`/x`).
    UninstallProduct,
}

/// Sanitized request passed to [`WindowsElevationLauncher`] (ADR 0191).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevationLaunchRequest {
    pub action: ElevationAction,
    pub executable: PathBuf,
    pub arguments: String,
    pub hide_window: bool,
}

/// Outcome returned by [`WindowsElevationLauncher`] (ADR 0191).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElevationLaunchOutcome {
    Succeeded(PathBuf),
    Cancelled,
    Failed(String),
}

/// Abstracts Windows UAC elevation (`ShellExecuteExW` with `"runas"`) for production vs. mocks.
pub trait WindowsElevationLauncher: Send {
    fn launch_elevated(&mut self, req: &ElevationLaunchRequest) -> ElevationLaunchOutcome;
}

/// Computes driver-engine compatibility from the installation state.
#[must_use]
pub const fn compatibility_for(
    install: &DriverInstallState,
    engine_protocol_version: u32,
) -> Compatibility {
    match install {
        DriverInstallState::NotInstalled => Compatibility::NotInstalled,
        DriverInstallState::NotApplicable => Compatibility::NotApplicable,
        DriverInstallState::Installed(info) => {
            if info.protocol_version == engine_protocol_version {
                Compatibility::Compatible
            } else {
                Compatibility::ProtocolMismatch {
                    driver: info.protocol_version,
                    engine: engine_protocol_version,
                }
            }
        }
    }
}

/// Validates that `bundle.protocol_version == SHM_PROTOCOL_VERSION`.
pub fn validate_bundle_protocol(bundle: &DriverBundleInfo) -> Result<(), DriverError> {
    if bundle.protocol_version == SHM_PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(DriverError::ProtocolMismatch {
            bundle: bundle.protocol_version,
            engine: SHM_PROTOCOL_VERSION,
        })
    }
}

/// Result of comparing the installed bundle with the bundle to install (root ADR 0248).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleMatch {
    Same,
    /// Not installed, different contents, owner, or mode, or the comparison failed.
    Different,
}

/// Whether `coreaudiod` started after the installed bundle was put in place (root ADR 0248).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreAudioLoad {
    StartedAfterInstall,
    /// Started before or at the same time as the installation, or a time is unknown.
    StartedBeforeOrUnknown,
    NotRunning,
}

/// What `voxid driver install` does to the system (root ADR 0248).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallAction {
    Replace,
    RestartOnly,
    Nothing,
}

/// Chooses the action of `voxid driver install` without performing any I/O.
#[must_use]
pub const fn decide_install_action(
    bundle: BundleMatch,
    load: CoreAudioLoad,
    force: bool,
) -> InstallAction {
    match (bundle, load, force) {
        (_, _, true) | (BundleMatch::Different, _, _) => InstallAction::Replace,
        (BundleMatch::Same, CoreAudioLoad::StartedBeforeOrUnknown, false) => {
            InstallAction::RestartOnly
        }
        (
            BundleMatch::Same,
            CoreAudioLoad::StartedAfterInstall | CoreAudioLoad::NotRunning,
            false,
        ) => InstallAction::Nothing,
    }
}

/// Compares the `coreaudiod` start times with the latest ctime in the installed bundle.
///
/// Both are durations since the Unix epoch. `None` means that the value could not be read.
#[must_use]
pub fn coreaudio_load(
    start_times: Option<&[Duration]>,
    latest_ctime: Option<Duration>,
) -> CoreAudioLoad {
    let Some(start_times) = start_times else {
        return CoreAudioLoad::StartedBeforeOrUnknown;
    };
    match (start_times.iter().min(), latest_ctime) {
        (None, _) => CoreAudioLoad::NotRunning,
        (Some(earliest), Some(ctime)) if *earliest > ctime => CoreAudioLoad::StartedAfterInstall,
        (Some(_), _) => CoreAudioLoad::StartedBeforeOrUnknown,
    }
}

/// Generates the plan of `action` without performing any I/O.
#[must_use]
pub fn plan_install(
    bundle: &DriverBundleInfo,
    hal_dir: &Path,
    installed: &DriverInstallState,
    action: InstallAction,
    restart: bool,
) -> InstallPlan {
    let steps = match action {
        InstallAction::Replace => replace_steps(bundle, hal_dir, installed),
        InstallAction::RestartOnly | InstallAction::Nothing => Vec::new(),
    };
    let restart_step = (restart && !matches!(action, InstallAction::Nothing))
        .then_some(InstallStep::RestartCoreAudio);
    InstallPlan {
        steps: steps.into_iter().chain(restart_step).collect(),
    }
}

fn replace_steps(
    bundle: &DriverBundleInfo,
    hal_dir: &Path,
    installed: &DriverInstallState,
) -> Vec<InstallStep> {
    let staging = hal_dir.join(STAGING_BUNDLE_NAME);
    let target = hal_dir.join(DRIVER_BUNDLE_NAME);
    let previous = hal_dir.join(PREVIOUS_BUNDLE_NAME);
    let has_existing = matches!(installed, DriverInstallState::Installed(_));

    let mut steps = vec![
        InstallStep::EnsureDir {
            path: hal_dir.to_path_buf(),
            mode: 0o755,
        },
        InstallStep::CopyTree {
            from: bundle.path.clone(),
            to: staging.clone(),
        },
        InstallStep::NormalizeOwnershipAndModes {
            path: staging.clone(),
        },
    ];
    if has_existing {
        steps.push(InstallStep::Rename {
            from: target.clone(),
            to: previous.clone(),
        });
    }
    steps.push(InstallStep::Rename {
        from: staging,
        to: target,
    });
    if has_existing {
        steps.push(InstallStep::RemoveTree { path: previous });
    }
    steps
}

/// Generates an uninstallation plan without performing any I/O.
#[must_use]
pub fn plan_uninstall(
    hal_dir: &Path,
    installed: &DriverInstallState,
    restart: bool,
) -> InstallPlan {
    if !matches!(installed, DriverInstallState::Installed(_)) {
        return InstallPlan { steps: Vec::new() };
    }
    let mut steps = vec![InstallStep::RemoveTree {
        path: hal_dir.join(DRIVER_BUNDLE_NAME),
    }];
    if restart {
        steps.push(InstallStep::RestartCoreAudio);
    }
    InstallPlan { steps }
}

/// Executes `plan` using `ops` when `privilege == Privilege::Root`.
pub fn execute(
    plan: &InstallPlan,
    privilege: Privilege,
    ops: &mut dyn PrivilegedOps,
    retry_command: &str,
) -> Result<(), DriverError> {
    if privilege != Privilege::Root {
        return Err(DriverError::PermissionRequired {
            command: retry_command.to_string(),
        });
    }

    let mut staging_path: Option<PathBuf> = None;
    let mut succeeded_renames: Vec<(PathBuf, PathBuf)> = Vec::new();

    for step in &plan.steps {
        if let InstallStep::CopyTree { to, .. } = step {
            staging_path = Some(to.clone());
        }

        if let Err(err) = ops.apply(step) {
            for (from, to) in succeeded_renames.into_iter().rev() {
                let _ = ops.apply(&InstallStep::Rename { from: to, to: from });
            }
            if let Some(staging) = staging_path.take() {
                let _ = ops.apply(&InstallStep::RemoveTree { path: staging });
            }
            return Err(match err {
                DriverError::Io { .. } => err,
                other => DriverError::Io {
                    failed: step.clone(),
                    message: other.to_string(),
                },
            });
        }

        if let InstallStep::Rename { from, to } = step {
            if staging_path.as_ref() == Some(from) {
                staging_path = None;
            }
            if to.file_name().and_then(|n| n.to_str()) == Some(DRIVER_BUNDLE_NAME) {
                // New bundle is now in place; do not roll back past this point.
                succeeded_renames.clear();
            } else {
                succeeded_renames.push((from.clone(), to.clone()));
            }
        }
    }

    Ok(())
}

/// Attaches to a shared ring buffer or degrades the device to `Faulted` with silence.
pub fn attach_shared_ring_or_fault(
    buf: &[u8],
    capacity_frames: usize,
    out_samples: &mut [f32],
) -> DeviceLifecycleState {
    match SharedRing::attach_bytes(buf, capacity_frames) {
        Ok(ring) if ring.header().version == crate::backend::SHARED_RING_VERSION => {
            DeviceLifecycleState::Enabled
        }
        _ => {
            out_samples.fill(0.0_f32);
            DeviceLifecycleState::Faulted
        }
    }
}

/// Evaluates runtime lifecycle states for configured inputs given microphone and system audio permissions.
#[must_use]
pub fn evaluate_input_states_with_permissions(
    config: &VoxidConfig,
    permission: MicrophonePermission,
    system_audio: SystemAudioPermission,
) -> Vec<(String, DeviceLifecycleState)> {
    let mic_blocked = matches!(
        permission,
        MicrophonePermission::Denied | MicrophonePermission::Restricted
    );
    let sys_blocked = matches!(system_audio, SystemAudioPermission::Denied);
    config
        .inputs
        .iter()
        .map(|input| {
            let blocked = match input.source_kind {
                InputSourceKind::Application | InputSourceKind::SystemAudio => sys_blocked,
                InputSourceKind::PhysicalDevice => mic_blocked,
                InputSourceKind::Virtual => mic_blocked && input.driver_device.is_some(),
                InputSourceKind::LoopAudio
                | InputSourceKind::OneShotAudio
                | InputSourceKind::SeQueue
                | InputSourceKind::BgmDeck
                | InputSourceKind::FoleyLoops => false,
            };
            let state = if blocked {
                DeviceLifecycleState::Faulted
            } else if input.enabled {
                DeviceLifecycleState::Enabled
            } else {
                DeviceLifecycleState::Disabled
            };
            (input.id.clone(), state)
        })
        .collect()
}

/// Evaluates runtime lifecycle states for configured inputs given microphone permission.
#[must_use]
pub fn evaluate_input_states(
    config: &VoxidConfig,
    permission: MicrophonePermission,
) -> Vec<(String, DeviceLifecycleState)> {
    evaluate_input_states_with_permissions(config, permission, SystemAudioPermission::NotApplicable)
}

/// Formats the warning emitted when microphone access is denied or restricted.
#[must_use]
pub fn format_microphone_denied_warning(faulted_input_ids: &[&str]) -> Option<String> {
    if faulted_input_ids.is_empty() {
        return None;
    }
    Some(format!(
        "warning: microphone access is denied for this process.\nThese inputs are muted until access is granted: {}\nAllow access in System Settings > Privacy & Security > Microphone, then restart voxid.",
        faulted_input_ids.join(", ")
    ))
}

/// Parses an XML `Info.plist` string and extracts [`DriverBundleInfo`] plus `CFBundleExecutable`.
pub fn parse_info_plist(
    bundle_path: &Path,
    plist_xml: &str,
) -> Result<(DriverBundleInfo, String), DriverError> {
    let invalid = |reason: &str| DriverError::InvalidBundle {
        path: bundle_path.to_path_buf(),
        reason: reason.to_string(),
    };

    let bundle_id = plist_value(plist_xml, "CFBundleIdentifier", "string")
        .ok_or_else(|| invalid("missing <key>CFBundleIdentifier</key> string"))?;
    if bundle_id != DRIVER_BUNDLE_ID {
        return Err(invalid(&format!(
            "unexpected CFBundleIdentifier `{bundle_id}` (expected `{DRIVER_BUNDLE_ID}`)"
        )));
    }

    let executable = plist_value(plist_xml, "CFBundleExecutable", "string")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("missing <key>CFBundleExecutable</key> string"))?;

    let version = plist_value(plist_xml, "CFBundleShortVersionString", "string")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("missing <key>CFBundleShortVersionString</key> string"))?;

    let proto_raw = plist_value(plist_xml, "VoxidShmProtocolVersion", "integer")
        .ok_or_else(|| invalid("missing <key>VoxidShmProtocolVersion</key> integer"))?;
    let protocol_version = proto_raw
        .trim()
        .parse::<u32>()
        .map_err(|_| invalid("VoxidShmProtocolVersion is not a valid u32 integer"))?;

    Ok((
        DriverBundleInfo {
            path: bundle_path.to_path_buf(),
            bundle_id,
            version,
            protocol_version,
        },
        executable,
    ))
}

fn plist_value(xml: &str, key: &str, value_tag: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let start = xml.find(&needle)? + needle.len();
    let rest = xml[start..].trim_start();
    let open = format!("<{value_tag}>");
    let close = format!("</{value_tag}>");
    let after_open = rest.strip_prefix(&open)?;
    let end = after_open.find(&close)?;
    Some(after_open[..end].trim().to_string())
}

/// Resolves the systemd user unit path from `XDG_CONFIG_HOME` or `HOME`.
#[must_use]
pub fn systemd_user_unit_path(
    xdg_config_home: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    let base = match xdg_config_home {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(home.filter(|h| !h.is_empty())?).join(".config"),
    };
    Some(base.join("systemd").join("user").join("voxid.service"))
}

/// Renders the `voxid.service` systemd user unit file.
#[must_use]
pub fn render_systemd_unit(voxid_bin: &Path, config_path: &Path) -> String {
    format!(
        "[Unit]\nDescription=voxid headless audio routing\nWants=pipewire.service\nAfter=pipewire.service\n\n[Service]\nType=simple\nExecStart={} --config {} run\nRestart=on-failure\n\n[Install]\nWantedBy=default.target\n",
        voxid_bin.display(),
        config_path.display()
    )
}

/// Warning emitted by `voxid run` pre-flight diagnostics (ADR 0009, ADR 0013).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreflightWarning {
    DriverNotInstalled,
    DriverProtocolMismatch {
        driver: u32,
        engine: u32,
    },
    MicrophonePermissionNotAuthorized(MicrophonePermission),
    SystemAudioPermissionNotAuthorized(SystemAudioPermission),
    /// Linux PipeWire session is unavailable (non-fatal degraded mode, no sudo required).
    PipeWireUnavailable {
        reason: String,
    },
}

/// Result of `voxid run` pre-flight driver and permission diagnostics (ADR 0009, ADR 0013).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightReport {
    pub compatibility: Compatibility,
    pub microphone: MicrophonePermission,
    pub system_audio: SystemAudioPermission,
    pub warnings: Vec<PreflightWarning>,
    pub virtual_routing_ready: bool,
}

/// Evaluates driver compatibility and permissions without blocking virtual routing.
#[must_use]
pub fn evaluate_preflight(status: &DriverStatus, _config: &VoxidConfig) -> PreflightReport {
    let mut warnings = Vec::new();
    match status.compatibility {
        Compatibility::NotInstalled => warnings.push(PreflightWarning::DriverNotInstalled),
        Compatibility::ProtocolMismatch { driver, engine } => {
            warnings.push(PreflightWarning::DriverProtocolMismatch { driver, engine });
        }
        Compatibility::Compatible | Compatibility::NotApplicable => {}
    }

    if status.platform == Platform::MacOs && status.microphone != MicrophonePermission::Authorized {
        warnings.push(PreflightWarning::MicrophonePermissionNotAuthorized(
            status.microphone,
        ));
    }

    if status.platform == Platform::MacOs
        && status.system_audio != SystemAudioPermission::Authorized
        && status.system_audio != SystemAudioPermission::NotApplicable
    {
        warnings.push(PreflightWarning::SystemAudioPermissionNotAuthorized(
            status.system_audio,
        ));
    }

    if status.platform == Platform::Linux
        && let Some(PipeWireStatus::Unreachable { reason }) = &status.pipewire
    {
        warnings.push(PreflightWarning::PipeWireUnavailable {
            reason: reason.clone(),
        });
    }

    PreflightReport {
        compatibility: status.compatibility,
        microphone: status.microphone,
        system_audio: status.system_audio,
        warnings,
        virtual_routing_ready: true,
    }
}

/// Formats a [`PreflightWarning`] as a `voxid: warning:` diagnostic line for the given [`Platform`].
#[must_use]
pub fn format_preflight_warning_for(platform: Platform, warning: &PreflightWarning) -> String {
    match (platform, warning) {
        (Platform::MacOs, PreflightWarning::DriverNotInstalled) => {
            "voxid: warning: Voxid.driver is not installed; use Install Driver in the Voxid app (or Settings -> Driver) to enable CoreAudio virtual devices".to_string()
        }
        (Platform::Windows, PreflightWarning::DriverNotInstalled) => {
            "voxid: warning: Windows virtual audio driver is not installed; use Install Driver in the Voxid app (or Settings -> Driver) to enable Windows virtual devices".to_string()
        }
        (_, PreflightWarning::DriverNotInstalled) => {
            "voxid: warning: virtual audio driver is not installed; use Install Driver in the Voxid app (or Settings -> Driver) to enable virtual audio devices".to_string()
        }
        (Platform::MacOs, PreflightWarning::DriverProtocolMismatch { driver, engine }) => format!(
            "voxid: warning: Voxid.driver protocol version {driver} mismatches engine {engine}; use Update Driver in the Voxid app (or Settings -> Driver) to update"
        ),
        (Platform::Windows, PreflightWarning::DriverProtocolMismatch { driver, engine }) => format!(
            "voxid: warning: Windows virtual audio driver protocol version {driver} mismatches engine {engine}; use Update Driver in the Voxid app (or Settings -> Driver) to update"
        ),
        (_, PreflightWarning::DriverProtocolMismatch { driver, engine }) => format!(
            "voxid: warning: virtual audio driver protocol version {driver} mismatches engine {engine}; use Update Driver in the Voxid app (or Settings -> Driver) to update"
        ),
        (Platform::MacOs, PreflightWarning::MicrophonePermissionNotAuthorized(perm)) => format!(
            "voxid: warning: macOS microphone permission is `{}` (allow microphone access in System Settings -> Privacy & Security -> Microphone)",
            perm.as_str()
        ),
        (_, PreflightWarning::MicrophonePermissionNotAuthorized(perm)) => format!(
            "voxid: warning: microphone permission is `{}` (allow microphone access in system privacy settings)",
            perm.as_str()
        ),
        (Platform::MacOs, PreflightWarning::SystemAudioPermissionNotAuthorized(perm)) => format!(
            "voxid: warning: macOS system audio recording permission is `{}` (allow access in System Settings -> Privacy & Security -> Screen & System Audio Recording)",
            perm.as_str()
        ),
        (_, PreflightWarning::SystemAudioPermissionNotAuthorized(perm)) => format!(
            "voxid: warning: system audio recording permission is `{}` (allow access in system privacy settings)",
            perm.as_str()
        ),
        (_, PreflightWarning::PipeWireUnavailable { reason }) => format!(
            "voxid: warning: PipeWire audio session is unavailable ({reason}); virtual devices are running in in-app mode only (not exposed to the OS)"
        ),
    }
}

/// Formats a [`PreflightWarning`] as a `voxid: warning:` diagnostic line for [`Platform::current()`].
#[must_use]
pub fn format_preflight_warning(warning: &PreflightWarning) -> String {
    format_preflight_warning_for(Platform::current(), warning)
}

/// Formats a [`PreflightWarning`] for GUI banner display without CLI prefixes or `sudo` commands.
#[must_use]
pub fn format_preflight_warning_for_gui(platform: Platform, warning: &PreflightWarning) -> String {
    match (platform, warning) {
        (Platform::MacOs, PreflightWarning::DriverNotInstalled) => {
            "Voxid.driver is not installed. Click Install Driver below (or open Settings -> Driver) to enable CoreAudio virtual devices.".to_string()
        }
        (Platform::Windows, PreflightWarning::DriverNotInstalled) => {
            "Windows virtual audio driver is not installed. Click Install Driver below (or open Settings -> Driver) to enable Windows virtual devices.".to_string()
        }
        (_, PreflightWarning::DriverNotInstalled) => {
            "Virtual audio driver is not installed. Click Install Driver below (or open Settings -> Driver) to enable virtual audio devices.".to_string()
        }
        (Platform::MacOs, PreflightWarning::DriverProtocolMismatch { driver, engine }) => format!(
            "Voxid.driver protocol version {driver} does not match engine {engine}. Click Update Driver below (or open Settings -> Driver) to update."
        ),
        (Platform::Windows, PreflightWarning::DriverProtocolMismatch { driver, engine }) => format!(
            "Windows virtual audio driver protocol version {driver} does not match engine {engine}. Click Update Driver below (or open Settings -> Driver) to update."
        ),
        (_, PreflightWarning::DriverProtocolMismatch { driver, engine }) => format!(
            "Virtual audio driver protocol version {driver} does not match engine {engine}. Click Update Driver below (or open Settings -> Driver) to update."
        ),
        (Platform::MacOs, PreflightWarning::MicrophonePermissionNotAuthorized(perm)) => format!(
            "macOS microphone permission is `{}` (allow access in System Settings -> Privacy & Security -> Microphone).",
            perm.as_str()
        ),
        (_, PreflightWarning::MicrophonePermissionNotAuthorized(perm)) => format!(
            "Microphone permission is `{}` (allow access in system privacy settings).",
            perm.as_str()
        ),
        (Platform::MacOs, PreflightWarning::SystemAudioPermissionNotAuthorized(perm)) => format!(
            "macOS system audio recording permission is `{}` (allow access in System Settings -> Privacy & Security -> Screen & System Audio Recording).",
            perm.as_str()
        ),
        (_, PreflightWarning::SystemAudioPermissionNotAuthorized(perm)) => format!(
            "System audio recording permission is `{}` (allow access in system privacy settings).",
            perm.as_str()
        ),
        (_, PreflightWarning::PipeWireUnavailable { reason }) => format!(
            "PipeWire audio session is unavailable ({reason}). Virtual devices are running in in-app mode only and are not exposed to the OS. Start your PipeWire user session and click Refresh."
        ),
    }
}
