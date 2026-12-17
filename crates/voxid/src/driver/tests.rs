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

    let install_plan = plan_install(&bundle, hal_dir, &DriverInstallState::NotInstalled, true);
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
    let fresh_plan = plan_install(&bundle, hal_dir, &DriverInstallState::NotInstalled, true);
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
    let p1 = plan_install(&b1, hal_dir, &DriverInstallState::NotInstalled, true);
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
    let p2 = plan_install(&b2, hal_dir, &DriverInstallState::Installed(b1), true);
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

    let install_plan = plan_install(&bundle, hal_dir, &DriverInstallState::NotInstalled, false);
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
                gain_db: 0.0,
                pan: 0.0,
                mute: false,
                solo: InputSoloMode::Off,
                phase_invert: false,
                delay_ms: 0.0,
                bypass: false,
            },
            InputDevice {
                id: "virtual-game".to_string(),
                name: "Game".to_string(),
                enabled: true,
                source_kind: crate::config::InputSourceKind::Virtual,
                app_selector: None,
                driver_device: None,
                gain_db: 0.0,
                pan: 0.0,
                mute: false,
                solo: InputSoloMode::Off,
                phase_invert: false,
                delay_ms: 0.0,
                bypass: false,
            },
        ],
        outputs: vec![],
        groups: vec![],
        sends: vec![],
        graph: None,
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
