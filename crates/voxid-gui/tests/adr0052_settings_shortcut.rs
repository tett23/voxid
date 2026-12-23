//! Integration tests for ADR 0052: OS-standard settings shortcut (`Cmd+,` on macOS, `Ctrl+,` elsewhere)
//! (docs/adr/0052-os-standard-settings-shortcut.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{KeyDownEvent, Keystroke, Modifiers, VisualTestContext};
use voxid::config::{InputDevice, OutputDevice, VoiceTuningMode, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::SelectionTarget;
use voxid_gui::app::{
    AssetTextField, DevicePicker, PickerKind, SidebarTab, VoxidApp, is_settings_shortcut,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0052-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn os_settings_modifiers() -> Modifiers {
    #[cfg(target_os = "macos")]
    {
        Modifiers {
            platform: true,
            ..Modifiers::default()
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        Modifiers {
            control: true,
            ..Modifiers::default()
        }
    }
}

fn settings_keystroke() -> Keystroke {
    Keystroke {
        modifiers: os_settings_modifiers(),
        key: ",".to_string(),
        key_char: Some(",".to_string()),
    }
}

fn send_key_down(vcx: &mut VisualTestContext, keystroke: Keystroke) {
    vcx.simulate_event(KeyDownEvent {
        keystroke,
        is_held: false,
        prefer_character_input: false,
    });
    vcx.run_until_parked();
}

#[test]
fn adr0052_i1_settings_shortcut_matches_os_modifier_only() {
    assert!(
        is_settings_shortcut(&settings_keystroke()),
        "OS-standard settings shortcut must match"
    );

    // Opposite primary modifier must not match.
    #[cfg(target_os = "macos")]
    let opposite = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    #[cfg(not(target_os = "macos"))]
    let opposite = Modifiers {
        platform: true,
        ..Modifiers::default()
    };
    assert!(!is_settings_shortcut(&Keystroke {
        modifiers: opposite,
        key: ",".to_string(),
        key_char: Some(",".to_string()),
    }));

    // Unmodified comma must not match.
    assert!(!is_settings_shortcut(&Keystroke {
        modifiers: Modifiers::default(),
        key: ",".to_string(),
        key_char: Some(",".to_string()),
    }));

    // Extra shift or alt modifiers must not match.
    let mut with_shift = os_settings_modifiers();
    with_shift.shift = true;
    assert!(!is_settings_shortcut(&Keystroke {
        modifiers: with_shift,
        key: ",".to_string(),
        key_char: Some(",".to_string()),
    }));

    let mut with_alt = os_settings_modifiers();
    with_alt.alt = true;
    assert!(!is_settings_shortcut(&Keystroke {
        modifiers: with_alt,
        key: ",".to_string(),
        key_char: Some(",".to_string()),
    }));

    let both_primary = Modifiers {
        control: true,
        platform: true,
        ..Modifiers::default()
    };
    assert!(!is_settings_shortcut(&Keystroke {
        modifiers: both_primary,
        key: ",".to_string(),
        key_char: Some(",".to_string()),
    }));

    // Non-comma key with primary modifier must not match.
    assert!(!is_settings_shortcut(&Keystroke {
        modifiers: os_settings_modifiers(),
        key: ".".to_string(),
        key_char: Some(".".to_string()),
    }));
}

#[gpui::test]
async fn adr0052_i1_global_shortcut_toggles_settings_panel(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i1-global");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, window, cx| {
            assert!(!this.ui.is_settings_shown());
            window.focus(&this.root_focus, cx);
        })
        .unwrap();
    vcx.run_until_parked();

    // Open with OS-standard shortcut.
    send_key_down(&mut vcx, settings_keystroke());
    window
        .update(&mut vcx, |this, _window, _cx| {
            assert!(
                this.ui.is_settings_shown(),
                "settings shortcut must open settings panel"
            );
            this.forms_mut_for_test()
                .start_editing(AssetTextField::RecordingOutputDir);
        })
        .unwrap();

    // Close with OS-standard shortcut; also clears RecordingOutputDir focus state.
    send_key_down(&mut vcx, settings_keystroke());
    window
        .update(&mut vcx, |this, _window, _cx| {
            assert!(
                !this.ui.is_settings_shown(),
                "settings shortcut must close settings panel"
            );
            assert_eq!(this.forms().editing(), None);
        })
        .unwrap();

    // Unmodified comma or extra modifiers must not toggle settings panel.
    send_key_down(
        &mut vcx,
        Keystroke {
            modifiers: Modifiers::default(),
            key: ",".to_string(),
            key_char: Some(",".to_string()),
        },
    );
    let mut with_shift = os_settings_modifiers();
    with_shift.shift = true;
    send_key_down(
        &mut vcx,
        Keystroke {
            modifiers: with_shift,
            key: ",".to_string(),
            key_char: Some(",".to_string()),
        },
    );
    window
        .update(&mut vcx, |this, _window, _cx| {
            assert!(!this.ui.is_settings_shown());
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0052_i2_text_input_ignores_modified_comma_shortcut(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i2-inputs");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // 1. Picker search field
    window
        .update(&mut vcx, |this, window, cx| {
            this.ui.open_picker(DevicePicker {
                kind: PickerKind::InputSource,
                replace_channel: None,
            });
            this.picker_search_query = "mic".to_string();
            window.focus(&this.picker_focus, cx);
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    send_key_down(&mut vcx, settings_keystroke());
    window
        .update(&mut vcx, |this, _window, _cx| {
            assert_eq!(this.picker_search_query, "mic");
            assert!(this.ui.is_settings_shown());
            this.ui.close_picker();
        })
        .unwrap();
    send_key_down(&mut vcx, settings_keystroke());
    window
        .update(&mut vcx, |this, _window, _cx| {
            assert!(!this.ui.is_settings_shown());
        })
        .unwrap();

    // 2. Asset search / Recording output directory field
    window
        .update(&mut vcx, |this, window, cx| {
            this.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            this.forms_mut_for_test()
                .start_editing(AssetTextField::SearchQuery);
            this.assets_mut_for_test().type_search_text("bgm");
            window.focus(this.forms().text_focus(), cx);
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    send_key_down(&mut vcx, settings_keystroke());
    window
        .update(&mut vcx, |this, _window, _cx| {
            assert_eq!(this.assets().search_text(), "bgm");
            assert!(this.ui.is_settings_shown());
            this.forms_mut_for_test()
                .start_editing(AssetTextField::RecordingOutputDir);
            this.forms_mut_for_test()
                .set_text_for_test(AssetTextField::RecordingOutputDir, "/tmp/rec".to_string());
        })
        .unwrap();
    send_key_down(&mut vcx, settings_keystroke());
    window
        .update(&mut vcx, |this, _window, _cx| {
            assert_eq!(
                this.forms().text(AssetTextField::RecordingOutputDir),
                "/tmp/rec"
            );
            assert!(!this.ui.is_settings_shown());
        })
        .unwrap();

    // 3. Inline rename field
    window
        .update(&mut vcx, |this, window, cx| {
            this.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Devices);
            let cid = this.state.channels.first().expect("channel must exist").id;
            this.begin_inline_rename(SelectionTarget::Channel(cid), window, cx);
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    send_key_down(&mut vcx, settings_keystroke());
    window
        .update(&mut vcx, |this, _window, _cx| {
            assert_eq!(this.inline_rename.as_ref().unwrap().buffer, "Mic 1");
            assert!(this.ui.is_settings_shown());
            this.cancel_inline_rename();
        })
        .unwrap();
    send_key_down(&mut vcx, settings_keystroke());
    window
        .update(&mut vcx, |this, _window, _cx| {
            assert!(!this.ui.is_settings_shown());
        })
        .unwrap();

    // 4. Profile rename field
    window
        .update(&mut vcx, |this, window, cx| {
            this.bridge_mut()
                .unwrap()
                .create_profile("prof-1", Some("Voice 1"), VoiceTuningMode::Manual)
                .unwrap();
            this.state.right_pane_collapsed = false;
            let fh = cx.focus_handle();
            this.profile_rename = Some(("prof-1".to_string(), "Voice 1".to_string(), fh.clone()));
            window.focus(&fh, cx);
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    send_key_down(&mut vcx, settings_keystroke());
    window
        .update(&mut vcx, |this, _window, _cx| {
            assert_eq!(this.profile_rename.as_ref().unwrap().1, "Voice 1");
            assert!(this.ui.is_settings_shown());
            this.profile_rename = None;
        })
        .unwrap();
    send_key_down(&mut vcx, settings_keystroke());
    window
        .update(&mut vcx, |this, _window, _cx| {
            assert!(!this.ui.is_settings_shown());
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}
