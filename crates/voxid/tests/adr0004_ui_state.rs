use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use voxid::ui_state::{
    AudioEngineStatus, BusId, BusSend, ChannelId, ChannelMixerState, GroupId, IoDirection, IoGroup,
    PrePostMode, SelectionTarget, SidebarFilter, SnapshotId, Timebase, VoxidShellState,
    WaveformBucket, WaveformRing, WaveformScope,
};

struct CountingAllocator;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
    static DEALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNTING.with(|c| {
            if c.get() {
                ALLOC_COUNT.with(|n| n.set(n.get() + 1));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        COUNTING.with(|c| {
            if c.get() {
                DEALLOC_COUNT.with(|n| n.set(n.get() + 1));
            }
        });
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn sample_channel(
    id: u32,
    name: &str,
    direction: IoDirection,
    group_id: Option<GroupId>,
) -> ChannelMixerState {
    ChannelMixerState {
        id: ChannelId(id),
        name: name.to_string(),
        direction,
        group_id,
        enabled: true,
        solo: false,
        gain_db: 0.0,
        pan: 0.0,
        delay_ms: 0.0,
        phase_inverted: false,
        conversion_bypass: false,
        bus_sends: vec![BusSend {
            bus_id: BusId(1),
            level_db: 0.0,
            mode: PrePostMode::PostFader,
            enabled: true,
        }],
    }
}

fn sample_shell_state() -> VoxidShellState {
    VoxidShellState::new(
        SnapshotId("default".to_string()),
        vec![
            SnapshotId("default".to_string()),
            SnapshotId("stream-live".to_string()),
        ],
        AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 256,
            estimated_latency_ms: 5.33,
        },
    )
}

fn make_bucket(channel_id: ChannelId, seq: u64, peak: f32, clipped: bool) -> WaveformBucket {
    WaveformBucket {
        channel_id,
        seq,
        peak_l_linear: peak,
        peak_r_linear: peak * 0.9,
        rms_l_linear: peak * 0.7,
        rms_r_linear: peak * 0.65,
        true_peak_dbtp: if clipped { 0.5 } else { -6.0 },
        lufs_momentary: -18.0,
        clipped,
    }
}

#[test]
fn adr0004_i1_mixer_parameter_clamping() {
    let mut state = sample_shell_state();
    state.add_channel(sample_channel(1, "Mic 1", IoDirection::Input, None));
    state.add_group(IoGroup {
        id: GroupId(10),
        name: "Voices".to_string(),
        collapsed: false,
        enabled: true,
        solo: false,
        gain_db: 0.0,
        member_ids: vec![ChannelId(1)],
    });

    state.set_channel_gain_db(ChannelId(1), 24.0);
    state.set_channel_pan(ChannelId(1), -1.5);
    state.set_channel_delay_ms(ChannelId(1), -5.0);

    let ch = state.channel(ChannelId(1)).unwrap();
    assert_eq!(ch.gain_db, 12.0);
    assert_eq!(ch.pan, -1.0);
    assert_eq!(ch.delay_ms, 0.0);

    state.set_channel_gain_db(ChannelId(1), -99.0);
    state.set_channel_pan(ChannelId(1), 2.5);
    state.set_channel_delay_ms(ChannelId(1), 999.0);

    let ch = state.channel(ChannelId(1)).unwrap();
    assert_eq!(ch.gain_db, -60.0);
    assert_eq!(ch.pan, 1.0);
    assert_eq!(ch.delay_ms, 500.0);

    state.set_group_gain_db(GroupId(10), 40.0);
    assert_eq!(state.group(GroupId(10)).unwrap().gain_db, 12.0);
    state.set_group_gain_db(GroupId(10), -120.0);
    assert_eq!(state.group(GroupId(10)).unwrap().gain_db, -60.0);
}

#[test]
fn adr0004_i2_sidebar_filter_search_and_enabled_only() {
    let mut state = sample_shell_state();
    // Boundary: 0 channels and empty query does not panic
    assert!(state.filtered_channels().is_empty());

    let groups = [
        (GroupId(1), "Voice Mics"),
        (GroupId(2), "Game Audio"),
        (GroupId(3), "Music Beds"),
    ];
    for (gid, name) in groups {
        state.add_group(IoGroup {
            id: gid,
            name: name.to_string(),
            collapsed: false,
            enabled: true,
            solo: false,
            gain_db: 0.0,
            member_ids: Vec::new(),
        });
    }

    for i in 1..=12 {
        let gid = GroupId(((i - 1) % 3) + 1);
        let mut ch = sample_channel(i, &format!("Channel {i:02}"), IoDirection::Input, Some(gid));
        ch.enabled = i % 2 == 1;
        state.add_channel(ch);
    }

    // Empty query + enabled_only = false -> all 12
    state.set_sidebar_filter(SidebarFilter {
        query: String::new(),
        enabled_only: false,
    });
    assert_eq!(state.filtered_channels().len(), 12);

    // Case-insensitive match on group name ("voice mics") + enabled_only = true
    state.set_sidebar_filter(SidebarFilter {
        query: "VOICE".to_string(),
        enabled_only: true,
    });
    let matched: Vec<ChannelId> = state.filtered_channels().iter().map(|c| c.id).collect();
    // Group 1 has channels 1, 4, 7, 10; odd ones are enabled: 1, 7
    assert_eq!(matched, vec![ChannelId(1), ChannelId(7)]);

    // Case-insensitive match on channel name
    state.set_sidebar_filter(SidebarFilter {
        query: "channel 02".to_string(),
        enabled_only: false,
    });
    assert_eq!(
        state
            .filtered_channels()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![ChannelId(2)]
    );
}

#[test]
fn adr0004_i3_solo_precedence_over_enabled() {
    let mut state = sample_shell_state();
    for i in 1..=12 {
        let mut ch = sample_channel(i, &format!("In {i}"), IoDirection::Input, None);
        ch.enabled = i <= 8;
        state.add_channel(ch);
    }

    // No solo -> enabled channels (1..=8) are monitored
    assert_eq!(state.monitored_channel_ids().len(), 8);

    // Single solo on channel 10 (even if disabled or enabled) -> only channel 10
    state.set_channel_solo(ChannelId(10), true);
    assert_eq!(state.monitored_channel_ids(), vec![ChannelId(10)]);

    // Multiple solos -> 3 and 10
    state.set_channel_solo(ChannelId(3), true);
    assert_eq!(
        state.monitored_channel_ids(),
        vec![ChannelId(3), ChannelId(10)]
    );

    // Clear all solos -> back to enabled channels (1..=8)
    state.set_channel_solo(ChannelId(10), false);
    state.set_channel_solo(ChannelId(3), false);
    assert_eq!(state.monitored_channel_ids().len(), 8);
}

#[test]
fn adr0004_i4_freeze_preserves_displayed_waveform() {
    let mut state = sample_shell_state();
    state.add_channel(sample_channel(1, "Mic", IoDirection::Input, None));
    let (mut tx, mut rx) = WaveformRing::new(128);

    assert!(tx.push(make_bucket(ChannelId(1), 1, 0.25, false)));
    state.drain_waveform_ring(&mut rx);
    assert_eq!(state.histories[&ChannelId(1)].buckets.len(), 1);
    assert_eq!(state.histories[&ChannelId(1)].buckets[0].seq, 1);

    // Freeze and send 100 new buckets
    state.set_frozen(true);
    for seq in 2..=101 {
        assert!(tx.push(make_bucket(ChannelId(1), seq, 0.8, false)));
    }
    state.drain_waveform_ring(&mut rx);

    let hist = &state.histories[&ChannelId(1)];
    assert_eq!(hist.buckets.len(), 1);
    assert_eq!(hist.buckets[0].seq, 1);
}

#[test]
fn adr0004_i5_clip_latch_and_manual_reset() {
    let mut state = sample_shell_state();
    state.add_channel(sample_channel(1, "Mic", IoDirection::Input, None));
    let (mut tx, mut rx) = WaveformRing::new(32);

    assert!(tx.push(make_bucket(ChannelId(1), 1, 0.5, false)));
    state.drain_waveform_ring(&mut rx);
    assert!(!state.histories[&ChannelId(1)].clip_latched);

    assert!(tx.push(make_bucket(ChannelId(1), 2, 1.1, true)));
    state.drain_waveform_ring(&mut rx);
    assert!(state.histories[&ChannelId(1)].clip_latched);

    // Subsequent non-clipping buckets keep clip_latched == true
    for seq in 3..=10 {
        assert!(tx.push(make_bucket(ChannelId(1), seq, 0.2, false)));
    }
    state.drain_waveform_ring(&mut rx);
    assert!(state.histories[&ChannelId(1)].clip_latched);

    // Manual reset clears clip_latched
    state.reset_clip(ChannelId(1));
    assert!(!state.histories[&ChannelId(1)].clip_latched);
}

#[test]
fn adr0004_i6_history_capacity_and_lockfree_feed() {
    let mut state = sample_shell_state();
    state.add_channel(sample_channel(1, "Mic", IoDirection::Input, None));
    let (mut tx, mut rx) = WaveformRing::new(1024);

    ALLOC_COUNT.with(|n| n.set(0));
    DEALLOC_COUNT.with(|n| n.set(0));
    COUNTING.with(|c| c.set(true));

    for seq in 1..=1001_u64 {
        let bucket = make_bucket(ChannelId(1), seq, 0.3, false);
        assert!(tx.push(bucket));
    }

    COUNTING.with(|c| c.set(false));
    assert_eq!(
        ALLOC_COUNT.with(|n| n.get()),
        0,
        "audio thread push must not allocate"
    );
    assert_eq!(
        DEALLOC_COUNT.with(|n| n.get()),
        0,
        "audio thread push must not deallocate"
    );

    state.drain_waveform_ring(&mut rx);
    let hist = &state.histories[&ChannelId(1)];
    assert_eq!(hist.buckets.len(), 1000);
    assert_eq!(hist.buckets.front().unwrap().seq, 2);
    assert_eq!(hist.buckets.back().unwrap().seq, 1001);
    assert_eq!(Timebase::Ms500.visible_bucket_count(), 50);
    assert_eq!(Timebase::Sec2.visible_bucket_count(), 200);
    assert_eq!(Timebase::Sec10.visible_bucket_count(), 1000);
}

#[test]
fn adr0004_i7_waveform_scope_track_selection() {
    let mut state = sample_shell_state();
    state.add_group(IoGroup {
        id: GroupId(10),
        name: "G1".to_string(),
        collapsed: false,
        enabled: true,
        solo: false,
        gain_db: 0.0,
        member_ids: vec![ChannelId(1), ChannelId(2)],
    });
    let mut ch1 = sample_channel(1, "Ch1", IoDirection::Input, Some(GroupId(10)));
    ch1.enabled = true;
    let mut ch2 = sample_channel(2, "Ch2", IoDirection::Input, Some(GroupId(10)));
    ch2.enabled = false;
    let mut ch3 = sample_channel(3, "Ch3", IoDirection::Output, None);
    ch3.enabled = true;
    state.add_channel(ch1);
    state.add_channel(ch2);
    state.add_channel(ch3);

    state.waveform_scope = WaveformScope::All;
    assert_eq!(
        state
            .visible_waveform_channels()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![ChannelId(1), ChannelId(2), ChannelId(3)]
    );

    state.waveform_scope = WaveformScope::EnabledOnly;
    assert_eq!(
        state
            .visible_waveform_channels()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![ChannelId(1), ChannelId(3)]
    );

    state.waveform_scope = WaveformScope::SelectedOnly;
    state.selected_target = Some(SelectionTarget::Channel(ChannelId(2)));
    assert_eq!(
        state
            .visible_waveform_channels()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![ChannelId(2)]
    );

    state.selected_target = Some(SelectionTarget::Group(GroupId(10)));
    assert_eq!(
        state
            .visible_waveform_channels()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![ChannelId(1), ChannelId(2)]
    );
}

#[test]
fn adr0004_a1_snapshot_switch_and_master_bypass() {
    let mut state = sample_shell_state();
    assert_eq!(state.active_snapshot, SnapshotId("default".to_string()));
    assert!(!state.master_bypass);

    assert!(state.switch_snapshot(SnapshotId("stream-live".to_string())));
    assert_eq!(state.active_snapshot, SnapshotId("stream-live".to_string()));
    assert!(!state.switch_snapshot(SnapshotId("missing".to_string())));
    assert_eq!(state.active_snapshot, SnapshotId("stream-live".to_string()));

    state.toggle_master_bypass();
    assert!(state.master_bypass);
    state.toggle_master_bypass();
    assert!(!state.master_bypass);
}
