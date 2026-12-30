//! Integration tests for root ADR 0191: Windows terminal-free GUI execution,
//! zero shell spawns, Windows preflight warning copy, and shared driver settings UI.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, VisualTestContext};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::driver::inspect::{
    MockWindowsDriverProbe, MockWindowsElevationLauncher, WindowsDriverInstaller,
};
use voxid::driver::{
    BundleSearchContext, Compatibility, DriverBundleInfo, DriverInstallState,
    ElevationLaunchOutcome, GuiDriverInstallOutcome, GuiDriverInstaller, GuiDriverUninstallOutcome,
    MicrophonePermission, MicrophonePermissionProvider, Platform, PreflightWarning,
    SHM_PROTOCOL_VERSION, SystemAudioPermission, SystemAudioPermissionProvider,
    SystemSettingsOpener, SystemSettingsPane, WINDOWS_INSTALLER_MSI_NAME,
    format_preflight_warning_for, format_preflight_warning_for_gui,
};
use voxid::fs::save_config;
use voxid::ui_state::{ConsentAction, ConsentPromptState};
use voxid_gui::app::{SettingsTab, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0191-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn strip_cfg_test_tail(src: &str) -> &str {
    // Only inspect production code sections to avoid matching test assertions on forbidden names.
    src.find("#[cfg(test)]\nmod tests")
        .map_or(src, |idx| &src[..idx])
}

#[test]
fn adr0191_i1_a1_gui_declares_windows_subsystem_and_forbids_shell_spawns() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let main_rs =
        fs::read_to_string(root.join("crates/voxid-gui/src/main.rs")).expect("read main.rs");
    assert!(
        main_rs.contains(
            r#"#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]"#
        ),
        "voxid-gui/src/main.rs must declare windows_subsystem = \"windows\" on Windows outside tests"
    );

    let bridge_rs = fs::read_to_string(root.join("crates/voxid-gui/src/bridge/ipc.rs"))
        .expect("read bridge/ipc.rs");
    assert!(
        bridge_rs.contains("CREATE_NO_WINDOW") && bridge_rs.contains("0x0800_0000"),
        "voxid-gui/src/bridge/ipc.rs must apply CREATE_NO_WINDOW (0x0800_0000) to Windows child processes"
    );

    let detached_rs =
        fs::read_to_string(root.join("crates/voxid/src/detached.rs")).expect("read detached.rs");
    assert!(
        detached_rs.contains("CREATE_NO_WINDOW"),
        "voxid/src/detached.rs must keep CREATE_NO_WINDOW for detached daemon and player spawns"
    );
    for user in ["voxid-cli/src/daemon_cmd.rs", "voxid/src/player/client.rs"] {
        let text = fs::read_to_string(root.join("crates").join(user)).expect(user);
        assert!(text.contains("detached::detach("), "{user} must use it");
    }

    let forbidden = [
        ["cm", "d.exe"].concat(),
        ["power", "shell.exe"].concat(),
        ["pnp", "util.exe"].concat(),
    ];

    let mut files = Vec::new();
    collect_rs_files(&root.join("crates/voxid-gui/src"), &mut files);
    collect_rs_files(&root.join("crates/voxid/src/driver"), &mut files);
    files.push(root.join("crates/voxid/src/backend/windows.rs"));

    for path in files {
        let content = fs::read_to_string(&path).expect("read source");
        let prod = strip_cfg_test_tail(&content);
        let lower = prod.to_ascii_lowercase();
        for needle in &forbidden {
            assert!(
                !lower.contains(needle),
                "forbidden shell/console tool `{needle}` found in {}",
                path.display()
            );
        }
    }
}

struct NoopMic;
impl MicrophonePermissionProvider for NoopMic {
    fn authorization_status(&self) -> MicrophonePermission {
        MicrophonePermission::NotApplicable
    }
    fn request_access(&mut self) -> MicrophonePermission {
        MicrophonePermission::NotApplicable
    }
}

struct NoopSysAudio;
impl SystemAudioPermissionProvider for NoopSysAudio {
    fn authorization_status(&self) -> SystemAudioPermission {
        SystemAudioPermission::NotApplicable
    }
    fn request_access(&mut self) -> SystemAudioPermission {
        SystemAudioPermission::NotApplicable
    }
}

struct NoopSettingsOpener;
impl SystemSettingsOpener for NoopSettingsOpener {
    fn open_pane(&mut self, _pane: SystemSettingsPane) -> Result<(), String> {
        Ok(())
    }
}

struct SyncWindowsInstaller {
    inner: WindowsDriverInstaller,
}

impl GuiDriverInstaller for SyncWindowsInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome {
        self.inner.install_driver()
    }
    fn uninstall_driver(&mut self) -> GuiDriverUninstallOutcome {
        self.inner.uninstall_driver()
    }
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg
}

#[gpui::test]
fn adr0191_i7_a3_windows_preflight_and_uninstall_ui_have_no_terminal_copy(
    cx: &mut gpui::TestAppContext,
) {
    let warnings = [
        PreflightWarning::DriverNotInstalled,
        PreflightWarning::DriverProtocolMismatch {
            driver: SHM_PROTOCOL_VERSION - 1,
            engine: SHM_PROTOCOL_VERSION,
        },
    ];
    for w in &warnings {
        let cli = format_preflight_warning_for(Platform::Windows, w);
        let gui = format_preflight_warning_for_gui(Platform::Windows, w);
        for msg in [&cli, &gui] {
            assert!(
                !msg.contains("sudo "),
                "Windows warning must not contain `sudo `: {msg}"
            );
            assert!(
                !msg.contains("Voxid.driver"),
                "Windows warning must not contain `Voxid.driver`: {msg}"
            );
            assert!(
                msg.contains("Settings -> Driver"),
                "Windows warning must guide user to Settings -> Driver: {msg}"
            );
        }
    }
    assert!(
        format_preflight_warning_for_gui(Platform::Windows, &PreflightWarning::DriverNotInstalled)
            .contains("Install Driver")
    );
    assert!(
        format_preflight_warning_for_gui(
            Platform::Windows,
            &PreflightWarning::DriverProtocolMismatch {
                driver: SHM_PROTOCOL_VERSION - 1,
                engine: SHM_PROTOCOL_VERSION,
            }
        )
        .contains("Update Driver")
    );

    let win_prompt = ConsentPromptState::uninstall_driver_for(Platform::Windows);
    assert_eq!(win_prompt.action, ConsentAction::UninstallDriver);
    assert!(
        !win_prompt.message.contains("Voxid.driver")
            && !win_prompt.message.contains("coreaudiod")
            && win_prompt.message.contains("Windows"),
        "Windows uninstall consent prompt must be platform-specific: {}",
        win_prompt.message
    );

    // Exercise GuiEngineBridge + MockWindowsDriverProbe + SettingsTab::Driver + ConsentAction::UninstallDriver.
    let dir = temp_dir("i7");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    let installer_path = dir.join(WINDOWS_INSTALLER_MSI_NAME);
    fs::create_dir_all(&rt_dir).unwrap();
    fs::write(&installer_path, b"msi-placeholder").unwrap();
    save_config(&cfg_path, &sample_config()).unwrap();

    let mismatch_state = DriverInstallState::Installed(DriverBundleInfo {
        path: installer_path.clone(),
        bundle_id: "com.github.tett23.voxid.windows-driver".to_string(),
        version: "0.9.0".to_string(),
        protocol_version: SHM_PROTOCOL_VERSION - 1,
    });

    let _launcher_marker = Arc::new(());
    let launcher = MockWindowsElevationLauncher {
        requests: Vec::new(),
        next_outcome: Some(ElevationLaunchOutcome::Succeeded(installer_path.clone())),
    };
    let installer = SyncWindowsInstaller {
        inner: WindowsDriverInstaller::new(
            Box::new(launcher),
            BundleSearchContext {
                env_override: Some(installer_path.clone()),
                exe_path: None,
                cwd: Some(dir.clone()),
            },
        ),
    };

    let window = cx.add_window(|_window, cx| {
        let mut app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir);
        let bridge = app.bridge_mut().expect("bridge present");
        bridge.set_preflight_environment(
            Platform::Windows,
            PathBuf::new(),
            Box::new(NoopMic),
            Box::new(NoopSysAudio),
            Box::new(installer),
            Box::new(NoopSettingsOpener),
        );
        bridge.set_windows_driver_probe(Some(Box::new(MockWindowsDriverProbe {
            state: mismatch_state.clone(),
        })));
        app.refresh_preflight();
        app
    });

    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            assert_eq!(app.driver().platform(), Platform::Windows);
            assert_eq!(
                app.driver().status().compatibility,
                Compatibility::ProtocolMismatch {
                    driver: SHM_PROTOCOL_VERSION - 1,
                    engine: SHM_PROTOCOL_VERSION,
                }
            );
            assert!(app.driver().preflight().warnings.iter().any(|w| matches!(
                w,
                PreflightWarning::DriverProtocolMismatch { driver, engine }
                    if *driver == SHM_PROTOCOL_VERSION - 1 && *engine == SHM_PROTOCOL_VERSION
            )));
            for w in &app.driver().preflight().warnings {
                let text = format_preflight_warning_for_gui(app.driver().platform(), w);
                assert!(!text.contains("sudo "));
                assert!(!text.contains("Voxid.driver"));
            }

            // Open Settings -> Driver and request uninstall consent modal.
            app.toggle_settings_panel();
            app.set_settings_tab(SettingsTab::Driver);
            app.request_uninstall_driver_consent();
            let prompt = app.ui.consent_prompt().expect("consent prompt open");
            assert_eq!(prompt.action, ConsentAction::UninstallDriver);
            assert!(!prompt.message.contains("Voxid.driver"));
            assert!(!prompt.message.contains("coreaudiod"));
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("settings-nav-driver").is_some());
    assert!(vcx.debug_bounds("settings-pane-driver").is_some());
    let confirm_bounds = vcx
        .debug_bounds("consent-confirm-btn")
        .expect("consent-confirm-btn should be rendered");
    vcx.simulate_click(confirm_bounds.center(), gpui::Modifiers::none());
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            assert!(app.ui.consent_prompt().is_none());
            assert!(
                app.driver()
                    .status_message()
                    .is_some_and(|m| m.to_ascii_lowercase().contains("uninstalled")),
                "expected uninstalled status message, got {:?}",
                app.driver().status_message()
            );
        });
    })
    .unwrap();

    // Verify CI workflow runs this exact test target on windows-latest.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let ci_yml = fs::read_to_string(root.join(".github/workflows/ci.yml")).expect("read ci.yml");
    assert!(
        ci_yml.contains("cargo test -p voxid-gui --test adr0191_windows_terminal_free"),
        "ci.yml windows-test job must run adr0191_windows_terminal_free"
    );
}
