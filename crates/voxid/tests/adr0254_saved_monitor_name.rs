//! Tests for root ADR 0254: the name of the chosen monitor device is kept with its UID.

use voxid::chain::{ChainExportOptions, export_portable_chain};
use voxid::config::{
    AudioGraphConfig, GraphNodeConfig, GraphNodeKind, InputDevice, MonitorDeviceMemo, NodePosition,
    OutputDevice, VoxidConfig,
};
use voxid::engine::{EngineReconciler, ReconcilePlan};

fn memo(uid: &str, name: &str) -> Option<MonitorDeviceMemo> {
    Some(MonitorDeviceMemo {
        uid: uid.to_string(),
        name: name.to_string(),
    })
}

fn node(id: &str, kind: GraphNodeKind, label: &str, device_id: Option<&str>) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: Some(label.to_string()),
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 0.0, y: 0.0 },
        params: Default::default(),
    }
}

#[test]
fn adr0254_a2_absent_name_is_not_written() {
    let old = "schema_version = 1\nmonitor_device = \"USB:1\"\n\n[audio]\n\
               sample_rate = 48000\nbuffer_frames = 256\n";
    let config = VoxidConfig::from_toml_str(old).unwrap();
    assert_eq!(config.last_monitor_device, None);
    assert_eq!(config.monitor_device.as_deref(), Some("USB:1"));

    let written = config.to_toml_string().unwrap();
    assert!(!written.contains("last_monitor_device"), "{written}");
}

#[test]
fn adr0254_saved_name_survives_a_roundtrip_and_belongs_to_its_uid_only() {
    let config = VoxidConfig {
        monitor_device: Some("USB:1".to_string()),
        last_monitor_device: memo("USB:1", "FOSTEX HP-A4"),
        ..VoxidConfig::default()
    };
    let read = VoxidConfig::from_toml_str(&config.to_toml_string().unwrap()).unwrap();
    assert_eq!(read, config.normalized());
    assert_eq!(read.saved_monitor_name("USB:1"), Some("FOSTEX HP-A4"));
    assert_eq!(read.saved_monitor_name("USB:2"), None);
}

#[test]
fn adr0254_changing_only_the_saved_name_keeps_the_streams() {
    let before = VoxidConfig {
        monitor_device: Some("USB:1".to_string()),
        ..VoxidConfig::default()
    };
    let after = VoxidConfig {
        last_monitor_device: memo("USB:1", "FOSTEX HP-A4"),
        ..before.clone()
    };
    assert_eq!(
        EngineReconciler::diff(&before, &after).unwrap(),
        ReconcilePlan::NoOp
    );
}

#[test]
fn adr0254_a5_chain_export_hides_the_saved_device() {
    const UID: &str = "UsbDac:Serial:4242";
    const NAME: &str = "Private Headphones";
    let config = VoxidConfig {
        monitor_device: Some("Other:Device".to_string()),
        last_monitor_device: memo(UID, NAME),
        inputs: vec![
            InputDevice::new("in-1", UID),
            InputDevice::new("in-2", format!("{NAME} mic")),
        ],
        outputs: vec![
            OutputDevice::new("out-1", NAME),
            OutputDevice::new("out-2", format!("to {UID}")),
        ],
        graph: Some(AudioGraphConfig {
            nodes: vec![
                node("n-in-1", GraphNodeKind::Input, UID, Some("in-1")),
                node("n-in-2", GraphNodeKind::Input, NAME, Some("in-2")),
                node("n-out-1", GraphNodeKind::Output, NAME, Some("out-1")),
                node("n-out-2", GraphNodeKind::Output, UID, Some("out-2")),
                node("gate", GraphNodeKind::NoiseGate, NAME, None),
                node("comp", GraphNodeKind::Compressor, UID, None),
            ],
            edges: Vec::new(),
            node_groups: Vec::new(),
        }),
        ..VoxidConfig::default()
    };

    let text = export_portable_chain(
        &config,
        &ChainExportOptions {
            name: "Chain".to_string(),
            author: None,
            description: None,
            tags: Vec::new(),
            include_master_eq: None,
            include_howling_guard: false,
            include_voice_profiles: false,
            available_voice_profiles: Vec::new(),
        },
    )
    .unwrap()
    .to_toml_string()
    .unwrap();

    assert!(!text.contains(UID), "{text}");
    assert!(!text.contains(NAME), "{text}");
}
