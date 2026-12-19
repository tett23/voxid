//! Host filesystem and OS inspection helpers for `voxid::driver` (non-wasm32 only).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub use super::{
    BundleSearchContext, DriverBundleResolution, GuiDriverInstallOutcome, GuiDriverInstaller,
    GuiDriverUninstallOutcome, PipeWireStatus, SystemAudioPermissionProvider, SystemSettingsOpener,
    SystemSettingsPane,
};
use super::{
    DRIVER_BUNDLE_NAME, DriverBundleInfo, DriverError, DriverInstallState, DriverStatus,
    InstallStep, MicrophonePermission, MicrophonePermissionProvider, Platform, Privilege,
    PrivilegedOps, SHM_PROTOCOL_VERSION, SystemAudioPermission, compatibility_for,
    parse_info_plist,
};
use crate::VERSION;

impl BundleSearchContext {
    /// Builds a [`BundleSearchContext`] from process environment (`VOXID_DRIVER_BUNDLE`,
    /// `current_exe`, and `current_dir`).
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            env_override: std::env::var_os("VOXID_DRIVER_BUNDLE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            exe_path: std::env::current_exe()
                .ok()
                .map(|p| fs::canonicalize(&p).unwrap_or(p)),
            cwd: std::env::current_dir().ok(),
        }
    }
}

fn push_unique_candidate(candidates: &mut Vec<PathBuf>, path: PathBuf) {
    if !candidates.contains(&path) {
        candidates.push(path);
    }
}

/// Searches for a valid `Voxid.driver` bundle in priority order (ADR 0014):
/// 1. `env_override` (`VOXID_DRIVER_BUNDLE`)
/// 2. `<exe_dir>/Voxid.driver`
/// 3. `<exe_dir>/../Resources/Voxid.driver`
/// 4. `target/{driver-bundle,release,debug}/Voxid.driver` relative to `cwd` and `exe_path` ancestors.
#[must_use]
pub fn resolve_driver_bundle_path(ctx: &BundleSearchContext) -> DriverBundleResolution {
    let mut candidates = Vec::new();

    if let Some(env_path) = &ctx.env_override
        && !env_path.as_os_str().is_empty()
    {
        push_unique_candidate(&mut candidates, env_path.clone());
    }

    let canonical_exe = ctx
        .exe_path
        .as_ref()
        .map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()));

    if let Some(exe_path) = &canonical_exe
        && let Some(exe_dir) = exe_path.parent()
    {
        push_unique_candidate(&mut candidates, exe_dir.join(DRIVER_BUNDLE_NAME));
        if let Some(contents_dir) = exe_dir.parent() {
            push_unique_candidate(
                &mut candidates,
                contents_dir.join("Resources").join(DRIVER_BUNDLE_NAME),
            );
        }
    }

    let mut search_roots = Vec::new();
    if let Some(cwd) = &ctx.cwd {
        for ancestor in cwd.ancestors() {
            search_roots.push(ancestor);
        }
    }
    if let Some(exe_path) = &canonical_exe
        && let Some(exe_dir) = exe_path.parent()
    {
        for ancestor in exe_dir.ancestors() {
            if !search_roots.contains(&ancestor) {
                search_roots.push(ancestor);
            }
        }
    }

    for root in search_roots {
        for profile_dir in ["driver-bundle", "release", "debug"] {
            push_unique_candidate(
                &mut candidates,
                root.join("target")
                    .join(profile_dir)
                    .join(DRIVER_BUNDLE_NAME),
            );
        }
    }

    if candidates.is_empty() {
        candidates.push(PathBuf::from(DRIVER_BUNDLE_NAME));
    }

    for candidate in &candidates {
        if inspect_bundle(candidate).is_ok() {
            return DriverBundleResolution::Found(candidate.clone());
        }
    }

    DriverBundleResolution::NotFound {
        searched_paths: candidates,
    }
}

/// Inspects a `.driver` bundle directory and parses its `Contents/Info.plist`.
pub fn inspect_bundle(bundle_path: &Path) -> Result<DriverBundleInfo, DriverError> {
    let is_driver_name = bundle_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".driver"));
    if !bundle_path.is_dir() || !is_driver_name {
        return Err(DriverError::BundleNotFound(bundle_path.to_path_buf()));
    }

    let plist_path = bundle_path.join("Contents").join("Info.plist");
    let plist_xml = fs::read_to_string(&plist_path).map_err(|err| DriverError::InvalidBundle {
        path: bundle_path.to_path_buf(),
        reason: format!("cannot read {}: {err}", plist_path.display()),
    })?;

    let (info, executable) = parse_info_plist(bundle_path, &plist_xml)?;
    let exec_path = bundle_path.join("Contents").join("MacOS").join(&executable);
    if !exec_path.is_file() {
        return Err(DriverError::InvalidBundle {
            path: bundle_path.to_path_buf(),
            reason: format!("missing executable {}", exec_path.display()),
        });
    }

    Ok(info)
}

/// Inspects `hal_dir/Voxid.driver` without modifying any files.
#[must_use]
pub fn inspect_installed_bundle(hal_dir: &Path) -> DriverInstallState {
    let target = hal_dir.join(DRIVER_BUNDLE_NAME);
    if !target.exists() {
        return DriverInstallState::NotInstalled;
    }
    match inspect_bundle(&target) {
        Ok(info) => DriverInstallState::Installed(info),
        Err(_) => DriverInstallState::NotInstalled,
    }
}

/// Determines whether the current process has effective UID 0.
#[must_use]
pub fn current_privilege() -> Privilege {
    #[cfg(unix)]
    {
        if let Ok(output) = Command::new("/usr/bin/id").arg("-u").output()
            && output.status.success()
            && String::from_utf8_lossy(&output.stdout).trim() == "0"
        {
            return Privilege::Root;
        }
        Privilege::User
    }
    #[cfg(not(unix))]
    {
        Privilege::User
    }
}

/// Collects read-only driver status for the given HAL directory and permission providers.
#[must_use]
pub fn collect_status(
    platform: Platform,
    hal_dir: &Path,
    mic_provider: &dyn MicrophonePermissionProvider,
    sys_audio_provider: &dyn SystemAudioPermissionProvider,
    pipewire: Option<PipeWireStatus>,
) -> DriverStatus {
    let install = match platform {
        Platform::MacOs => inspect_installed_bundle(hal_dir),
        Platform::Linux | Platform::Windows | Platform::Other => DriverInstallState::NotApplicable,
    };
    let compatibility = compatibility_for(&install, SHM_PROTOCOL_VERSION);
    let microphone = match platform {
        Platform::MacOs => mic_provider.authorization_status(),
        Platform::Linux | Platform::Windows | Platform::Other => {
            MicrophonePermission::NotApplicable
        }
    };
    let system_audio = match platform {
        Platform::MacOs => sys_audio_provider.authorization_status(),
        Platform::Linux | Platform::Windows | Platform::Other => {
            SystemAudioPermission::NotApplicable
        }
    };
    DriverStatus {
        platform,
        install,
        engine_version: VERSION.to_string(),
        engine_protocol_version: SHM_PROTOCOL_VERSION,
        compatibility,
        microphone,
        system_audio,
        pipewire,
    }
}

#[cfg(target_os = "macos")]
pub(super) mod macos_tcc {
    use core::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};

    use super::{MicrophonePermission, SystemAudioPermission};

    static SYSTEM_AUDIO_REQUESTED: AtomicBool = AtomicBool::new(false);

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {
        static AVMediaTypeAudio: *const c_void;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *const c_void;
        fn sel_registerName(name: *const c_char) -> *const c_void;
        fn objc_msgSend();
    }

    #[link(name = "System")]
    unsafe extern "C" {
        static _NSConcreteStackBlock: *const c_void;
    }

    pub(in crate::driver) const BLOCK_HAS_COPY_DISPOSE: i32 = 1 << 25;

    #[repr(C)]
    pub(in crate::driver) struct BlockDescriptor {
        pub(in crate::driver) reserved: usize,
        pub(in crate::driver) size: usize,
        pub(in crate::driver) copy_helper:
            unsafe extern "C" fn(*mut AuthBlockLiteral, *const AuthBlockLiteral),
        pub(in crate::driver) dispose_helper: unsafe extern "C" fn(*mut AuthBlockLiteral),
    }

    #[repr(C)]
    pub(in crate::driver) struct AuthBlockLiteral {
        pub(in crate::driver) isa: *const c_void,
        pub(in crate::driver) flags: i32,
        pub(in crate::driver) reserved: i32,
        pub(in crate::driver) invoke: unsafe extern "C" fn(*mut AuthBlockLiteral, bool),
        pub(in crate::driver) descriptor: *const BlockDescriptor,
        pub(in crate::driver) tx_ptr: *const mpsc::SyncSender<bool>,
    }

    pub(in crate::driver) struct RawArcGuard<T>(pub(in crate::driver) *const T);

    impl<T> Drop for RawArcGuard<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Constructed from `Arc::into_raw`; dropped once on scope exit.
                unsafe { drop(Arc::from_raw(self.0)) };
            }
        }
    }

    pub(in crate::driver) unsafe extern "C" fn copy_helper(
        dst: *mut AuthBlockLiteral,
        src: *const AuthBlockLiteral,
    ) {
        if !dst.is_null() && !src.is_null() {
            // SAFETY: Caller (ObjC block runtime) provides valid `dst` and `src` block pointers.
            unsafe {
                let tx_ptr = (*src).tx_ptr;
                (*dst).tx_ptr = tx_ptr;
                if !tx_ptr.is_null() {
                    Arc::increment_strong_count(tx_ptr);
                }
            }
        }
    }

    pub(in crate::driver) unsafe extern "C" fn dispose_helper(block: *mut AuthBlockLiteral) {
        if !block.is_null() {
            // SAFETY: Caller invokes dispose once per copied block; clearing `tx_ptr` prevents reuse.
            unsafe {
                let tx_ptr = (*block).tx_ptr;
                if !tx_ptr.is_null() {
                    (*block).tx_ptr = core::ptr::null();
                    drop(Arc::from_raw(tx_ptr));
                }
            }
        }
    }

    pub(in crate::driver) static AUTH_BLOCK_DESCRIPTOR: BlockDescriptor = BlockDescriptor {
        reserved: 0,
        size: std::mem::size_of::<AuthBlockLiteral>(),
        copy_helper,
        dispose_helper,
    };

    unsafe extern "C" fn auth_block_invoke(block: *mut AuthBlockLiteral, granted: bool) {
        if !block.is_null() {
            let tx_ptr = unsafe { (*block).tx_ptr };
            if !tx_ptr.is_null() {
                let _ = unsafe { &*tx_ptr }.send(granted);
            }
        }
    }

    pub(super) fn microphone_authorization_status() -> MicrophonePermission {
        unsafe {
            let cls = objc_getClass(c"AVCaptureDevice".as_ptr());
            if cls.is_null() || AVMediaTypeAudio.is_null() {
                return MicrophonePermission::NotDetermined;
            }
            let sel = sel_registerName(c"authorizationStatusForMediaType:".as_ptr());
            let msg_send: unsafe extern "C" fn(
                *const c_void,
                *const c_void,
                *const c_void,
            ) -> isize = std::mem::transmute(objc_msgSend as *const c_void);
            match msg_send(cls, sel, AVMediaTypeAudio) {
                0 => MicrophonePermission::NotDetermined,
                1 => MicrophonePermission::Restricted,
                2 => MicrophonePermission::Denied,
                3 => MicrophonePermission::Authorized,
                _ => MicrophonePermission::NotDetermined,
            }
        }
    }

    pub(super) fn request_microphone_access() -> MicrophonePermission {
        let current = microphone_authorization_status();
        if current != MicrophonePermission::NotDetermined {
            return current;
        }
        unsafe {
            let cls = objc_getClass(c"AVCaptureDevice".as_ptr());
            if cls.is_null() || AVMediaTypeAudio.is_null() {
                return MicrophonePermission::NotDetermined;
            }
            let sel = sel_registerName(c"requestAccessForMediaType:completionHandler:".as_ptr());
            let (tx, rx) = mpsc::sync_channel::<bool>(1);
            let tx_raw = Arc::into_raw(Arc::new(tx));
            let _tx_guard = RawArcGuard(tx_raw);

            let mut block = AuthBlockLiteral {
                isa: &raw const _NSConcreteStackBlock as *const c_void,
                flags: BLOCK_HAS_COPY_DISPOSE,
                reserved: 0,
                invoke: auth_block_invoke,
                descriptor: &raw const AUTH_BLOCK_DESCRIPTOR,
                tx_ptr: tx_raw,
            };

            let msg_send: unsafe extern "C" fn(
                *const c_void,
                *const c_void,
                *const c_void,
                *mut AuthBlockLiteral,
            ) = std::mem::transmute(objc_msgSend as *const c_void);
            msg_send(cls, sel, AVMediaTypeAudio, &raw mut block);

            let _ = rx.recv();
        }
        microphone_authorization_status()
    }

    pub(super) fn system_audio_authorization_status() -> SystemAudioPermission {
        if unsafe { CGPreflightScreenCaptureAccess() } {
            SystemAudioPermission::Authorized
        } else if SYSTEM_AUDIO_REQUESTED.load(Ordering::Relaxed) {
            SystemAudioPermission::Denied
        } else {
            SystemAudioPermission::NotDetermined
        }
    }

    pub(super) fn request_system_audio_access() -> SystemAudioPermission {
        SYSTEM_AUDIO_REQUESTED.store(true, Ordering::Relaxed);
        if unsafe { CGRequestScreenCaptureAccess() } {
            SystemAudioPermission::Authorized
        } else {
            SystemAudioPermission::Denied
        }
    }
}

/// macOS microphone permission provider backed by `AVCaptureDevice` (read-only on `authorization_status`).
pub struct SystemMicrophonePermissionProvider;

impl MicrophonePermissionProvider for SystemMicrophonePermissionProvider {
    fn authorization_status(&self) -> MicrophonePermission {
        #[cfg(target_os = "macos")]
        {
            macos_tcc::microphone_authorization_status()
        }
        #[cfg(not(target_os = "macos"))]
        {
            MicrophonePermission::NotApplicable
        }
    }

    fn request_access(&mut self) -> MicrophonePermission {
        #[cfg(target_os = "macos")]
        {
            macos_tcc::request_microphone_access()
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.authorization_status()
        }
    }
}

/// macOS system audio recording permission provider backed by `CoreGraphics` (`CGPreflightScreenCaptureAccess`).
pub struct SystemAudioPermissionDetector;

impl SystemAudioPermissionProvider for SystemAudioPermissionDetector {
    fn authorization_status(&self) -> SystemAudioPermission {
        #[cfg(target_os = "macos")]
        {
            macos_tcc::system_audio_authorization_status()
        }
        #[cfg(not(target_os = "macos"))]
        {
            SystemAudioPermission::NotApplicable
        }
    }

    fn request_access(&mut self) -> SystemAudioPermission {
        #[cfg(target_os = "macos")]
        {
            macos_tcc::request_system_audio_access()
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.authorization_status()
        }
    }
}

/// Quotes a string safely for POSIX `sh` using single quotes.
#[must_use]
pub fn shell_single_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

/// Escapes backslashes, double quotes, and common whitespace escapes (`\n`, `\r`, `\t`)
/// for an AppleScript double-quoted string literal, stripping all other control characters.
#[must_use]
pub fn applescript_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn wrap_osascript_admin_shell(shell_cmd: &str) -> String {
    format!(
        "do shell script \"{}\" with administrator privileges",
        applescript_escape(shell_cmd)
    )
}

/// Builds the AppleScript `do shell script "..." with administrator privileges` expression
/// that invokes `voxid driver install --bundle <bundle_path>`.
#[must_use]
pub fn build_osascript_install_script(voxid_bin: &Path, bundle_path: &Path) -> String {
    let shell_cmd = format!(
        "{} driver install --bundle {}",
        shell_single_quote(&voxid_bin.to_string_lossy()),
        shell_single_quote(&bundle_path.to_string_lossy()),
    );
    wrap_osascript_admin_shell(&shell_cmd)
}

/// Builds the AppleScript `do shell script "..." with administrator privileges` expression
/// that invokes `voxid driver uninstall`.
#[must_use]
pub fn build_osascript_uninstall_script(voxid_bin: &Path) -> String {
    let shell_cmd = format!(
        "{} driver uninstall",
        shell_single_quote(&voxid_bin.to_string_lossy()),
    );
    wrap_osascript_admin_shell(&shell_cmd)
}

#[cfg(target_os = "macos")]
pub(super) fn find_dev_build_driver_script(ctx: &BundleSearchContext) -> Option<PathBuf> {
    let exe = ctx.exe_path.as_ref()?;
    let dir = exe.parent()?;
    for root in dir.ancestors() {
        let candidate = root.join("scripts/macos/build-driver-bundle.sh");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(target_os = "macos")]
pub(super) fn resolve_voxid_cli_bin_from(exe_path: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(exe) = exe_path {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("voxid");
            if sibling.is_file() {
                return Ok(sibling);
            }
        }
        if let Ok(canonical) = fs::canonicalize(exe)
            && let Some(dir) = canonical.parent()
        {
            let sibling = dir.join("voxid");
            if sibling.is_file() {
                return Ok(sibling);
            }
        }
    }
    Err("voxid CLI binary not found next to current executable".to_string())
}

#[cfg(target_os = "macos")]
fn resolve_voxid_cli_bin() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().ok();
    resolve_voxid_cli_bin_from(exe.as_deref())
}

/// Production GUI driver installer using macOS `osascript` administrator privileges dialog.
pub struct OsascriptDriverInstaller;

impl GuiDriverInstaller for OsascriptDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome {
        #[cfg(target_os = "macos")]
        {
            let ctx = BundleSearchContext::from_env();
            let bundle_path = match resolve_driver_bundle_path(&ctx) {
                DriverBundleResolution::Found(path) => path,
                DriverBundleResolution::NotFound { searched_paths } => {
                    if let Some(script) = find_dev_build_driver_script(&ctx) {
                        match Command::new("/bin/sh").arg(&script).output() {
                            Ok(out) if out.status.success() => {
                                match resolve_driver_bundle_path(&ctx) {
                                    DriverBundleResolution::Found(path) => path,
                                    DriverBundleResolution::NotFound { searched_paths } => {
                                        return GuiDriverInstallOutcome::BundleMissing {
                                            searched_paths,
                                        };
                                    }
                                }
                            }
                            Ok(out) => {
                                let stderr =
                                    String::from_utf8_lossy(&out.stderr).trim().to_string();
                                return GuiDriverInstallOutcome::Failed(format!(
                                    "failed to build Voxid.driver via {}: {stderr}",
                                    script.display()
                                ));
                            }
                            Err(err) => {
                                return GuiDriverInstallOutcome::Failed(format!(
                                    "failed to run {}: {err}",
                                    script.display()
                                ));
                            }
                        }
                    } else {
                        return GuiDriverInstallOutcome::BundleMissing { searched_paths };
                    }
                }
            };

            let voxid_bin = match resolve_voxid_cli_bin() {
                Ok(bin) => bin,
                Err(err) => return GuiDriverInstallOutcome::Failed(err),
            };
            let script = build_osascript_install_script(&voxid_bin, &bundle_path);
            match Command::new("/usr/bin/osascript")
                .args(["-e", &script])
                .output()
            {
                Ok(out) if out.status.success() => GuiDriverInstallOutcome::Installed(bundle_path),
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if stderr.contains("User canceled") || stderr.contains("-128") {
                        GuiDriverInstallOutcome::Cancelled
                    } else if stderr.is_empty() {
                        GuiDriverInstallOutcome::Failed(format!(
                            "osascript exited with {}",
                            out.status
                        ))
                    } else {
                        GuiDriverInstallOutcome::Failed(stderr)
                    }
                }
                Err(err) => {
                    GuiDriverInstallOutcome::Failed(format!("failed to launch osascript: {err}"))
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            GuiDriverInstallOutcome::Failed(
                "GUI driver installation is only supported on macOS".to_string(),
            )
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn spawn_install(&mut self) -> Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let outcome = OsascriptDriverInstaller.install_driver();
            let _ = tx.send(outcome);
        });
        Some(rx)
    }

    fn uninstall_driver(&mut self) -> GuiDriverUninstallOutcome {
        #[cfg(target_os = "macos")]
        {
            let voxid_bin = match resolve_voxid_cli_bin() {
                Ok(bin) => bin,
                Err(err) => return GuiDriverUninstallOutcome::Failed(err),
            };
            let script = build_osascript_uninstall_script(&voxid_bin);
            match Command::new("/usr/bin/osascript")
                .args(["-e", &script])
                .output()
            {
                Ok(out) if out.status.success() => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    if stdout.contains("Voxid.driver is not installed.") {
                        GuiDriverUninstallOutcome::NotInstalled
                    } else {
                        GuiDriverUninstallOutcome::Uninstalled
                    }
                }
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if stderr.contains("User canceled") || stderr.contains("-128") {
                        GuiDriverUninstallOutcome::Cancelled
                    } else if stderr.is_empty() {
                        GuiDriverUninstallOutcome::Failed(format!(
                            "osascript exited with {}",
                            out.status
                        ))
                    } else {
                        GuiDriverUninstallOutcome::Failed(stderr)
                    }
                }
                Err(err) => {
                    GuiDriverUninstallOutcome::Failed(format!("failed to launch osascript: {err}"))
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            GuiDriverUninstallOutcome::Failed(
                "GUI driver uninstallation is only supported on macOS".to_string(),
            )
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn spawn_uninstall(&mut self) -> Option<std::sync::mpsc::Receiver<GuiDriverUninstallOutcome>> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let outcome = OsascriptDriverInstaller.uninstall_driver();
            let _ = tx.send(outcome);
        });
        Some(rx)
    }
}

/// Production macOS System Settings opener using `/usr/bin/open`.
pub struct MacOsSystemSettingsOpener;

impl SystemSettingsOpener for MacOsSystemSettingsOpener {
    fn open_pane(&mut self, pane: SystemSettingsPane) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            let status = Command::new("/usr/bin/open")
                .arg(pane.url())
                .status()
                .map_err(|err| format!("failed to launch System Settings: {err}"))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("open System Settings exited with {status}"))
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = pane;
            Err("System Settings is only available on macOS".to_string())
        }
    }
}

/// Inspects PipeWire status on Linux; returns `None` on other platforms.
#[must_use]
pub fn inspect_pipewire_status() -> Option<PipeWireStatus> {
    #[cfg(target_os = "linux")]
    {
        match Command::new("pw-cli").arg("info").arg("0").output() {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                let version = text
                    .lines()
                    .find_map(|line| line.trim().strip_prefix("version:"))
                    .map(|v| v.trim().trim_matches('"').to_string())
                    .unwrap_or_else(|| "unknown".to_string());
                Some(PipeWireStatus::Connected {
                    server_version: version,
                })
            }
            Ok(out) => Some(PipeWireStatus::Unreachable {
                reason: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            }),
            Err(err) => Some(PipeWireStatus::Unreachable {
                reason: err.to_string(),
            }),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Real privileged executor used only when the user runs `voxid` with `sudo`.
pub struct RealPrivilegedOps;

impl PrivilegedOps for RealPrivilegedOps {
    fn apply(&mut self, step: &InstallStep) -> Result<(), DriverError> {
        let io_err = |err: std::io::Error| DriverError::Io {
            failed: step.clone(),
            message: err.to_string(),
        };
        match step {
            InstallStep::EnsureDir { path, mode } => {
                fs::create_dir_all(path).map_err(&io_err)?;
                set_mode(path, *mode).map_err(&io_err)
            }
            InstallStep::CopyTree { from, to } => {
                if to.exists() {
                    fs::remove_dir_all(to).map_err(&io_err)?;
                }
                copy_dir_recursive(from, to).map_err(&io_err)
            }
            InstallStep::NormalizeOwnershipAndModes { path } => {
                normalize_tree(path).map_err(&io_err)
            }
            InstallStep::Rename { from, to } => fs::rename(from, to).map_err(&io_err),
            InstallStep::RemoveTree { path } => {
                if path.exists() {
                    fs::remove_dir_all(path).map_err(&io_err)?;
                }
                Ok(())
            }
            InstallStep::RestartCoreAudio => {
                #[cfg(all(target_os = "macos", not(target_family = "wasm")))]
                let default_snapshot = crate::io_macos::capture_os_audio_defaults();

                let status = Command::new("/usr/bin/killall")
                    .arg("coreaudiod")
                    .status()
                    .map_err(&io_err)?;
                if status.success() {
                    #[cfg(all(target_os = "macos", not(target_family = "wasm")))]
                    {
                        let _ =
                            crate::io_macos::wait_and_restore_os_audio_defaults(&default_snapshot);
                    }
                    Ok(())
                } else {
                    Err(DriverError::Io {
                        failed: step.clone(),
                        message: format!("killall coreaudiod exited with {status}"),
                    })
                }
            }
        }
    }
}

fn copy_dir_recursive(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        if src.is_dir() {
            copy_dir_recursive(&src, &dst)?;
        } else {
            fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

fn normalize_tree(root: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let status = Command::new("/usr/sbin/chown")
            .args(["-R", "root:wheel"])
            .arg(root)
            .status()?;
        if !status.success() {
            return Err(std::io::Error::other(format!(
                "chown -R root:wheel exited with {status}"
            )));
        }
    }
    normalize_modes_recursive(root, false)
}

fn normalize_modes_recursive(dir: &Path, in_macos_bin: bool) -> std::io::Result<()> {
    set_mode(dir, 0o755)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            let is_macos = in_macos_bin
                || path.file_name().and_then(|n| n.to_str()) == Some("MacOS")
                    && dir.file_name().and_then(|n| n.to_str()) == Some("Contents");
            normalize_modes_recursive(&path, is_macos)?;
        } else {
            set_mode(&path, if in_macos_bin { 0o755 } else { 0o644 })?;
        }
    }
    Ok(())
}
