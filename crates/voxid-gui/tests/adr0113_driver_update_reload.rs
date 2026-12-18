//! Integration tests for ADR 0113: Non-blocking io_driver restart after driver install/update (I1, A1).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui::AppContext;
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::driver::{
    DRIVER_BUNDLE_ID, DRIVER_BUNDLE_NAME, GuiDriverInstallOutcome, GuiDriverInstaller,
    MicrophonePermission, MicrophonePermissionProvider, Platform, SHM_PROTOCOL_VERSION,
    SystemAudioPermission, SystemAudioPermissionProvider, SystemSettingsOpener, SystemSettingsPane,
};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0113-gui-{label}-{}-{n}",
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

struct ChannelMockInstaller {
    rx: Option<mpsc::Receiver<GuiDriverInstallOutcome>>,
}

impl GuiDriverInstaller for ChannelMockInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome {
        GuiDriverInstallOutcome::Failed("sync install not expected".to_string())
    }

    fn spawn_install(&mut self) -> Option<mpsc::Receiver<GuiDriverInstallOutcome>> {
        self.rx.take()
    }
}

#[gpui::test]
fn adr0113_i1_a1_driver_install_restarts_io_driver_async_and_recovers(
    cx: &mut gpui::TestAppContext,
) {
    let (tx_ok, rx_ok) = mpsc::channel();
    let dir = temp_dir("reload");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let hal_dir = dir.join("hal");
    fs::create_dir_all(&rt_dir).unwrap();
    fs::create_dir_all(&hal_dir).unwrap();
    save_config(&cfg_path, &sample_config()).unwrap();

    let installed_bundle = write_valid_installed_bundle(&hal_dir);

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        this.bridge_mut().unwrap().set_preflight_environment(
            Platform::MacOs,
            hal_dir.clone(),
            Box::new(MockMicProvider),
            Box::new(MockSysAudioProvider),
            Box::new(ChannelMockInstaller { rx: Some(rx_ok) }),
            Box::new(MockSettingsOpener),
        );
        this.refresh_preflight();

        let bridge = this.bridge_mut().unwrap();
        assert!(
            bridge.has_io_driver(),
            "EmbeddedInGui must start with io_driver"
        );
        assert!(!bridge.is_io_driver_restarting());

        this.handle_install_or_update_driver();
        assert!(this.is_driver_install_in_progress());
    });

    tx_ok
        .send(GuiDriverInstallOutcome::Installed(installed_bundle))
        .unwrap();

    app.update(cx, |this, _cx| {
        assert!(this.tick_ui());
        assert!(!this.is_driver_install_in_progress());

        let bridge = this.bridge_mut().unwrap();
        assert!(
            !bridge.has_io_driver(),
            "io_driver must be moved to background worker on Installed"
        );
        assert!(
            bridge.is_io_driver_restarting(),
            "background driver restart must be active"
        );

        // Triggering another restart while one is in flight sets pending_restart flag.
        bridge.restart_io_driver_async();
        assert!(
            bridge.is_monitor_switch_pending_restart(),
            "concurrent restart must queue monitor_switch_pending_restart"
        );
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let done = app.update(cx, |this, _cx| {
            let _ = this.tick_ui();
            let bridge = this.bridge_mut().unwrap();
            bridge.has_io_driver()
                && !bridge.is_io_driver_restarting()
                && !bridge.is_monitor_switch_pending_restart()
        });
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for async io_driver restart to restore io_driver"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    let _ = fs::remove_dir_all(&dir);
}
