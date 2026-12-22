//! Integration tests for root ADR 0189: macOS driver settings tab and GUI uninstall.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;

use gpui::{AppContext, VisualTestContext};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::driver::{
    Compatibility, DRIVER_BUNDLE_ID, DRIVER_BUNDLE_NAME, GuiDriverInstallOutcome,
    GuiDriverInstaller, GuiDriverUninstallOutcome, MicrophonePermission,
    MicrophonePermissionProvider, Platform, PreflightWarning, SHM_PROTOCOL_VERSION,
    SystemAudioPermission, SystemAudioPermissionProvider, SystemSettingsOpener, SystemSettingsPane,
};
use voxid::fs::save_config;
use voxid::ui_state::ConsentAction;
use voxid_gui::app::{SettingsTab, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0189-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg
}

fn write_valid_installed_bundle(hal_dir: &Path) -> PathBuf {
    let bundle = hal_dir.join(DRIVER_BUNDLE_NAME);
    fs::create_dir_all(bundle.join("Contents").join("MacOS")).unwrap();
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{DRIVER_BUNDLE_ID}</string>
<key>CFBundleExecutable</key><string>Voxid</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>VoxidShmProtocolVersion</key><integer>{SHM_PROTOCOL_VERSION}</integer>
</dict></plist>"#
    );
    fs::write(bundle.join("Contents").join("Info.plist"), plist).unwrap();
    fs::write(bundle.join("Contents").join("MacOS").join("Voxid"), b"bin").unwrap();
    bundle
}

struct MockMicProvider;

impl MicrophonePermissionProvider for MockMicProvider {
    fn authorization_status(&self) -> MicrophonePermission {
        MicrophonePermission::Authorized
    }

    fn request_access(&mut self) -> MicrophonePermission {
        MicrophonePermission::Authorized
    }
}

struct MockSysAudioProvider;

impl SystemAudioPermissionProvider for MockSysAudioProvider {
    fn authorization_status(&self) -> SystemAudioPermission {
        SystemAudioPermission::Authorized
    }

    fn request_access(&mut self) -> SystemAudioPermission {
        SystemAudioPermission::Authorized
    }
}

struct MockSettingsOpener;

impl SystemSettingsOpener for MockSettingsOpener {
    fn open_pane(&mut self, _pane: SystemSettingsPane) -> Result<(), String> {
        Ok(())
    }
}

struct MockDriverInstaller {
    install_spawn_calls: Arc<AtomicUsize>,
    install_sync_calls: Arc<AtomicUsize>,
    uninstall_spawn_calls: Arc<AtomicUsize>,
    uninstall_sync_calls: Arc<AtomicUsize>,
    pending_install_rxs: Vec<mpsc::Receiver<GuiDriverInstallOutcome>>,
    pending_uninstall_rxs: Vec<mpsc::Receiver<GuiDriverUninstallOutcome>>,
}

impl MockDriverInstaller {
    fn new(
        install_spawn_calls: Arc<AtomicUsize>,
        install_sync_calls: Arc<AtomicUsize>,
        uninstall_spawn_calls: Arc<AtomicUsize>,
        uninstall_sync_calls: Arc<AtomicUsize>,
        pending_install_rxs: Vec<mpsc::Receiver<GuiDriverInstallOutcome>>,
        pending_uninstall_rxs: Vec<mpsc::Receiver<GuiDriverUninstallOutcome>>,
    ) -> Self {
        Self {
            install_spawn_calls,
            install_sync_calls,
            uninstall_spawn_calls,
            uninstall_sync_calls,
            pending_install_rxs,
            pending_uninstall_rxs,
        }
    }
}

impl GuiDriverInstaller for MockDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome {
        self.install_sync_calls.fetch_add(1, Ordering::SeqCst);
        GuiDriverInstallOutcome::Failed("unexpected sync install".to_string())
    }

    fn spawn_install(&mut self) -> Option<mpsc::Receiver<GuiDriverInstallOutcome>> {
        self.install_spawn_calls.fetch_add(1, Ordering::SeqCst);
        if self.pending_install_rxs.is_empty() {
            None
        } else {
            Some(self.pending_install_rxs.remove(0))
        }
    }

    fn uninstall_driver(&mut self) -> GuiDriverUninstallOutcome {
        self.uninstall_sync_calls.fetch_add(1, Ordering::SeqCst);
        GuiDriverUninstallOutcome::Failed("unexpected sync uninstall".to_string())
    }

    fn spawn_uninstall(&mut self) -> Option<mpsc::Receiver<GuiDriverUninstallOutcome>> {
        self.uninstall_spawn_calls.fetch_add(1, Ordering::SeqCst);
        if self.pending_uninstall_rxs.is_empty() {
            None
        } else {
            Some(self.pending_uninstall_rxs.remove(0))
        }
    }
}

fn open_app_window(
    cx: &mut gpui::TestAppContext,
    label: &str,
    platform: Platform,
    preinstall_driver: bool,
    installer: Box<dyn GuiDriverInstaller>,
) -> (gpui::AnyWindowHandle, VisualTestContext, PathBuf) {
    let dir = temp_dir(label);
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let hal_dir = dir.join("hal");
    fs::create_dir_all(&rt_dir).unwrap();
    fs::create_dir_all(&hal_dir).unwrap();
    if preinstall_driver {
        write_valid_installed_bundle(&hal_dir);
    }
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        let mut app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir);
        app.bridge_mut().unwrap().set_preflight_environment(
            platform,
            hal_dir.clone(),
            Box::new(MockMicProvider),
            Box::new(MockSysAudioProvider),
            installer,
            Box::new(MockSettingsOpener),
        );
        app.refresh_preflight();
        app
    });
    let vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    (window.into(), vcx, hal_dir)
}

#[gpui::test]
fn adr0189_i4_uninstall_requires_consent_prompt_and_respects_cancel(cx: &mut gpui::TestAppContext) {
    let install_spawn = Arc::new(AtomicUsize::new(0));
    let install_sync = Arc::new(AtomicUsize::new(0));
    let uninstall_spawn = Arc::new(AtomicUsize::new(0));
    let uninstall_sync = Arc::new(AtomicUsize::new(0));

    let installer = MockDriverInstaller::new(
        install_spawn.clone(),
        install_sync.clone(),
        uninstall_spawn.clone(),
        uninstall_sync.clone(),
        Vec::new(),
        Vec::new(),
    );

    let (window, mut vcx, _hal_dir) =
        open_app_window(cx, "i4", Platform::MacOs, true, Box::new(installer));

    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.toggle_settings_panel();
            app.set_settings_tab(SettingsTab::Driver);
            assert_eq!(
                app.driver().status().compatibility,
                Compatibility::Compatible
            );
            app.request_uninstall_driver_consent();
            let prompt = app
                .state
                .consent_prompt
                .as_ref()
                .expect("consent modal should open");
            assert_eq!(prompt.action, ConsentAction::UninstallDriver);
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("settings-nav-driver").is_some());
    assert!(vcx.debug_bounds("settings-pane-driver").is_some());
    assert!(vcx.debug_bounds("consent-confirm-btn").is_some());
    let cancel_bounds = vcx
        .debug_bounds("consent-cancel-btn")
        .expect("consent-cancel-btn should be rendered");
    vcx.simulate_click(cancel_bounds.center(), gpui::Modifiers::none());
    vcx.run_until_parked();

    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            assert!(app.state.consent_prompt.is_none());
            assert_eq!(
                app.driver().status().compatibility,
                Compatibility::Compatible
            );
        });
    })
    .unwrap();

    assert_eq!(uninstall_spawn.load(Ordering::SeqCst), 0);
    assert_eq!(uninstall_sync.load(Ordering::SeqCst), 0);
    assert_eq!(install_spawn.load(Ordering::SeqCst), 0);
    assert_eq!(install_sync.load(Ordering::SeqCst), 0);
}

#[gpui::test]
fn adr0189_i5_install_and_uninstall_are_mutually_exclusive(cx: &mut gpui::TestAppContext) {
    let install_spawn = Arc::new(AtomicUsize::new(0));
    let install_sync = Arc::new(AtomicUsize::new(0));
    let uninstall_spawn = Arc::new(AtomicUsize::new(0));
    let uninstall_sync = Arc::new(AtomicUsize::new(0));

    let (install_tx, install_rx) = mpsc::channel();
    let (uninstall_tx, uninstall_rx) = mpsc::channel();

    let installer = MockDriverInstaller::new(
        install_spawn.clone(),
        install_sync.clone(),
        uninstall_spawn.clone(),
        uninstall_sync.clone(),
        vec![install_rx],
        vec![uninstall_rx],
    );

    let (window, mut vcx, _hal_dir) =
        open_app_window(cx, "i5", Platform::MacOs, true, Box::new(installer));

    // Phase 1: Install in progress blocks uninstall.
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.handle_install_or_update_driver();
            assert!(app.is_driver_install_in_progress());
            assert!(app.is_driver_operation_in_progress());

            app.handle_uninstall_driver();
            assert!(!app.is_driver_uninstall_in_progress());
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert_eq!(
        install_spawn.load(Ordering::SeqCst)
            + install_sync.load(Ordering::SeqCst)
            + uninstall_spawn.load(Ordering::SeqCst)
            + uninstall_sync.load(Ordering::SeqCst),
        1
    );

    // Finish install phase.
    install_tx.send(GuiDriverInstallOutcome::Cancelled).unwrap();
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            assert!(app.tick_loading());
            assert!(!app.is_driver_operation_in_progress());
        });
    })
    .unwrap();

    // Phase 2: Uninstall in progress blocks install.
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            app.handle_uninstall_driver();
            assert!(app.is_driver_uninstall_in_progress());
            assert!(app.is_driver_operation_in_progress());

            app.handle_install_or_update_driver();
            assert!(!app.is_driver_install_in_progress());
        });
    })
    .unwrap();

    assert_eq!(install_spawn.load(Ordering::SeqCst), 1);
    assert_eq!(uninstall_spawn.load(Ordering::SeqCst), 1);
    assert_eq!(install_sync.load(Ordering::SeqCst), 0);
    assert_eq!(uninstall_sync.load(Ordering::SeqCst), 0);

    uninstall_tx
        .send(GuiDriverUninstallOutcome::Cancelled)
        .unwrap();
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            assert!(app.tick_loading());
            assert!(!app.is_driver_operation_in_progress());
        });
    })
    .unwrap();
}

#[gpui::test]
fn adr0189_i6_async_uninstall_cancel_and_disconnect_preserve_state(cx: &mut gpui::TestAppContext) {
    let install_spawn = Arc::new(AtomicUsize::new(0));
    let install_sync = Arc::new(AtomicUsize::new(0));
    let uninstall_spawn = Arc::new(AtomicUsize::new(0));
    let uninstall_sync = Arc::new(AtomicUsize::new(0));

    let (tx_cancel, rx_cancel) = mpsc::channel();
    let (tx_drop, rx_drop) = mpsc::channel();

    let installer = MockDriverInstaller::new(
        install_spawn,
        install_sync,
        uninstall_spawn,
        uninstall_sync,
        Vec::new(),
        vec![rx_cancel, rx_drop],
    );

    let (window, mut vcx, _hal_dir) =
        open_app_window(cx, "i6", Platform::MacOs, true, Box::new(installer));

    // Case 1: Cancelled preserves installed state and finishes loading tracker.
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            app.handle_uninstall_driver();
            assert_eq!(app.state.loading_tracker.active_count(), 1);
        });
    })
    .unwrap();
    tx_cancel
        .send(GuiDriverUninstallOutcome::Cancelled)
        .unwrap();
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            assert!(app.tick_loading());
            assert_eq!(app.state.loading_tracker.active_count(), 0);
            assert!(!app.is_driver_operation_in_progress());
            assert_eq!(
                app.driver().status().compatibility,
                Compatibility::Compatible
            );
            assert!(
                app.driver()
                    .status_message()
                    .is_some_and(|m| m.contains("cancelled"))
            );
        });
    })
    .unwrap();

    // Case 2: Channel disconnect preserves installed state and finishes loading tracker.
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            app.handle_uninstall_driver();
            assert_eq!(app.state.loading_tracker.active_count(), 1);
        });
    })
    .unwrap();
    drop(tx_drop);
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            assert!(app.tick_loading());
            assert_eq!(app.state.loading_tracker.active_count(), 0);
            assert!(!app.is_driver_operation_in_progress());
            assert_eq!(
                app.driver().status().compatibility,
                Compatibility::Compatible
            );
            assert!(
                app.driver()
                    .status_message()
                    .is_some_and(|m| m.contains("disconnected"))
            );
        });
    })
    .unwrap();
}

#[gpui::test]
fn adr0189_i7_async_uninstall_success_updates_status_and_preflight(cx: &mut gpui::TestAppContext) {
    let install_spawn = Arc::new(AtomicUsize::new(0));
    let install_sync = Arc::new(AtomicUsize::new(0));
    let uninstall_spawn = Arc::new(AtomicUsize::new(0));
    let uninstall_sync = Arc::new(AtomicUsize::new(0));

    let (tx, rx) = mpsc::channel();
    let installer = MockDriverInstaller::new(
        install_spawn,
        install_sync,
        uninstall_spawn.clone(),
        uninstall_sync,
        Vec::new(),
        vec![rx],
    );

    let (window, mut vcx, hal_dir) =
        open_app_window(cx, "i7", Platform::MacOs, true, Box::new(installer));

    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.toggle_settings_panel();
            app.set_settings_tab(SettingsTab::Driver);
            assert_eq!(
                app.driver().status().compatibility,
                Compatibility::Compatible
            );
            app.request_uninstall_driver_consent();
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    let confirm_bounds = vcx
        .debug_bounds("consent-confirm-btn")
        .expect("consent-confirm-btn should be rendered");
    vcx.simulate_click(confirm_bounds.center(), gpui::Modifiers::none());
    vcx.run_until_parked();

    assert_eq!(uninstall_spawn.load(Ordering::SeqCst), 1);

    // Simulate the driver bundle being removed by the privileged CLI command.
    fs::remove_dir_all(hal_dir.join(DRIVER_BUNDLE_NAME)).unwrap();
    tx.send(GuiDriverUninstallOutcome::Uninstalled).unwrap();

    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            assert!(app.tick_loading());
            assert!(!app.is_driver_operation_in_progress());
            assert_eq!(app.state.loading_tracker.active_count(), 0);
            assert_eq!(
                app.driver().status().compatibility,
                Compatibility::NotInstalled
            );
            assert!(
                app.driver()
                    .preflight()
                    .warnings
                    .contains(&PreflightWarning::DriverNotInstalled)
            );
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("settings-driver-status-msg").is_some());
}
