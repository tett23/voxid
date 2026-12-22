//! Integration tests for root ADR 0202 GUI onboarding wizard, Settings -> Advanced
//! integrated uninstall route, consent checkbox default, and OverlayState restoration.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, VisualTestContext};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::driver::Platform;
use voxid::fs::save_config;
use voxid::install::OnboardingCompletionMarker;
use voxid::ui_state::ConsentAction;
use voxid_gui::app::{
    EscapeOutcome, OnboardingStep, OverlayKind, OverlayState, SettingsTab, VoxidApp,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0202-gui-{label}-{}-{n}",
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

fn open_app(
    cx: &mut gpui::TestAppContext,
    label: &str,
) -> (gpui::AnyWindowHandle, VisualTestContext, PathBuf) {
    let dir = temp_dir(label);
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
    });
    let vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    (window.into(), vcx, dir)
}

#[gpui::test]
fn adr0202_a2_onboarding_wizard_runs_and_skips_when_ready(cx: &mut gpui::TestAppContext) {
    let (window, mut vcx, dir) = open_app(cx, "onboarding");

    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            // Virtual I/O already ready -> never opens.
            assert!(!app.maybe_open_onboarding_wizard(true, None));
            assert_eq!(app.active_overlay_kind(), OverlayKind::None);

            // Already completed or skipped -> never opens.
            let done = OnboardingCompletionMarker {
                completed: true,
                skipped: false,
                engine_version: voxid::VERSION.to_string(),
            };
            assert!(!app.maybe_open_onboarding_wizard(false, Some(&done)));

            let skipped = OnboardingCompletionMarker {
                completed: false,
                skipped: true,
                engine_version: voxid::VERSION.to_string(),
            };
            assert!(!app.maybe_open_onboarding_wizard(false, Some(&skipped)));

            // Not ready and no marker -> opens wizard.
            assert!(app.maybe_open_onboarding_wizard(false, None));
            assert_eq!(app.active_overlay_kind(), OverlayKind::OnboardingWizard);
            assert_eq!(
                app.onboarding_wizard.as_ref().unwrap().step,
                OnboardingStep::WelcomeAndDriver
            );
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("onboarding-wizard-card").is_some());
    assert!(vcx.debug_bounds("onboarding-next-btn").is_some());
    assert!(vcx.debug_bounds("onboarding-skip-btn").is_some());

    // Advance through steps to completion.
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.advance_onboarding_step();
            assert_eq!(
                app.onboarding_wizard.as_ref().unwrap().step,
                OnboardingStep::ResidentDaemonOption
            );
            app.toggle_onboarding_install_daemon();
            assert!(app.onboarding_wizard.as_ref().unwrap().install_daemon);
            app.advance_onboarding_step();
            assert_eq!(
                app.onboarding_wizard.as_ref().unwrap().step,
                OnboardingStep::HealthCheckResult
            );
            app.advance_onboarding_step();
            assert_eq!(app.active_overlay_kind(), OverlayKind::None);
            cx.notify();
        });
    })
    .unwrap();

    // Completion marker persisted on disk.
    let marker_path = dir.join(voxid::install::ONBOARDING_STATE_FILENAME);
    assert!(marker_path.is_file());
    let loaded = voxid::install::load_onboarding_marker(&dir.join("config.toml")).unwrap();
    assert!(loaded.completed);
    assert!(!loaded.skipped);

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0202_a2_settings_advanced_uninstall_route_and_settings_restore(
    cx: &mut gpui::TestAppContext,
) {
    let (window, mut vcx, dir) = open_app(cx, "adv-route");

    // Settings -> Driver must NOT contain settings-app-uninstall-btn.
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.toggle_settings_panel();
            app.set_settings_tab(SettingsTab::Driver);
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("settings-driver-uninstall-btn").is_some());
    assert!(vcx.debug_bounds("settings-app-uninstall-btn").is_none());

    // Settings -> Advanced MUST contain the single settings-app-uninstall-btn.
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.set_settings_tab(SettingsTab::Advanced);
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();
    let app_uninstall_bounds = vcx
        .debug_bounds("settings-app-uninstall-btn")
        .expect("settings-app-uninstall-btn must be rendered on SettingsTab::Advanced");
    vcx.simulate_click(app_uninstall_bounds.center(), gpui::Modifiers::none());
    vcx.run_until_parked();

    // Consent modal opens WITH Settings -> Advanced rendered underneath.
    assert!(vcx.debug_bounds("settings-panel-modal").is_some());
    assert!(vcx.debug_bounds("consent-modal-card").is_some());
    assert!(
        vcx.debug_bounds("consent-remove-user-data-checkbox")
            .is_some()
    );

    // Cancel restores OverlayState::Settings { tab: SettingsTab::Advanced }.
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            assert_eq!(app.handle_escape_key(), EscapeOutcome::ClosedOverlay);
            assert!(matches!(
                app.active_overlay(),
                OverlayState::Settings {
                    tab: SettingsTab::Advanced
                }
            ));
            assert!(matches!(
                app.ui.overlay,
                OverlayState::Settings {
                    tab: SettingsTab::Advanced
                }
            ));
            cx.notify();
        });
    })
    .unwrap();

    // Re-open and confirm also restores OverlayState::Settings { tab: SettingsTab::Advanced }.
    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.request_uninstall_application_consent();
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();
    let confirm_bounds = vcx
        .debug_bounds("consent-confirm-btn")
        .expect("consent-confirm-btn must be rendered");
    vcx.simulate_click(confirm_bounds.center(), gpui::Modifiers::none());
    vcx.run_until_parked();

    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            assert!(app.state.consent_prompt.is_none());
            assert!(matches!(
                app.active_overlay(),
                OverlayState::Settings {
                    tab: SettingsTab::Advanced
                }
            ));
            assert!(matches!(
                app.ui.overlay,
                OverlayState::Settings {
                    tab: SettingsTab::Advanced
                }
            ));
        });
    })
    .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0202_i8_a2_uninstall_application_modal_defaults_to_preserve_user_data(
    cx: &mut gpui::TestAppContext,
) {
    let (window, mut vcx, dir) = open_app(cx, "defaults");

    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.driver_mut_for_test()
                .set_platform_for_test(Platform::MacOs);
            app.toggle_settings_panel();
            app.set_settings_tab(SettingsTab::Advanced);
            app.request_uninstall_application_consent();
            let prompt = app
                .state
                .consent_prompt
                .as_ref()
                .expect("consent prompt should be present");
            assert_eq!(
                prompt.action,
                ConsentAction::UninstallApplication {
                    remove_user_data: false
                }
            );
            assert!(!prompt.message.to_ascii_lowercase().contains("sudo"));
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    // Clicking the checkbox toggles remove_user_data to true.
    let cb_bounds = vcx
        .debug_bounds("consent-remove-user-data-checkbox")
        .expect("checkbox must be rendered");
    vcx.simulate_click(cb_bounds.center(), gpui::Modifiers::none());
    vcx.run_until_parked();

    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            let prompt = app.state.consent_prompt.as_ref().unwrap();
            assert_eq!(
                prompt.action,
                ConsentAction::UninstallApplication {
                    remove_user_data: true
                }
            );
        });
    })
    .unwrap();

    // Clicking again toggles back to false.
    vcx.simulate_click(cb_bounds.center(), gpui::Modifiers::none());
    vcx.run_until_parked();

    vcx.update_window(window, |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, _cx| {
            let prompt = app.state.consent_prompt.as_ref().unwrap();
            assert_eq!(
                prompt.action,
                ConsentAction::UninstallApplication {
                    remove_user_data: false
                }
            );
        });
    })
    .unwrap();

    let _ = fs::remove_dir_all(&dir);
}
