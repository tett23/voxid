use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, VisualTestContext};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoiceConversionLatencyMode, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0140-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn base_io_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("in-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 400.0, y: 80.0 },
                params: BTreeMap::new(),
            },
        ],
        edges: vec![GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-in".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-out".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        }],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected `{selector}` to be rendered"));
    let center = bounds.center();
    vcx.simulate_mouse_move(center, None, Modifiers::default());
    vcx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
}

#[gpui::test]
async fn adr0140_i4_a2_low_latency_mode_selector(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("vc-low-latency");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &base_io_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, window, cx| {
            this.state.center_pane_mode = CenterPaneMode::Waveform2D;
            this.state.right_pane_collapsed = false;
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    click_selector(&mut vcx, "vc-add-btn");
    assert!(
        vcx.debug_bounds("right-pane-vc-latency-standard").is_some(),
        "expected right-pane-vc-latency-standard selector"
    );
    assert!(
        vcx.debug_bounds("right-pane-vc-latency-low-latency")
            .is_some(),
        "expected right-pane-vc-latency-low-latency selector"
    );

    click_selector(&mut vcx, "right-pane-vc-latency-low-latency");

    window
        .read_with(&vcx, |this, _| {
            let vc = this
                .active_voice_conversion_node()
                .expect("VoiceConversion node should exist");
            assert_eq!(
                vc.params.get("latency_mode").and_then(|v| v.as_str()),
                Some(VoiceConversionLatencyMode::LowLatency.as_str())
            );
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}
