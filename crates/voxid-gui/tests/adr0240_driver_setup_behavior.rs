//! root ADR 0240 stage 2: moving the driver state into `DriverSetup` keeps the messages, the
//! preflight, and the diagnosis feedback of the driver operations.

#![cfg(not(target_family = "wasm"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use gpui::{AppContext, Entity, TestAppContext};
use voxid::config::VoxidConfig;
use voxid::driver::{
    Compatibility, GuiDriverInstallOutcome, GuiDriverInstaller, GuiDriverUninstallOutcome,
    MicrophonePermission, MicrophonePermissionProvider, Platform, SystemAudioPermission,
    SystemAudioPermissionProvider, SystemSettingsOpener, SystemSettingsPane,
};
use voxid::fs::save_config;
use voxid_gui::app::{DegradedRecoveryFeedback, VoxidApp};
use voxid_gui::degraded::DegradedAction;

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Permission {
    microphone: MicrophonePermission,
    system_audio: SystemAudioPermission,
}

impl MicrophonePermissionProvider for Permission {
    fn authorization_status(&self) -> MicrophonePermission {
        self.microphone
    }

    fn request_access(&mut self) -> MicrophonePermission {
        self.microphone
    }
}

impl SystemAudioPermissionProvider for Permission {
    fn authorization_status(&self) -> SystemAudioPermission {
        self.system_audio
    }

    fn request_access(&mut self) -> SystemAudioPermission {
        self.system_audio
    }
}

struct FailingOpener;

impl SystemSettingsOpener for FailingOpener {
    fn open_pane(&mut self, pane: SystemSettingsPane) -> Result<(), String> {
        Err(format!("cannot open {pane:?}"))
    }
}

/// Hands out the queued receivers, then falls back to a synchronous cancellation.
struct QueuedInstaller {
    installs: Vec<Receiver<GuiDriverInstallOutcome>>,
    uninstalls: Vec<Receiver<GuiDriverUninstallOutcome>>,
}

impl GuiDriverInstaller for QueuedInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome {
        GuiDriverInstallOutcome::Cancelled
    }

    fn spawn_install(&mut self) -> Option<Receiver<GuiDriverInstallOutcome>> {
        self.installs.pop()
    }

    fn uninstall_driver(&mut self) -> GuiDriverUninstallOutcome {
        GuiDriverUninstallOutcome::NotInstalled
    }

    fn spawn_uninstall(&mut self) -> Option<Receiver<GuiDriverUninstallOutcome>> {
        self.uninstalls.pop()
    }
}

struct Fixture {
    app: Entity<VoxidApp>,
    dir: PathBuf,
    install: Sender<GuiDriverInstallOutcome>,
    uninstall: Sender<GuiDriverUninstallOutcome>,
}

fn fixture(cx: &mut TestAppContext, authorized: bool) -> Fixture {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx240d-{}-{n}", std::process::id()));
    fs::create_dir_all(dir.join("hal")).unwrap();
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &VoxidConfig::default()).unwrap();
    let (install, install_rx) = mpsc::channel();
    let (uninstall, uninstall_rx) = mpsc::channel();
    let (microphone, system_audio) = if authorized {
        (
            MicrophonePermission::Authorized,
            SystemAudioPermission::Authorized,
        )
    } else {
        (MicrophonePermission::Denied, SystemAudioPermission::Denied)
    };
    let permission = || {
        Box::new(Permission {
            microphone,
            system_audio,
        })
    };
    let app = cx.new(|cx| {
        let mut app =
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.join("rt"));
        app.bridge_mut().unwrap().set_preflight_environment(
            Platform::MacOs,
            dir.join("hal"),
            permission(),
            permission(),
            Box::new(QueuedInstaller {
                installs: vec![install_rx],
                uninstalls: vec![uninstall_rx],
            }),
            Box::new(FailingOpener),
        );
        app.refresh_preflight();
        app
    });
    Fixture {
        app,
        dir,
        install,
        uninstall,
    }
}

fn status(app: &VoxidApp) -> Option<&str> {
    app.driver().status_message()
}

#[gpui::test]
fn adr0240_failed_install_is_reported_to_the_diagnosis(cx: &mut TestAppContext) {
    let f = fixture(cx, true);
    f.app.update(cx, |app, _| {
        assert_eq!(app.driver().platform(), Platform::MacOs);
        assert_eq!(
            app.driver().status().compatibility,
            Compatibility::NotInstalled
        );

        assert!(app.trigger_degraded_action(DegradedAction::InstallDriver));
        assert!(app.is_driver_install_in_progress() && !app.is_driver_uninstall_in_progress());
        assert_eq!(app.state.loading_tracker.active_count(), 1);
        assert!(matches!(
            app.degraded_diagnosis_modal.feedback,
            Some(DegradedRecoveryFeedback::InProgress { .. })
        ));

        f.install
            .send(GuiDriverInstallOutcome::Failed("boom".to_string()))
            .unwrap();
        assert!(app.tick_loading());
        assert!(!app.is_driver_operation_in_progress());
        assert_eq!(app.state.loading_tracker.active_count(), 0);
        assert_eq!(status(app), Some("Driver install failed: boom"));
        assert_eq!(app.degraded_diagnosis_modal.active_action, None);
        assert_eq!(
            app.degraded_diagnosis_modal.feedback,
            Some(DegradedRecoveryFeedback::Failed {
                message: "Driver install failed: boom".to_string()
            })
        );

        // Without a worker the outcome is applied at once.
        app.handle_install_or_update_driver();
        assert!(!app.is_driver_operation_in_progress());
        assert_eq!(app.state.loading_tracker.active_count(), 0);
        assert_eq!(status(app), Some("Driver installation cancelled."));
    });
    drop(f.app);
    let _ = fs::remove_dir_all(&f.dir);
}

#[gpui::test]
fn adr0240_uninstall_outcomes_set_the_status_message(cx: &mut TestAppContext) {
    let f = fixture(cx, true);
    f.app.update(cx, |app, _| {
        app.handle_uninstall_driver();
        assert!(app.is_driver_uninstall_in_progress() && !app.is_driver_install_in_progress());
        f.uninstall
            .send(GuiDriverUninstallOutcome::BundleMissing {
                searched_paths: vec![PathBuf::from("/a/Voxid.driver"), PathBuf::from("/b")],
            })
            .unwrap();
        assert!(app.tick_loading());
        assert!(!app.is_driver_operation_in_progress());
        assert_eq!(app.state.loading_tracker.active_count(), 0);
        assert_eq!(
            status(app),
            Some("Voxid.driver bundle not found (checked /a/Voxid.driver and 1 other locations).")
        );

        app.handle_uninstall_driver();
        assert_eq!(status(app), Some("Voxid.driver is not installed."));
    });
    drop(f.app);
    let _ = fs::remove_dir_all(&f.dir);
}

#[gpui::test]
fn adr0240_permission_requests_clear_the_message_only_when_authorized(cx: &mut TestAppContext) {
    for authorized in [true, false] {
        let f = fixture(cx, authorized);
        f.app.update(cx, |app, _| {
            app.handle_open_microphone_settings();
            assert_eq!(status(app), Some("cannot open Microphone"));
            app.handle_request_microphone_access();
            assert_eq!(status(app).is_none(), authorized);

            app.handle_open_system_audio_settings();
            assert_eq!(status(app), Some("cannot open ScreenAndSystemAudio"));
            app.handle_request_system_audio_access();
            assert_eq!(status(app).is_none(), authorized);
            assert_eq!(app.state.loading_tracker.active_count(), 0);
        });
        drop(f.app);
        let _ = fs::remove_dir_all(&f.dir);
    }
}

#[gpui::test]
fn adr0240_preflight_is_kept_without_a_bridge(cx: &mut TestAppContext) {
    let f = fixture(cx, false);
    f.app.update(cx, |app, _| {
        let before = app.driver().preflight().clone();
        assert!(!before.warnings.is_empty());
        app.detach_bridge_for_test();
        app.refresh_preflight();
        assert_eq!(*app.driver().preflight(), before);

        assert!(!app.is_os_settings_supported());
        app.set_os_settings_supported_for_test(Some(true));
        assert!(app.is_os_settings_supported());
    });
    drop(f.app);
    let _ = fs::remove_dir_all(&f.dir);
}
