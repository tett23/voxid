//! Integration tests for ADR 0062: Async Driver Install & Non-Blocking UI (I1..I4, A1..A3).

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use gpui::AppContext;
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::driver::{
    DRIVER_BUNDLE_ID, DRIVER_BUNDLE_NAME, GuiDriverInstallOutcome, GuiDriverInstaller,
    MicrophonePermission, MicrophonePermissionProvider, Platform, PreflightWarning,
    SHM_PROTOCOL_VERSION, SystemAudioPermission, SystemAudioPermissionProvider,
    SystemSettingsOpener, SystemSettingsPane,
};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0062-gui-{label}-{}-{n}",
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

/// Async mock installer whose `spawn_install` hands out a receiver from a pre-queued channel.
struct AsyncMockDriverInstaller {
    spawn_calls: Arc<AtomicUsize>,
    sync_calls: Arc<AtomicUsize>,
    pending_rxs: Vec<mpsc::Receiver<GuiDriverInstallOutcome>>,
}

impl AsyncMockDriverInstaller {
    fn new(
        spawn_calls: Arc<AtomicUsize>,
        sync_calls: Arc<AtomicUsize>,
        pending_rxs: Vec<mpsc::Receiver<GuiDriverInstallOutcome>>,
    ) -> Self {
        Self {
            spawn_calls,
            sync_calls,
            pending_rxs,
        }
    }
}

impl GuiDriverInstaller for AsyncMockDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome {
        self.sync_calls.fetch_add(1, Ordering::SeqCst);
        GuiDriverInstallOutcome::Failed("sync fallback should not be called".to_string())
    }

    fn spawn_install(&mut self) -> Option<mpsc::Receiver<GuiDriverInstallOutcome>> {
        self.spawn_calls.fetch_add(1, Ordering::SeqCst);
        if self.pending_rxs.is_empty() {
            None
        } else {
            Some(self.pending_rxs.remove(0))
        }
    }
}

/// `!Send` synchronous mock installer (mirrors `adr0014_gui_driver_actions::MockDriverInstaller`).
struct SyncNonSendMockInstaller {
    hal_dir: PathBuf,
    calls: Rc<RefCell<usize>>,
}

impl GuiDriverInstaller for SyncNonSendMockInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome {
        *self.calls.borrow_mut() += 1;
        let installed = write_valid_installed_bundle(&self.hal_dir);
        GuiDriverInstallOutcome::Installed(installed)
    }
}

fn setup_app_with_installer(
    cx: &mut gpui::TestAppContext,
    label: &str,
    installer: Box<dyn GuiDriverInstaller>,
) -> (gpui::Entity<VoxidApp>, PathBuf) {
    let dir = temp_dir(label);
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let hal_dir = dir.join("hal");
    fs::create_dir_all(&rt_dir).unwrap();
    fs::create_dir_all(&hal_dir).unwrap();
    save_config(&cfg_path, &sample_config()).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        this.bridge_mut().unwrap().set_preflight_environment(
            Platform::MacOs,
            hal_dir.clone(),
            Box::new(MockMicProvider),
            Box::new(MockSysAudioProvider),
            installer,
            Box::new(MockSettingsOpener),
        );
        this.refresh_preflight();
    });
    (app, hal_dir)
}

#[gpui::test]
fn adr0062_i1_i3_a1_async_driver_install_nonblocking_and_poll(cx: &mut gpui::TestAppContext) {
    let (tx_ok, rx_ok) = mpsc::channel();
    let (tx_cancel, rx_cancel) = mpsc::channel();
    let (tx_missing, rx_missing) = mpsc::channel();
    let (tx_failed, rx_failed) = mpsc::channel();
    let (tx_drop, rx_drop) = mpsc::channel::<GuiDriverInstallOutcome>();

    let spawn_calls = Arc::new(AtomicUsize::new(0));
    let sync_calls = Arc::new(AtomicUsize::new(0));
    let installer = AsyncMockDriverInstaller::new(
        Arc::clone(&spawn_calls),
        Arc::clone(&sync_calls),
        vec![rx_cancel, rx_missing, rx_failed, rx_drop, rx_ok],
    );

    let (app, hal_dir) = setup_app_with_installer(cx, "a1", Box::new(installer));

    // 1. Cancelled outcome
    app.update(cx, |this, _cx| {
        assert!(
            this.driver()
                .preflight()
                .warnings
                .contains(&PreflightWarning::DriverNotInstalled)
        );
        this.handle_install_or_update_driver();
        assert!(this.is_driver_install_in_progress());
        assert!(this.state.loading_tracker.active_count() >= 1);
        assert_eq!(spawn_calls.load(Ordering::SeqCst), 1);
        assert_eq!(sync_calls.load(Ordering::SeqCst), 0);

        // Before 500 ms and without result: tick_loading returns false.
        assert!(!this.tick_loading());
        assert!(this.is_driver_install_in_progress());

        // After 500 ms without result: spinner becomes visible and tick_loading returns true.
        std::thread::sleep(Duration::from_millis(520));
        assert!(this.tick_loading());
        assert!(this.is_driver_install_in_progress());

        // Send Cancelled -> tick_ui/tick_loading completes operation and updates message.
        tx_cancel.send(GuiDriverInstallOutcome::Cancelled).unwrap();
        assert!(this.tick_ui());
        assert!(!this.is_driver_install_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), 0);
        assert_eq!(
            this.driver().status_message(),
            Some("Driver installation cancelled.")
        );
        assert!(
            this.driver()
                .preflight()
                .warnings
                .contains(&PreflightWarning::DriverNotInstalled)
        );
    });

    // 2. BundleMissing outcome
    app.update(cx, |this, _cx| {
        this.handle_install_or_update_driver();
        assert!(this.is_driver_install_in_progress());
        tx_missing
            .send(GuiDriverInstallOutcome::BundleMissing {
                searched_paths: vec![PathBuf::from("/tmp/missing/Voxid.driver")],
            })
            .unwrap();
        assert!(this.tick_loading());
        assert!(!this.is_driver_install_in_progress());
        assert!(
            this.driver()
                .status_message()
                .unwrap_or("")
                .contains("Voxid.driver bundle not found")
        );
    });

    // 3. Failed outcome
    app.update(cx, |this, _cx| {
        this.handle_install_or_update_driver();
        tx_failed
            .send(GuiDriverInstallOutcome::Failed("boom".to_string()))
            .unwrap();
        assert!(this.tick_loading());
        assert!(!this.is_driver_install_in_progress());
        assert_eq!(
            this.driver().status_message(),
            Some("Driver install failed: boom")
        );
    });

    // 4. Disconnected channel (worker panic / dropped sender)
    app.update(cx, |this, _cx| {
        this.handle_install_or_update_driver();
        drop(tx_drop);
        assert!(this.tick_loading());
        assert!(!this.is_driver_install_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), 0);
        assert!(this.driver().status_message().is_some());
    });

    // 5. Installed outcome clears warning and status message
    app.update(cx, |this, _cx| {
        this.handle_install_or_update_driver();
        let installed = write_valid_installed_bundle(&hal_dir);
        tx_ok
            .send(GuiDriverInstallOutcome::Installed(installed))
            .unwrap();
        assert!(this.tick_loading());
        assert!(!this.is_driver_install_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), 0);
        assert_eq!(this.driver().status_message(), None);
        assert_eq!(this.last_error, None);
        assert!(
            !this
                .driver()
                .preflight()
                .warnings
                .contains(&PreflightWarning::DriverNotInstalled)
        );
    });

    // 6. bridge == None early return does not start loading_tracker
    app.update(cx, |this, _cx| {
        this.detach_bridge_for_test();
        this.handle_install_or_update_driver();
        assert!(!this.is_driver_install_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), 0);
    });
}

#[gpui::test]
fn adr0062_i2_a2_double_click_guard_ignores_reentry_until_finished(cx: &mut gpui::TestAppContext) {
    let (tx1, rx1) = mpsc::channel();
    let (tx2, rx2) = mpsc::channel();
    let spawn_calls = Arc::new(AtomicUsize::new(0));
    let sync_calls = Arc::new(AtomicUsize::new(0));
    let installer = AsyncMockDriverInstaller::new(
        Arc::clone(&spawn_calls),
        Arc::clone(&sync_calls),
        vec![rx1, rx2],
    );

    let (app, hal_dir) = setup_app_with_installer(cx, "a2", Box::new(installer));

    app.update(cx, |this, _cx| {
        this.handle_install_or_update_driver();
        assert!(this.is_driver_install_in_progress());
        let count_after_first = this.state.loading_tracker.active_count();
        assert_eq!(count_after_first, 1);
        assert_eq!(spawn_calls.load(Ordering::SeqCst), 1);

        // Re-entry while in progress must be ignored.
        this.handle_install_or_update_driver();
        this.handle_install_or_update_driver();
        assert_eq!(spawn_calls.load(Ordering::SeqCst), 1);
        assert_eq!(this.state.loading_tracker.active_count(), 1);

        // Finish first operation.
        tx1.send(GuiDriverInstallOutcome::Cancelled).unwrap();
        assert!(this.tick_loading());
        assert!(!this.is_driver_install_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), 0);

        // Second invocation is accepted once the first has finished.
        this.handle_install_or_update_driver();
        assert!(this.is_driver_install_in_progress());
        assert_eq!(spawn_calls.load(Ordering::SeqCst), 2);
        let installed = write_valid_installed_bundle(&hal_dir);
        tx2.send(GuiDriverInstallOutcome::Installed(installed))
            .unwrap();
        assert!(this.tick_loading());
        assert!(!this.is_driver_install_in_progress());
    });
}

#[gpui::test]
fn adr0062_i4_a3_sync_mock_installer_completes_synchronously(cx: &mut gpui::TestAppContext) {
    let calls = Rc::new(RefCell::new(0usize));
    let dir = temp_dir("a3");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let hal_dir = dir.join("hal");
    fs::create_dir_all(&rt_dir).unwrap();
    fs::create_dir_all(&hal_dir).unwrap();
    save_config(&cfg_path, &sample_config()).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        this.bridge_mut().unwrap().set_preflight_environment(
            Platform::MacOs,
            hal_dir,
            Box::new(MockMicProvider),
            Box::new(MockSysAudioProvider),
            Box::new(SyncNonSendMockInstaller {
                hal_dir: dir.join("hal"),
                calls: Rc::clone(&calls),
            }),
            Box::new(MockSettingsOpener),
        );
        this.refresh_preflight();
        assert!(
            this.driver()
                .preflight()
                .warnings
                .contains(&PreflightWarning::DriverNotInstalled)
        );

        this.handle_install_or_update_driver();
        assert_eq!(*calls.borrow(), 1);
        assert!(!this.is_driver_install_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), 0);
        assert_eq!(this.driver().status_message(), None);
        assert!(
            !this
                .driver()
                .preflight()
                .warnings
                .contains(&PreflightWarning::DriverNotInstalled)
        );
    });
}
