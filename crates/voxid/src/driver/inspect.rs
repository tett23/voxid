//! Host filesystem and OS inspection helpers for `voxid::driver` (non-wasm32 only).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::{
    BundleMatch, CoreAudioLoad, DRIVER_BUNDLE_NAME, DriverBundleInfo, DriverError,
    DriverInstallState, DriverStatus, InstallStep, MicrophonePermission,
    MicrophonePermissionProvider, Platform, Privilege, PrivilegedOps, SHM_PROTOCOL_VERSION,
    SystemAudioPermission, compatibility_for, coreaudio_load, parse_info_plist,
};
pub use super::{
    BundleSearchContext, DriverBundleResolution, ElevationAction, ElevationLaunchOutcome,
    ElevationLaunchRequest, GuiDriverInstallOutcome, GuiDriverInstaller, GuiDriverUninstallOutcome,
    MockWindowsDriverProbe, PipeWireStatus, SystemAudioPermissionProvider, SystemSettingsOpener,
    SystemSettingsPane, WINDOWS_DRIVER_HELPER_NAME, WINDOWS_INSTALLER_MSI_NAME,
    Win32WindowsDriverProbe, WindowsDriverProbe, WindowsElevationLauncher,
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

    /// Builds a [`BundleSearchContext`] for Windows installer discovery
    /// (`VOXID_WINDOWS_INSTALLER`, `current_exe`, and `current_dir`).
    #[must_use]
    pub fn from_windows_env() -> Self {
        Self {
            env_override: std::env::var_os("VOXID_WINDOWS_INSTALLER")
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

/// Owner and group that an installed bundle must have (root ADR 0248).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundleOwner {
    pub uid: u32,
    pub gid: u32,
}

impl BundleOwner {
    /// `root:wheel`, as set by [`InstallStep::NormalizeOwnershipAndModes`].
    pub const ROOT_WHEEL: Self = Self { uid: 0, gid: 0 };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Dir,
    File,
}

/// Compares the installed bundle with `new_bundle` (root ADR 0248).
///
/// `read_cdhash` verifies the signature of a bundle and returns its CDHash. It is called
/// only when nothing but the main executable differs. Any failure yields `Different`.
#[must_use]
pub fn compare_bundles(
    installed_bundle: &Path,
    new_bundle: &Path,
    owner: BundleOwner,
    read_cdhash: &dyn Fn(&Path) -> io::Result<String>,
) -> BundleMatch {
    match bundles_are_same(installed_bundle, new_bundle, owner, read_cdhash) {
        Ok(true) => BundleMatch::Same,
        Ok(false) | Err(_) => BundleMatch::Different,
    }
}

fn bundles_are_same(
    installed_bundle: &Path,
    new_bundle: &Path,
    owner: BundleOwner,
    read_cdhash: &dyn Fn(&Path) -> io::Result<String>,
) -> io::Result<bool> {
    let entries = bundle_entries(installed_bundle)?;
    if entries != bundle_entries(new_bundle)?
        || !is_placed_as_installed(installed_bundle, &entries, owner)?
    {
        return Ok(false);
    }

    let mut differing = Vec::new();
    for (rel, kind) in &entries {
        if *kind == EntryKind::File
            && fs::read(installed_bundle.join(rel))? != fs::read(new_bundle.join(rel))?
        {
            differing.push(rel);
        }
    }
    match differing.as_slice() {
        [] => Ok(true),
        [rel] if **rel == main_executable(new_bundle)? => {
            Ok(read_cdhash(installed_bundle)? == read_cdhash(new_bundle)?)
        }
        _ => Ok(false),
    }
}

/// Lists the bundle itself (as an empty path) and everything below it.
/// Fails on anything other than a regular file or a directory, such as a symbolic link.
fn bundle_entries(bundle: &Path) -> io::Result<BTreeMap<PathBuf, EntryKind>> {
    fn visit(
        bundle: &Path,
        rel: PathBuf,
        entries: &mut BTreeMap<PathBuf, EntryKind>,
    ) -> io::Result<()> {
        let path = bundle.join(&rel);
        let file_type = fs::symlink_metadata(&path)?.file_type();
        if file_type.is_dir() {
            for child in fs::read_dir(&path)? {
                visit(bundle, rel.join(child?.file_name()), entries)?;
            }
            entries.insert(rel, EntryKind::Dir);
        } else if file_type.is_file() {
            entries.insert(rel, EntryKind::File);
        } else {
            return Err(io::Error::other(format!(
                "{} is neither a regular file nor a directory",
                path.display()
            )));
        }
        Ok(())
    }

    let mut entries = BTreeMap::new();
    visit(bundle, PathBuf::new(), &mut entries)?;
    Ok(entries)
}

/// Path of the file named by `CFBundleExecutable`, relative to the bundle.
fn main_executable(bundle: &Path) -> io::Result<PathBuf> {
    let plist_xml = fs::read_to_string(bundle.join("Contents").join("Info.plist"))?;
    let (_, executable) = parse_info_plist(bundle, &plist_xml).map_err(io::Error::other)?;
    Ok(Path::new("Contents").join("MacOS").join(executable))
}

#[cfg(unix)]
fn is_placed_as_installed(
    bundle: &Path,
    entries: &BTreeMap<PathBuf, EntryKind>,
    owner: BundleOwner,
) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    for (rel, kind) in entries {
        let meta = fs::symlink_metadata(bundle.join(rel))?;
        let mode = match kind {
            EntryKind::Dir => INSTALLED_DIR_MODE,
            EntryKind::File => installed_file_mode(rel),
        };
        if meta.uid() != owner.uid || meta.gid() != owner.gid || meta.mode() & 0o7777 != mode {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(not(unix))]
fn is_placed_as_installed(
    _bundle: &Path,
    _entries: &BTreeMap<PathBuf, EntryKind>,
    _owner: BundleOwner,
) -> io::Result<bool> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// Verifies the signature of `bundle` and returns its CDHash.
fn codesign_cdhash(bundle: &Path) -> io::Result<String> {
    let run = |args: &[&str]| -> io::Result<String> {
        let output = Command::new("/usr/bin/codesign")
            .args(args)
            .arg(bundle)
            .output()?;
        // `codesign` writes its report to standard error.
        let report = String::from_utf8_lossy(&output.stderr).into_owned();
        if output.status.success() {
            Ok(report)
        } else {
            Err(io::Error::other(report))
        }
    };
    run(&["--verify", "--strict"])?;
    run(&["-dvvv"])?
        .lines()
        .find_map(|line| line.strip_prefix("CDHash="))
        .filter(|hash| !hash.is_empty())
        .map(str::to_string)
        .ok_or_else(|| io::Error::other("codesign did not report a CDHash"))
}

/// Compares the installed driver with `new_bundle` using `root:wheel` and `codesign`.
#[must_use]
pub fn inspect_bundle_match(installed: &DriverInstallState, new_bundle: &Path) -> BundleMatch {
    match installed {
        DriverInstallState::Installed(info) => compare_bundles(
            &info.path,
            new_bundle,
            BundleOwner::ROOT_WHEEL,
            &codesign_cdhash,
        ),
        DriverInstallState::NotInstalled | DriverInstallState::NotApplicable => {
            BundleMatch::Different
        }
    }
}

/// Determines whether the running `coreaudiod` started after `hal_dir/Voxid.driver` was placed.
#[must_use]
pub fn inspect_coreaudio_load(hal_dir: &Path) -> CoreAudioLoad {
    coreaudio_load(
        process_start_times("coreaudiod").ok().as_deref(),
        latest_ctime(&hal_dir.join(DRIVER_BUNDLE_NAME)).ok(),
    )
}

/// Latest ctime of the bundle and everything below it, since the Unix epoch.
#[cfg(unix)]
pub(super) fn latest_ctime(bundle: &Path) -> io::Result<Duration> {
    use std::os::unix::fs::MetadataExt;
    bundle_entries(bundle)?
        .keys()
        .map(|rel| {
            let meta = fs::symlink_metadata(bundle.join(rel))?;
            let secs = u64::try_from(meta.ctime()).map_err(io::Error::other)?;
            let nanos = u32::try_from(meta.ctime_nsec()).map_err(io::Error::other)?;
            Ok(Duration::new(secs, nanos))
        })
        .try_fold(Duration::ZERO, |latest, ctime: io::Result<Duration>| {
            Ok(latest.max(ctime?))
        })
}

#[cfg(not(unix))]
fn latest_ctime(_bundle: &Path) -> io::Result<Duration> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// Start times of all processes named `name`, since the Unix epoch.
///
/// Reads `KERN_PROC_ALL`, which reports processes of other users without root.
#[cfg(target_os = "macos")]
pub(super) fn process_start_times(name: &str) -> io::Result<Vec<Duration>> {
    // Layout of `struct kinfo_proc` in <sys/sysctl.h> on 64-bit macOS. `libc` does not define it.
    const RECORD_SIZE: usize = 648;
    const START_SECS: usize = 0; // kp_proc.p_un.__p_starttime.tv_sec (i64)
    const START_MICROS: usize = 8; // kp_proc.p_un.__p_starttime.tv_usec (i32)
    const COMM: usize = 243; // kp_proc.p_comm
    const COMM_LEN: usize = 17;

    let table = read_process_table()?;
    let (records, rest) = table.as_chunks::<RECORD_SIZE>();
    if !rest.is_empty() {
        return Err(io::Error::other("unexpected size of struct kinfo_proc"));
    }
    records
        .iter()
        .filter(|record| {
            record[COMM..COMM + COMM_LEN]
                .split(|&byte| byte == 0)
                .next()
                .is_some_and(|comm| comm == name.as_bytes())
        })
        .map(|record| {
            let secs = i64::from_ne_bytes(field(record, START_SECS));
            let micros = i32::from_ne_bytes(field(record, START_MICROS));
            let secs = u64::try_from(secs).map_err(io::Error::other)?;
            let micros = u64::try_from(micros).map_err(io::Error::other)?;
            Ok(Duration::from_secs(secs) + Duration::from_micros(micros))
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn process_start_times(_name: &str) -> io::Result<Vec<Duration>> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(target_os = "macos")]
fn field<const N: usize>(record: &[u8], offset: usize) -> [u8; N] {
    std::array::from_fn(|i| record[offset + i])
}

#[cfg(target_os = "macos")]
fn read_process_table() -> io::Result<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL];
    let mut query = |buf: *mut libc::c_void, len: &mut usize| -> io::Result<()> {
        // SAFETY: `mib` holds 3 elements, and `buf` is null or points to `*len` writable bytes.
        let rc = unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf, len, std::ptr::null_mut(), 0) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };

    let mut size = 0;
    query(std::ptr::null_mut(), &mut size)?;
    // Leave room for processes that start between the two calls.
    let mut table = vec![0_u8; size * 2];
    let mut len = table.len();
    query(table.as_mut_ptr().cast(), &mut len)?;
    table.truncate(len);
    Ok(table)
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

/// Collects read-only driver status for the given HAL directory, permission providers,
/// and optional [`WindowsDriverProbe`] (ADR 0191).
#[must_use]
pub fn collect_status_with_windows_bridge(
    platform: Platform,
    hal_dir: &Path,
    mic_provider: &dyn MicrophonePermissionProvider,
    sys_audio_provider: &dyn SystemAudioPermissionProvider,
    pipewire: Option<PipeWireStatus>,
    windows_probe: Option<&dyn WindowsDriverProbe>,
) -> DriverStatus {
    let install = match platform {
        Platform::MacOs => inspect_installed_bundle(hal_dir),
        Platform::Windows => windows_probe
            .map(WindowsDriverProbe::probe_install_state)
            .unwrap_or(DriverInstallState::NotApplicable),
        Platform::Linux | Platform::Other => DriverInstallState::NotApplicable,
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

/// Collects read-only driver status for the given HAL directory and permission providers.
#[must_use]
pub fn collect_status(
    platform: Platform,
    hal_dir: &Path,
    mic_provider: &dyn MicrophonePermissionProvider,
    sys_audio_provider: &dyn SystemAudioPermissionProvider,
    pipewire: Option<PipeWireStatus>,
) -> DriverStatus {
    collect_status_with_windows_bridge(
        platform,
        hal_dir,
        mic_provider,
        sys_audio_provider,
        pipewire,
        None,
    )
}

/// Searches for a Windows installer package (`VoxidSetup.msi` preferred, then
/// `voxid-driver-helper.exe`) in priority order (ADR 0191).
#[must_use]
pub fn resolve_windows_installer_path(ctx: &BundleSearchContext) -> DriverBundleResolution {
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

    let names = [WINDOWS_INSTALLER_MSI_NAME, WINDOWS_DRIVER_HELPER_NAME];

    if let Some(exe_path) = &canonical_exe
        && let Some(exe_dir) = exe_path.parent()
    {
        for name in names {
            push_unique_candidate(&mut candidates, exe_dir.join(name));
        }
        if let Some(contents_dir) = exe_dir.parent() {
            for name in names {
                push_unique_candidate(&mut candidates, contents_dir.join("Resources").join(name));
            }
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
            for name in names {
                push_unique_candidate(
                    &mut candidates,
                    root.join("target").join(profile_dir).join(name),
                );
            }
        }
    }

    if candidates.is_empty() {
        for name in names {
            candidates.push(PathBuf::from(name));
        }
    }

    for candidate in &candidates {
        if candidate.is_file() {
            return DriverBundleResolution::Found(candidate.clone());
        }
    }

    DriverBundleResolution::NotFound {
        searched_paths: candidates,
    }
}

/// Quotes an argument following Win32 `CommandLineToArgvW` escaping rules while
/// rejecting NUL and newline control characters (ADR 0191).
pub fn quote_windows_arg(raw: &str) -> Result<String, String> {
    if raw.contains('\0') || raw.contains('\r') || raw.contains('\n') {
        return Err("Windows installer argument contains forbidden control character".to_string());
    }
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in raw.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                out.push(ch);
                backslashes = 0;
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    Ok(out)
}

fn windows_msiexec_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetSystemDirectoryW(lp_buffer: *mut u16, u_size: u32) -> u32;
        }
        let mut buf = vec![0u16; 260];
        // SAFETY: `buf` has room for 260 UTF-16 code units.
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len > 0 && len < buf.len() {
            let sys_dir = String::from_utf16_lossy(&buf[..len]);
            return PathBuf::from(sys_dir).join("msiexec.exe");
        }
        if len >= buf.len() {
            buf.resize(len + 1, 0);
            let len2 = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
            if len2 > 0 && len2 < buf.len() {
                let sys_dir = String::from_utf16_lossy(&buf[..len2]);
                return PathBuf::from(sys_dir).join("msiexec.exe");
            }
        }
    }
    PathBuf::from(r"C:\Windows\System32\msiexec.exe")
}

/// Builds a sanitized [`ElevationLaunchRequest`] for `VoxidSetup.msi` or
/// `voxid-driver-helper.exe` with `hide_window: true` (ADR 0191).
pub fn build_windows_elevation_request(
    action: ElevationAction,
    installer_path: &Path,
) -> Result<ElevationLaunchRequest, String> {
    let path_str = installer_path.to_string_lossy();
    let is_msi = installer_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("msi"));

    let (executable, arguments) = if is_msi {
        let quoted = quote_windows_arg(&path_str)?;
        let args = match action {
            ElevationAction::Install | ElevationAction::Update => {
                format!("/i {quoted} /passive /norestart")
            }
            ElevationAction::Uninstall => {
                format!("/i {quoted} REMOVE=DriverFeature /passive /norestart")
            }
            ElevationAction::UninstallProduct => {
                format!("/x {quoted} /passive /norestart")
            }
        };
        (windows_msiexec_path(), args)
    } else {
        if path_str.contains('\0') || path_str.contains('\r') || path_str.contains('\n') {
            return Err("Windows helper path contains forbidden control character".to_string());
        }
        let flag = match action {
            ElevationAction::Install => "--install",
            ElevationAction::Update => "--update",
            ElevationAction::Uninstall => "--uninstall",
            ElevationAction::UninstallProduct => "--uninstall-product",
        };
        (installer_path.to_path_buf(), flag.to_string())
    };

    Ok(ElevationLaunchRequest {
        action,
        executable,
        arguments,
        hide_window: true,
    })
}

/// Production Windows UAC elevation launcher backed by `ShellExecuteExW("runas")` with `SW_HIDE`.
pub struct Win32ShellExecuteLauncher;

impl WindowsElevationLauncher for Win32ShellExecuteLauncher {
    fn launch_elevated(&mut self, req: &ElevationLaunchRequest) -> ElevationLaunchOutcome {
        #[cfg(target_os = "windows")]
        {
            use core::ffi::c_void;

            const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
            const SW_HIDE: i32 = 0;
            const SW_SHOWNORMAL: i32 = 1;
            const ERROR_CANCELLED: u32 = 1223;
            const INFINITE: u32 = 0xFFFF_FFFF;

            #[repr(C)]
            struct ShellExecuteInfoW {
                cb_size: u32,
                f_mask: u32,
                hwnd: *mut c_void,
                lp_verb: *const u16,
                lp_file: *const u16,
                lp_parameters: *const u16,
                lp_directory: *const u16,
                n_show: i32,
                h_inst_app: *mut c_void,
                lp_id_list: *mut c_void,
                lp_class: *const u16,
                hkey_class: *mut c_void,
                dw_hot_key: u32,
                h_icon_or_monitor: *mut c_void,
                h_process: *mut c_void,
            }

            #[link(name = "shell32")]
            unsafe extern "system" {
                fn ShellExecuteExW(p_exec_info: *mut ShellExecuteInfoW) -> i32;
            }

            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetLastError() -> u32;
                fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
                fn GetExitCodeProcess(h_process: *mut c_void, lp_exit_code: *mut u32) -> i32;
                fn CloseHandle(h_object: *mut c_void) -> i32;
            }

            let verb: Vec<u16> = "runas".encode_utf16().chain(core::iter::once(0)).collect();
            let file: Vec<u16> = req
                .executable
                .to_string_lossy()
                .encode_utf16()
                .chain(core::iter::once(0))
                .collect();
            let params: Vec<u16> = req
                .arguments
                .encode_utf16()
                .chain(core::iter::once(0))
                .collect();

            let mut info = ShellExecuteInfoW {
                cb_size: core::mem::size_of::<ShellExecuteInfoW>() as u32,
                f_mask: SEE_MASK_NOCLOSEPROCESS,
                hwnd: core::ptr::null_mut(),
                lp_verb: verb.as_ptr(),
                lp_file: file.as_ptr(),
                lp_parameters: params.as_ptr(),
                lp_directory: core::ptr::null(),
                n_show: if req.hide_window {
                    SW_HIDE
                } else {
                    SW_SHOWNORMAL
                },
                h_inst_app: core::ptr::null_mut(),
                lp_id_list: core::ptr::null_mut(),
                lp_class: core::ptr::null(),
                hkey_class: core::ptr::null_mut(),
                dw_hot_key: 0,
                h_icon_or_monitor: core::ptr::null_mut(),
                h_process: core::ptr::null_mut(),
            };

            // SAFETY: All UTF-16 pointers remain live for the duration of `ShellExecuteExW`.
            let ok = unsafe { ShellExecuteExW(&mut info) };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                if code == ERROR_CANCELLED {
                    return ElevationLaunchOutcome::Cancelled;
                }
                return ElevationLaunchOutcome::Failed(format!(
                    "ShellExecuteExW(runas) failed with Win32 error {code}"
                ));
            }

            if !info.h_process.is_null() {
                unsafe {
                    let _ = WaitForSingleObject(info.h_process, INFINITE);
                    let mut exit_code: u32 = 0;
                    let got_code = GetExitCodeProcess(info.h_process, &mut exit_code);
                    let _ = CloseHandle(info.h_process);
                    if got_code != 0 && exit_code != 0 {
                        if exit_code == ERROR_CANCELLED || exit_code == 1602 {
                            return ElevationLaunchOutcome::Cancelled;
                        }
                        return ElevationLaunchOutcome::Failed(format!(
                            "Windows installer exited with code {exit_code}"
                        ));
                    }
                }
            }

            ElevationLaunchOutcome::Succeeded(req.executable.clone())
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = req;
            ElevationLaunchOutcome::Failed(
                "ShellExecuteExW elevation is only available on Windows".to_string(),
            )
        }
    }
}

/// Deterministic mock [`WindowsElevationLauncher`] for automated tests and CI.
#[derive(Debug, Default)]
pub struct MockWindowsElevationLauncher {
    pub requests: Vec<ElevationLaunchRequest>,
    pub next_outcome: Option<ElevationLaunchOutcome>,
}

impl WindowsElevationLauncher for MockWindowsElevationLauncher {
    fn launch_elevated(&mut self, req: &ElevationLaunchRequest) -> ElevationLaunchOutcome {
        self.requests.push(req.clone());
        self.next_outcome
            .clone()
            .unwrap_or_else(|| ElevationLaunchOutcome::Succeeded(req.executable.clone()))
    }
}

/// Terminal-free Windows GUI driver installer backed by [`WindowsElevationLauncher`].
pub struct WindowsDriverInstaller {
    launcher: Box<dyn WindowsElevationLauncher>,
    search_ctx: BundleSearchContext,
}

impl WindowsDriverInstaller {
    /// Constructs a [`WindowsDriverInstaller`] with an explicit launcher and search context.
    #[must_use]
    pub fn new(
        launcher: Box<dyn WindowsElevationLauncher>,
        search_ctx: BundleSearchContext,
    ) -> Self {
        Self {
            launcher,
            search_ctx,
        }
    }

    /// Constructs a production [`WindowsDriverInstaller`] using `ShellExecuteExW("runas")`.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            launcher: Box::new(Win32ShellExecuteLauncher),
            search_ctx: BundleSearchContext::from_windows_env(),
        }
    }

    /// Resolves the Windows installer and executes `action` through the configured launcher.
    pub fn execute_action(
        &mut self,
        action: ElevationAction,
    ) -> Result<ElevationLaunchOutcome, Vec<PathBuf>> {
        let installer_path = match resolve_windows_installer_path(&self.search_ctx) {
            DriverBundleResolution::Found(path) => path,
            DriverBundleResolution::NotFound { searched_paths } => return Err(searched_paths),
        };
        let req = match build_windows_elevation_request(action, &installer_path) {
            Ok(req) => req,
            Err(err) => return Ok(ElevationLaunchOutcome::Failed(err)),
        };
        let outcome = self.launcher.launch_elevated(&req);
        Ok(match outcome {
            ElevationLaunchOutcome::Succeeded(_) => {
                ElevationLaunchOutcome::Succeeded(installer_path)
            }
            other => other,
        })
    }
}

impl GuiDriverInstaller for WindowsDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome {
        match self.execute_action(ElevationAction::Install) {
            Err(searched_paths) => GuiDriverInstallOutcome::BundleMissing { searched_paths },
            Ok(ElevationLaunchOutcome::Succeeded(path)) => GuiDriverInstallOutcome::Installed(path),
            Ok(ElevationLaunchOutcome::Cancelled) => GuiDriverInstallOutcome::Cancelled,
            Ok(ElevationLaunchOutcome::Failed(err)) => GuiDriverInstallOutcome::Failed(err),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn spawn_install(&mut self) -> Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let outcome = WindowsDriverInstaller::from_env().install_driver();
            let _ = tx.send(outcome);
        });
        Some(rx)
    }

    fn uninstall_driver(&mut self) -> GuiDriverUninstallOutcome {
        match self.execute_action(ElevationAction::Uninstall) {
            Err(searched_paths) => GuiDriverUninstallOutcome::BundleMissing { searched_paths },
            Ok(ElevationLaunchOutcome::Succeeded(_)) => GuiDriverUninstallOutcome::Uninstalled,
            Ok(ElevationLaunchOutcome::Cancelled) => GuiDriverUninstallOutcome::Cancelled,
            Ok(ElevationLaunchOutcome::Failed(err)) => GuiDriverUninstallOutcome::Failed(err),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn spawn_uninstall(&mut self) -> Option<std::sync::mpsc::Receiver<GuiDriverUninstallOutcome>> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let outcome = WindowsDriverInstaller::from_env().uninstall_driver();
            let _ = tx.send(outcome);
        });
        Some(rx)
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
/// that invokes `voxid driver install --bundle <bundle_path> --force`.
///
/// `--force` keeps the GUI a way to repair the driver: it always reinstalls the driver and
/// restarts `coreaudiod` (root ADR 0248).
#[must_use]
pub fn build_osascript_install_script(voxid_bin: &Path, bundle_path: &Path) -> String {
    let shell_cmd = format!(
        "{} driver install --bundle {} --force",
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
    fn is_supported(&self) -> bool {
        cfg!(target_os = "macos")
    }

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
    normalize_modes_recursive(root, Path::new(""))
}

/// Mode of every directory in an installed bundle.
const INSTALLED_DIR_MODE: u32 = 0o755;

/// Mode of the file at `rel` (relative to the bundle) in an installed bundle:
/// `755` under a `Contents/MacOS` directory and `644` elsewhere.
fn installed_file_mode(rel: &Path) -> u32 {
    let parents: Vec<_> = rel.parent().into_iter().flat_map(Path::iter).collect();
    if parents.windows(2).any(|pair| pair == ["Contents", "MacOS"]) {
        0o755
    } else {
        0o644
    }
}

fn normalize_modes_recursive(root: &Path, rel_dir: &Path) -> std::io::Result<()> {
    let dir = root.join(rel_dir);
    set_mode(&dir, INSTALLED_DIR_MODE)?;
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        let rel = rel_dir.join(entry.file_name());
        if path.is_dir() {
            normalize_modes_recursive(root, &rel)?;
        } else {
            set_mode(&path, installed_file_mode(&rel))?;
        }
    }
    Ok(())
}
