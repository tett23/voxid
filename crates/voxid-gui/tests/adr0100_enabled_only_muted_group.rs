//! Integration tests for ADR 0100: Enabled Only waveform excludes disabled or muted group
//! (docs/adr/0100-enabled-only-waveform-excludes-muted-group.md).

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{ChannelGroup, GroupKind, InputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::{
    ChannelId, GroupId, SelectionTarget, SnapshotId, VoxidShellState, WaveformEmptyState,
    WaveformScope,
};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx100-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0100_i1_sync_into_shell_state_propagates_group_mute() {
    let dir = temp_dir("m");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");

    let mut cfg = VoxidConfig::default();
    let mut mic1 = InputDevice::new("in-1", "Mic 1");
    mic1.enabled = true;
    cfg.inputs.push(mic1);

    let mut grp = ChannelGroup::new("grp-1", "Voices", GroupKind::Link);
    grp.enabled = true;
    grp.mute = true;
    grp.member_ids.push("in-1".to_string());
    cfg.groups.push(grp);

    save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    let mut state = VoxidShellState::new(
        SnapshotId("snap-0".to_string()),
        Vec::new(),
        bridge.status(),
    );
    let mut monitors = HashMap::new();
    bridge.sync_into_shell_state(&mut state, &mut monitors);

    let gid = GroupId(0);
    let group = state.group(gid).expect("synced group must exist");
    assert!(group.enabled);
    assert!(group.mute);
    assert!(!state.is_group_effectively_enabled(gid));

    state.waveform_scope = WaveformScope::EnabledOnly;
    assert!(state.visible_waveform_channels().is_empty());
    assert_eq!(
        state.waveform_empty_state(),
        WaveformEmptyState::NoEnabledChannels
    );

    bridge.shutdown().unwrap();
}

#[gpui::test]
fn adr0100_i1_i2_i3_a1_a2_a3_group_toggle_updates_enabled_only_waveform_list(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("group-toggle");
    let cfg_path = dir.join("config.toml");

    let mut cfg = VoxidConfig::default();
    let mut mic1 = InputDevice::new("in-1", "Mic 1");
    mic1.enabled = true;
    let mut mic2 = InputDevice::new("in-2", "Mic 2");
    mic2.enabled = false;
    cfg.inputs.push(mic1);
    cfg.inputs.push(mic2);

    let mut grp = ChannelGroup::new("grp-1", "Voices", GroupKind::Link);
    grp.enabled = true;
    grp.mute = false;
    grp.member_ids.push("in-1".to_string());
    grp.member_ids.push("in-2".to_string());
    cfg.groups.push(grp);

    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let gid = GroupId(0);

    // Switch to EnabledOnly: only Mic 1 (ChannelId(0)) is visible
    window
        .update(&mut vcx, |app, _window, cx| {
            app.state.toggle_waveform_enabled_only();
            assert_eq!(app.state.waveform_scope, WaveformScope::EnabledOnly);
            let visible: Vec<ChannelId> = app
                .state
                .visible_waveform_channels()
                .into_iter()
                .map(|c| c.id)
                .collect();
            assert_eq!(visible, vec![ChannelId(0)]);
            assert_eq!(app.state.waveform_empty_state(), WaveformEmptyState::None);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Disable group -> visible waveform channels becomes empty and empty state is NoEnabledChannels,
    // while individual channel enabled flags remain unchanged
    window
        .update(&mut vcx, |app, _window, cx| {
            app.apply_group_enabled(gid, false);
            cx.notify();
            assert!(app.state.visible_waveform_channels().is_empty());
            assert_eq!(
                app.state.waveform_empty_state(),
                WaveformEmptyState::NoEnabledChannels
            );
            assert!(app.state.channel(ChannelId(0)).unwrap().enabled);
            assert!(!app.state.channel(ChannelId(1)).unwrap().enabled);
        })
        .unwrap();
    vcx.run_until_parked();

    // WaveformScope::All and SelectedOnly still include group channels when group is disabled
    window
        .update(&mut vcx, |app, _window, _cx| {
            app.state.waveform_scope = WaveformScope::All;
            assert_eq!(app.state.visible_waveform_channels().len(), 2);

            app.state.waveform_scope = WaveformScope::SelectedOnly;
            app.state.selected_target = Some(SelectionTarget::Group(gid));
            assert_eq!(app.state.visible_waveform_channels().len(), 2);

            // Switch back to EnabledOnly before re-enabling group
            app.state.waveform_scope = WaveformScope::EnabledOnly;
            assert!(app.state.visible_waveform_channels().is_empty());
        })
        .unwrap();

    // Re-enable group -> only originally enabled Mic 1 (ChannelId(0)) is restored
    window
        .update(&mut vcx, |app, _window, cx| {
            app.apply_group_enabled(gid, true);
            cx.notify();
            let visible: Vec<ChannelId> = app
                .state
                .visible_waveform_channels()
                .into_iter()
                .map(|c| c.id)
                .collect();
            assert_eq!(visible, vec![ChannelId(0)]);
            assert_eq!(app.state.waveform_empty_state(), WaveformEmptyState::None);
        })
        .unwrap();
    vcx.run_until_parked();
}
