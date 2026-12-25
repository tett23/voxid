//! Integration tests for ADR 0032 (sidebar channel context menu and double-click inline rename).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, VisualTestContext, px, size,
};
use voxid::config::{ChannelGroup, GroupKind, InputDevice, OutputDevice, VoxidConfig};
use voxid::driver::{Compatibility, MicrophonePermission, PreflightReport, SystemAudioPermission};
use voxid::fs as vfs;
use voxid::ui_state::{ChannelId, GroupId, IoDirection, SelectionTarget, UiBlockingReason};
use voxid_gui::app::{ContextMenuState, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0032-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Without warnings, whether or not the audio driver of the OS is installed.
fn preflight_without_warnings() -> PreflightReport {
    PreflightReport {
        compatibility: Compatibility::NotApplicable,
        microphone: MicrophonePermission::NotApplicable,
        system_audio: SystemAudioPermission::NotApplicable,
        warnings: Vec::new(),
        virtual_routing_ready: true,
    }
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("mic-2", "Mic 2"));
    cfg.outputs.push(OutputDevice::new("bus-1", "Bus 1"));
    cfg.groups.push(ChannelGroup {
        id: "grp-a".to_string(),
        name: "Group A".to_string(),
        kind: GroupKind::Dca,
        member_ids: Vec::new(),
        gain_db: 0.0,
        mute: false,
        enabled: true,
        solo: false,
        monitor: false,
        collapsed: false,
    });
    cfg.normalized()
}

#[gpui::test]
fn adr0032_i1_a1_channel_context_menu_open_and_dismiss(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i1-a1");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        let mut app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir);
        // The banner pushes the rows out of the visible part of the sidebar.
        app.driver_mut_for_test()
            .set_preflight_for_test(preflight_without_warnings());
        app
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let input_cid = window
        .read_with(&vcx, |this, _| {
            this.state
                .channels
                .iter()
                .find(|c| c.direction == IoDirection::Input)
                .unwrap()
                .id
        })
        .unwrap();
    let output_cid = window
        .read_with(&vcx, |this, _| {
            this.state
                .channels
                .iter()
                .find(|c| c.direction == IoDirection::Output)
                .unwrap()
                .id
        })
        .unwrap();

    // Initially closed
    window
        .read_with(&vcx, |this, _| {
            assert_eq!(this.active_context_menu(), None);
        })
        .unwrap();

    // Right-click on input channel row opens context menu at cursor and selects channel
    let row_id: &'static str = Box::leak(format!("ch-row-{}", input_cid.0).into_boxed_str());
    let row_bounds = vcx.debug_bounds(row_id).expect("ch-row should be rendered");
    let click_pos = row_bounds.center();
    vcx.simulate_mouse_down(click_pos, MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(click_pos, MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            let expected_x: f32 = click_pos.x.into();
            let expected_y: f32 = click_pos.y.into();
            assert_eq!(
                this.active_context_menu(),
                Some(ContextMenuState::Channel {
                    id: input_cid,
                    x: expected_x,
                    y: expected_y,
                })
            );
            assert_eq!(
                this.state.selected_target,
                Some(SelectionTarget::Channel(input_cid))
            );
        })
        .unwrap();

    // Opening on another channel via right-click replaces the previous context menu
    let out_row_id: &'static str = Box::leak(format!("ch-row-{}", output_cid.0).into_boxed_str());
    let out_pos = vcx
        .debug_bounds(out_row_id)
        .expect("output ch-row should be rendered")
        .center();
    vcx.simulate_mouse_down(out_pos, MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(out_pos, MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            let expected_x: f32 = out_pos.x.into();
            let expected_y: f32 = out_pos.y.into();
            assert_eq!(
                this.active_context_menu(),
                Some(ContextMenuState::Channel {
                    id: output_cid,
                    x: expected_x,
                    y: expected_y,
                })
            );
            assert_eq!(
                this.state.selected_target,
                Some(SelectionTarget::Channel(output_cid))
            );
        })
        .unwrap();

    // Pressing Escape dismisses the context menu
    vcx.dispatch_keystroke(
        window.into(),
        Keystroke {
            modifiers: Modifiers::none(),
            key: "escape".to_string(),
            key_char: None,
        },
    );
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(this.active_context_menu(), None);
        })
        .unwrap();

    // Re-open and dismiss via left-click outside
    window
        .update(&mut vcx, |this, _, cx| {
            this.open_channel_context_menu(input_cid, 100.0, 180.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("channel-context-menu").is_some(),
        "channel-context-menu should be rendered when open"
    );

    vcx.simulate_mouse_down(
        gpui::point(gpui::px(700.0), gpui::px(500.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(this.active_context_menu(), None);
        })
        .unwrap();
}

#[gpui::test]
fn adr0032_i2_a2_channel_context_menu_output_monitor_and_actions(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i2-a2");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let input_cid = window
        .read_with(&vcx, |this, _| {
            this.state
                .channels
                .iter()
                .find(|c| c.direction == IoDirection::Input)
                .unwrap()
                .id
        })
        .unwrap();
    let output_cid = window
        .read_with(&vcx, |this, _| {
            this.state
                .channels
                .iter()
                .find(|c| c.direction == IoDirection::Output)
                .unwrap()
                .id
        })
        .unwrap();

    // Input channel: Monitor must NOT be rendered
    window
        .update(&mut vcx, |this, _, cx| {
            this.open_channel_context_menu(input_cid, 120.0, 200.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("ctx-ch-rename").is_some());
    assert!(vcx.debug_bounds("ctx-ch-enable").is_some());
    // Duplicate ctx-ch-mute removed in favor of unified ctx-ch-enable (ADR 0201).
    assert!(vcx.debug_bounds("ctx-ch-mute").is_none());
    assert!(vcx.debug_bounds("ctx-ch-solo").is_some());
    assert!(vcx.debug_bounds("ctx-ch-monitor").is_none());
    assert!(vcx.debug_bounds("ctx-ch-delete").is_some());

    // Click Mute/Disable -> toggles enabled
    let initial_enabled = window
        .read_with(&vcx, |this, _| {
            this.state.channel(input_cid).unwrap().enabled
        })
        .unwrap();
    let pos = vcx.debug_bounds("ctx-ch-enable").unwrap().center();
    vcx.simulate_click(pos, Modifiers::none());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.state.channel(input_cid).unwrap().enabled,
                !initial_enabled
            );
            assert_eq!(this.active_context_menu(), None);
        })
        .unwrap();

    // Re-open and click unified item again -> toggles enabled back
    window
        .update(&mut vcx, |this, _, cx| {
            this.open_channel_context_menu(input_cid, 120.0, 200.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let pos = vcx.debug_bounds("ctx-ch-enable").unwrap().center();
    vcx.simulate_click(pos, Modifiers::none());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.state.channel(input_cid).unwrap().enabled,
                initial_enabled
            );
            assert_eq!(this.active_context_menu(), None);
        })
        .unwrap();

    // Re-open and click Solo -> toggles solo
    let initial_solo = window
        .read_with(&vcx, |this, _| this.state.channel(input_cid).unwrap().solo)
        .unwrap();
    window
        .update(&mut vcx, |this, _, cx| {
            this.open_channel_context_menu(input_cid, 120.0, 200.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let pos = vcx.debug_bounds("ctx-ch-solo").unwrap().center();
    vcx.simulate_click(pos, Modifiers::none());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert_eq!(this.state.channel(input_cid).unwrap().solo, !initial_solo);
            assert_eq!(this.active_context_menu(), None);
        })
        .unwrap();

    // Re-open and click Rename -> opens inline rename for input_cid
    window
        .update(&mut vcx, |this, _, cx| {
            this.open_channel_context_menu(input_cid, 120.0, 200.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let pos = vcx.debug_bounds("ctx-ch-rename").unwrap().center();
    vcx.simulate_click(pos, Modifiers::none());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert_eq!(this.active_context_menu(), None);
            assert_eq!(
                this.inline_rename.as_ref().map(|r| r.target),
                Some(SelectionTarget::Channel(input_cid))
            );
        })
        .unwrap();

    // Output channel: Monitor IS rendered and toggles output_monitor_enabled
    window
        .update(&mut vcx, |this, _, cx| {
            this.cancel_inline_rename();
            this.open_channel_context_menu(output_cid, 120.0, 240.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("ctx-ch-monitor").is_some());
    let initial_mon = window
        .read_with(&vcx, |this, _| {
            this.output_monitor_enabled
                .get(&output_cid)
                .copied()
                .unwrap_or(false)
        })
        .unwrap();
    let pos = vcx.debug_bounds("ctx-ch-monitor").unwrap().center();
    vcx.simulate_click(pos, Modifiers::none());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.output_monitor_enabled
                    .get(&output_cid)
                    .copied()
                    .unwrap_or(false),
                !initial_mon
            );
            assert_eq!(this.active_context_menu(), None);
        })
        .unwrap();

    // Delete triggers request_delete_channel_consent (does NOT delete immediately)
    window
        .update(&mut vcx, |this, _, cx| {
            this.open_channel_context_menu(input_cid, 120.0, 200.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let pos = vcx.debug_bounds("ctx-ch-delete").unwrap().center();
    vcx.simulate_click(pos, Modifiers::none());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert_eq!(this.active_context_menu(), None);
            assert!(this.state.channel(input_cid).is_some());
            assert_eq!(
                this.ui.consent_prompt().map(|prompt| prompt.reason),
                Some(UiBlockingReason::UserConsentRequired)
            );
        })
        .unwrap();
}

#[gpui::test]
fn adr0032_i3_a3_sidebar_double_click_inline_rename(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i3-a3");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let cid = ChannelId(0);
    let gid = GroupId(0);

    // Single click on channel name selects channel without starting inline rename
    let ch_bounds = vcx
        .debug_bounds("ch-name-0")
        .expect("ch-name-0 should be rendered");
    vcx.simulate_click(ch_bounds.center(), Modifiers::none());
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.state.selected_target,
                Some(SelectionTarget::Channel(cid))
            );
            assert!(this.inline_rename.is_none());
        })
        .unwrap();

    // Double click on channel name starts inline rename and renders sb-rename-input
    let ch_center = vcx.debug_bounds("ch-name-0").unwrap().center();
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: ch_center,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: ch_center,
        modifiers: Modifiers::none(),
        click_count: 2,
    });
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.inline_rename.as_ref().map(|r| r.target),
                Some(SelectionTarget::Channel(cid))
            );
        })
        .unwrap();
    assert!(
        vcx.debug_bounds("sb-rename-input").is_some(),
        "sidebar inline rename input should be rendered"
    );

    // Cancel and test group double-click
    window
        .update(&mut vcx, |this, _, cx| {
            this.cancel_inline_rename();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let grp_center = vcx
        .debug_bounds("grp-name-0")
        .expect("grp-name-0 should be rendered")
        .center();
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: grp_center,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: grp_center,
        modifiers: Modifiers::none(),
        click_count: 2,
    });
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.inline_rename.as_ref().map(|r| r.target),
                Some(SelectionTarget::Group(gid))
            );
        })
        .unwrap();
    assert!(
        vcx.debug_bounds("sb-rename-input").is_some(),
        "sidebar group inline rename input should be rendered"
    );
}

/// Save and Cancel used to be covered by the controls at the end of the sidebar row.
#[gpui::test]
fn adr0032_rename_controls_stay_clear_of_the_row_controls(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("rename-width");
    let cfg_path = dir.join("config.toml");
    let mut cfg = sample_config();
    cfg.inputs[0].name = "A microphone with a name that is much wider than the row".to_string();
    cfg.groups[0].member_ids = vec!["mic-2".to_string()];
    vfs::save_config(&cfg_path, &cfg).unwrap();
    // High enough to show every row without scrolling at text scale 2.0.
    let window = cx.open_window(size(px(1400.0), px(2400.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // (target, the row, its enable toggle or collapse toggle, a control at the end of the row)
    let rows = window
        .read_with(&vcx, |this, _| {
            let mut rows: Vec<_> = this
                .state
                .channels
                .iter()
                .map(|c| {
                    let last = match c.direction {
                        IoDirection::Input => "ch-solo",
                        IoDirection::Output => "ch-mon",
                    };
                    (
                        SelectionTarget::Channel(c.id),
                        "ch-row",
                        "ch-en",
                        last,
                        c.id.0,
                    )
                })
                .collect();
            rows.extend(this.state.groups.iter().map(|g| {
                let id = g.id.0;
                (
                    SelectionTarget::Group(g.id),
                    "group-drop",
                    "grp-collapse",
                    "grp-solo",
                    id,
                )
            }));
            rows
        })
        .unwrap();
    assert_eq!(rows.len(), 4);

    for text_scale in [1.0, 2.0] {
        for (target, row, first, last, id) in &rows {
            let at = format!("{target:?} at text scale {text_scale}");
            let mut bounds = |name: String| vcx.debug_bounds(Box::leak(name.into_boxed_str()));
            assert!(bounds(format!("{last}-{id}")).is_some(), "{at}: before");
            window
                .update(&mut vcx, |this, window, cx| {
                    this.layout_mut_for_test()
                        .edit_for_test(|c| c.ui_text_scale = text_scale);
                    this.begin_inline_rename(*target, window, cx);
                    cx.notify();
                })
                .unwrap();
            vcx.run_until_parked();

            let mut bounds = |name: String| {
                vcx.debug_bounds(Box::leak(name.clone().into_boxed_str()))
                    .unwrap_or_else(|| panic!("{at}: missing `{name}`"))
            };
            let row = bounds(format!("{row}-{id}"));
            let mut placed = vec![bounds(format!("{first}-{id}"))];
            for name in ["sb-rename-input", "sb-rename-save", "sb-rename-cancel"] {
                let b = bounds(name.to_string());
                assert!(
                    b.left() >= row.left() && b.right() <= row.right(),
                    "{at}: `{name}` leaves the row"
                );
                assert!(
                    placed.iter().all(|other| !other.intersects(&b)),
                    "{at}: `{name}` overlaps a control"
                );
                placed.push(b);
            }
            let input_width = f32::from(placed[1].size.width);
            assert!(
                input_width >= 80.0,
                "{at}: the name field is {input_width} px"
            );
            assert!(
                vcx.debug_bounds(Box::leak(format!("{last}-{id}").into_boxed_str()))
                    .is_none(),
                "{at}: the row controls are still drawn"
            );

            let cancel = vcx.debug_bounds("sb-rename-cancel").unwrap().center();
            vcx.simulate_click(cancel, Modifiers::none());
            vcx.run_until_parked();
            window
                .read_with(&vcx, |this, _| {
                    assert!(this.inline_rename.is_none(), "{at}")
                })
                .unwrap();
        }
    }
}
