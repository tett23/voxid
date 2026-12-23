use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::*;
use crate::backend::{
    CHANNELS, DeviceLifecycleState, SAMPLE_RATE_HZ, SHARED_RING_MAGIC, SharedRing, SharedRingHeader,
};
use crate::config::{AudioSettings, InputDevice, InputSoloMode, VoxidConfig};

fn sample_bundle(path: &str, version: &str, protocol_version: u32) -> DriverBundleInfo {
    DriverBundleInfo {
        path: PathBuf::from(path),
        bundle_id: DRIVER_BUNDLE_ID.to_string(),
        version: version.to_string(),
        protocol_version,
    }
}

#[derive(Default)]
struct MockOps {
    /// Virtual directory tree: relative path -> content tag.
    entries: BTreeMap<PathBuf, String>,
    applied: Vec<InstallStep>,
    fail_on_step_index: Option<usize>,
    restart_count: usize,
}

impl MockOps {
    fn with_installed(hal_dir: &Path, tag: &str) -> Self {
        let mut entries = BTreeMap::new();
        entries.insert(hal_dir.join(DRIVER_BUNDLE_NAME), tag.to_string());
        Self {
            entries,
            ..Self::default()
        }
    }

    fn apply_inner(&mut self, step: &InstallStep) -> Result<(), DriverError> {
        match step {
            InstallStep::EnsureDir { .. } => Ok(()),
            InstallStep::CopyTree { from, to } => {
                self.entries
                    .insert(to.clone(), format!("from:{}", from.display()));
                Ok(())
            }
            InstallStep::NormalizeOwnershipAndModes { .. } => Ok(()),
            InstallStep::Rename { from, to } => {
                let val = self.entries.remove(from).ok_or_else(|| DriverError::Io {
                    failed: step.clone(),
                    message: format!("missing source {}", from.display()),
                })?;
                self.entries.insert(to.clone(), val);
                Ok(())
            }
            InstallStep::RemoveTree { path } => {
                self.entries.remove(path);
                Ok(())
            }
            InstallStep::RestartCoreAudio => {
                self.restart_count += 1;
                Ok(())
            }
        }
    }
}

impl PrivilegedOps for MockOps {
    fn apply(&mut self, step: &InstallStep) -> Result<(), DriverError> {
        let idx = self.applied.len();
        self.applied.push(step.clone());
        if self.fail_on_step_index == Some(idx) {
            return Err(DriverError::Io {
                failed: step.clone(),
                message: "injected failure".to_string(),
            });
        }
        self.apply_inner(step)
    }
}

#[test]
fn adr0008_i1_user_privilege_never_calls_privileged_ops() {
    let hal_dir = Path::new("/tmp/hal-test");
    let bundle = sample_bundle("/tmp/build/Voxid.driver", "0.1.0", SHM_PROTOCOL_VERSION);
    let retry = "sudo /usr/local/bin/voxid driver install --bundle /tmp/build/Voxid.driver";

    let install_plan = plan_install(
        &bundle,
        hal_dir,
        &DriverInstallState::NotInstalled,
        InstallAction::Replace,
        true,
    );
    let mut ops = MockOps::default();
    let err = execute(&install_plan, Privilege::User, &mut ops, retry).unwrap_err();
    assert_eq!(ops.applied.len(), 0);
    assert_eq!(ops.restart_count, 0);
    assert_eq!(err.exit_code(), EXIT_NOPERM);
    match err {
        DriverError::PermissionRequired { command } => {
            assert!(command.contains("sudo"));
            assert!(command.contains("/usr/local/bin/voxid"));
            assert!(command.contains("/tmp/build/Voxid.driver"));
        }
        other => panic!("expected PermissionRequired, got {other:?}"),
    }

    let installed = DriverInstallState::Installed(bundle.clone());
    let uninstall_plan = plan_uninstall(hal_dir, &installed, true);
    let mut ops2 = MockOps::with_installed(hal_dir, "v1");
    let err2 = execute(
        &uninstall_plan,
        Privilege::User,
        &mut ops2,
        "sudo /usr/local/bin/voxid driver uninstall",
    )
    .unwrap_err();
    assert_eq!(ops2.applied.len(), 0);
    assert_eq!(err2.exit_code(), EXIT_NOPERM);
}

#[test]
fn adr0008_i2_protocol_mismatch_leaves_target_unchanged() {
    let bundle = sample_bundle("/tmp/build/Voxid.driver", "0.2.0", SHM_PROTOCOL_VERSION + 1);
    let err = validate_bundle_protocol(&bundle).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_PROTOCOL);
    assert_eq!(
        err,
        DriverError::ProtocolMismatch {
            bundle: SHM_PROTOCOL_VERSION + 1,
            engine: SHM_PROTOCOL_VERSION,
        }
    );

    let compat = compatibility_for(&DriverInstallState::Installed(bundle), SHM_PROTOCOL_VERSION);
    assert_eq!(
        compat,
        Compatibility::ProtocolMismatch {
            driver: SHM_PROTOCOL_VERSION + 1,
            engine: SHM_PROTOCOL_VERSION,
        }
    );
}

#[test]
fn adr0008_i3_i6_failure_at_each_step_restores_previous_state() {
    let hal_dir = Path::new("/tmp/hal-rollback");
    let bundle = sample_bundle("/tmp/build/Voxid.driver", "0.2.0", SHM_PROTOCOL_VERSION);

    // Case 1: fresh install failing at every step.
    let fresh_plan = plan_install(
        &bundle,
        hal_dir,
        &DriverInstallState::NotInstalled,
        InstallAction::Replace,
        true,
    );
    for fail_idx in 0..fresh_plan.steps.len() {
        let mut ops = MockOps {
            fail_on_step_index: Some(fail_idx),
            ..MockOps::default()
        };
        let err = execute(&fresh_plan, Privilege::Root, &mut ops, "sudo voxid").unwrap_err();
        assert_eq!(err.exit_code(), EXIT_IOERR);

        // If failure happened before RestartCoreAudio (last step), restart_count must be 0.
        if !matches!(fresh_plan.steps[fail_idx], InstallStep::RestartCoreAudio) {
            assert_eq!(ops.restart_count, 0, "step {fail_idx} restarted coreaudiod");
            assert!(
                !ops.entries.contains_key(&hal_dir.join(DRIVER_BUNDLE_NAME)),
                "step {fail_idx} left Voxid.driver behind"
            );
        }
        assert!(
            !ops.entries.contains_key(&hal_dir.join(STAGING_BUNDLE_NAME)),
            "step {fail_idx} left staging behind"
        );
        assert!(
            !ops.entries
                .contains_key(&hal_dir.join(PREVIOUS_BUNDLE_NAME)),
            "step {fail_idx} left previous behind"
        );
    }

    // Case 2: update over existing Voxid.driver failing at every step.
    let existing = sample_bundle(
        "/tmp/hal-rollback/Voxid.driver",
        "0.1.0",
        SHM_PROTOCOL_VERSION,
    );
    let update_plan = plan_install(
        &bundle,
        hal_dir,
        &DriverInstallState::Installed(existing),
        InstallAction::Replace,
        true,
    );
    for fail_idx in 0..update_plan.steps.len() {
        let mut ops = MockOps::with_installed(hal_dir, "old-v1");
        ops.fail_on_step_index = Some(fail_idx);
        let err = execute(&update_plan, Privilege::Root, &mut ops, "sudo voxid").unwrap_err();
        assert_eq!(err.exit_code(), EXIT_IOERR);

        if !matches!(update_plan.steps[fail_idx], InstallStep::RestartCoreAudio) {
            assert_eq!(
                ops.restart_count, 0,
                "update step {fail_idx} restarted coreaudiod"
            );
        }
        if fail_idx <= 4 {
            assert_eq!(
                ops.entries
                    .get(&hal_dir.join(DRIVER_BUNDLE_NAME))
                    .map(String::as_str),
                Some("old-v1"),
                "update step {fail_idx} did not restore previous bundle"
            );
        }
        assert!(
            !ops.entries.contains_key(&hal_dir.join(STAGING_BUNDLE_NAME)),
            "update step {fail_idx} left staging behind"
        );
        if fail_idx != 5 {
            assert!(
                !ops.entries
                    .contains_key(&hal_dir.join(PREVIOUS_BUNDLE_NAME)),
                "update step {fail_idx} left previous behind"
            );
        }
    }
}

#[test]
fn adr0008_i4_install_and_update_leave_single_bundle() {
    let hal_dir = Path::new("/tmp/hal-install");
    let b1 = sample_bundle("/tmp/build/v1/Voxid.driver", "0.1.0", SHM_PROTOCOL_VERSION);
    let b2 = sample_bundle("/tmp/build/v2/Voxid.driver", "0.2.0", SHM_PROTOCOL_VERSION);

    // Fresh install
    let mut ops = MockOps::default();
    let p1 = plan_install(
        &b1,
        hal_dir,
        &DriverInstallState::NotInstalled,
        InstallAction::Replace,
        true,
    );
    execute(&p1, Privilege::Root, &mut ops, "sudo voxid").unwrap();
    assert_eq!(ops.entries.len(), 1);
    assert_eq!(
        ops.entries
            .get(&hal_dir.join(DRIVER_BUNDLE_NAME))
            .map(String::as_str),
        Some("from:/tmp/build/v1/Voxid.driver")
    );
    assert_eq!(ops.restart_count, 1);

    // Update
    let p2 = plan_install(
        &b2,
        hal_dir,
        &DriverInstallState::Installed(b1),
        InstallAction::Replace,
        true,
    );
    execute(&p2, Privilege::Root, &mut ops, "sudo voxid").unwrap();
    assert_eq!(ops.entries.len(), 1);
    assert_eq!(
        ops.entries
            .get(&hal_dir.join(DRIVER_BUNDLE_NAME))
            .map(String::as_str),
        Some("from:/tmp/build/v2/Voxid.driver")
    );
    assert_eq!(ops.restart_count, 2);

    // Re-install same bundle
    let p3 = plan_install(
        &b2,
        hal_dir,
        &DriverInstallState::Installed(b2.clone()),
        InstallAction::Replace,
        true,
    );
    execute(&p3, Privilege::Root, &mut ops, "sudo voxid").unwrap();
    assert_eq!(ops.entries.len(), 1);
    assert_eq!(
        ops.entries
            .get(&hal_dir.join(DRIVER_BUNDLE_NAME))
            .map(String::as_str),
        Some("from:/tmp/build/v2/Voxid.driver")
    );
    assert_eq!(ops.restart_count, 3);
}

#[test]
fn adr0008_i6_no_restart_skips_coreaudio_restart() {
    let hal_dir = Path::new("/tmp/hal-norestart");
    let bundle = sample_bundle("/tmp/build/Voxid.driver", "0.1.0", SHM_PROTOCOL_VERSION);

    let install_plan = plan_install(
        &bundle,
        hal_dir,
        &DriverInstallState::NotInstalled,
        InstallAction::Replace,
        false,
    );
    assert!(!install_plan.steps.contains(&InstallStep::RestartCoreAudio));

    let mut ops = MockOps::default();
    execute(&install_plan, Privilege::Root, &mut ops, "sudo voxid").unwrap();
    assert_eq!(ops.restart_count, 0);

    let uninstall_plan = plan_uninstall(hal_dir, &DriverInstallState::Installed(bundle), false);
    assert!(
        !uninstall_plan
            .steps
            .contains(&InstallStep::RestartCoreAudio)
    );
    execute(&uninstall_plan, Privilege::Root, &mut ops, "sudo voxid").unwrap();
    assert_eq!(ops.restart_count, 0);
}

#[test]
fn adr0008_i7_uninstall_without_bundle_is_noop() {
    let hal_dir = Path::new("/tmp/hal-empty");
    let plan = plan_uninstall(hal_dir, &DriverInstallState::NotInstalled, true);
    assert!(plan.steps.is_empty());
}

#[test]
fn adr0008_i9_protocol_mismatch_on_attach_faults_device_with_silence() {
    let required = SharedRing::required_bytes(64);
    let mut aligned = vec![0u64; required.div_ceil(8)];
    // SAFETY: `aligned` is 8-byte aligned and has at least `required` bytes.
    let bytes =
        unsafe { std::slice::from_raw_parts_mut(aligned.as_mut_ptr().cast::<u8>(), required) };
    SharedRing::init_in_bytes(bytes, 64).unwrap();

    // Corrupt version to 0
    // SAFETY: `bytes` starts with aligned SharedRingHeader.
    unsafe {
        let hdr = &mut *bytes.as_mut_ptr().cast::<SharedRingHeader>();
        assert_eq!(hdr.magic, SHARED_RING_MAGIC);
        assert_eq!(hdr.sample_rate_hz, SAMPLE_RATE_HZ);
        assert_eq!(hdr.channels, CHANNELS);
        hdr.version = 0;
    }
    let mut out = [1.0_f32; 16];
    let state = attach_shared_ring_or_fault(bytes, 64, &mut out);
    assert_eq!(state, DeviceLifecycleState::Faulted);
    assert!(out.iter().all(|&s| s == 0.0_f32));

    // Set version to SHM_PROTOCOL_VERSION + 1
    unsafe {
        let hdr = &mut *bytes.as_mut_ptr().cast::<SharedRingHeader>();
        hdr.version = SHM_PROTOCOL_VERSION + 1;
    }
    let mut out2 = [0.5_f32; 16];
    let state2 = attach_shared_ring_or_fault(bytes, 64, &mut out2);
    assert_eq!(state2, DeviceLifecycleState::Faulted);
    assert!(out2.iter().all(|&s| s == 0.0_f32));
}

#[test]
fn adr0008_i10_denied_microphone_faults_only_physical_inputs() {
    let config = VoxidConfig {
        schema_version: 1,
        audio: AudioSettings::default(),
        active_snapshot: None,
        active_profile: None,
        monitor_device: None,
        inputs: vec![
            InputDevice {
                id: "mic-main".to_string(),
                name: "Main Mic".to_string(),
                enabled: true,
                source_kind: crate::config::InputSourceKind::Virtual,
                app_selector: None,
                driver_device: Some("BuiltInMicrophoneDevice".to_string()),
                audio_file: None,
                gain_db: 0.0,
                pan: 0.0,
                mute: false,
                solo: InputSoloMode::Off,
                phase_invert: false,
                delay_ms: 0.0,
                bypass: false,
                channel_mode: Default::default(),
                eq: Default::default(),
                mute_system_output: false,
            },
            InputDevice {
                id: "virtual-game".to_string(),
                name: "Game".to_string(),
                enabled: true,
                source_kind: crate::config::InputSourceKind::Virtual,
                app_selector: None,
                driver_device: None,
                audio_file: None,
                gain_db: 0.0,
                pan: 0.0,
                mute: false,
                solo: InputSoloMode::Off,
                phase_invert: false,
                delay_ms: 0.0,
                bypass: false,
                channel_mode: Default::default(),
                eq: Default::default(),
                mute_system_output: false,
            },
        ],
        outputs: vec![],
        groups: vec![],
        sends: vec![],
        graph: None,
        assets: Default::default(),
        howling_guard: Default::default(),
        window_bounds: None,
        recording: Default::default(),
        ducking: Vec::new(),
        master_eq: Default::default(),
        ..VoxidConfig::default()
    };

    for perm in [
        MicrophonePermission::Denied,
        MicrophonePermission::Restricted,
    ] {
        let states = evaluate_input_states(&config, perm);
        assert_eq!(
            states,
            vec![
                ("mic-main".to_string(), DeviceLifecycleState::Faulted),
                ("virtual-game".to_string(), DeviceLifecycleState::Enabled),
            ]
        );
    }

    let warning = format_microphone_denied_warning(&["mic-main"]).unwrap();
    assert_eq!(
        warning,
        "warning: microphone access is denied for this process.\nThese inputs are muted until access is granted: mic-main\nAllow access in System Settings > Privacy & Security > Microphone, then restart voxid."
    );
}

#[cfg(not(target_arch = "wasm32"))]
fn create_dummy_bundle(root: &Path, version: &str, protocol_version: u32, valid: bool) -> PathBuf {
    let bundle = root.join(DRIVER_BUNDLE_NAME);
    std::fs::create_dir_all(bundle.join("Contents").join("MacOS")).unwrap();
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{DRIVER_BUNDLE_ID}</string>
<key>CFBundleExecutable</key><string>Voxid</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
<key>VoxidShmProtocolVersion</key><integer>{protocol_version}</integer>
</dict></plist>"#
    );
    std::fs::write(bundle.join("Contents").join("Info.plist"), plist).unwrap();
    if valid {
        std::fs::write(bundle.join("Contents").join("MacOS").join("Voxid"), b"bin").unwrap();
    }
    bundle
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0014_i1_bundle_resolver_respects_priority_and_skips_invalid() {
    use super::inspect::{BundleSearchContext, DriverBundleResolution, resolve_driver_bundle_path};

    let base = std::env::temp_dir().join(format!("voxid-adr0014-i1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);

    let env_dir = base.join("env");
    let exe_dir = base.join("MyApp.app").join("Contents").join("MacOS");
    let res_dir = base.join("MyApp.app").join("Contents").join("Resources");
    let cwd_dir = base.join("repo");
    let target_release = cwd_dir.join("target").join("release");

    std::fs::create_dir_all(&exe_dir).unwrap();
    std::fs::create_dir_all(&res_dir).unwrap();
    std::fs::create_dir_all(&target_release).unwrap();

    let env_bundle = create_dummy_bundle(&env_dir, "0.1.0", SHM_PROTOCOL_VERSION, true);
    let _res_invalid = create_dummy_bundle(&res_dir, "0.1.0", SHM_PROTOCOL_VERSION, false);
    let release_bundle = create_dummy_bundle(&target_release, "0.1.0", SHM_PROTOCOL_VERSION, true);

    let exe_path = exe_dir.join("voxid-gui");

    // 1. env_override wins over target/release
    let ctx_env = BundleSearchContext {
        env_override: Some(env_bundle.clone()),
        exe_path: Some(exe_path.clone()),
        cwd: Some(cwd_dir.clone()),
    };
    assert_eq!(
        resolve_driver_bundle_path(&ctx_env),
        DriverBundleResolution::Found(env_bundle)
    );

    // 2. Invalid .app/Contents/Resources/Voxid.driver is skipped, falling back to target/release
    let ctx_fallback = BundleSearchContext {
        env_override: None,
        exe_path: Some(exe_path),
        cwd: Some(cwd_dir),
    };
    assert_eq!(
        resolve_driver_bundle_path(&ctx_fallback),
        DriverBundleResolution::Found(release_bundle)
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0014_i2_a1_bundle_resolver_reports_searched_paths_when_missing() {
    use super::inspect::{BundleSearchContext, DriverBundleResolution, resolve_driver_bundle_path};

    let base = std::env::temp_dir().join(format!("voxid-adr0014-i2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let exe_dir = base.join("bin");
    let cwd_dir = base.join("work");
    std::fs::create_dir_all(&exe_dir).unwrap();
    std::fs::create_dir_all(&cwd_dir).unwrap();

    let ctx = BundleSearchContext {
        env_override: Some(base.join("missing.driver")),
        exe_path: Some(exe_dir.join("voxid-gui")),
        cwd: Some(cwd_dir),
    };
    match resolve_driver_bundle_path(&ctx) {
        DriverBundleResolution::NotFound { searched_paths } => {
            assert!(!searched_paths.is_empty());
            assert!(searched_paths.contains(&base.join("missing.driver")));
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0014_i4_osascript_command_builder_escapes_special_characters() {
    use super::inspect::build_osascript_install_script;

    let bin = Path::new("/Applications/Voxid App/voxid");
    let bundle = Path::new("/tmp/it's a \"test\"\\dir/Voxid.driver");
    let script = build_osascript_install_script(bin, bundle);

    assert!(script.starts_with("do shell script \""));
    assert!(script.ends_with("\" with administrator privileges"));
    assert!(script.contains("'/Applications/Voxid App/voxid'"));
    // Single quote inside POSIX single-quoted string is escaped as '\'' and then backslash-escaped for AppleScript as '\\''
    assert!(script.contains("'\\\\''"));
    // Double quote and backslash are escaped for AppleScript literal
    assert!(script.contains("\\\"test\\\""));
    assert!(script.contains("\\\\dir"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0014_i6_status_collection_never_requests_permissions() {
    use super::inspect::collect_status;
    use std::cell::Cell;

    struct CountingMic {
        requests: Cell<usize>,
    }
    impl MicrophonePermissionProvider for CountingMic {
        fn authorization_status(&self) -> MicrophonePermission {
            MicrophonePermission::NotDetermined
        }
        fn request_access(&mut self) -> MicrophonePermission {
            self.requests.set(self.requests.get() + 1);
            MicrophonePermission::Authorized
        }
    }

    struct CountingSysAudio {
        requests: Cell<usize>,
    }
    impl SystemAudioPermissionProvider for CountingSysAudio {
        fn authorization_status(&self) -> SystemAudioPermission {
            SystemAudioPermission::NotDetermined
        }
        fn request_access(&mut self) -> SystemAudioPermission {
            self.requests.set(self.requests.get() + 1);
            SystemAudioPermission::Authorized
        }
    }

    let mic = CountingMic {
        requests: Cell::new(0),
    };
    let sys_audio = CountingSysAudio {
        requests: Cell::new(0),
    };
    let hal_dir = Path::new("/tmp/nonexistent-voxid-hal");
    let status = collect_status(Platform::MacOs, hal_dir, &mic, &sys_audio, None);

    assert_eq!(status.microphone, MicrophonePermission::NotDetermined);
    assert_eq!(status.system_audio, SystemAudioPermission::NotDetermined);
    assert_eq!(mic.requests.get(), 0);
    assert_eq!(sys_audio.requests.get(), 0);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0014_a3_no_osascript_or_sudo_in_automated_tests() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().unwrap().parent().unwrap();
    let sudo_call = ["Command::new(\"", "su", "do", "\")"].concat();
    let osa_call = ["Command::new(\"", "osa", "script", "\")"].concat();

    let test_files = [
        workspace_root.join("crates/voxid/src/driver/tests.rs"),
        workspace_root.join("crates/voxid-gui/tests/adr0014_gui_driver_actions.rs"),
    ];
    for path in test_files {
        let src = std::fs::read_to_string(&path).unwrap();
        assert!(
            !src.contains(&sudo_call),
            "forbidden sudo execution in {}",
            path.display()
        );
        assert!(
            !src.contains(&osa_call),
            "forbidden osascript execution in {}",
            path.display()
        );
    }
}

#[cfg(all(target_os = "macos", not(target_family = "wasm")))]
#[test]
fn adr0115_i3_restore_os_audio_defaults_restores_surviving_input_output_and_system_output_uids() {
    use std::collections::HashMap;

    use crate::io_macos::{
        K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE,
        K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
        K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE, OsAudioDefaultDeviceSnapshot,
        OsAudioDefaultRestoreOutcome, wait_and_restore_os_audio_defaults_with,
    };

    let snapshot = OsAudioDefaultDeviceSnapshot {
        input_uid: Some("usb-mic-uid-A".to_string()),
        output_uid: Some("usb-dac-uid-B".to_string()),
        system_output_uid: Some("usb-sys-uid-C".to_string()),
    };

    let devices: HashMap<&str, u32> = HashMap::from([
        ("usb-mic-uid-A", 101),
        ("usb-dac-uid-B", 202),
        ("usb-sys-uid-C", 303),
    ]);

    let sleep_count = std::cell::Cell::new(0usize);
    let mut applied: Vec<(u32, u32)> = Vec::new();

    let outcome = wait_and_restore_os_audio_defaults_with(
        &snapshot,
        50,
        |uid| {
            // Simulate coreaudiod taking 2 poll intervals before re-enumerating devices.
            if sleep_count.get() < 2 {
                None
            } else {
                devices.get(uid).copied()
            }
        },
        |selector, id| {
            applied.push((selector, id));
            true
        },
        || {
            sleep_count.set(sleep_count.get() + 1);
        },
    );

    assert_eq!(sleep_count.get(), 2);
    assert_eq!(
        outcome,
        OsAudioDefaultRestoreOutcome {
            input_restored: true,
            output_restored: true,
            system_output_restored: true,
        }
    );
    assert_eq!(
        applied,
        vec![
            (K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE, 101),
            (K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE, 202),
            (K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE, 303),
        ]
    );
}

#[cfg(all(target_os = "macos", not(target_family = "wasm")))]
#[test]
fn adr0115_i4_a4_restore_os_audio_defaults_skips_disappeared_uid_without_error() {
    use std::collections::HashMap;

    use crate::io_macos::{
        K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE, OsAudioDefaultDeviceSnapshot,
        OsAudioDefaultRestoreOutcome, restore_os_audio_defaults,
    };

    let snapshot = OsAudioDefaultDeviceSnapshot {
        input_uid: Some("voxid-virtual-mic-A".to_string()),
        output_uid: Some("usb-dac-uid-B".to_string()),
        system_output_uid: None,
    };

    // Input UID "voxid-virtual-mic-A" disappeared; only output UID "usb-dac-uid-B" remains.
    let devices: HashMap<&str, u32> = HashMap::from([("usb-dac-uid-B", 202)]);
    let mut applied: Vec<(u32, u32)> = Vec::new();

    let outcome = restore_os_audio_defaults(
        &snapshot,
        |uid| devices.get(uid).copied(),
        |selector, id| {
            applied.push((selector, id));
            true
        },
    );

    assert_eq!(
        outcome,
        OsAudioDefaultRestoreOutcome {
            input_restored: false,
            output_restored: true,
            system_output_restored: false,
        }
    );
    assert_eq!(
        applied,
        vec![(K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE, 202)]
    );
}

#[cfg(unix)]
struct TestTempDir(PathBuf);

#[cfg(unix)]
impl TestTempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("voxid_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(unix)]
impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn adr0157_i1_dev_build_script_ignores_untrusted_cwd_ancestors() {
    use super::inspect::{BundleSearchContext, find_dev_build_driver_script};

    let tmp = TestTempDir::new("adr0157_i1");
    let untrusted_cwd = tmp.path().join("untrusted_repo/sub");
    std::fs::create_dir_all(&untrusted_cwd).expect("create untrusted cwd");
    let fake_script_dir = tmp.path().join("untrusted_repo/scripts/macos");
    std::fs::create_dir_all(&fake_script_dir).expect("create fake script dir");
    std::fs::write(
        fake_script_dir.join("build-driver-bundle.sh"),
        "#!/bin/sh\n",
    )
    .expect("write fake script");

    // 1. exe_path is None: must NOT fall back to cwd ancestors.
    let ctx_no_exe = BundleSearchContext {
        exe_path: None,
        cwd: Some(untrusted_cwd.clone()),
        env_override: None,
    };
    assert_eq!(find_dev_build_driver_script(&ctx_no_exe), None);

    // 2. exe_path is in a separate directory without script: must NOT return cwd script.
    let other_exe = tmp.path().join("bin/voxid-gui");
    std::fs::create_dir_all(other_exe.parent().unwrap()).expect("create bin dir");
    let ctx_other_exe = BundleSearchContext {
        exe_path: Some(other_exe),
        cwd: Some(untrusted_cwd),
        env_override: None,
    };
    assert_eq!(find_dev_build_driver_script(&ctx_other_exe), None);

    // 3. exe_path has script in ancestor: returns the exe_path ancestor script.
    let trusted_repo = tmp.path().join("trusted_repo");
    let trusted_script_dir = trusted_repo.join("scripts/macos");
    std::fs::create_dir_all(&trusted_script_dir).expect("create trusted script dir");
    let trusted_script = trusted_script_dir.join("build-driver-bundle.sh");
    std::fs::write(&trusted_script, "#!/bin/sh\n").expect("write trusted script");
    let trusted_exe = trusted_repo.join("target/debug/voxid-gui");
    let ctx_trusted = BundleSearchContext {
        exe_path: Some(trusted_exe),
        cwd: None,
        env_override: None,
    };
    assert_eq!(
        find_dev_build_driver_script(&ctx_trusted),
        Some(trusted_script)
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0157_i2_applescript_escape_sanitizes_control_characters() {
    use super::inspect::applescript_escape;

    let escaped = applescript_escape("a\nb\rc\td\0\x1b\x7f\"\\");
    assert_eq!(escaped, "a\\nb\\rc\\td\\\"\\\\");
    assert!(
        !escaped.chars().any(char::is_control),
        "escaped output must not contain control characters: {escaped:?}"
    );
}

#[test]
fn adr0157_a1_driver_inspect_uses_absolute_command_paths() {
    let src = include_str!("inspect.rs");
    for forbidden in [
        "Command::new(\"id\")",
        "Command::new(\"sh\")",
        "Command::new(\"osascript\")",
        "Command::new(\"open\")",
        "Command::new(\"killall\")",
        "Command::new(\"chown\")",
        "Command::new(\"codesign\")",
        "PathBuf::from(\"voxid\")",
    ] {
        assert!(
            !src.contains(forbidden),
            "driver/inspect.rs must not contain {forbidden}"
        );
    }

    #[cfg(target_os = "macos")]
    {
        use super::inspect::resolve_voxid_cli_bin_from;
        let tmp = TestTempDir::new("adr0157_a1");
        let exe_without_sibling = tmp.path().join("voxid-gui");
        assert!(resolve_voxid_cli_bin_from(Some(&exe_without_sibling)).is_err());
        assert!(resolve_voxid_cli_bin_from(None).is_err());

        let sibling_voxid = tmp.path().join("voxid");
        std::fs::write(&sibling_voxid, b"").expect("create sibling voxid");
        assert_eq!(
            resolve_voxid_cli_bin_from(Some(&exe_without_sibling)).unwrap(),
            sibling_voxid
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn adr0186_i4_a2_tcc_block_copy_dispose_balances_arc_refcount() {
    use std::sync::{Arc, mpsc};

    use super::inspect::macos_tcc::{
        AUTH_BLOCK_DESCRIPTOR, AuthBlockLiteral, BLOCK_HAS_COPY_DISPOSE, RawArcGuard, copy_helper,
        dispose_helper,
    };

    unsafe extern "C" fn noop_invoke(_block: *mut AuthBlockLiteral, _granted: bool) {}

    // Path 1: block is copied once and later disposed; both copy and stack guard release.
    let (tx1, _rx1) = mpsc::sync_channel::<bool>(1);
    let arc1 = Arc::new(tx1);
    let weak1 = Arc::downgrade(&arc1);
    let raw1 = Arc::into_raw(arc1);
    let guard1 = RawArcGuard(raw1);
    let src_block = AuthBlockLiteral {
        isa: core::ptr::null(),
        flags: BLOCK_HAS_COPY_DISPOSE,
        reserved: 0,
        invoke: noop_invoke,
        descriptor: &raw const AUTH_BLOCK_DESCRIPTOR,
        tx_ptr: raw1,
    };
    let mut dst_block = AuthBlockLiteral {
        isa: core::ptr::null(),
        flags: BLOCK_HAS_COPY_DISPOSE,
        reserved: 0,
        invoke: noop_invoke,
        descriptor: &raw const AUTH_BLOCK_DESCRIPTOR,
        tx_ptr: core::ptr::null(),
    };
    assert_eq!(
        AUTH_BLOCK_DESCRIPTOR.size,
        core::mem::size_of::<AuthBlockLiteral>()
    );
    unsafe { copy_helper(&raw mut dst_block, &raw const src_block) };
    assert_eq!(dst_block.tx_ptr, raw1);
    assert_eq!(weak1.strong_count(), 2);

    unsafe { dispose_helper(&raw mut dst_block) };
    assert!(dst_block.tx_ptr.is_null());
    assert_eq!(weak1.strong_count(), 1);
    // Repeated dispose on cleared block must be a no-op.
    unsafe { dispose_helper(&raw mut dst_block) };
    assert_eq!(weak1.strong_count(), 1);

    drop(guard1);
    assert!(weak1.upgrade().is_none());

    // Path 2: block is never copied; only the stack RAII guard releases the single strong ref.
    let (tx2, _rx2) = mpsc::sync_channel::<bool>(1);
    let arc2 = Arc::new(tx2);
    let weak2 = Arc::downgrade(&arc2);
    let raw2 = Arc::into_raw(arc2);
    let guard2 = RawArcGuard(raw2);
    assert_eq!(weak2.strong_count(), 1);
    drop(guard2);
    assert!(weak2.upgrade().is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn adr0189_i1_app_bundle_paths_resolve_from_arbitrary_location_and_symlink() {
    use super::inspect::resolve_driver_bundle_path;

    let tmp = TestTempDir::new("adr0189_i1");
    let app_root = tmp.path().join("My 'Voxid' App").join("Voxid.app");
    let macos_dir = app_root.join("Contents").join("MacOS");
    let resources_dir = app_root.join("Contents").join("Resources");
    std::fs::create_dir_all(&macos_dir).expect("create MacOS dir");
    let bundle_dir = create_dummy_bundle(&resources_dir, "0.1.0", SHM_PROTOCOL_VERSION, true);

    let gui_bin = macos_dir.join("voxid-gui");
    let cli_bin = macos_dir.join("voxid");
    std::fs::write(&gui_bin, b"").expect("create gui bin");
    std::fs::write(&cli_bin, b"").expect("create cli bin");

    let canonical_bundle = std::fs::canonicalize(&bundle_dir).expect("canonicalize bundle");
    let canonical_cli = std::fs::canonicalize(&cli_bin).expect("canonicalize cli");

    let direct_ctx = BundleSearchContext {
        env_override: None,
        exe_path: Some(gui_bin.clone()),
        cwd: Some(tmp.path().join("unrelated-cwd")),
    };
    assert_eq!(
        resolve_driver_bundle_path(&direct_ctx),
        DriverBundleResolution::Found(canonical_bundle.clone())
    );

    #[cfg(unix)]
    {
        let link_dir = tmp.path().join("symlink launcher");
        std::fs::create_dir_all(&link_dir).expect("create link dir");
        let gui_link = link_dir.join("voxid-gui-link");
        std::os::unix::fs::symlink(&gui_bin, &gui_link).expect("create symlink to voxid-gui");

        let symlink_ctx = BundleSearchContext {
            env_override: None,
            exe_path: Some(gui_link.clone()),
            cwd: Some(tmp.path().join("another-cwd")),
        };
        assert_eq!(
            resolve_driver_bundle_path(&symlink_ctx),
            DriverBundleResolution::Found(canonical_bundle)
        );

        #[cfg(target_os = "macos")]
        {
            use super::inspect::resolve_voxid_cli_bin_from;
            assert_eq!(resolve_voxid_cli_bin_from(Some(&gui_bin)).unwrap(), cli_bin);
            assert_eq!(
                resolve_voxid_cli_bin_from(Some(&gui_link)).unwrap(),
                canonical_cli
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        use super::inspect::resolve_voxid_cli_bin_from;
        let missing_dir = tmp.path().join("My 'Voxid' Missing").join("Contents/MacOS");
        std::fs::create_dir_all(&missing_dir).expect("create missing dir");
        let lonely_gui = missing_dir.join("voxid-gui");
        std::fs::write(&lonely_gui, b"").expect("create lonely gui");
        assert!(resolve_voxid_cli_bin_from(Some(&lonely_gui)).is_err());
    }
    let _ = canonical_cli;
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0189_i2_osascript_uninstall_script_escapes_special_characters() {
    use super::inspect::build_osascript_uninstall_script;

    let voxid_bin = Path::new("/Applications/My \"Voxid\" 'App'\\\n\r\t\0/Contents/MacOS/voxid");
    let script = build_osascript_uninstall_script(voxid_bin);
    assert!(script.starts_with("do shell script \""));
    assert!(script.ends_with("\" with administrator privileges"));
    assert!(script.contains("driver uninstall"));
    assert!(
        !script.chars().any(char::is_control),
        "script must not contain raw control chars: {script:?}"
    );
    assert!(script.contains("\\\""));
    assert!(script.contains("\\\\"));
    assert!(script.contains("'\\\\''"));
    assert!(script.contains("\\n"));
    assert!(script.contains("\\r"));
    assert!(script.contains("\\t"));
}

#[test]
fn adr0190_i5_a3_degraded_fallback_and_preflight_contain_no_sudo() {
    let empty_cfg = VoxidConfig::default();
    let status_unreachable = DriverStatus {
        platform: Platform::Linux,
        install: DriverInstallState::NotApplicable,
        engine_version: crate::VERSION.to_string(),
        engine_protocol_version: SHM_PROTOCOL_VERSION,
        compatibility: Compatibility::NotApplicable,
        microphone: MicrophonePermission::NotApplicable,
        system_audio: SystemAudioPermission::NotApplicable,
        pipewire: Some(PipeWireStatus::Unreachable {
            reason: "no pipewire socket".to_string(),
        }),
    };
    let report = evaluate_preflight(&status_unreachable, &empty_cfg);
    assert_eq!(
        report.warnings,
        vec![PreflightWarning::PipeWireUnavailable {
            reason: "no pipewire socket".to_string(),
        }]
    );
    let cli_msg = format_preflight_warning_for(Platform::Linux, &report.warnings[0]);
    let gui_msg = format_preflight_warning_for_gui(Platform::Linux, &report.warnings[0]);
    assert!(cli_msg.contains("PipeWire audio session is unavailable (no pipewire socket)"));
    assert!(gui_msg.contains("PipeWire audio session is unavailable (no pipewire socket)"));
    assert!(gui_msg.contains("Refresh"));
    for msg in [&cli_msg, &gui_msg] {
        assert!(!msg.contains("sudo"));
        assert!(!msg.contains("pkexec"));
        assert!(!msg.contains("Voxid.driver"));
    }

    // Connected PipeWire on Linux produces no PipeWireUnavailable warning.
    let status_connected = DriverStatus {
        pipewire: Some(PipeWireStatus::Connected {
            server_version: "1.0.5".to_string(),
        }),
        ..status_unreachable.clone()
    };
    assert!(
        evaluate_preflight(&status_connected, &empty_cfg)
            .warnings
            .is_empty()
    );

    // Unreachable PipeWire status on macOS must not emit PipeWireUnavailable.
    let status_macos = DriverStatus {
        platform: Platform::MacOs,
        ..status_unreachable
    };
    assert!(
        !evaluate_preflight(&status_macos, &empty_cfg)
            .warnings
            .iter()
            .any(|w| matches!(w, PreflightWarning::PipeWireUnavailable { .. }))
    );
}

#[test]
fn adr0189_i3_a2_preflight_warnings_contain_no_sudo_and_point_to_gui() {
    let warnings = [
        PreflightWarning::DriverNotInstalled,
        PreflightWarning::DriverProtocolMismatch {
            driver: 2,
            engine: SHM_PROTOCOL_VERSION,
        },
        PreflightWarning::MicrophonePermissionNotAuthorized(MicrophonePermission::NotDetermined),
        PreflightWarning::MicrophonePermissionNotAuthorized(MicrophonePermission::Denied),
        PreflightWarning::SystemAudioPermissionNotAuthorized(SystemAudioPermission::NotDetermined),
        PreflightWarning::SystemAudioPermissionNotAuthorized(SystemAudioPermission::Denied),
    ];
    let platforms = [
        Platform::MacOs,
        Platform::Linux,
        Platform::Windows,
        Platform::Other,
    ];

    for platform in platforms {
        for warning in &warnings {
            let cli_msg = format_preflight_warning_for(platform, warning);
            let gui_msg = format_preflight_warning_for_gui(platform, warning);
            assert!(
                cli_msg.starts_with("voxid: warning:"),
                "CLI warning missing prefix for {platform:?}/{warning:?}: {cli_msg}"
            );
            assert!(
                !gui_msg.starts_with("voxid: warning:"),
                "GUI warning must omit CLI prefix for {platform:?}/{warning:?}: {gui_msg}"
            );
            for msg in [&cli_msg, &gui_msg] {
                assert!(
                    !msg.contains("sudo"),
                    "warning must not contain sudo for {platform:?}/{warning:?}: {msg}"
                );
                if matches!(platform, Platform::Windows | Platform::Linux) {
                    assert!(
                        !msg.contains("Voxid.driver"),
                        "non-macOS warning must not mention Voxid.driver for {platform:?}/{warning:?}: {msg}"
                    );
                }
            }
            if platform == Platform::MacOs {
                match warning {
                    PreflightWarning::DriverNotInstalled => {
                        assert!(cli_msg.contains("Install Driver"));
                        assert!(cli_msg.contains("Settings -> Driver"));
                        assert!(gui_msg.contains("Install Driver"));
                        assert!(gui_msg.contains("Settings -> Driver"));
                    }
                    PreflightWarning::DriverProtocolMismatch { .. } => {
                        assert!(cli_msg.contains("Update Driver"));
                        assert!(cli_msg.contains("Settings -> Driver"));
                        assert!(gui_msg.contains("Update Driver"));
                        assert!(gui_msg.contains("Settings -> Driver"));
                    }
                    _ => {}
                }
            }
        }
    }

    // Default wrapper must match Platform::current().
    for warning in &warnings {
        assert_eq!(
            format_preflight_warning(warning),
            format_preflight_warning_for(Platform::current(), warning)
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0189_a2_no_sudo_guidance_in_gui_sources() {
    fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read dir") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let gui_src = manifest_dir
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("crates/voxid-gui/src");
    let mut files = Vec::new();
    collect_rs_files(&gui_src, &mut files);
    assert!(
        !files.is_empty(),
        "expected rust files under {}",
        gui_src.display()
    );

    let sudo_voxid = ["su", "do voxid"].concat();
    let sudo_space = ["su", "do "].concat();

    for file in files {
        let content = std::fs::read_to_string(&file).expect("read gui source");
        let non_test = content.split("#[cfg(test)]").next().unwrap_or(&content);
        assert!(
            !non_test.contains(&sudo_voxid),
            "forbidden '{sudo_voxid}' in {}",
            file.display()
        );
        assert!(
            !non_test.contains(&sudo_space),
            "forbidden '{sudo_space}' in {}",
            file.display()
        );
    }
}

const ALL_LOADS: [CoreAudioLoad; 3] = [
    CoreAudioLoad::StartedAfterInstall,
    CoreAudioLoad::StartedBeforeOrUnknown,
    CoreAudioLoad::NotRunning,
];

/// Plans and executes an installation over an existing bundle, recording the applied steps.
fn adr0248_apply(
    matched: BundleMatch,
    load: CoreAudioLoad,
    force: bool,
    restart: bool,
) -> Vec<InstallStep> {
    let hal_dir = Path::new("/tmp/hal-0248");
    let bundle = sample_bundle("/tmp/build/Voxid.driver", "0.1.0", SHM_PROTOCOL_VERSION);
    let installed = DriverInstallState::Installed(sample_bundle(
        "/tmp/hal-0248/Voxid.driver",
        "0.1.0",
        SHM_PROTOCOL_VERSION,
    ));
    let action = decide_install_action(matched, load, force);
    let plan = plan_install(&bundle, hal_dir, &installed, action, restart);
    let mut ops = MockOps::with_installed(hal_dir, "old");
    execute(&plan, Privilege::Root, &mut ops, "sudo voxid").unwrap();
    assert_eq!(ops.applied, plan.steps);
    ops.applied
}

#[test]
fn adr0248_i1_same_and_loaded_driver_changes_nothing() {
    for load in [
        CoreAudioLoad::StartedAfterInstall,
        CoreAudioLoad::NotRunning,
    ] {
        assert_eq!(
            decide_install_action(BundleMatch::Same, load, false),
            InstallAction::Nothing
        );
        for restart in [true, false] {
            assert_eq!(
                adr0248_apply(BundleMatch::Same, load, false, restart),
                Vec::new(),
                "{load:?}, restart={restart}"
            );
        }
    }
}

#[test]
fn adr0248_i2_different_or_forced_driver_is_replaced_as_before() {
    let hal_dir = Path::new("/tmp/hal-0248");
    let target = hal_dir.join("Voxid.driver");
    let staging = hal_dir.join(".Voxid.driver.staging");
    let previous = hal_dir.join(".Voxid.driver.previous");
    // The plan that `plan_install` made before root ADR 0248.
    let replace = vec![
        InstallStep::EnsureDir {
            path: hal_dir.to_path_buf(),
            mode: 0o755,
        },
        InstallStep::CopyTree {
            from: PathBuf::from("/tmp/build/Voxid.driver"),
            to: staging.clone(),
        },
        InstallStep::NormalizeOwnershipAndModes {
            path: staging.clone(),
        },
        InstallStep::Rename {
            from: target.clone(),
            to: previous.clone(),
        },
        InstallStep::Rename {
            from: staging.clone(),
            to: target.clone(),
        },
        InstallStep::RemoveTree { path: previous },
    ];
    let replace_and_restart: Vec<_> = replace
        .iter()
        .cloned()
        .chain([InstallStep::RestartCoreAudio])
        .collect();

    for load in ALL_LOADS {
        for (matched, force) in [
            (BundleMatch::Different, false),
            (BundleMatch::Different, true),
            (BundleMatch::Same, true),
        ] {
            let label = format!("{matched:?}, {load:?}, force={force}");
            assert_eq!(
                decide_install_action(matched, load, force),
                InstallAction::Replace,
                "{label}"
            );
            assert_eq!(
                adr0248_apply(matched, load, force, true),
                replace_and_restart,
                "{label}"
            );
            assert_eq!(
                adr0248_apply(matched, load, force, false),
                replace,
                "{label}"
            );
        }
    }

    let fresh = plan_install(
        &sample_bundle("/tmp/build/Voxid.driver", "0.1.0", SHM_PROTOCOL_VERSION),
        hal_dir,
        &DriverInstallState::NotInstalled,
        InstallAction::Replace,
        true,
    );
    assert_eq!(
        fresh.steps,
        vec![
            replace[0].clone(),
            replace[1].clone(),
            replace[2].clone(),
            InstallStep::Rename {
                from: staging,
                to: target,
            },
            InstallStep::RestartCoreAudio,
        ]
    );
}

#[test]
fn adr0248_i3_same_but_not_loaded_driver_only_restarts() {
    let load = CoreAudioLoad::StartedBeforeOrUnknown;
    assert_eq!(
        decide_install_action(BundleMatch::Same, load, false),
        InstallAction::RestartOnly
    );
    assert_eq!(
        adr0248_apply(BundleMatch::Same, load, false, true),
        vec![InstallStep::RestartCoreAudio]
    );
    assert_eq!(
        adr0248_apply(BundleMatch::Same, load, false, false),
        Vec::new()
    );
}

/// An installed bundle and a new bundle with equal contents, owned by the current user.
#[cfg(unix)]
struct BundlePair {
    _tmp: TestTempDir,
    installed: PathBuf,
    new: PathBuf,
}

#[cfg(unix)]
impl BundlePair {
    const MAIN: &str = "Contents/MacOS/Voxid";

    fn new(name: &str) -> Self {
        let tmp = TestTempDir::new(name);
        let [installed, new] = ["hal", "build"].map(|dir| {
            let bundle =
                create_dummy_bundle(&tmp.path().join(dir), "0.1.0", SHM_PROTOCOL_VERSION, true);
            std::fs::create_dir_all(bundle.join("Contents/_CodeSignature")).unwrap();
            std::fs::write(
                bundle.join("Contents/_CodeSignature/CodeResources"),
                "resources",
            )
            .unwrap();
            for (rel, mode) in [
                ("", 0o755),
                ("Contents", 0o755),
                ("Contents/MacOS", 0o755),
                ("Contents/_CodeSignature", 0o755),
                (Self::MAIN, 0o755),
                ("Contents/Info.plist", 0o644),
                ("Contents/_CodeSignature/CodeResources", 0o644),
            ] {
                chmod(&bundle.join(rel), mode);
            }
            bundle
        });
        Self {
            _tmp: tmp,
            installed,
            new,
        }
    }

    fn owner(&self) -> super::inspect::BundleOwner {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(&self.installed).unwrap();
        super::inspect::BundleOwner {
            uid: meta.uid(),
            gid: meta.gid(),
        }
    }

    fn compare(&self, read_cdhash: &dyn Fn(&Path) -> std::io::Result<String>) -> BundleMatch {
        super::inspect::compare_bundles(&self.installed, &self.new, self.owner(), read_cdhash)
    }

    fn compare_without_cdhash(&self) -> BundleMatch {
        self.compare(&|bundle| panic!("CDHash of {} must not be read", bundle.display()))
    }
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
#[test]
fn adr0248_i4_equal_bundles_are_the_same_without_codesign() {
    let pair = BundlePair::new("adr0248_i4_equal");
    assert_eq!(pair.compare_without_cdhash(), BundleMatch::Same);
}

#[cfg(unix)]
#[test]
fn adr0248_i4_main_executable_falls_back_to_cdhash() {
    let pair = BundlePair::new("adr0248_i4_main");
    std::fs::write(pair.new.join(BundlePair::MAIN), "signed at another time").unwrap();

    assert_eq!(
        pair.compare(&|_| Ok("cdhash".to_string())),
        BundleMatch::Same
    );
    assert_eq!(
        pair.compare(&|bundle| Ok(bundle.display().to_string())),
        BundleMatch::Different
    );

    // Another difference is not excused by an equal CDHash.
    std::fs::write(
        pair.new.join("Contents/_CodeSignature/CodeResources"),
        "changed",
    )
    .unwrap();
    assert_eq!(pair.compare_without_cdhash(), BundleMatch::Different);
}

#[cfg(unix)]
#[test]
fn adr0248_i4_any_other_difference_is_different() {
    type Change = fn(&BundlePair);
    let changes: [(&str, Change); 10] = [
        ("one byte of Info.plist", |pair| {
            let plist = pair.new.join("Contents/Info.plist");
            let mut bytes = std::fs::read(&plist).unwrap();
            bytes.push(b'\n');
            std::fs::write(&plist, bytes).unwrap();
        }),
        ("an extra file", |pair| {
            std::fs::write(pair.new.join("Contents/extra"), "").unwrap();
        }),
        ("a missing file", |pair| {
            std::fs::remove_file(pair.new.join("Contents/_CodeSignature/CodeResources")).unwrap();
        }),
        ("an extra empty directory", |pair| {
            std::fs::create_dir(pair.new.join("Contents/Resources")).unwrap();
        }),
        ("a file in place of a directory", |pair| {
            std::fs::create_dir(pair.installed.join("Contents/entry")).unwrap();
            chmod(&pair.installed.join("Contents/entry"), 0o755);
            std::fs::write(pair.new.join("Contents/entry"), "").unwrap();
        }),
        ("the mode of the main executable", |pair| {
            chmod(&pair.installed.join(BundlePair::MAIN), 0o644);
        }),
        ("the mode of another file", |pair| {
            chmod(&pair.installed.join("Contents/Info.plist"), 0o755);
        }),
        ("the mode of the bundle directory", |pair| {
            chmod(&pair.installed, 0o775);
        }),
        ("a symbolic link in the new bundle", |pair| {
            std::os::unix::fs::symlink("Info.plist", pair.new.join("Contents/link")).unwrap();
        }),
        ("the same symbolic link in both bundles", |pair| {
            for bundle in [&pair.installed, &pair.new] {
                std::os::unix::fs::symlink("Info.plist", bundle.join("Contents/link")).unwrap();
            }
        }),
    ];
    for (index, (label, change)) in changes.into_iter().enumerate() {
        let pair = BundlePair::new(&format!("adr0248_i4_other_{index}"));
        assert_eq!(pair.compare_without_cdhash(), BundleMatch::Same);
        change(&pair);
        assert_eq!(
            pair.compare_without_cdhash(),
            BundleMatch::Different,
            "{label}"
        );
    }
}

#[cfg(unix)]
#[test]
fn adr0248_i4_unexpected_owner_is_different() {
    use super::inspect::{BundleOwner, compare_bundles};
    let pair = BundlePair::new("adr0248_i4_owner");
    let owner = pair.owner();
    for unexpected in [
        BundleOwner {
            uid: owner.uid + 1,
            ..owner
        },
        BundleOwner {
            gid: owner.gid + 1,
            ..owner
        },
    ] {
        assert_eq!(
            compare_bundles(&pair.installed, &pair.new, unexpected, &|_| Ok(
                String::new()
            )),
            BundleMatch::Different
        );
    }
}

#[cfg(unix)]
#[test]
fn adr0248_i5_failed_comparison_is_different() {
    let pair = BundlePair::new("adr0248_i5_cdhash");
    std::fs::write(pair.new.join(BundlePair::MAIN), "signed at another time").unwrap();
    let failure = || Err(std::io::Error::other("codesign failed"));
    assert_eq!(pair.compare(&|_| failure()), BundleMatch::Different);
    for failing in [&pair.installed, &pair.new] {
        assert_eq!(
            pair.compare(&|bundle| {
                if bundle == failing {
                    failure()
                } else {
                    Ok("cdhash".to_string())
                }
            }),
            BundleMatch::Different
        );
    }

    let missing = BundlePair::new("adr0248_i5_missing");
    std::fs::remove_dir_all(&missing.new).unwrap();
    assert_eq!(missing.compare_without_cdhash(), BundleMatch::Different);

    let unreadable = BundlePair::new("adr0248_i5_unreadable");
    let file = unreadable.new.join("Contents/Info.plist");
    chmod(&file, 0o000);
    // root can read the file regardless of its mode.
    if std::fs::read(&file).is_err() {
        assert_eq!(unreadable.compare_without_cdhash(), BundleMatch::Different);
    }
}

#[test]
fn adr0248_i6_load_requires_every_coreaudiod_to_start_after_the_last_change() {
    use std::time::Duration;
    let ctime = Duration::new(1_798_013_583, 67_326_000);
    let micro = Duration::from_micros(1);
    let (before, after) = (ctime - micro, ctime + micro);

    for (starts, latest, expected) in [
        (vec![after], Some(ctime), CoreAudioLoad::StartedAfterInstall),
        (
            vec![ctime],
            Some(ctime),
            CoreAudioLoad::StartedBeforeOrUnknown,
        ),
        (
            vec![before],
            Some(ctime),
            CoreAudioLoad::StartedBeforeOrUnknown,
        ),
        (
            vec![after, before],
            Some(ctime),
            CoreAudioLoad::StartedBeforeOrUnknown,
        ),
        (
            vec![before, after],
            Some(ctime),
            CoreAudioLoad::StartedBeforeOrUnknown,
        ),
        (vec![after], None, CoreAudioLoad::StartedBeforeOrUnknown),
        (vec![], Some(ctime), CoreAudioLoad::NotRunning),
    ] {
        assert_eq!(
            coreaudio_load(Some(&starts), latest),
            expected,
            "{starts:?}, {latest:?}"
        );
    }
    assert_eq!(
        coreaudio_load(None, Some(ctime)),
        CoreAudioLoad::StartedBeforeOrUnknown
    );
}

#[cfg(unix)]
#[test]
fn adr0248_i6_latest_ctime_covers_every_entry() {
    use super::inspect::latest_ctime;
    let pair = BundlePair::new("adr0248_i6_ctime");
    let mut latest = latest_ctime(&pair.installed).unwrap();
    for rel in ["", "Contents", BundlePair::MAIN, "Contents/Info.plist"] {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let path = pair.installed.join(rel);
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(&path).unwrap().permissions(),
        );
        chmod(&path, mode & 0o7777 ^ 0o001);
        let changed = latest_ctime(&pair.installed).unwrap();
        assert!(changed > latest, "{rel:?}: {changed:?} <= {latest:?}");
        latest = changed;
    }
}

#[cfg(target_os = "macos")]
#[test]
fn adr0248_i6_process_start_times_reads_the_kernel_process_table() {
    use super::inspect::process_start_times;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let exe = std::env::current_exe().unwrap();
    let name = exe.file_name().unwrap().to_str().unwrap();
    // The kernel keeps the first 16 bytes of the name.
    let starts = process_start_times(&name[..name.len().min(16)]).unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    assert!(
        starts
            .iter()
            .any(|start| *start <= now && now - *start < Duration::from_secs(3600)),
        "{starts:?}, now {now:?}"
    );
    assert_eq!(process_start_times("no-such-process").unwrap(), Vec::new());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0248_i7_gui_forces_the_installation_and_the_pkg_does_not() {
    use super::inspect::build_osascript_install_script;

    assert_eq!(
        build_osascript_install_script(
            Path::new("/Applications/Voxid.app/Contents/MacOS/voxid"),
            Path::new("/Applications/Voxid.app/Contents/Resources/Voxid.driver"),
        ),
        "do shell script \"'/Applications/Voxid.app/Contents/MacOS/voxid' driver install \
         --bundle '/Applications/Voxid.app/Contents/Resources/Voxid.driver' --force\" \
         with administrator privileges"
    );

    let pkg_script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/macos/build-macos-pkg.sh");
    let pkg_script = std::fs::read_to_string(pkg_script).unwrap();
    let install_lines: Vec<_> = pkg_script
        .lines()
        .map(str::trim)
        .filter(|line| line.contains("driver install"))
        .collect();
    assert_eq!(
        install_lines,
        ["\"$VOXID_BIN\" driver install --bundle \"$DRIVER_SRC\""]
    );
}
