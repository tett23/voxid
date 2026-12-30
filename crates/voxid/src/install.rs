//! Cross-platform installer self-diagnosis, staged rollback, upgrade planning,
//! onboarding completion state, uninstall planning, and residual verification
//! (root ADR 0202).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::driver::Platform;

/// Filename stored under `<base_dir(config_path)>` recording onboarding completion (root ADR 0202).
pub const ONBOARDING_STATE_FILENAME: &str = "onboarding-state.toml";

/// macOS `.pkg` product distribution identifier (root ADR 0202).
pub const MACOS_PKG_PRODUCT_ID: &str = "com.github.tett23.voxid.pkg";
/// macOS `.pkg` application component identifier (root ADR 0202).
pub const MACOS_PKG_APP_ID: &str = "com.github.tett23.voxid.pkg.app";
/// macOS `.pkg` HAL driver component identifier (root ADR 0202).
pub const MACOS_PKG_DRIVER_ID: &str = "com.github.tett23.voxid.pkg.driver";
/// macOS `.pkg` optional user-level LaunchAgent component identifier (root ADR 0202).
pub const MACOS_PKG_DAEMON_ID: &str = "com.github.tett23.voxid.pkg.daemon";

/// File-backed shared memory path created on macOS for `coreaudiod` interoperability (ADR 0113, ADR 0202).
pub const MACOS_SHM_FILE_FALLBACK_PATH: &str = crate::backend::shm::SHM_FILE_FALLBACK_PATH;

/// System-installed `systemd --user` unit template path on Linux (root ADR 0202).
pub const LINUX_SYSTEM_UNIT_PATH: &str = "/usr/lib/systemd/user/voxid-engine.service";

/// Verification status for a single installation health check item (root ADR 0202).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallVerificationState {
    Pass,
    Warn,
    Fail,
}

impl InstallVerificationState {
    /// Returns a stable uppercase label for human-readable output.
    #[must_use]
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
        }
    }
}

/// Single diagnostic check entry inside [`InstallHealthReport`] (root ADR 0202).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallCheckItem {
    pub id: String,
    pub label: String,
    pub state: InstallVerificationState,
    pub detail: String,
}

/// Read-only self-diagnosis snapshot returned by `voxid install verify` and GUI onboarding (root ADR 0202).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallHealthReport {
    pub platform: Platform,
    pub engine_version: String,
    pub shm_protocol_version: u32,
    pub ipc_protocol_version: u32,
    pub config_path: PathBuf,
    pub virtual_io_ready: bool,
    pub checks: Vec<InstallCheckItem>,
}

impl InstallHealthReport {
    /// Returns `true` when any check has state [`InstallVerificationState::Fail`].
    #[must_use]
    pub fn has_failure(&self) -> bool {
        self.checks
            .iter()
            .any(|item| item.state == InstallVerificationState::Fail)
    }

    /// Returns `true` when no check failed and virtual audio I/O preconditions are ready.
    #[must_use]
    pub fn is_healthy(&self) -> bool {
        self.virtual_io_ready && !self.has_failure()
    }
}

/// User data retention policy for integrated uninstall (default preserves user data; root ADR 0202).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UninstallDataPolicy {
    pub remove_user_data: bool,
}

/// Ordered action in an integrated uninstall plan (root ADR 0202).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UninstallStep {
    StopRecordingIfActive,
    ShutdownDaemonIpc,
    WaitDaemonExit { timeout_ms: u64 },
    UnregisterUserService { path: PathBuf },
    RemoveNativeDriver,
    RemoveAppArtifacts { paths: Vec<PathBuf> },
    RemoveRuntimeAndLogs { paths: Vec<PathBuf> },
    RemoveManagedUserData { dir: PathBuf },
}

/// Pure integrated uninstall plan produced before modifying any OS state (root ADR 0202).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallPlan {
    pub platform: Platform,
    pub policy: UninstallDataPolicy,
    pub recording_active: bool,
    pub steps: Vec<UninstallStep>,
    /// Paths that must never be automatically deleted (e.g., `Downloads`, external recording dirs).
    pub protected_paths: Vec<PathBuf>,
}

impl UninstallPlan {
    /// Returns `true` if `candidate` equals or lies inside any protected path.
    #[must_use]
    pub fn is_protected(&self, candidate: &Path) -> bool {
        self.protected_paths
            .iter()
            .any(|protected| candidate == protected || candidate.starts_with(protected))
    }

    /// Returns `true` if a protected path would be deleted by any step in this plan.
    #[must_use]
    pub fn touches_protected_path(&self) -> bool {
        for step in &self.steps {
            match step {
                UninstallStep::RemoveAppArtifacts { paths }
                | UninstallStep::RemoveRuntimeAndLogs { paths } => {
                    if paths.iter().any(|p| self.is_protected(p)) {
                        return true;
                    }
                }
                UninstallStep::RemoveManagedUserData { dir } => {
                    if self.is_protected(dir) {
                        return true;
                    }
                }
                UninstallStep::StopRecordingIfActive
                | UninstallStep::ShutdownDaemonIpc
                | UninstallStep::WaitDaemonExit { .. }
                | UninstallStep::UnregisterUserService { .. }
                | UninstallStep::RemoveNativeDriver => {}
            }
        }
        false
    }
}

/// Verification report checking for leftover artifacts after uninstall (root ADR 0202).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResidualCheckReport {
    pub clean: bool,
    pub remaining_artifacts: Vec<PathBuf>,
    pub preserved_user_data_present: bool,
}

/// Completion/skip marker persisted at `<base_dir(config_path)>/onboarding-state.toml` (root ADR 0202).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OnboardingCompletionMarker {
    pub completed: bool,
    pub skipped: bool,
    pub engine_version: String,
}

/// Returns `<base_dir(config_path)>/onboarding-state.toml` (root ADR 0202).
#[must_use]
pub fn onboarding_marker_path(config_path: &Path) -> PathBuf {
    let base = match config_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    base.join(ONBOARDING_STATE_FILENAME)
}

/// Returns `true` only when virtual I/O is not ready and the user has neither completed
/// nor skipped onboarding (root ADR 0202).
#[must_use]
pub fn should_open_onboarding_wizard(
    virtual_io_ready: bool,
    marker: Option<&OnboardingCompletionMarker>,
) -> bool {
    if virtual_io_ready {
        return false;
    }
    !matches!(
        marker,
        Some(m) if m.completed || m.skipped
    )
}

/// Inputs for pure installation self-diagnosis evaluation (root ADR 0202 `I2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthCheckInput {
    pub platform: Platform,
    pub engine_version: String,
    pub expected_shm_protocol: u32,
    pub expected_ipc_protocol: u32,
    pub config_path: PathBuf,
    pub config_dir_writable: bool,
    pub app_binary_present: bool,
    pub driver_bundle_present: bool,
    pub driver_shm_protocol: Option<u32>,
    pub driver_permissions_ok: bool,
    pub driver_ioctl_ready: bool,
    pub pipewire_reachable: bool,
    pub daemon_running: bool,
    pub daemon_ipc_protocol: Option<u32>,
    pub daemon_engine_version: Option<String>,
    pub service_definition_present: bool,
    pub service_exec_matches_current: bool,
}

/// Evaluates the 4 read-only installation health checks defined by root ADR 0202 (`I2`).
#[must_use]
pub fn evaluate_health_report(input: &HealthCheckInput) -> InstallHealthReport {
    let mut checks = Vec::with_capacity(4);

    // 1. Binary and config directory health.
    let bin_config_state = if input.app_binary_present && input.config_dir_writable {
        InstallVerificationState::Pass
    } else if !input.config_dir_writable {
        InstallVerificationState::Fail
    } else {
        InstallVerificationState::Warn
    };
    let bin_config_detail = match (input.app_binary_present, input.config_dir_writable) {
        (true, true) => format!(
            "Config directory writable ({})",
            input.config_path.display()
        ),
        (false, true) => format!(
            "Application binary not found alongside current executable; config path: {}",
            input.config_path.display()
        ),
        (_, false) => format!(
            "Config directory is not writable ({})",
            input.config_path.display()
        ),
    };
    checks.push(InstallCheckItem {
        id: "binary_and_config".to_string(),
        label: "Binary & Config Directory".to_string(),
        state: bin_config_state,
        detail: bin_config_detail,
    });

    // 2. OS virtual I/O readiness precondition.
    let (vio_state, vio_ready, vio_detail) = match input.platform {
        Platform::MacOs => {
            if !input.driver_bundle_present {
                (
                    InstallVerificationState::Fail,
                    false,
                    "Voxid.driver is not installed in /Library/Audio/Plug-Ins/HAL/Voxid.driver."
                        .to_string(),
                )
            } else if !input.driver_permissions_ok {
                (
                    InstallVerificationState::Fail,
                    false,
                    "Voxid.driver ownership or permissions are invalid for coreaudiod.".to_string(),
                )
            } else if input.driver_shm_protocol != Some(input.expected_shm_protocol) {
                (
                    InstallVerificationState::Fail,
                    false,
                    format!(
                        "Voxid.driver SHM protocol mismatch (expected {}, found {:?}).",
                        input.expected_shm_protocol, input.driver_shm_protocol
                    ),
                )
            } else {
                (
                    InstallVerificationState::Pass,
                    true,
                    "Voxid.driver is installed and SHM protocol matches.".to_string(),
                )
            }
        }
        Platform::Windows => {
            if !input.driver_ioctl_ready {
                (
                    InstallVerificationState::Fail,
                    false,
                    "Voxid Windows virtual audio driver is not responding to IOCTL_VOXID_GET_VERSION."
                        .to_string(),
                )
            } else if input.driver_shm_protocol != Some(input.expected_shm_protocol) {
                (
                    InstallVerificationState::Fail,
                    false,
                    format!(
                        "Windows driver SHM protocol mismatch (expected {}, found {:?}).",
                        input.expected_shm_protocol, input.driver_shm_protocol
                    ),
                )
            } else {
                (
                    InstallVerificationState::Pass,
                    true,
                    "Windows virtual audio driver is ready and SHM protocol matches.".to_string(),
                )
            }
        }
        Platform::Linux | Platform::Other => {
            if input.pipewire_reachable {
                (
                    InstallVerificationState::Pass,
                    true,
                    "PipeWire user session is reachable for dynamic virtual nodes.".to_string(),
                )
            } else {
                (
                    InstallVerificationState::Warn,
                    false,
                    "PipeWire user session is unavailable; start PipeWire and refresh.".to_string(),
                )
            }
        }
    };
    checks.push(InstallCheckItem {
        id: "virtual_io_ready".to_string(),
        label: "Virtual Audio I/O".to_string(),
        state: vio_state,
        detail: vio_detail,
    });

    // 3. Protocol and version alignment.
    let (proto_state, proto_detail) = if !input.daemon_running {
        (
            InstallVerificationState::Pass,
            format!(
                "Daemon not running (expected IPC v{}, SHM v{}).",
                input.expected_ipc_protocol, input.expected_shm_protocol
            ),
        )
    } else {
        let ipc_ok = input.daemon_ipc_protocol == Some(input.expected_ipc_protocol);
        let ver_ok = input.daemon_engine_version.as_deref() == Some(input.engine_version.as_str());
        if ipc_ok && ver_ok {
            (
                InstallVerificationState::Pass,
                format!(
                    "Daemon matches v{} (IPC v{}, SHM v{}).",
                    input.engine_version, input.expected_ipc_protocol, input.expected_shm_protocol
                ),
            )
        } else {
            (
                InstallVerificationState::Fail,
                format!(
                    "Daemon version/protocol mismatch (daemon version {:?}, ipc {:?}; expected {}, ipc {}).",
                    input.daemon_engine_version,
                    input.daemon_ipc_protocol,
                    input.engine_version,
                    input.expected_ipc_protocol
                ),
            )
        }
    };
    checks.push(InstallCheckItem {
        id: "protocol_alignment".to_string(),
        label: "Protocol & Version Alignment".to_string(),
        state: proto_state,
        detail: proto_detail,
    });

    // 4. Resident service alignment.
    let (svc_state, svc_detail) = if !input.service_definition_present {
        (
            InstallVerificationState::Pass,
            "No resident daemon service definition installed (optional).".to_string(),
        )
    } else if input.service_exec_matches_current {
        (
            InstallVerificationState::Pass,
            "Resident daemon service points to the current executable.".to_string(),
        )
    } else {
        (
            InstallVerificationState::Warn,
            "Resident daemon service definition points to a stale executable path.".to_string(),
        )
    };
    checks.push(InstallCheckItem {
        id: "resident_service".to_string(),
        label: "Resident Service Alignment".to_string(),
        state: svc_state,
        detail: svc_detail,
    });

    InstallHealthReport {
        platform: input.platform,
        engine_version: input.engine_version.clone(),
        shm_protocol_version: input.expected_shm_protocol,
        ipc_protocol_version: input.expected_ipc_protocol,
        config_path: input.config_path.clone(),
        virtual_io_ready: vio_ready,
        checks,
    }
}

/// Ordered action in an upgrade plan (root ADR 0202 `I4`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeStep {
    StopRecordingIfActive,
    ShutdownDaemonIpc,
    ReplaceAppAndDriver {
        app_target: PathBuf,
        driver_target: Option<PathBuf>,
    },
    VerifyHealth,
    RestartDaemonIfEnabled,
}

/// Context for building a data-preserving upgrade plan (root ADR 0202 `I4`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradePlanContext {
    pub platform: Platform,
    pub recording_active: bool,
    pub daemon_service_enabled: bool,
    pub app_target: PathBuf,
    pub driver_target: Option<PathBuf>,
    pub config_dir: PathBuf,
    pub recording_dir: Option<PathBuf>,
}

/// Pure upgrade plan documenting preserved user data paths (root ADR 0202 `I4`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradePlan {
    pub platform: Platform,
    pub steps: Vec<UpgradeStep>,
    pub preserved_paths: Vec<PathBuf>,
}

/// Builds the 5-step data-preserving upgrade plan defined in root ADR 0202 section 2.
#[must_use]
pub fn plan_upgrade(ctx: &UpgradePlanContext) -> UpgradePlan {
    let mut steps = Vec::new();
    if ctx.recording_active {
        steps.push(UpgradeStep::StopRecordingIfActive);
    }
    steps.push(UpgradeStep::ShutdownDaemonIpc);
    steps.push(UpgradeStep::ReplaceAppAndDriver {
        app_target: ctx.app_target.clone(),
        driver_target: ctx.driver_target.clone(),
    });
    steps.push(UpgradeStep::VerifyHealth);
    if ctx.daemon_service_enabled {
        steps.push(UpgradeStep::RestartDaemonIfEnabled);
    }

    let mut preserved_paths = vec![
        ctx.config_dir.join("config.toml"),
        ctx.config_dir.join("profiles"),
        ctx.config_dir.join("snapshots"),
        ctx.config_dir.join(ONBOARDING_STATE_FILENAME),
    ];
    if let Some(rec) = &ctx.recording_dir {
        push_unique_path(&mut preserved_paths, rec.clone());
    }

    UpgradePlan {
        platform: ctx.platform,
        steps,
        preserved_paths,
    }
}

/// Context describing OS paths for pure uninstall planning and residual checks (root ADR 0202).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallPlanContext {
    pub platform: Platform,
    pub managed_config_dir: PathBuf,
    pub downloads_dir: Option<PathBuf>,
    pub recording_output_dir: Option<PathBuf>,
    pub app_artifacts: Vec<PathBuf>,
    pub driver_artifacts: Vec<PathBuf>,
    pub user_service_paths: Vec<PathBuf>,
    pub system_service_paths: Vec<PathBuf>,
    pub runtime_and_log_paths: Vec<PathBuf>,
    pub daemon_wait_timeout_ms: u64,
}

fn push_unique_path(list: &mut Vec<PathBuf>, path: PathBuf) {
    if !list.iter().any(|existing| existing == &path) {
        list.push(path);
    }
}

fn is_path_within(candidate: &Path, root: &Path) -> bool {
    candidate == root || candidate.starts_with(root)
}

/// Builds the pure [`UninstallPlan`] enforcing `I5` (default keeps user data; `Downloads` and
/// external custom recording directories are always protected) and `I6` (recording stop guard).
#[must_use]
pub fn plan_uninstall(
    ctx: &UninstallPlanContext,
    policy: UninstallDataPolicy,
    recording_active: bool,
) -> UninstallPlan {
    let mut protected_paths = Vec::new();
    if let Some(dl) = &ctx.downloads_dir {
        push_unique_path(&mut protected_paths, dl.clone());
    }
    if let Some(rec) = &ctx.recording_output_dir
        && !is_path_within(rec, &ctx.managed_config_dir)
    {
        push_unique_path(&mut protected_paths, rec.clone());
    }

    let is_protected = |p: &Path| {
        protected_paths
            .iter()
            .any(|protected| is_path_within(p, protected))
    };

    let mut steps = Vec::new();
    if recording_active {
        steps.push(UninstallStep::StopRecordingIfActive);
    }
    steps.push(UninstallStep::ShutdownDaemonIpc);
    steps.push(UninstallStep::WaitDaemonExit {
        timeout_ms: ctx.daemon_wait_timeout_ms,
    });

    for svc in &ctx.user_service_paths {
        if !is_protected(svc) {
            steps.push(UninstallStep::UnregisterUserService { path: svc.clone() });
        }
    }

    if ctx.platform != Platform::Linux {
        steps.push(UninstallStep::RemoveNativeDriver);
    }

    let mut app_paths = Vec::new();
    for p in ctx
        .app_artifacts
        .iter()
        .chain(ctx.system_service_paths.iter())
    {
        if !is_protected(p) {
            push_unique_path(&mut app_paths, p.clone());
        }
    }
    if !app_paths.is_empty() {
        steps.push(UninstallStep::RemoveAppArtifacts { paths: app_paths });
    }

    let mut runtime_paths = Vec::new();
    for p in &ctx.runtime_and_log_paths {
        if !is_protected(p) {
            push_unique_path(&mut runtime_paths, p.clone());
        }
    }
    if !runtime_paths.is_empty() {
        steps.push(UninstallStep::RemoveRuntimeAndLogs {
            paths: runtime_paths,
        });
    }

    if policy.remove_user_data && !is_protected(&ctx.managed_config_dir) {
        steps.push(UninstallStep::RemoveManagedUserData {
            dir: ctx.managed_config_dir.clone(),
        });
    }

    UninstallPlan {
        platform: ctx.platform,
        policy,
        recording_active,
        steps,
        protected_paths,
    }
}

/// Inputs for pure residual artifact evaluation (root ADR 0202 `I7`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResidualCheckInput {
    pub policy: UninstallDataPolicy,
    pub existing_default_artifacts: Vec<PathBuf>,
    pub existing_managed_user_data: Vec<PathBuf>,
    pub running_process_count: usize,
}

/// Evaluates whether uninstall left zero residuals while respecting `remove_user_data` (root ADR 0202 `I7`).
#[must_use]
pub fn evaluate_residuals(input: &ResidualCheckInput) -> ResidualCheckReport {
    let mut remaining = input.existing_default_artifacts.clone();
    let preserved_user_data_present = !input.existing_managed_user_data.is_empty();
    if input.policy.remove_user_data {
        for p in &input.existing_managed_user_data {
            push_unique_path(&mut remaining, p.clone());
        }
    }
    let clean = remaining.is_empty() && input.running_process_count == 0;
    ResidualCheckReport {
        clean,
        remaining_artifacts: remaining,
        preserved_user_data_present,
    }
}

/// Error returned when executing an [`UninstallPlan`] cannot proceed safely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UninstallError {
    /// Active recording was detected without explicit approval to stop (`I6`).
    RecordingActiveRequiresStopApproval,
    /// A step attempted to delete a protected path (`I5`).
    ProtectedPathRefused(PathBuf),
    /// An underlying OS or executor step failed.
    StepFailed { step: String, message: String },
}

impl std::fmt::Display for UninstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RecordingActiveRequiresStopApproval => write!(
                f,
                "active recording detected; re-run with --stop-recording or stop recording first"
            ),
            Self::ProtectedPathRefused(path) => {
                write!(f, "refusing to delete protected path: {}", path.display())
            }
            Self::StepFailed { step, message } => {
                write!(f, "uninstall step {step} failed: {message}")
            }
        }
    }
}

impl std::error::Error for UninstallError {}

/// Abstract executor for [`UninstallPlan`] steps to allow deterministic tests.
pub trait UninstallExecutor {
    fn stop_recording(&mut self) -> Result<(), String>;
    fn shutdown_daemon_ipc(&mut self) -> Result<(), String>;
    fn wait_daemon_exit(&mut self, timeout_ms: u64) -> Result<(), String>;
    fn unregister_user_service(&mut self, path: &Path) -> Result<(), String>;
    fn remove_native_driver(&mut self) -> Result<(), String>;
    fn remove_path(&mut self, path: &Path) -> Result<(), String>;
}

/// Executes `plan` while enforcing recording stop approval (`I6`) and protected paths (`I5`).
pub fn execute_uninstall_plan(
    plan: &UninstallPlan,
    stop_recording_approved: bool,
    executor: &mut dyn UninstallExecutor,
) -> Result<(), UninstallError> {
    if plan.recording_active && !stop_recording_approved {
        return Err(UninstallError::RecordingActiveRequiresStopApproval);
    }
    if plan.touches_protected_path() {
        return Err(UninstallError::ProtectedPathRefused(
            plan.protected_paths.first().cloned().unwrap_or_default(),
        ));
    }

    for step in &plan.steps {
        match step {
            UninstallStep::StopRecordingIfActive => {
                executor
                    .stop_recording()
                    .map_err(|m| UninstallError::StepFailed {
                        step: "stop_recording".to_string(),
                        message: m,
                    })?
            }
            UninstallStep::ShutdownDaemonIpc => {
                executor
                    .shutdown_daemon_ipc()
                    .map_err(|m| UninstallError::StepFailed {
                        step: "shutdown_daemon_ipc".to_string(),
                        message: m,
                    })?
            }
            UninstallStep::WaitDaemonExit { timeout_ms } => executor
                .wait_daemon_exit(*timeout_ms)
                .map_err(|m| UninstallError::StepFailed {
                    step: "wait_daemon_exit".to_string(),
                    message: m,
                })?,
            UninstallStep::UnregisterUserService { path } => executor
                .unregister_user_service(path)
                .map_err(|m| UninstallError::StepFailed {
                    step: format!("unregister_user_service({})", path.display()),
                    message: m,
                })?,
            UninstallStep::RemoveNativeDriver => {
                executor
                    .remove_native_driver()
                    .map_err(|m| UninstallError::StepFailed {
                        step: "remove_native_driver".to_string(),
                        message: m,
                    })?
            }
            UninstallStep::RemoveAppArtifacts { paths }
            | UninstallStep::RemoveRuntimeAndLogs { paths } => {
                for p in paths {
                    if plan.is_protected(p) {
                        return Err(UninstallError::ProtectedPathRefused(p.clone()));
                    }
                    executor
                        .remove_path(p)
                        .map_err(|m| UninstallError::StepFailed {
                            step: format!("remove_path({})", p.display()),
                            message: m,
                        })?;
                }
            }
            UninstallStep::RemoveManagedUserData { dir } => {
                if plan.is_protected(dir) {
                    return Err(UninstallError::ProtectedPathRefused(dir.clone()));
                }
                executor
                    .remove_path(dir)
                    .map_err(|m| UninstallError::StepFailed {
                        step: format!("remove_managed_user_data({})", dir.display()),
                        message: m,
                    })?;
            }
        }
    }

    Ok(())
}

/// Abstract filesystem operations for staged atomic replacement with `.previous` rollback (`I3`).
pub trait StageReplaceOps {
    fn exists(&self, path: &Path) -> bool;
    fn validate(&self, staging: &Path) -> Result<(), String>;
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String>;
    fn remove_tree(&mut self, path: &Path) -> Result<(), String>;
}

/// Outcome of [`execute_staged_replace`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageReplaceError {
    ValidationFailed(String),
    ReplaceFailed { message: String, rolled_back: bool },
}

impl std::fmt::Display for StageReplaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ValidationFailed(msg) => write!(f, "staging validation failed: {msg}"),
            Self::ReplaceFailed {
                message,
                rolled_back,
            } => write!(
                f,
                "staged replace failed (rolled_back={rolled_back}): {message}"
            ),
        }
    }
}

impl std::error::Error for StageReplaceError {}

/// Validates `staging`, moves an existing `target` to `previous`, promotes `staging` to `target`,
/// and cleans up `staging` / restores `previous` if any step fails (root ADR 0202 `I3`).
pub fn execute_staged_replace(
    target: &Path,
    staging: &Path,
    previous: &Path,
    ops: &mut dyn StageReplaceOps,
) -> Result<(), StageReplaceError> {
    if let Err(err) = ops.validate(staging) {
        let _ = ops.remove_tree(staging);
        return Err(StageReplaceError::ValidationFailed(err));
    }

    if ops.exists(previous) {
        let _ = ops.remove_tree(previous);
    }

    let had_existing = ops.exists(target);
    if had_existing && let Err(err) = ops.rename(target, previous) {
        let _ = ops.remove_tree(staging);
        return Err(StageReplaceError::ReplaceFailed {
            message: err,
            rolled_back: true,
        });
    }

    if let Err(err) = ops.rename(staging, target) {
        let rolled_back = if had_existing {
            ops.rename(previous, target).is_ok()
        } else {
            true
        };
        let _ = ops.remove_tree(staging);
        return Err(StageReplaceError::ReplaceFailed {
            message: err,
            rolled_back,
        });
    }

    if had_existing {
        let _ = ops.remove_tree(previous);
    }
    Ok(())
}

/// Formats an [`InstallHealthReport`] as human-readable text.
#[must_use]
pub fn format_health_report_text(report: &InstallHealthReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Voxid install health report ({:?}, v{}, SHM v{}, IPC v{})\n",
        report.platform,
        report.engine_version,
        report.shm_protocol_version,
        report.ipc_protocol_version
    ));
    out.push_str(&format!("Config: {}\n", report.config_path.display()));
    out.push_str(&format!(
        "Virtual I/O ready: {}\n",
        if report.virtual_io_ready { "yes" } else { "no" }
    ));
    for item in &report.checks {
        out.push_str(&format!(
            "[{}] {} ({}): {}\n",
            item.state.as_label(),
            item.label,
            item.id,
            item.detail
        ));
    }
    out
}

/// Formats an [`UninstallPlan`] as human-readable text for `--dry-run`.
#[must_use]
pub fn format_uninstall_plan_text(plan: &UninstallPlan) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Voxid uninstall plan ({:?}, remove_user_data={})\n",
        plan.platform, plan.policy.remove_user_data
    ));
    if plan.recording_active {
        out.push_str("WARNING: active recording detected.\n");
    }
    out.push_str("Planned steps:\n");
    for step in &plan.steps {
        match step {
            UninstallStep::StopRecordingIfActive => {
                out.push_str("  - Stop and finalize active recording\n");
            }
            UninstallStep::ShutdownDaemonIpc => {
                out.push_str("  - Send shutdown request to running daemon\n");
            }
            UninstallStep::WaitDaemonExit { timeout_ms } => {
                out.push_str(&format!(
                    "  - Wait for daemon exit (timeout {timeout_ms} ms)\n"
                ));
            }
            UninstallStep::UnregisterUserService { path } => {
                out.push_str(&format!(
                    "  - Unregister user service: {}\n",
                    path.display()
                ));
            }
            UninstallStep::RemoveNativeDriver => {
                out.push_str("  - Remove native virtual audio driver\n");
            }
            UninstallStep::RemoveAppArtifacts { paths } => {
                for p in paths {
                    out.push_str(&format!("  - Remove app artifact: {}\n", p.display()));
                }
            }
            UninstallStep::RemoveRuntimeAndLogs { paths } => {
                for p in paths {
                    out.push_str(&format!("  - Remove runtime/log: {}\n", p.display()));
                }
            }
            UninstallStep::RemoveManagedUserData { dir } => {
                out.push_str(&format!(
                    "  - Remove managed user data: {}\n",
                    dir.display()
                ));
            }
        }
    }
    if !plan.protected_paths.is_empty() {
        out.push_str("Protected paths (never auto-deleted):\n");
        for p in &plan.protected_paths {
            out.push_str(&format!("  - {}\n", p.display()));
        }
    }
    out
}

/// Formats a [`ResidualCheckReport`] as human-readable text.
#[must_use]
pub fn format_residual_report_text(report: &ResidualCheckReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Residual check: {}\n",
        if report.clean {
            "CLEAN"
        } else {
            "RESIDUALS_FOUND"
        }
    ));
    out.push_str(&format!(
        "Preserved user data present: {}\n",
        if report.preserved_user_data_present {
            "yes"
        } else {
            "no"
        }
    ));
    if !report.remaining_artifacts.is_empty() {
        out.push_str("Remaining artifacts:\n");
        for p in &report.remaining_artifacts {
            out.push_str(&format!("  - {}\n", p.display()));
        }
    }
    out
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
mod native_fs {
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};

    use super::*;

    /// Loads [`OnboardingCompletionMarker`] if present and valid TOML.
    #[must_use]
    pub fn load_onboarding_marker(config_path: &Path) -> Option<OnboardingCompletionMarker> {
        let path = onboarding_marker_path(config_path);
        let text = fs::read_to_string(path).ok()?;
        toml::from_str(&text).ok()
    }

    /// Saves [`OnboardingCompletionMarker`] under `<base_dir(config_path)>/onboarding-state.toml`.
    pub fn save_onboarding_marker(
        config_path: &Path,
        marker: &OnboardingCompletionMarker,
    ) -> io::Result<()> {
        let path = onboarding_marker_path(config_path);
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let body = toml::to_string_pretty(marker)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, body)?;
        if let Err(err) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        Ok(())
    }

    /// Filesystem-backed implementation of [`StageReplaceOps`].
    pub struct FsStageReplaceOps;

    impl StageReplaceOps for FsStageReplaceOps {
        fn exists(&self, path: &Path) -> bool {
            path.exists()
        }

        fn validate(&self, staging: &Path) -> Result<(), String> {
            if staging.exists() {
                Ok(())
            } else {
                Err(format!(
                    "staging path does not exist: {}",
                    staging.display()
                ))
            }
        }

        fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
            fs::rename(from, to)
                .map_err(|e| format!("rename {} -> {}: {e}", from.display(), to.display()))
        }

        fn remove_tree(&mut self, path: &Path) -> Result<(), String> {
            if !path.exists() {
                return Ok(());
            }
            let res = if path.is_dir() {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            };
            res.map_err(|e| format!("remove {}: {e}", path.display()))
        }
    }

    fn is_dir_writable_probe(dir: &Path) -> bool {
        if dir.exists() {
            let meta = match fs::metadata(dir) {
                Ok(m) => m,
                Err(_) => return false,
            };
            return meta.is_dir() && !meta.permissions().readonly();
        }
        if let Some(parent) = dir
            .ancestors()
            .find(|p| !p.as_os_str().is_empty() && p.exists())
        {
            return fs::metadata(parent).is_ok_and(|m| m.is_dir() && !m.permissions().readonly());
        }
        false
    }

    fn read_plist_shm_protocol(driver_bundle: &Path) -> Option<u32> {
        let info_plist = driver_bundle.join("Contents").join("Info.plist");
        let text = fs::read_to_string(info_plist).ok()?;
        let key_pos = text.find("VoxidShmProtocolVersion")?;
        let rest = &text[key_pos..];
        let start = rest.find("<integer>")? + "<integer>".len();
        let end = rest[start..].find("</integer>")?;
        rest[start..start + end].trim().parse::<u32>().ok()
    }

    /// Builds a platform-appropriate [`UninstallPlanContext`] respecting `VOXID_HAL_DIR`,
    /// `VOXID_RUNTIME_DIR`, `HOME`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, and `APPDATA`.
    #[must_use]
    pub fn build_default_uninstall_context(
        config_path: &Path,
        policy: UninstallDataPolicy,
        recording_active: bool,
    ) -> UninstallPlanContext {
        let _ = (policy, recording_active);
        let platform = Platform::current();
        let managed_config_dir = crate::fs::base_dir(config_path).to_path_buf();
        let downloads_dir = Some(crate::fs::default_recording_dir());
        let home = std::env::var("HOME").ok();
        let xdg_config_home = std::env::var("XDG_CONFIG_HOME").ok();
        let xdg_state_home = std::env::var("XDG_STATE_HOME").ok();
        let local_app_data = std::env::var("LOCALAPPDATA").ok();
        let user_profile = std::env::var("USERPROFILE").ok();

        let mut app_artifacts = Vec::new();
        let mut driver_artifacts = Vec::new();
        let mut user_service_paths = Vec::new();
        let mut system_service_paths = Vec::new();
        let mut runtime_and_log_paths = Vec::new();

        match platform {
            Platform::MacOs => {
                app_artifacts.push(PathBuf::from("/Applications/Voxid.app"));
                let hal_dir = std::env::var("VOXID_HAL_DIR")
                    .ok()
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(crate::driver::HAL_PLUGIN_DIR));
                driver_artifacts.push(hal_dir.join(crate::driver::DRIVER_BUNDLE_NAME));
                if let Some(h) = &home {
                    user_service_paths.push(
                        PathBuf::from(h)
                            .join("Library")
                            .join("LaunchAgents")
                            .join(crate::daemon::MACOS_LAUNCH_AGENT_FILENAME),
                    );
                }
                runtime_and_log_paths.push(PathBuf::from(MACOS_SHM_FILE_FALLBACK_PATH));
            }
            Platform::Windows => {
                let pf = std::env::var("ProgramFiles")
                    .ok()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| r"C:\Program Files".to_string());
                app_artifacts.push(PathBuf::from(pf).join("Voxid"));
                if let Ok(appdata) = std::env::var("APPDATA")
                    && !appdata.is_empty()
                {
                    user_service_paths
                        .push(PathBuf::from(appdata).join("voxid").join("VoxidEngine.xml"));
                }
            }
            Platform::Linux | Platform::Other => {
                app_artifacts.push(PathBuf::from("/usr/bin/voxid"));
                app_artifacts.push(PathBuf::from("/usr/bin/voxid-gui"));
                app_artifacts.push(PathBuf::from(
                    "/usr/share/applications/com.github.tett23.voxid.desktop",
                ));
                system_service_paths.push(PathBuf::from(LINUX_SYSTEM_UNIT_PATH));
                if let Some(xdg) = xdg_config_home.as_deref().filter(|s| !s.is_empty()) {
                    user_service_paths.push(
                        PathBuf::from(xdg)
                            .join("systemd")
                            .join("user")
                            .join(crate::daemon::LINUX_DAEMON_UNIT_FILENAME),
                    );
                } else if let Some(h) = home.as_deref().filter(|s| !s.is_empty()) {
                    user_service_paths.push(
                        PathBuf::from(h)
                            .join(".config")
                            .join("systemd")
                            .join("user")
                            .join(crate::daemon::LINUX_DAEMON_UNIT_FILENAME),
                    );
                }
            }
        }

        // Only there when somebody installed it (root ADR 0262).
        let player_service = crate::daemon::service_path(
            crate::daemon::ServiceRole::Player,
            crate::daemon::DaemonServiceKind::for_platform(platform),
            xdg_config_home.as_deref(),
            home.as_deref(),
            std::env::var("APPDATA").ok().as_deref(),
        );
        user_service_paths.extend(player_service.filter(|path| path.exists()));

        #[cfg(unix)]
        {
            let rt_dir = crate::engine::lock::default_runtime_dir();
            runtime_and_log_paths.push(crate::engine::lock::socket_file_path(&rt_dir));
            runtime_and_log_paths.push(crate::engine::lock::lock_file_path(&rt_dir));
            runtime_and_log_paths.push(rt_dir);
        }

        if let Some(log_paths) = crate::diagnostics::resolve_daemon_log_paths_for_platform(
            platform,
            std::env::var("VOXID_LOG_DIR").ok().as_deref(),
            None,
            home.as_deref(),
            xdg_state_home.as_deref(),
            local_app_data.as_deref(),
            user_profile.as_deref(),
        ) {
            runtime_and_log_paths.push(log_paths.dir);
        }

        UninstallPlanContext {
            platform,
            managed_config_dir,
            downloads_dir,
            recording_output_dir: None,
            app_artifacts,
            driver_artifacts,
            user_service_paths,
            system_service_paths,
            runtime_and_log_paths,
            daemon_wait_timeout_ms: 5_000,
        }
    }

    /// Inspects the filesystem read-only for residual artifacts matching `ctx` (root ADR 0202 `I7`).
    #[must_use]
    pub fn check_residuals_fs(
        ctx: &UninstallPlanContext,
        policy: UninstallDataPolicy,
        running_process_count: usize,
    ) -> ResidualCheckReport {
        let mut existing_default = Vec::new();
        for p in ctx
            .app_artifacts
            .iter()
            .chain(ctx.driver_artifacts.iter())
            .chain(ctx.user_service_paths.iter())
            .chain(ctx.system_service_paths.iter())
            .chain(ctx.runtime_and_log_paths.iter())
        {
            if p.exists() {
                push_unique_path(&mut existing_default, p.clone());
            }
        }

        let mut existing_user_data = Vec::new();
        for rel in [
            "config.toml",
            "profiles",
            "snapshots",
            ONBOARDING_STATE_FILENAME,
            "assets",
        ] {
            let candidate = ctx.managed_config_dir.join(rel);
            if candidate.exists() {
                push_unique_path(&mut existing_user_data, candidate);
            }
        }

        evaluate_residuals(&ResidualCheckInput {
            policy,
            existing_default_artifacts: existing_default,
            existing_managed_user_data: existing_user_data,
            running_process_count,
        })
    }

    /// Performs a read-only self-diagnosis of the current installation (root ADR 0202 `I2`).
    #[must_use]
    pub fn inspect_current_installation(config_path: &Path) -> InstallHealthReport {
        let platform = Platform::current();
        let config_dir = crate::fs::base_dir(config_path);
        let config_dir_writable = is_dir_writable_probe(config_dir);
        let app_binary_present = std::env::current_exe().is_ok_and(|p| p.exists());

        let (driver_bundle_present, driver_shm_protocol, driver_permissions_ok) =
            if platform == Platform::MacOs {
                let hal_dir = std::env::var("VOXID_HAL_DIR")
                    .ok()
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(crate::driver::HAL_PLUGIN_DIR));
                let bundle = hal_dir.join(crate::driver::DRIVER_BUNDLE_NAME);
                let present = bundle.is_dir();
                let proto = if present {
                    read_plist_shm_protocol(&bundle)
                } else {
                    None
                };
                let perm_ok = present && bundle.join("Contents/MacOS/Voxid").is_file();
                (present, proto, perm_ok)
            } else {
                (false, None, false)
            };

        let pipewire_reachable = if platform == Platform::Linux {
            let xdg_runtime = std::env::var("XDG_RUNTIME_DIR").ok();
            xdg_runtime
                .as_deref()
                .filter(|s| !s.is_empty())
                .is_some_and(|dir| Path::new(dir).join("pipewire-0").exists())
        } else {
            false
        };

        let ctx =
            build_default_uninstall_context(config_path, UninstallDataPolicy::default(), false);
        let service_path = ctx.user_service_paths.first();
        let (service_definition_present, service_exec_matches_current) = match service_path {
            Some(p) if p.is_file() => {
                let text = fs::read_to_string(p).unwrap_or_default();
                let matches = std::env::current_exe()
                    .ok()
                    .map(|e| e.to_string_lossy().into_owned())
                    .is_some_and(|exe| text.contains(&exe));
                (true, matches)
            }
            _ => (false, true),
        };

        evaluate_health_report(&HealthCheckInput {
            platform,
            engine_version: crate::VERSION.to_string(),
            expected_shm_protocol: crate::driver::SHM_PROTOCOL_VERSION,
            expected_ipc_protocol: crate::engine::IPC_PROTOCOL_VERSION,
            config_path: config_path.to_path_buf(),
            config_dir_writable,
            app_binary_present,
            driver_bundle_present,
            driver_shm_protocol,
            driver_permissions_ok,
            driver_ioctl_ready: false,
            pipewire_reachable,
            daemon_running: false,
            daemon_ipc_protocol: None,
            daemon_engine_version: None,
            service_definition_present,
            service_exec_matches_current,
        })
    }
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub use native_fs::{
    FsStageReplaceOps, build_default_uninstall_context, check_residuals_fs,
    inspect_current_installation, load_onboarding_marker, save_onboarding_marker,
};
