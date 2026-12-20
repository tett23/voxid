//! Integration tests for root ADR 0202: cross-platform installer self-diagnosis,
//! staged rollback, upgrade data preservation, uninstall planning, and residual checks.

#![cfg(all(feature = "fs", not(target_family = "wasm")))]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use voxid::driver::inspect::build_windows_elevation_request;
use voxid::driver::{ElevationAction, Platform, SHM_PROTOCOL_VERSION};
use voxid::engine::IPC_PROTOCOL_VERSION;
use voxid::fs::resolve_default_config_path_for;
use voxid::install::{
    FsStageReplaceOps, HealthCheckInput, LINUX_SYSTEM_UNIT_PATH, MACOS_SHM_FILE_FALLBACK_PATH,
    OnboardingCompletionMarker, ResidualCheckInput, StageReplaceError, StageReplaceOps,
    UninstallDataPolicy, UninstallError, UninstallExecutor, UninstallPlanContext, UninstallStep,
    UpgradePlanContext, UpgradeStep, evaluate_health_report, evaluate_residuals,
    execute_staged_replace, execute_uninstall_plan, load_onboarding_marker, onboarding_marker_path,
    plan_uninstall, plan_upgrade, save_onboarding_marker, should_open_onboarding_wizard,
};

fn unique_temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0202-{name}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0202_i1_a1_default_config_path_uses_os_dir_unless_cwd_exists() {
    // CLI overrides everything.
    assert_eq!(
        resolve_default_config_path_for(
            Platform::MacOs,
            Some(Path::new("/custom/cli.toml")),
            Some("/custom/env.toml"),
            true,
            Some("/xdg"),
            Some("/Users/alice"),
            Some(r"C:\AppData"),
        ),
        PathBuf::from("/custom/cli.toml")
    );

    // Env overrides cwd and OS default.
    assert_eq!(
        resolve_default_config_path_for(
            Platform::Linux,
            None,
            Some("/custom/env.toml"),
            true,
            Some("/xdg"),
            Some("/home/alice"),
            None,
        ),
        PathBuf::from("/custom/env.toml")
    );

    // Existing ./config.toml preserved for dev compatibility.
    assert_eq!(
        resolve_default_config_path_for(
            Platform::MacOs,
            None,
            None,
            true,
            None,
            Some("/Users/alice"),
            None,
        ),
        PathBuf::from("config.toml")
    );

    // Without ./config.toml, resolves to OS standard user config dirs.
    assert_eq!(
        resolve_default_config_path_for(
            Platform::MacOs,
            None,
            None,
            false,
            None,
            Some("/Users/alice"),
            None,
        ),
        PathBuf::from("/Users/alice/Library/Application Support/voxid/config.toml")
    );
    assert_eq!(
        resolve_default_config_path_for(
            Platform::Linux,
            None,
            None,
            false,
            Some("/xdg/config"),
            Some("/home/alice"),
            None,
        ),
        PathBuf::from("/xdg/config/voxid/config.toml")
    );
    assert_eq!(
        resolve_default_config_path_for(
            Platform::Linux,
            None,
            None,
            false,
            Some("   "),
            Some("/home/alice"),
            None,
        ),
        PathBuf::from("/home/alice/.config/voxid/config.toml")
    );
    let win_path = resolve_default_config_path_for(
        Platform::Windows,
        None,
        None,
        false,
        None,
        None,
        Some(r"C:\Users\alice\AppData\Roaming"),
    );
    assert!(win_path.to_string_lossy().contains("voxid"));
    assert!(win_path.to_string_lossy().ends_with("config.toml"));
    assert_ne!(win_path, PathBuf::from("config.toml"));
}

#[test]
fn adr0202_i2_a1_install_verify_requires_virtual_io_preconditions() {
    let mac_missing_driver = evaluate_health_report(&HealthCheckInput {
        platform: Platform::MacOs,
        engine_version: voxid::VERSION.to_string(),
        expected_shm_protocol: SHM_PROTOCOL_VERSION,
        expected_ipc_protocol: IPC_PROTOCOL_VERSION,
        config_path: PathBuf::from("/Users/alice/Library/Application Support/voxid/config.toml"),
        config_dir_writable: true,
        app_binary_present: true,
        driver_bundle_present: false,
        driver_shm_protocol: None,
        driver_permissions_ok: false,
        driver_ioctl_ready: false,
        pipewire_reachable: false,
        daemon_running: false,
        daemon_ipc_protocol: None,
        daemon_engine_version: None,
        service_definition_present: false,
        service_exec_matches_current: true,
    });
    assert!(!mac_missing_driver.virtual_io_ready);
    assert!(mac_missing_driver.has_failure());

    let linux_no_pipewire = evaluate_health_report(&HealthCheckInput {
        platform: Platform::Linux,
        engine_version: voxid::VERSION.to_string(),
        expected_shm_protocol: SHM_PROTOCOL_VERSION,
        expected_ipc_protocol: IPC_PROTOCOL_VERSION,
        config_path: PathBuf::from("/home/alice/.config/voxid/config.toml"),
        config_dir_writable: true,
        app_binary_present: true,
        driver_bundle_present: false,
        driver_shm_protocol: None,
        driver_permissions_ok: false,
        driver_ioctl_ready: false,
        pipewire_reachable: false,
        daemon_running: false,
        daemon_ipc_protocol: None,
        daemon_engine_version: None,
        service_definition_present: false,
        service_exec_matches_current: true,
    });
    assert!(!linux_no_pipewire.virtual_io_ready);
    assert!(!linux_no_pipewire.has_failure());

    let win_no_ioctl = evaluate_health_report(&HealthCheckInput {
        platform: Platform::Windows,
        engine_version: voxid::VERSION.to_string(),
        expected_shm_protocol: SHM_PROTOCOL_VERSION,
        expected_ipc_protocol: IPC_PROTOCOL_VERSION,
        config_path: PathBuf::from(r"C:\Users\alice\AppData\Roaming\voxid\config.toml"),
        config_dir_writable: true,
        app_binary_present: true,
        driver_bundle_present: false,
        driver_shm_protocol: None,
        driver_permissions_ok: false,
        driver_ioctl_ready: false,
        pipewire_reachable: false,
        daemon_running: false,
        daemon_ipc_protocol: None,
        daemon_engine_version: None,
        service_definition_present: false,
        service_exec_matches_current: true,
    });
    assert!(!win_no_ioctl.virtual_io_ready);
    assert!(win_no_ioctl.has_failure());
}

struct FailingPromoteOps {
    existing: BTreeSet<PathBuf>,
    fail_staging_rename: bool,
    ops_log: Vec<String>,
}

impl StageReplaceOps for FailingPromoteOps {
    fn exists(&self, path: &Path) -> bool {
        self.existing.contains(path)
    }

    fn validate(&self, staging: &Path) -> Result<(), String> {
        if self.existing.contains(staging) {
            Ok(())
        } else {
            Err("missing staging".to_string())
        }
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        self.ops_log
            .push(format!("rename:{}->{}", from.display(), to.display()));
        if self.fail_staging_rename && from.to_string_lossy().contains(".staging") {
            return Err("simulated permission denied".to_string());
        }
        self.existing.remove(from);
        self.existing.insert(to.to_path_buf());
        Ok(())
    }

    fn remove_tree(&mut self, path: &Path) -> Result<(), String> {
        self.ops_log.push(format!("remove:{}", path.display()));
        self.existing.remove(path);
        Ok(())
    }
}

#[test]
fn adr0202_i3_a1_failed_replace_rolls_back_staging_and_restores_previous() {
    let target = PathBuf::from("/tmp/Voxid.app");
    let staging = PathBuf::from("/tmp/.Voxid.app.staging");
    let previous = PathBuf::from("/tmp/.Voxid.app.previous");

    let mut ops = FailingPromoteOps {
        existing: [target.clone(), staging.clone()].into_iter().collect(),
        fail_staging_rename: true,
        ops_log: Vec::new(),
    };

    let err = execute_staged_replace(&target, &staging, &previous, &mut ops).unwrap_err();
    assert!(matches!(
        err,
        StageReplaceError::ReplaceFailed {
            rolled_back: true,
            ..
        }
    ));
    assert!(ops.existing.contains(&target));
    assert!(!ops.existing.contains(&staging));
    assert!(!ops.existing.contains(&previous));

    // Verify filesystem success path too.
    let dir = unique_temp_dir("staged-fs");
    let fs_target = dir.join("Voxid.app");
    let fs_staging = dir.join(".Voxid.app.staging");
    let fs_previous = dir.join(".Voxid.app.previous");
    fs::create_dir_all(&fs_target).unwrap();
    fs::write(fs_target.join("version.txt"), b"1.0").unwrap();
    fs::create_dir_all(&fs_staging).unwrap();
    fs::write(fs_staging.join("version.txt"), b"2.0").unwrap();
    execute_staged_replace(
        &fs_target,
        &fs_staging,
        &fs_previous,
        &mut FsStageReplaceOps,
    )
    .unwrap();
    assert_eq!(fs::read(fs_target.join("version.txt")).unwrap(), b"2.0");
    assert!(!fs_staging.exists());
    assert!(!fs_previous.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0202_i4_a1_upgrade_preserves_config_profiles_and_recordings() {
    let dir = unique_temp_dir("upgrade");
    let cfg_dir = dir.join("config");
    let profiles_dir = cfg_dir.join("profiles");
    let snapshots_dir = cfg_dir.join("snapshots");
    let downloads_dir = dir.join("Downloads");
    fs::create_dir_all(&profiles_dir).unwrap();
    fs::create_dir_all(&snapshots_dir).unwrap();
    fs::create_dir_all(&downloads_dir).unwrap();

    let cfg_file = cfg_dir.join("config.toml");
    let profile_file = profiles_dir.join("p1.toml");
    let snapshot_file = snapshots_dir.join("s1.toml");
    let rec_file = downloads_dir.join("rec.wav");
    fs::write(&cfg_file, b"version = 1\n").unwrap();
    fs::write(&profile_file, b"name = 'voice'\n").unwrap();
    fs::write(&snapshot_file, b"name = 'snap'\n").unwrap();
    fs::write(&rec_file, b"RIFFDATA").unwrap();

    let marker = OnboardingCompletionMarker {
        completed: true,
        skipped: false,
        engine_version: voxid::VERSION.to_string(),
    };
    save_onboarding_marker(&cfg_file, &marker).unwrap();
    assert_eq!(load_onboarding_marker(&cfg_file), Some(marker.clone()));
    assert!(!should_open_onboarding_wizard(false, Some(&marker)));
    assert!(!should_open_onboarding_wizard(true, None));
    assert!(should_open_onboarding_wizard(false, None));

    let plan = plan_upgrade(&UpgradePlanContext {
        platform: Platform::MacOs,
        recording_active: false,
        daemon_service_enabled: true,
        app_target: dir.join("Voxid.app"),
        driver_target: Some(dir.join("Voxid.driver")),
        config_dir: cfg_dir.clone(),
        recording_dir: Some(downloads_dir.clone()),
    });
    assert!(plan.steps.contains(&UpgradeStep::VerifyHealth));
    assert!(plan.steps.contains(&UpgradeStep::RestartDaemonIfEnabled));
    assert!(plan.preserved_paths.contains(&cfg_file));
    assert!(plan.preserved_paths.contains(&profiles_dir));
    assert!(plan.preserved_paths.contains(&snapshots_dir));
    assert!(
        plan.preserved_paths
            .contains(&onboarding_marker_path(&cfg_file))
    );
    assert!(plan.preserved_paths.contains(&downloads_dir));

    assert_eq!(fs::read(&cfg_file).unwrap(), b"version = 1\n");
    assert_eq!(fs::read(&profile_file).unwrap(), b"name = 'voice'\n");
    assert_eq!(fs::read(&snapshot_file).unwrap(), b"name = 'snap'\n");
    assert_eq!(fs::read(&rec_file).unwrap(), b"RIFFDATA");

    let _ = fs::remove_dir_all(&dir);
}

#[derive(Default)]
struct RecordingUninstallExecutor {
    called: Vec<String>,
}

impl UninstallExecutor for RecordingUninstallExecutor {
    fn stop_recording(&mut self) -> Result<(), String> {
        self.called.push("stop_recording".to_string());
        Ok(())
    }

    fn shutdown_daemon_ipc(&mut self) -> Result<(), String> {
        self.called.push("shutdown".to_string());
        Ok(())
    }

    fn wait_daemon_exit(&mut self, timeout_ms: u64) -> Result<(), String> {
        self.called.push(format!("wait:{timeout_ms}"));
        Ok(())
    }

    fn unregister_user_service(&mut self, path: &Path) -> Result<(), String> {
        self.called.push(format!("svc:{}", path.display()));
        Ok(())
    }

    fn remove_native_driver(&mut self) -> Result<(), String> {
        self.called.push("driver".to_string());
        Ok(())
    }

    fn remove_path(&mut self, path: &Path) -> Result<(), String> {
        self.called.push(format!("rm:{}", path.display()));
        Ok(())
    }
}

#[test]
fn adr0202_i5_i6_a1_uninstall_plan_respects_data_policy_downloads_guard_and_recording() {
    let ctx = UninstallPlanContext {
        platform: Platform::MacOs,
        managed_config_dir: PathBuf::from("/Users/alice/Library/Application Support/voxid"),
        downloads_dir: Some(PathBuf::from("/Users/alice/Downloads")),
        recording_output_dir: Some(PathBuf::from("/Volumes/Media/Recordings")),
        app_artifacts: vec![PathBuf::from("/Applications/Voxid.app")],
        driver_artifacts: vec![PathBuf::from("/Library/Audio/Plug-Ins/HAL/Voxid.driver")],
        user_service_paths: vec![PathBuf::from(
            "/Users/alice/Library/LaunchAgents/com.voxid.engine.plist",
        )],
        system_service_paths: Vec::new(),
        runtime_and_log_paths: vec![
            PathBuf::from(MACOS_SHM_FILE_FALLBACK_PATH),
            PathBuf::from("/Users/alice/Library/Logs/voxid"),
            // Deliberately inject protected path to ensure planner filters it out.
            PathBuf::from("/Users/alice/Downloads/rec.wav"),
        ],
        daemon_wait_timeout_ms: 5_000,
    };

    // Default policy preserves managed user data.
    let default_plan = plan_uninstall(&ctx, UninstallDataPolicy::default(), false);
    assert!(
        !default_plan
            .steps
            .iter()
            .any(|s| matches!(s, UninstallStep::RemoveManagedUserData { .. }))
    );
    assert!(!default_plan.touches_protected_path());
    assert!(
        default_plan
            .protected_paths
            .contains(&PathBuf::from("/Users/alice/Downloads"))
    );
    assert!(
        default_plan
            .protected_paths
            .contains(&PathBuf::from("/Volumes/Media/Recordings"))
    );

    // remove_user_data = true deletes only managed config dir, never Downloads or external rec dir.
    let purge_plan = plan_uninstall(
        &ctx,
        UninstallDataPolicy {
            remove_user_data: true,
        },
        false,
    );
    assert!(purge_plan.steps.iter().any(|s| matches!(
        s,
        UninstallStep::RemoveManagedUserData { dir } if dir == &ctx.managed_config_dir
    )));
    assert!(!purge_plan.touches_protected_path());

    // Recording active blocks execution without explicit approval (I6).
    let rec_plan = plan_uninstall(&ctx, UninstallDataPolicy::default(), true);
    assert_eq!(
        rec_plan.steps.first(),
        Some(&UninstallStep::StopRecordingIfActive)
    );
    let mut exec = RecordingUninstallExecutor::default();
    assert_eq!(
        execute_uninstall_plan(&rec_plan, false, &mut exec).unwrap_err(),
        UninstallError::RecordingActiveRequiresStopApproval
    );
    assert!(exec.called.is_empty());

    execute_uninstall_plan(&rec_plan, true, &mut exec).unwrap();
    assert_eq!(
        exec.called.first().map(String::as_str),
        Some("stop_recording")
    );
}

#[test]
fn adr0202_i7_a1_residual_check_detects_leftovers_and_verifies_zero_residuals() {
    let leftover_mac = evaluate_residuals(&ResidualCheckInput {
        policy: UninstallDataPolicy {
            remove_user_data: false,
        },
        existing_default_artifacts: vec![PathBuf::from(MACOS_SHM_FILE_FALLBACK_PATH)],
        existing_managed_user_data: vec![PathBuf::from(
            "/Users/alice/Library/Application Support/voxid/config.toml",
        )],
        running_process_count: 0,
    });
    assert!(!leftover_mac.clean);
    assert!(leftover_mac.preserved_user_data_present);
    assert_eq!(
        leftover_mac.remaining_artifacts,
        vec![PathBuf::from(MACOS_SHM_FILE_FALLBACK_PATH)]
    );

    let leftover_linux = evaluate_residuals(&ResidualCheckInput {
        policy: UninstallDataPolicy {
            remove_user_data: false,
        },
        existing_default_artifacts: vec![PathBuf::from(LINUX_SYSTEM_UNIT_PATH)],
        existing_managed_user_data: Vec::new(),
        running_process_count: 0,
    });
    assert!(!leftover_linux.clean);

    // Keeping user data with remove_user_data=false is clean.
    let clean_keep = evaluate_residuals(&ResidualCheckInput {
        policy: UninstallDataPolicy {
            remove_user_data: false,
        },
        existing_default_artifacts: Vec::new(),
        existing_managed_user_data: vec![PathBuf::from("/home/alice/.config/voxid/config.toml")],
        running_process_count: 0,
    });
    assert!(clean_keep.clean);
    assert!(clean_keep.preserved_user_data_present);

    // Leaving user data with remove_user_data=true is NOT clean.
    let dirty_purge = evaluate_residuals(&ResidualCheckInput {
        policy: UninstallDataPolicy {
            remove_user_data: true,
        },
        existing_default_artifacts: Vec::new(),
        existing_managed_user_data: vec![PathBuf::from("/home/alice/.config/voxid/config.toml")],
        running_process_count: 0,
    });
    assert!(!dirty_purge.clean);

    // Windows MSI request separation (ADR 0202 supersedes ADR 0191 /x for driver-only uninstall).
    let msi = PathBuf::from(r"C:\Program Files\Voxid\VoxidSetup.msi");
    let drv_req = build_windows_elevation_request(ElevationAction::Uninstall, &msi).unwrap();
    assert!(drv_req.arguments.starts_with("/i "));
    assert!(drv_req.arguments.contains("REMOVE=DriverFeature"));
    let app_req = build_windows_elevation_request(ElevationAction::UninstallProduct, &msi).unwrap();
    assert!(app_req.arguments.starts_with("/x "));
}
