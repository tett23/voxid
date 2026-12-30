//! Integration tests for ADR 0078 (sidebar input drag reorder, top drop zone, `ChannelId` invariance, and persistence).

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use voxid::config::{
    ChannelGroup, GroupKind, InputDevice, MixerSend, OutputDevice, SendTap, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{
    AudioEngineStatus, ChannelId, GroupId, IoDirection, SelectionTarget, ShellInputPlacement,
    SnapshotId, VoxidShellState, WaveformBucket,
};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0078-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut mic1 = InputDevice::new("mic-1", "Mic 1");
    mic1.gain_db = -6.0;
    mic1.enabled = true;
    let mut mic2 = InputDevice::new("mic-2", "Mic 2");
    mic2.gain_db = 3.0;
    mic2.enabled = false;
    let mic3 = InputDevice::new("mic-3", "Mic 3");
    cfg.inputs.push(mic1);
    cfg.inputs.push(mic2);
    cfg.inputs.push(mic3);
    cfg.outputs.push(OutputDevice::new("bus-1", "Bus 1"));
    cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "bus-1".to_string(),
        level_db: -3.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.sends.push(MixerSend {
        input_id: "mic-2".to_string(),
        output_id: "bus-1".to_string(),
        level_db: 0.0,
        tap: SendTap::PreFader,
        enabled: true,
    });
    cfg.groups.push(ChannelGroup {
        id: "grp-a".to_string(),
        name: "Group A".to_string(),
        kind: GroupKind::Dca,
        member_ids: vec!["mic-1".to_string(), "mic-2".to_string()],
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
fn adr0078_i1_a2_channel_id_audio_routing_gain_mute_and_waveform_integrity() {
    let dir = temp_dir("bridge-integrity");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    let mut state = new_shell_state();
    let mut mon = HashMap::new();
    bridge.sync_into_shell_state(&mut state, &mut mon);

    // Seed distinct waveform history on ChannelId(0) (mic-1) and ChannelId(1) (mic-2).
    state
        .histories
        .get_mut(&ChannelId(0))
        .unwrap()
        .push_bucket(WaveformBucket {
            channel_id: ChannelId(0),
            seq: 1,
            peak_l_linear: 0.25,
            peak_r_linear: 0.25,
            rms_l_linear: 0.15,
            rms_r_linear: 0.15,
            true_peak_dbtp: -12.0,
            lufs_momentary: -16.0,
            clipped: false,
        });
    state
        .histories
        .get_mut(&ChannelId(1))
        .unwrap()
        .push_bucket(WaveformBucket {
            channel_id: ChannelId(1),
            seq: 2,
            peak_l_linear: 0.75,
            peak_r_linear: 0.75,
            rms_l_linear: 0.50,
            rms_r_linear: 0.50,
            true_peak_dbtp: -2.5,
            lufs_momentary: -6.0,
            clipped: false,
        });
    state.selected_target = Some(SelectionTarget::Channel(ChannelId(1)));

    // Move mic-2 (ChannelId(1)) to Top and unassign from grp-a.
    let outcome = bridge
        .reorder_input_channel(ChannelId(1), ShellInputPlacement::Top, Some(None))
        .unwrap();
    assert!(outcome.changed);
    assert!(outcome.group_changed);
    bridge.sync_into_shell_state(&mut state, &mut mon);

    // Display order is now ["mic-2", "mic-1", "mic-3"], while ChannelId mapping stays invariant.
    let input_display_ids: Vec<ChannelId> = state
        .channels
        .iter()
        .filter(|c| c.direction == IoDirection::Input)
        .map(|c| c.id)
        .collect();
    assert_eq!(
        input_display_ids,
        vec![ChannelId(1), ChannelId(0), ChannelId(2)]
    );
    assert_eq!(
        bridge.channel_config_id(ChannelId(0)).as_deref(),
        Some("mic-1")
    );
    assert_eq!(
        bridge.channel_config_id(ChannelId(1)).as_deref(),
        Some("mic-2")
    );
    assert_eq!(
        bridge.channel_config_id(ChannelId(2)).as_deref(),
        Some("mic-3")
    );
    assert_eq!(
        state.selected_target,
        Some(SelectionTarget::Channel(ChannelId(1)))
    );

    // Existing waveform histories are preserved for their original ChannelId.
    assert_eq!(state.histories[&ChannelId(0)].buckets.len(), 1);
    assert_eq!(state.histories[&ChannelId(0)].buckets[0].seq, 1);
    assert_eq!(state.histories[&ChannelId(1)].buckets.len(), 1);
    assert_eq!(state.histories[&ChannelId(1)].buckets[0].seq, 2);

    // Operating on ChannelId(1) affects only mic-2, leaving mic-1 untouched.
    bridge.set_input_gain_db(ChannelId(1), 6.0).unwrap();
    bridge.set_input_enabled(ChannelId(1), true).unwrap();
    assert!((bridge.config().inputs[0].gain_db - (-6.0)).abs() < 1e-4);
    assert!(bridge.config().inputs[0].enabled);
    assert!((bridge.config().inputs[1].gain_db - 6.0).abs() < 1e-4);
    assert!(bridge.config().inputs[1].enabled);

    // Send routing remains bound to canonical IDs.
    assert_eq!(bridge.config().sends[0].input_id, "mic-1");
    assert_eq!(bridge.config().sends[1].input_id, "mic-2");

    bridge.shutdown().unwrap();
}

#[gpui::test]
fn adr0078_i1_i2_i3_a1_a3_gui_sidebar_drag_to_top_mark_dirty_and_restart(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("gui-reorder");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let (window, app) = {
        let win = cx.add_window(|_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
        });
        let entity = win.root(cx).unwrap();
        (win, entity)
    };

    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Verify top drop zone and channel rows are rendered.
    assert!(vcx.debug_bounds("input-top-drop-zone").is_some());
    assert!(vcx.debug_bounds("ch-row-0").is_some());
    assert!(vcx.debug_bounds("ch-row-1").is_some());
    assert!(vcx.debug_bounds("ch-row-2").is_some());

    // 1. Drop grouped mic-2 (ChannelId(1)) onto input-top-drop-zone (Top, Some(None)).
    app.update(&mut vcx, |this, cx| {
        this.state.selected_target = Some(SelectionTarget::Channel(ChannelId(1)));
        this.reorder_input_channel(ChannelId(1), ShellInputPlacement::Top, Some(None));
        assert!(this.last_error.is_none());
        cx.notify();
    });
    vcx.run_until_parked();

    // Verify mic-2 is now first in display order, ungrouped, and rendered above group-drop-0.
    app.read_with(&vcx, |this, _| {
        let ids: Vec<ChannelId> = this
            .state
            .channels
            .iter()
            .filter(|c| c.direction == IoDirection::Input)
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, vec![ChannelId(1), ChannelId(0), ChannelId(2)]);
        assert_eq!(this.state.channel(ChannelId(1)).unwrap().group_id, None);
        assert_eq!(
            this.state.selected_target,
            Some(SelectionTarget::Channel(ChannelId(1)))
        );
        assert!(this.channel_row_bounds.borrow().contains_key(&ChannelId(1)));
    });
    let top_row_bounds = vcx.debug_bounds("ch-row-1").unwrap();
    let group_bounds = vcx.debug_bounds("group-drop-0").unwrap();
    assert!(
        top_row_bounds.origin.y < group_bounds.origin.y,
        "top ungrouped row ({:?}) should render above group-drop-0 ({:?})",
        top_row_bounds.origin.y,
        group_bounds.origin.y
    );

    // 2. Pure reorder without group change: move mic-3 (ChannelId(2)) Before mic-1 (ChannelId(0))
    //    Wait: mic-1 is in Group A, so let's move mic-3 Before mic-2 (ChannelId(1), ungrouped) to test
    //    pure reorder without group change!
    let saves_before = app.read_with(&vcx, |this, _| this.config_save_count());
    app.update(&mut vcx, |this, cx| {
        this.reorder_input_channel(
            ChannelId(2),
            ShellInputPlacement::Before(ChannelId(1)),
            Some(None),
        );
        assert!(this.bridge_mut().unwrap().pending_save());
        assert_eq!(this.config_save_count(), saves_before);
        cx.notify();
    });

    // Self-drop is a no-op and does not trigger extra saves.
    app.update(&mut vcx, |this, _| {
        this.reorder_input_channel(
            ChannelId(2),
            ShellInputPlacement::Before(ChannelId(2)),
            Some(None),
        );
    });

    // Output channel drop is ignored.
    app.update(&mut vcx, |this, _| {
        let out_id = this
            .state
            .channels
            .iter()
            .find(|c| c.direction == IoDirection::Output)
            .unwrap()
            .id;
        this.reorder_input_channel(out_id, ShellInputPlacement::Top, Some(None));
    });

    // 3. Debounce expiration flushes `input_order` to config.toml.
    app.update(&mut vcx, |this, _| {
        this.backdate_dirty_for_test(Duration::from_secs(6));
        this.pump_engine_io();
        assert!(!this.bridge_mut().unwrap().pending_save());
        assert_eq!(this.config_save_count(), saves_before + 1);
    });

    // 4. Restart a fresh VoxidApp from the same config.toml and verify order & group restoration.
    let (_win2, app2) = {
        let win = cx.add_window(|_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(
                cx,
                cfg_path.clone(),
                dir.join("run2"),
            )
        });
        let entity = win.root(cx).unwrap();
        (win, entity)
    };
    app2.read_with(&vcx, |this, _| {
        let ids: Vec<ChannelId> = this
            .state
            .channels
            .iter()
            .filter(|c| c.direction == IoDirection::Input)
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, vec![ChannelId(2), ChannelId(1), ChannelId(0)]);
        assert_eq!(this.state.channel(ChannelId(2)).unwrap().group_id, None);
        assert_eq!(this.state.channel(ChannelId(1)).unwrap().group_id, None);
        assert_eq!(
            this.state.channel(ChannelId(0)).unwrap().group_id,
            Some(GroupId(0))
        );
    });
}
