//! Integration tests for ADR 0109: bidirectional sync of device enabled state
//! between left sidebar and node editor (docs/adr/0109-sync-device-enabled-between-sidebar-and-node-editor.md).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs::save_config;
use voxid::ui_state::{ChannelId, WaveformScope};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::OUTPUT_CHANNEL_ID_OFFSET;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx109-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    enabled: bool,
    x: f32,
    y: f32,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

fn edge_cfg(from: &str, to: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to.to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    }
}

fn duplicate_endpoint_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut mic1 = InputDevice::new("in-1", "Mic 1");
    mic1.enabled = true;
    let mut out1 = OutputDevice::new("out-1", "Main");
    out1.enabled = true;
    cfg.inputs.push(mic1);
    cfg.outputs.push(out1);
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg(
                "n-in-1a",
                GraphNodeKind::Input,
                Some("in-1"),
                true,
                0.0,
                0.0,
            ),
            node_cfg(
                "n-in-1b",
                GraphNodeKind::Input,
                Some("in-1"),
                true,
                0.0,
                120.0,
            ),
            node_cfg("n-gain", GraphNodeKind::GainPan, None, true, 160.0, 0.0),
            node_cfg(
                "n-out-1",
                GraphNodeKind::Output,
                Some("out-1"),
                true,
                320.0,
                0.0,
            ),
        ],
        edges: vec![edge_cfg("n-in-1a", "n-gain"), edge_cfg("n-gain", "n-out-1")],
        node_groups: Vec::new(),
    });
    cfg
}

#[gpui::test]
fn adr0109_i1_i4_a1_a5_sidebar_toggle_syncs_node_editor_live(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("sidebar");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &duplicate_endpoint_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let in_cid = ChannelId(0);
    let out_cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET);

    window
        .update(&mut vcx, |app, _window, cx| {
            let initial_saves = app.config_save_count();

            app.apply_channel_enabled(in_cid, false);
            assert!(!app.state.channel(in_cid).unwrap().enabled);
            let cfg = app.config_snapshot();
            assert!(!cfg.inputs[0].enabled);
            let g = cfg.graph.as_ref().unwrap();
            assert!(!g.nodes.iter().find(|n| n.id == "n-in-1a").unwrap().enabled);
            assert!(!g.nodes.iter().find(|n| n.id == "n-in-1b").unwrap().enabled);
            assert!(app.has_pending_save());
            assert_eq!(app.config_save_count(), initial_saves);

            app.apply_channel_enabled(out_cid, false);
            assert!(!app.state.channel(out_cid).unwrap().enabled);
            let cfg = app.config_snapshot();
            assert!(!cfg.outputs[0].enabled);
            let g = cfg.graph.as_ref().unwrap();
            assert!(!g.nodes.iter().find(|n| n.id == "n-out-1").unwrap().enabled);
            assert!(app.has_pending_save());
            assert_eq!(app.config_save_count(), initial_saves);

            app.apply_channel_enabled(in_cid, true);
            app.apply_channel_enabled(out_cid, true);
            let cfg = app.config_snapshot();
            assert!(cfg.inputs[0].enabled);
            assert!(cfg.outputs[0].enabled);
            let g = cfg.graph.as_ref().unwrap();
            assert!(g.nodes.iter().find(|n| n.id == "n-in-1a").unwrap().enabled);
            assert!(g.nodes.iter().find(|n| n.id == "n-in-1b").unwrap().enabled);
            assert!(g.nodes.iter().find(|n| n.id == "n-out-1").unwrap().enabled);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
}

fn visible_channels(app: &VoxidApp) -> Vec<ChannelId> {
    app.state
        .visible_waveform_channels()
        .into_iter()
        .map(|c| c.id)
        .collect()
}

#[gpui::test]
fn adr0109_i2_a2_a3_node_toggle_syncs_sidebar_and_enabled_only_waveform(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("node");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &duplicate_endpoint_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let in_cid = ChannelId(0);
    let out_cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET);

    window
        .update(&mut vcx, |app, _window, cx| {
            app.state.waveform_scope = WaveformScope::EnabledOnly;
            assert_eq!(visible_channels(app), vec![in_cid, out_cid]);

            assert!(app.set_graph_node_enabled_with_undo("n-in-1a", false));
            assert!(!app.state.channel(in_cid).unwrap().enabled);
            let cfg = app.config_snapshot();
            assert!(!cfg.inputs[0].enabled);
            let g = cfg.graph.as_ref().unwrap();
            assert!(!g.nodes.iter().find(|n| n.id == "n-in-1a").unwrap().enabled);
            assert!(!g.nodes.iter().find(|n| n.id == "n-in-1b").unwrap().enabled);
            assert_eq!(visible_channels(app), vec![out_cid]);

            assert!(app.set_graph_node_enabled_with_undo("n-out-1", false));
            assert!(!app.state.channel(out_cid).unwrap().enabled);
            assert!(!app.config_snapshot().outputs[0].enabled);
            assert!(visible_channels(app).is_empty());

            assert!(app.set_graph_node_enabled_with_undo("n-in-1b", true));
            assert!(app.state.channel(in_cid).unwrap().enabled);
            let cfg = app.config_snapshot();
            assert!(cfg.inputs[0].enabled);
            let g = cfg.graph.as_ref().unwrap();
            assert!(g.nodes.iter().find(|n| n.id == "n-in-1a").unwrap().enabled);
            assert!(g.nodes.iter().find(|n| n.id == "n-in-1b").unwrap().enabled);
            assert_eq!(visible_channels(app), vec![in_cid]);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
}

#[gpui::test]
fn adr0109_i3_a4_undo_redo_syncs_sidebar_and_waveform(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("undo-redo");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &duplicate_endpoint_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let out_cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET);
    let in_cid = ChannelId(0);

    window
        .update(&mut vcx, |app, _window, cx| {
            app.state.waveform_scope = WaveformScope::EnabledOnly;

            assert!(app.set_graph_node_enabled_with_undo("n-out-1", false));
            assert!(!app.config_snapshot().outputs[0].enabled);
            assert!(!app.state.channel(out_cid).unwrap().enabled);
            assert_eq!(
                app.state
                    .visible_waveform_channels()
                    .into_iter()
                    .map(|c| c.id)
                    .collect::<Vec<_>>(),
                vec![in_cid]
            );

            assert!(app.undo_config());
            let cfg = app.config_snapshot();
            assert!(cfg.outputs[0].enabled);
            assert!(
                cfg.graph
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|n| n.id == "n-out-1")
                    .unwrap()
                    .enabled
            );
            assert!(app.state.channel(out_cid).unwrap().enabled);
            assert_eq!(
                app.state
                    .visible_waveform_channels()
                    .into_iter()
                    .map(|c| c.id)
                    .collect::<Vec<_>>(),
                vec![in_cid, out_cid]
            );

            assert!(app.redo_config());
            let cfg = app.config_snapshot();
            assert!(!cfg.outputs[0].enabled);
            assert!(
                !cfg.graph
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|n| n.id == "n-out-1")
                    .unwrap()
                    .enabled
            );
            assert!(!app.state.channel(out_cid).unwrap().enabled);
            assert_eq!(
                app.state
                    .visible_waveform_channels()
                    .into_iter()
                    .map(|c| c.id)
                    .collect::<Vec<_>>(),
                vec![in_cid]
            );
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
}
