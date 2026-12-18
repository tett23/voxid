use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::driver::{
    DRIVER_BUNDLE_ID, DRIVER_BUNDLE_NAME, GuiDriverInstallOutcome, GuiDriverInstaller,
    MicrophonePermission, MicrophonePermissionProvider, Platform, PreflightWarning,
    SHM_PROTOCOL_VERSION, SystemAudioPermission, SystemAudioPermissionProvider,
    SystemSettingsOpener, SystemSettingsPane,
};
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0014-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_valid_installed_bundle(hal_dir: &std::path::Path) -> PathBuf {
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

struct MockMicProvider {
    status: Rc<RefCell<MicrophonePermission>>,
    next_after_request: MicrophonePermission,
}

impl MicrophonePermissionProvider for MockMicProvider {
    fn authorization_status(&self) -> MicrophonePermission {
        *self.status.borrow()
    }

    fn request_access(&mut self) -> MicrophonePermission {
        *self.status.borrow_mut() = self.next_after_request;
        self.next_after_request
    }
}

struct MockSysAudioProvider {
    status: Rc<RefCell<SystemAudioPermission>>,
    next_after_request: SystemAudioPermission,
}

impl SystemAudioPermissionProvider for MockSysAudioProvider {
    fn authorization_status(&self) -> SystemAudioPermission {
        *self.status.borrow()
    }

    fn request_access(&mut self) -> SystemAudioPermission {
        *self.status.borrow_mut() = self.next_after_request;
        self.next_after_request
    }
}

struct MockDriverInstaller {
    hal_dir: PathBuf,
    cancel_next: bool,
    calls: Rc<RefCell<usize>>,
}

impl GuiDriverInstaller for MockDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome {
        *self.calls.borrow_mut() += 1;
        if self.cancel_next {
            self.cancel_next = false;
            return GuiDriverInstallOutcome::Cancelled;
        }
        let installed = write_valid_installed_bundle(&self.hal_dir);
        GuiDriverInstallOutcome::Installed(installed)
    }
}

struct MockSettingsOpener {
    opened: Rc<RefCell<Vec<SystemSettingsPane>>>,
}

impl SystemSettingsOpener for MockSettingsOpener {
    fn open_pane(&mut self, pane: SystemSettingsPane) -> Result<(), String> {
        self.opened.borrow_mut().push(pane);
        Ok(())
    }
}

#[test]
fn adr0014_i3_i5_a2_gui_install_action_handles_success_and_cancel() {
    let dir = temp_dir("install");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let hal_dir = dir.join("hal");
    fs::create_dir_all(&hal_dir).unwrap();

    let mic_status = Rc::new(RefCell::new(MicrophonePermission::Authorized));
    let sys_status = Rc::new(RefCell::new(SystemAudioPermission::Authorized));
    let install_calls = Rc::new(RefCell::new(0usize));
    let opened_panes = Rc::new(RefCell::new(Vec::new()));

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    bridge.set_preflight_environment(
        Platform::MacOs,
        hal_dir.clone(),
        Box::new(MockMicProvider {
            status: Rc::clone(&mic_status),
            next_after_request: MicrophonePermission::Authorized,
        }),
        Box::new(MockSysAudioProvider {
            status: Rc::clone(&sys_status),
            next_after_request: SystemAudioPermission::Authorized,
        }),
        Box::new(MockDriverInstaller {
            hal_dir: hal_dir.clone(),
            cancel_next: true,
            calls: Rc::clone(&install_calls),
        }),
        Box::new(MockSettingsOpener {
            opened: Rc::clone(&opened_panes),
        }),
    );

    // Startup itself never triggers installer (I3)
    let before = bridge.refresh_preflight();
    assert_eq!(*install_calls.borrow(), 0);
    assert!(
        before
            .warnings
            .contains(&PreflightWarning::DriverNotInstalled)
    );

    // Cancelled install preserves warning (I5)
    let cancelled = bridge.install_or_update_driver();
    assert_eq!(cancelled, GuiDriverInstallOutcome::Cancelled);
    let after_cancel = bridge.refresh_preflight();
    assert!(
        after_cancel
            .warnings
            .contains(&PreflightWarning::DriverNotInstalled)
    );

    // Successful install clears warning (A2)
    let installed = bridge.install_or_update_driver();
    assert!(matches!(installed, GuiDriverInstallOutcome::Installed(_)));
    let after_install = bridge.refresh_preflight();
    assert!(after_install.warnings.is_empty());

    bridge.shutdown().unwrap();
}

#[test]
fn adr0014_i7_a2_permission_actions_and_refresh_clear_resolved_warnings() {
    let dir = temp_dir("perms");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let hal_dir = dir.join("hal");
    fs::create_dir_all(&hal_dir).unwrap();
    write_valid_installed_bundle(&hal_dir);

    let mic_status = Rc::new(RefCell::new(MicrophonePermission::NotDetermined));
    let sys_status = Rc::new(RefCell::new(SystemAudioPermission::Denied));
    let install_calls = Rc::new(RefCell::new(0usize));
    let opened_panes = Rc::new(RefCell::new(Vec::new()));

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    bridge.set_preflight_environment(
        Platform::MacOs,
        hal_dir.clone(),
        Box::new(MockMicProvider {
            status: Rc::clone(&mic_status),
            next_after_request: MicrophonePermission::Authorized,
        }),
        Box::new(MockSysAudioProvider {
            status: Rc::clone(&sys_status),
            next_after_request: SystemAudioPermission::Authorized,
        }),
        Box::new(MockDriverInstaller {
            hal_dir,
            cancel_next: false,
            calls: Rc::clone(&install_calls),
        }),
        Box::new(MockSettingsOpener {
            opened: Rc::clone(&opened_panes),
        }),
    );

    let initial = bridge.refresh_preflight();
    assert!(
        initial
            .warnings
            .contains(&PreflightWarning::MicrophonePermissionNotAuthorized(
                MicrophonePermission::NotDetermined
            ))
    );
    assert!(
        initial
            .warnings
            .contains(&PreflightWarning::SystemAudioPermissionNotAuthorized(
                SystemAudioPermission::Denied
            ))
    );

    // Request microphone access clears mic warning
    assert_eq!(
        bridge.request_microphone_access(),
        MicrophonePermission::Authorized
    );
    let after_mic = bridge.refresh_preflight();
    assert!(
        !after_mic
            .warnings
            .iter()
            .any(|w| matches!(w, PreflightWarning::MicrophonePermissionNotAuthorized(_)))
    );

    // Open system settings records ScreenAndSystemAudio pane, then user grants permission & refreshes
    bridge.open_system_audio_settings().unwrap();
    bridge.open_microphone_settings().unwrap();
    assert_eq!(
        *opened_panes.borrow(),
        vec![
            SystemSettingsPane::ScreenAndSystemAudio,
            SystemSettingsPane::Microphone
        ]
    );

    *sys_status.borrow_mut() = SystemAudioPermission::Authorized;
    let final_report = bridge.refresh_preflight();
    assert!(final_report.warnings.is_empty());

    bridge.shutdown().unwrap();
}
