//! Integration tests for ADR 0012 (`GuiEngineBridge` and `VoxidApp` inline rename).

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext;
use voxid::config::{ChannelGroup, GroupKind, InputDevice, OutputDevice, VoxidConfig};
use voxid::fs as vfs;
use voxid::ui_state::{
    AudioEngineStatus, ChannelId, GroupId, SelectionTarget, SnapshotId, VoxidShellState,
};
use voxid_gui::app::{InlineRenameState, VoxidApp};
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0012-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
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
    cfg.groups.push(ChannelGroup {
        id: "grp-b".to_string(),
        name: "Group B".to_string(),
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

fn new_shell_state() -> VoxidShellState {
    VoxidShellState::new(
        SnapshotId("default".to_string()),
        vec![SnapshotId("default".to_string())],
        AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 256,
            estimated_latency_ms: 5.33,
            latency_metrics: Default::default(),
            clock_mode: Default::default(),
            howling_mode: Default::default(),
            howling_tripped: false,
            current_attenuation_db: 0.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            recording_start_path: None,
            recording_error: None,
            config_revision: 0,
        },
    )
}

#[test]
fn adr0012_i5_bridge_persists_rename_and_group_assignment_and_reloads() {
    let dir = temp_dir("bridge");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    let mut state = new_shell_state();
    let mut mon = HashMap::new();
    bridge.sync_into_shell_state(&mut state, &mut mon);

    // Select Group 0 and verify sync preserves SelectionTarget::Group(GroupId(0)).
    state.selected_target = Some(SelectionTarget::Group(GroupId(0)));
    bridge.rename_group(GroupId(0), "  Main Vox  ").unwrap();
    bridge.sync_into_shell_state(&mut state, &mut mon);
    assert_eq!(
        state.selected_target,
        Some(SelectionTarget::Group(GroupId(0)))
    );
    assert_eq!(bridge.config().groups[0].name, "Main Vox");
    let disk_cfg = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(disk_cfg.groups[0].name, "Main Vox");

    // Rename device
    bridge.rename_device(ChannelId(0), "  Lead Mic  ").unwrap();
    bridge.sync_into_shell_state(&mut state, &mut mon);
    assert_eq!(bridge.config().inputs[0].name, "Lead Mic");
    assert_eq!(state.channel(ChannelId(0)).unwrap().name, "Lead Mic");
    let disk_cfg = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(disk_cfg.inputs[0].name, "Lead Mic");

    // Assign device to Group 0, then move to Group 1, then unassign
    bridge
        .assign_device_group(ChannelId(0), Some(GroupId(0)))
        .unwrap();
    bridge.sync_into_shell_state(&mut state, &mut mon);
    assert_eq!(
        state.group(GroupId(0)).unwrap().member_ids,
        vec![ChannelId(0)]
    );
    assert_eq!(
        state.channel(ChannelId(0)).unwrap().group_id,
        Some(GroupId(0))
    );

    bridge
        .assign_device_group(ChannelId(0), Some(GroupId(1)))
        .unwrap();
    bridge.sync_into_shell_state(&mut state, &mut mon);
    assert!(state.group(GroupId(0)).unwrap().member_ids.is_empty());
    assert_eq!(
        state.group(GroupId(1)).unwrap().member_ids,
        vec![ChannelId(0)]
    );

    bridge.assign_device_group(ChannelId(0), None).unwrap();
    bridge.sync_into_shell_state(&mut state, &mut mon);
    assert!(state.group(GroupId(1)).unwrap().member_ids.is_empty());
    assert_eq!(state.channel(ChannelId(0)).unwrap().group_id, None);

    // Error cases must not mutate config or disk
    let before_cfg = bridge.config().clone();
    let before_disk = fs::read_to_string(&cfg_path).unwrap();
    assert!(bridge.rename_device(ChannelId(0), "   ").is_err());
    assert!(
        bridge
            .assign_device_group(ChannelId(0), Some(GroupId(99)))
            .is_err()
    );
    assert_eq!(bridge.config(), &before_cfg);
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), before_disk);

    bridge.shutdown().unwrap();
}

#[gpui::test]
fn adr0012_i6_inline_rename_commit_and_cancel_state_transitions(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("inline-rename");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let rt_dir = dir.join("rt");
    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));

    app.update(cx, |this, cx| {
        // 1. Start inline rename on Channel 0 (without Window via InlineRenameState)
        let focus_handle = cx.focus_handle();
        this.inline_rename = Some(InlineRenameState {
            target: SelectionTarget::Channel(ChannelId(0)),
            buffer: "Mic 1".to_string(),
            focus_handle,
        });

        // 2. Edit buffer with surrounding whitespace and commit (Enter)
        if let Some(rename) = this.inline_rename.as_mut() {
            rename.buffer = "  Main Mic  ".to_string();
        }
        this.commit_inline_rename();
        assert!(this.inline_rename.is_none());
        assert!(this.last_error.is_none());
        assert_eq!(this.state.channel(ChannelId(0)).unwrap().name, "Main Mic");

        // 3. Reject empty/whitespace commit
        let focus_handle = cx.focus_handle();
        this.inline_rename = Some(InlineRenameState {
            target: SelectionTarget::Channel(ChannelId(0)),
            buffer: "   \t ".to_string(),
            focus_handle,
        });
        this.commit_inline_rename();
        assert!(this.last_error.is_some());
        assert_eq!(this.state.channel(ChannelId(0)).unwrap().name, "Main Mic");

        // 4. Cancel (Escape) discards buffer and preserves existing name
        if let Some(rename) = this.inline_rename.as_mut() {
            rename.buffer = "Discarded Name".to_string();
        }
        this.cancel_inline_rename();
        assert!(this.inline_rename.is_none());
        assert_eq!(this.state.channel(ChannelId(0)).unwrap().name, "Main Mic");

        // 5. Switching selection target discards active inline rename
        let focus_handle = cx.focus_handle();
        this.inline_rename = Some(InlineRenameState {
            target: SelectionTarget::Channel(ChannelId(0)),
            buffer: "Unsaved".to_string(),
            focus_handle,
        });
        this.select_target(SelectionTarget::Group(GroupId(0)));
        assert!(this.inline_rename.is_none());
        assert_eq!(
            this.state.selected_target,
            Some(SelectionTarget::Group(GroupId(0)))
        );
        assert_eq!(this.state.channel(ChannelId(0)).unwrap().name, "Main Mic");
    });
}
