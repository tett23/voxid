//! GUI bridge and state model tests for ADR 0021 A4.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::HowlingProtectionMode;
use voxid::engine::{IpcRequest, IpcResponse};
use voxid::ui_state::{AudioEngineStatus, SnapshotId, VoxidShellState};
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0021-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0021_a4_gui_top_bar_mode_switch_and_reset() {
    let dir = temp_dir("gui-a4");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();

    // Initial mode is AutoAttenuate
    assert_eq!(
        bridge.config().howling_guard.mode,
        HowlingProtectionMode::AutoAttenuate
    );
    assert_eq!(
        bridge.status().howling_mode,
        HowlingProtectionMode::AutoAttenuate
    );
    assert!(!bridge.status().howling_tripped);

    // Cycle mode via bridge (Attenuate -> Mute -> Off -> Attenuate)
    bridge
        .set_howling_protection_mode(HowlingProtectionMode::AutoDisable)
        .unwrap();
    assert_eq!(
        bridge.config().howling_guard.mode,
        HowlingProtectionMode::AutoDisable
    );

    // IPC request handling
    let resp = bridge.send_ipc_request_for_test(IpcRequest::SetHowlingProtectionMode {
        mode: HowlingProtectionMode::Off,
    });
    assert!(matches!(resp, IpcResponse::Ok));

    let resp_reset = bridge.send_ipc_request_for_test(IpcRequest::ResetHowlingGuard);
    assert!(matches!(resp_reset, IpcResponse::Ok));

    // Shell state top-bar mode cycling & tripped badge helpers
    let mut state = VoxidShellState::new(
        SnapshotId("default".to_string()),
        vec![SnapshotId("default".to_string())],
        AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 128,
            estimated_latency_ms: 2.667,
            latency_metrics: Default::default(),
            clock_mode: Default::default(),
            howling_mode: HowlingProtectionMode::AutoAttenuate,
            howling_tripped: true,
            current_attenuation_db: -18.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            recording_start_path: None,
            recording_error: None,
            config_revision: 0,
        },
    );

    assert_eq!(state.howling_mode_label(), "Guard: Attenuate");
    assert_eq!(
        state.howling_tripped_badge_label().as_deref(),
        Some("GUARD -18.0 dB")
    );

    let next1 = state.cycle_howling_protection_mode();
    assert_eq!(next1, HowlingProtectionMode::AutoDisable);
    assert_eq!(state.howling_mode_label(), "Guard: Mute");
    assert_eq!(
        state.howling_tripped_badge_label().as_deref(),
        Some("GUARD MUTED")
    );

    let next2 = state.cycle_howling_protection_mode();
    assert_eq!(next2, HowlingProtectionMode::Off);
    assert_eq!(state.howling_mode_label(), "Guard: Off");
    assert_eq!(state.howling_tripped_badge_label(), None);

    let next3 = state.cycle_howling_protection_mode();
    assert_eq!(next3, HowlingProtectionMode::AutoAttenuate);
}
