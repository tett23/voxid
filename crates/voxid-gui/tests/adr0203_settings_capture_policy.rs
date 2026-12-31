//! Integration tests for root ADR 0203 GUI changes: `Settings -> Audio`
//! `CaptureBlockPolicy` switching, degraded diagnosis separation, and ADR 0201 density budget.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, VisualTestContext, px, size};
use voxid::config::{CaptureBlockPolicy, VoxidConfig};
use voxid::driver::{Compatibility, MicrophonePermission, PreflightReport, SystemAudioPermission};
use voxid::engine::{IoDiagnosticsSnapshot, RuntimeMode};
use voxid::fs as vfs;
use voxid::ui_state::{AudioEngineStatus, CenterPaneMode, DeviceLatencyMetrics, IoClockMode};
use voxid_gui::app::{SettingsTab, VoxidApp};
use voxid_gui::degraded::{DegradedDiagnosisInput, DegradedReason, diagnose_degraded_status};
use voxid_gui::tray::DaemonLifecycleState;
use voxid_gui::ui::ia::{UiRegionId, region_density_budget};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0203-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

const TOP_BAR_CANDIDATES: &[&str] = &[
    "profile-cycle",
    "master-bypass",
    "os-output-mute-toggle",
    "settings-toggle",
    "toggle-right-pane",
    "recording-toggle",
    "demo-audio-toggle",
    "audio-status-label",
    "snapshot-cycle",
    "config-profile-selector",
    "howling-guard-mode",
    "recording-target-link",
    "rec-edit-latest",
    "demo-source-toggle",
    "howling-guard-reset",
    "group-sync-conflict-badge",
];

fn count_visible(vcx: &mut VisualTestContext, ids: &[&'static str]) -> usize {
    ids.iter()
        .filter(|id| vcx.debug_bounds(id).is_some())
        .count()
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing selector `{selector}`"));
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
}

#[gpui::test]
async fn adr0203_i3_i6_a3_settings_audio_tab_switches_capture_block_policy(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("settings-audio");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 512;
    assert_eq!(
        cfg.audio.capture_block_policy,
        CaptureBlockPolicy::MatchOutput
    );
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.center_pane_mode = CenterPaneMode::Waveform2D;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Always-visible TopBar remains within ADR 0201 budget and policy buttons are hidden on main view.
    assert!(
        count_visible(&mut vcx, TOP_BAR_CANDIDATES)
            <= region_density_budget(UiRegionId::TopBar).max_always_visible_controls
    );
    assert!(
        vcx.debug_bounds("capture-block-policy-match-output")
            .is_none()
    );
    assert!(
        vcx.debug_bounds("capture-block-policy-decoupled-128")
            .is_none()
    );

    // Open Settings -> Audio tab.
    window
        .update(&mut vcx, |app, _, cx| {
            app.open_settings_panel();
            app.set_settings_tab(SettingsTab::Audio);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(
        vcx.debug_bounds("capture-block-policy-match-output")
            .is_some()
    );
    assert!(
        vcx.debug_bounds("capture-block-policy-decoupled-128")
            .is_some()
    );

    // Switch to Decoupled128 and back to MatchOutput via UI buttons.
    click_selector(&mut vcx, "capture-block-policy-decoupled-128");
    window
        .update(&mut vcx, |app, _, _| {
            app.finish_loading_audio_for_test();
            assert_eq!(
                app.desired_config.audio.capture_block_policy,
                CaptureBlockPolicy::Decoupled128
            );
        })
        .unwrap();
    let persisted_decoupled = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(
        persisted_decoupled.audio.capture_block_policy,
        CaptureBlockPolicy::Decoupled128
    );

    click_selector(&mut vcx, "capture-block-policy-match-output");
    window
        .update(&mut vcx, |app, _, _| {
            app.finish_loading_audio_for_test();
            assert_eq!(
                app.desired_config.audio.capture_block_policy,
                CaptureBlockPolicy::MatchOutput
            );
        })
        .unwrap();
    let persisted_match = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(
        persisted_match.audio.capture_block_policy,
        CaptureBlockPolicy::MatchOutput
    );
}

#[test]
fn adr0203_degraded_diagnosis_excludes_short_cycle_policy_hint_from_main_mismatch() {
    let diag = IoDiagnosticsSnapshot {
        io_state: voxid::engine::IoState::Running,
        recording_closed: false,
        clock_mode: IoClockMode::OutputCallbackDirect,
        faulted_slots: 0,
        recent_warnings: vec![
            "capture input `in-3` runs shorter cycle than output: actual_buffer_frames=128, block_frames=512; consider capture_block_policy = \"match_output\"".to_string(),
        ],
        capture_stream_metrics: Vec::new(),
        faulted_devices: Vec::new(),
    };
    let status = AudioEngineStatus {
        running: true,
        sample_rate_hz: 48_000,
        block_size_frames: 512,
        estimated_latency_ms: 10.67,
        latency_metrics: DeviceLatencyMetrics {
            actual_buffer_frames: 512,
            ..Default::default()
        },
        clock_mode: IoClockMode::OutputCallbackDirect,
        howling_mode: voxid::config::HowlingProtectionMode::default(),
        howling_tripped: false,
        current_attenuation_db: 0.0,
        recording_active: false,
        recording_elapsed_ms: 0,
        recording_dropped_frames: 0,
        recording_output_path: None,
        recording_start_path: None,
        recording_error: None,
        config_revision: 0,
    };
    let preflight = PreflightReport {
        compatibility: Compatibility::Compatible,
        microphone: MicrophonePermission::Authorized,
        system_audio: SystemAudioPermission::Authorized,
        warnings: Vec::new(),
        virtual_routing_ready: true,
    };
    let secrets = Vec::new();
    let diagnosis = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::AttachedClient),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 512,
        is_degraded: false,
        has_io_driver: true,
        io_diagnostics: Some(&diag),
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &DaemonLifecycleState::Running { pid: None },
        preflight: &preflight,
        last_error: None,
        secrets: &secrets,
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert!(
        !diagnosis
            .reasons
            .iter()
            .any(|r| matches!(r.reason, DegradedReason::BufferOrSampleRateMismatch { .. })),
        "short-cycle capture_block_policy hint must not trigger BufferOrSampleRateMismatch"
    );
}
