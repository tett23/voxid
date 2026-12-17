//! Host filesystem and OS inspection helpers for `voxid::driver` (non-wasm32 only).

use std::fs;
use std::path::Path;
use std::process::Command;

use super::{
    DRIVER_BUNDLE_NAME, DriverBundleInfo, DriverError, DriverInstallState, DriverStatus,
    InstallStep, MicrophonePermission, MicrophonePermissionProvider, PipeWireStatus, Platform,
    Privilege, PrivilegedOps, SHM_PROTOCOL_VERSION, SystemAudioPermission, compatibility_for,
    parse_info_plist,
};
use crate::VERSION;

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
        if let Ok(output) = Command::new("id").arg("-u").output()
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

/// Collects read-only driver status for the given HAL directory and permission provider.
#[must_use]
pub fn collect_status(
    platform: Platform,
    hal_dir: &Path,
    mic_provider: &dyn MicrophonePermissionProvider,
    pipewire: Option<PipeWireStatus>,
) -> DriverStatus {
    let install = match platform {
        Platform::MacOs => inspect_installed_bundle(hal_dir),
        Platform::Linux | Platform::Other => DriverInstallState::NotApplicable,
    };
    let compatibility = compatibility_for(&install, SHM_PROTOCOL_VERSION);
    let microphone = match platform {
        Platform::MacOs => mic_provider.authorization_status(),
        Platform::Linux | Platform::Other => MicrophonePermission::NotApplicable,
    };
    let system_audio = match platform {
        Platform::MacOs => SystemAudioPermission::NotDetermined,
        Platform::Linux | Platform::Other => SystemAudioPermission::NotApplicable,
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

/// Read-only macOS microphone permission provider that never prompts the user.
pub struct SystemMicrophonePermissionProvider;

impl MicrophonePermissionProvider for SystemMicrophonePermissionProvider {
    fn authorization_status(&self) -> MicrophonePermission {
        #[cfg(target_os = "macos")]
        {
            MicrophonePermission::NotDetermined
        }
        #[cfg(not(target_os = "macos"))]
        {
            MicrophonePermission::NotApplicable
        }
    }

    fn request_access(&mut self) -> MicrophonePermission {
        self.authorization_status()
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
                let status = Command::new("killall")
                    .arg("coreaudiod")
                    .status()
                    .map_err(&io_err)?;
                if status.success() {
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
        let status = Command::new("chown")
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
