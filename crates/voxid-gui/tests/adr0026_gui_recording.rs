//! GUI bridge and recording workflow tests for ADR 0026 (A1, A2).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{AudioAssetCategory, InputDevice, OutputDevice, RecordingTarget, VoxidConfig};
use voxid::engine::{IpcRequest, IpcResponse};
use voxid::fs::{load_config, save_config};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0026-gui-{label}-{}-{n}",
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

#[test]
fn adr0026_gui_a1_start_stop_recording_updates_status_and_catalog() {
    let dir = temp_dir("a1");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let rec_dir = dir.join("recorded");

    let mut cfg = sample_config();
    cfg.recording.output_dir = Some(rec_dir.display().to_string());
    save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    assert!(!bridge.status().recording_active);

    let started = bridge.start_recording().unwrap();
    assert!(started.recording_output_path.is_some());
    let rec_path = PathBuf::from(started.recording_output_path.unwrap());

    let stopped = bridge.stop_recording().unwrap();
    assert!(!stopped.recording_active);
    assert!(rec_path.exists());

    let expected_rec = fs::canonicalize(&rec_path).unwrap_or(rec_path);
    let catalog = bridge.scan_audio_assets();
    assert!(
        catalog
            .entries
            .iter()
            .any(|e| e.category == AudioAssetCategory::Recorded
                && std::path::Path::new(&e.path) == expected_rec)
    );
}

#[test]
fn adr0026_gui_a2_settings_persistence_validation_and_reset() {
    let dir = temp_dir("a2");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let custom_dir = dir.join("my-takes");

    save_config(&cfg_path, &sample_config()).unwrap();
    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();

    // Invalid empty/whitespace and traversal paths must be rejected without mutating config.toml
    for bad in ["", "   ", "../escape"] {
        let err = bridge
            .save_recording_settings(Some(bad.to_string()), RecordingTarget::MonitorOutput)
            .unwrap_err();
        assert!(err.to_string().contains("invalid recording.output_dir"));
        let disk = load_config(&cfg_path).unwrap().unwrap();
        assert_eq!(disk.recording.output_dir, None);
    }

    // Valid save persists to config.toml
    bridge
        .save_recording_settings(
            Some(custom_dir.display().to_string()),
            RecordingTarget::Input {
                id: "mic".to_string(),
            },
        )
        .unwrap();
    let disk = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(
        disk.recording.output_dir.as_deref(),
        Some(custom_dir.to_string_lossy().as_ref())
    );
    assert_eq!(
        disk.recording.target,
        RecordingTarget::Input {
            id: "mic".to_string()
        }
    );
    assert_eq!(bridge.effective_recording_dir(), custom_dir);

    // Reset Default restores output_dir = None
    bridge
        .save_recording_settings(None, RecordingTarget::MonitorOutput)
        .unwrap();
    let disk_reset = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(disk_reset.recording.output_dir, None);

    // IPC handling smoke test
    let resp = bridge.handle_ipc_request_for_test(IpcRequest::SetRecordingOutputDir {
        output_dir: Some(custom_dir.display().to_string()),
    });
    assert!(matches!(resp, IpcResponse::Ok));

    // Elapsed timer formatting
    assert_eq!(VoxidApp::format_recording_elapsed(0), "00:00");
    assert_eq!(VoxidApp::format_recording_elapsed(65_000), "01:05");
}
