use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::catalog::{
    CatalogAppEntry, CatalogCapabilities, CatalogDeviceEntry, CatalogSnapshot,
    MockAudioSourceCatalog,
};
use voxid::config::{AppAudioSelector, InputSourceKind, OutputTargetKind};
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0013-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0013_i7_a2_picker_selection_updates_config_and_preserves_state_on_error() {
    let dir = temp_dir("picker");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    bridge.set_catalog(Box::new(MockAudioSourceCatalog::new(CatalogSnapshot {
        capabilities: CatalogCapabilities {
            supports_physical_inputs: true,
            supports_physical_outputs: true,
            supports_application_audio: true,
            supports_system_audio: true,
        },
        physical_inputs: vec![CatalogDeviceEntry {
            uid: "AppleUSBAudioEngine:Mic:1".to_string(),
            name: "USB Mic".to_string(),
            channels: 2,
            sample_rate_hz: 48_000,
            is_default: true,
        }],
        physical_outputs: vec![CatalogDeviceEntry {
            uid: "BuiltInSpeakerDevice".to_string(),
            name: "MacBook Pro Speakers".to_string(),
            channels: 2,
            sample_rate_hz: 48_000,
            is_default: true,
        }],
        applications: vec![CatalogAppEntry {
            pid: 555,
            name: "Discord".to_string(),
            bundle_id: Some("com.hnc.Discord".to_string()),
        }],
        system_audio_available: true,
    })));

    let snap = bridge.refresh_catalog().unwrap();
    assert_eq!(snap.physical_inputs.len(), 1);
    assert_eq!(snap.physical_outputs.len(), 1);
    assert_eq!(snap.applications.len(), 1);
    assert!(snap.system_audio_available);

    bridge
        .add_input_from_source(
            "mic-1",
            "USB Mic",
            InputSourceKind::PhysicalDevice,
            Some("AppleUSBAudioEngine:Mic:1".to_string()),
            None,
        )
        .unwrap();
    bridge
        .add_input_from_source(
            "app-discord",
            "Discord",
            InputSourceKind::Application,
            None,
            Some(AppAudioSelector {
                bundle_id: Some("com.hnc.Discord".to_string()),
                process_name: Some("Discord".to_string()),
                pid: Some(555),
            }),
        )
        .unwrap();
    bridge
        .add_input_from_source(
            "sys-audio",
            "System Audio",
            InputSourceKind::SystemAudio,
            None,
            None,
        )
        .unwrap();
    bridge
        .add_output_from_target(
            "out-speaker",
            "Speakers",
            OutputTargetKind::PhysicalDevice,
            Some("BuiltInSpeakerDevice".to_string()),
        )
        .unwrap();
    bridge
        .set_monitor_device(Some("BuiltInSpeakerDevice".to_string()))
        .unwrap();
    bridge.finish_background_commit_for_test().unwrap();
    bridge.flush_debounced_save().unwrap();

    assert_eq!(bridge.config().inputs.len(), 3);
    assert_eq!(bridge.config().outputs.len(), 1);
    assert_eq!(
        bridge.config().monitor_device.as_deref(),
        Some("BuiltInSpeakerDevice")
    );

    // Invalid operation: duplicate id must fail and preserve state & disk.
    let before_cfg = bridge.config().clone();
    let before_disk = fs::read_to_string(&cfg_path).unwrap();
    let err = bridge.add_input_from_source(
        "mic-1",
        "Duplicate Mic",
        InputSourceKind::PhysicalDevice,
        Some("AppleUSBAudioEngine:Mic:1".to_string()),
        None,
    );
    assert!(err.is_err());
    assert_eq!(bridge.config(), &before_cfg);
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), before_disk);

    bridge.shutdown().unwrap();
}
