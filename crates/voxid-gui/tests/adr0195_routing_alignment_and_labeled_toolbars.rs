//! Integration tests for root ADR 0195: Inspector routing row alignment, labeled two-row
//! toolbars, explicit `"Reset 100%"` zoom reset label, and UI catalog entries
//! (docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md).

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, VisualTestContext, px, size};
use voxid::config::{GraphPortRef, InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::{CenterPaneMode, ChannelId, SelectionTarget};
use voxid::web_trial::RuntimeTarget;
use voxid_gui::app::VoxidApp;
use voxid_gui::ui::catalog::{ALL_CATALOG_STATES, UiCatalog, UiCatalogView};
use voxid_gui::ui::controls::{
    ROUTE_COL_GAP_PX, ROUTE_STEP_COL_W, ROUTE_TAP_COL_W, ROUTE_TOGGLE_COL_W,
};
use voxid_gui::ui::tokens::WCAG_TARGET_MIN_PX;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx195-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let pos = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"))
        .center();
    vcx.simulate_mouse_move(pos, None, Modifiers::default());
    vcx.simulate_click(pos, Modifiers::default());
    vcx.run_until_parked();
}

fn shutdown_app(app: &gpui::Entity<VoxidApp>, cx: &mut gpui::TestAppContext, dir: &PathBuf) {
    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(dir);
}

#[gpui::test]
fn adr0195_i1_a1_inspector_routing_rows_align_and_never_clip(cx: &mut gpui::TestAppContext) {
    // Structural check: inspector uses aligned_route_header / aligned_route_row / route_column_toggle
    // with with_truncated_tooltip and zero-output empty state preserved.
    let inspector_rs = include_str!("../src/app/views/inspector.rs");
    assert!(inspector_rs.contains("aligned_route_header(\"Output\", \"Send\", \"Tap\", \"dB\")"));
    assert!(inspector_rs.contains("aligned_route_row("));
    assert!(inspector_rs.contains("route_column_toggle("));
    assert!(inspector_rs.contains("with_truncated_tooltip("));
    assert!(inspector_rs.contains("in-route-label-"));
    assert!(inspector_rs.contains("in-route-controls-"));

    // 1. Mixed long connected output + short disconnected output.
    let dir = temp_dir("r");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = VoxidConfig::default();
    let mut mic = InputDevice::new("in-1", "Mic 1");
    mic.enabled = true;
    cfg.inputs.push(mic);
    cfg.outputs
        .push(OutputDevice::new("out-long", "FOSTEX USB AUDIO HP-A4"));
    cfg.outputs.push(OutputDevice::new("out-short", "Main"));
    cfg.sends.push(voxid::config::MixerSend {
        input_id: "in-1".to_string(),
        output_id: "out-long".to_string(),
        level_db: 0.0,
        tap: voxid::config::SendTap::PostFader,
        enabled: true,
    });
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let app = window.root(cx).unwrap();
    vcx.run_until_parked();

    // Ensure the input channel is selected in the inspector.
    let input_cid = app.update(cx, |this, cx| {
        let cid = this
            .state
            .channels
            .iter()
            .find(|c| c.direction == voxid::ui_state::IoDirection::Input)
            .unwrap_or_else(|| {
                panic!(
                    "must have input channel (channels={:?}, last_error={:?})",
                    this.state.channels, this.last_error
                )
            })
            .id;
        this.select_target(SelectionTarget::Channel(cid));
        cx.notify();
        cid
    });
    vcx.run_until_parked();

    assert_eq!(input_cid.0, 0, "expected first input channel to have id 0");
    let toggle_0_id = "in-route-0-0";
    let toggle_1_id = "in-route-0-1";
    let ctrl_0_id = "in-route-controls-0-0";
    let ctrl_1_id = "in-route-controls-0-1";
    let label_0_id = "in-route-label-0-0";
    let label_1_id = "in-route-label-0-1";
    let tap_0_id = "in-tap-0-0";
    let send_m_0_id = "in-send-m-0-0";
    let send_p_0_id = "in-send-p-0-0";

    let scroll = vcx
        .debug_bounds("inspector-scroll")
        .expect("inspector-scroll bounds missing");
    let ctrl_0 = vcx
        .debug_bounds(ctrl_0_id)
        .expect("connected controls bounds missing");
    let ctrl_1 = vcx
        .debug_bounds(ctrl_1_id)
        .expect("disconnected controls bounds missing");
    let toggle_0 = vcx
        .debug_bounds(toggle_0_id)
        .expect("connected toggle bounds missing");
    let toggle_1 = vcx
        .debug_bounds(toggle_1_id)
        .expect("disconnected toggle bounds missing");
    let label_0 = vcx
        .debug_bounds(label_0_id)
        .expect("connected label bounds missing");
    let label_1 = vcx
        .debug_bounds(label_1_id)
        .expect("disconnected label bounds missing");
    let tap_0 = vcx
        .debug_bounds(tap_0_id)
        .expect("connected tap bounds missing");
    let send_m_0 = vcx
        .debug_bounds(send_m_0_id)
        .expect("connected -3 bounds missing");
    let send_p_0 = vcx
        .debug_bounds(send_p_0_id)
        .expect("connected +3 bounds missing");

    // Disconnected row must not render tap / -3 / +3 buttons.
    assert!(vcx.debug_bounds("in-tap-0-1").is_none());
    assert!(vcx.debug_bounds("in-send-m-0-1").is_none());
    assert!(vcx.debug_bounds("in-send-p-0-1").is_none());

    // Exact X alignment and right-edge alignment between connected and disconnected rows.
    let dx_toggle = (f32::from(toggle_0.origin.x) - f32::from(toggle_1.origin.x)).abs();
    let dx_ctrl_right = (f32::from(ctrl_0.right()) - f32::from(ctrl_1.right())).abs();
    assert!(
        dx_toggle < 1e-3,
        "ON/OFF X mismatch: {dx_toggle} px ({toggle_0:?} vs {toggle_1:?})"
    );
    assert!(
        dx_ctrl_right < 1e-3,
        "controls right-edge mismatch: {dx_ctrl_right} px ({ctrl_0:?} vs {ctrl_1:?})"
    );

    // Fixed total width = 156.0 px.
    let expected_cluster_w =
        ROUTE_TOGGLE_COL_W + ROUTE_TAP_COL_W + ROUTE_STEP_COL_W * 2.0 + ROUTE_COL_GAP_PX * 3.0;
    assert!((f32::from(ctrl_0.size.width) - expected_cluster_w).abs() < 1e-3);
    assert!((f32::from(ctrl_1.size.width) - expected_cluster_w).abs() < 1e-3);

    // Labels must never overlap right controls, and controls must stay within inspector-scroll.
    assert!(
        label_0.right() <= ctrl_0.left() + px(1e-3),
        "long label {:?} overlaps controls {:?}",
        label_0,
        ctrl_0
    );
    assert!(
        label_1.right() <= ctrl_1.left() + px(1e-3),
        "short label {:?} overlaps controls {:?}",
        label_1,
        ctrl_1
    );
    assert!(
        ctrl_0.right() <= scroll.right() + px(1e-3),
        "connected controls {:?} overflow inspector-scroll {:?}",
        ctrl_0,
        scroll
    );
    assert!(
        ctrl_1.right() <= scroll.right() + px(1e-3),
        "disconnected controls {:?} overflow inspector-scroll {:?}",
        ctrl_1,
        scroll
    );

    // Fixed column widths and >= 24.0 px target height (ADR 0056).
    for (name, bounds, expected_w) in [
        ("in-route-0", toggle_0, ROUTE_TOGGLE_COL_W),
        ("in-route-1", toggle_1, ROUTE_TOGGLE_COL_W),
        ("in-tap-0", tap_0, ROUTE_TAP_COL_W),
        ("in-send-m-0", send_m_0, ROUTE_STEP_COL_W),
        ("in-send-p-0", send_p_0, ROUTE_STEP_COL_W),
    ] {
        assert!(
            (f32::from(bounds.size.width) - expected_w).abs() < 1e-3,
            "{name} width {:?} != {expected_w}",
            bounds.size.width
        );
        assert!(
            f32::from(bounds.size.height) >= WCAG_TARGET_MIN_PX,
            "{name} height {:?} < {WCAG_TARGET_MIN_PX}",
            bounds.size.height
        );
    }

    shutdown_app(&app, cx, &dir);

    // 2. Zero output channels: empty state shown with insp-sends-add-out.
    let dir_empty = temp_dir("re");
    let cfg_path_empty = dir_empty.join("config.toml");
    let rt_dir_empty = dir_empty.join("run");
    let mut cfg_empty = VoxidConfig::default();
    let mut mic_only = InputDevice::new("in-1", "Mic 1");
    mic_only.enabled = true;
    cfg_empty.inputs.push(mic_only);
    save_config(&cfg_path_empty, &cfg_empty).unwrap();

    let window_empty = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path_empty.clone(),
            rt_dir_empty.clone(),
        )
    });
    let mut vcx_empty = VisualTestContext::from_window(window_empty.into(), cx);
    let app_empty = window_empty.root(cx).unwrap();
    vcx_empty.run_until_parked();
    app_empty.update(cx, |this, cx| {
        this.select_target(SelectionTarget::Channel(ChannelId(0)));
        cx.notify();
    });
    vcx_empty.run_until_parked();

    assert!(vcx_empty.debug_bounds("insp-sends-add-out").is_some());
    assert!(vcx_empty.debug_bounds("in-route-controls-0-0").is_none());

    shutdown_app(&app_empty, cx, &dir_empty);
}

#[gpui::test]
fn adr0195_i2_a2_waveform_toolbar_two_row_labeled_layout(cx: &mut gpui::TestAppContext) {
    let waveform_rs = include_str!("../src/app/views/waveform.rs");
    for label in [
        "\"Channels:\"",
        "\"Range:\"",
        "\"Buffer:\"",
        "\"Time Zoom:\"",
        "\"Amp Zoom:\"",
    ] {
        assert!(
            waveform_rs.contains(label),
            "waveform.rs must include toolbar label {label}"
        );
    }
    for legacy in ["\"T:\"", "\"V:\"", "\"Buf:\""] {
        assert!(
            !waveform_rs.contains(legacy),
            "waveform.rs must not contain legacy abbreviated label {legacy}"
        );
    }
    assert!(waveform_rs.contains("labeled_toolbar_row()"));
    assert!(waveform_rs.contains("toolbar_group("));
    assert!(waveform_rs.contains("toolbar_divider()"));

    let required_selectors = [
        "waveform-toolbar",
        "waveform-enabled-only",
        "scope-all",
        "scope-selected",
        "tb-100ms",
        "tb-250ms",
        "tb-500ms",
        "tb-2s",
        "tb-10s",
        "freeze-toggle",
        "waveform-time-zoom-out",
        "waveform-time-zoom-label",
        "waveform-time-zoom-in",
        "waveform-time-zoom-reset",
        "waveform-time-window-readout",
        "waveform-zoom-out",
        "waveform-zoom-label",
        "waveform-zoom-in",
        "waveform-zoom-reset",
        "waveform-buffer-presets",
        "buffer-preset-64",
        "buffer-preset-128",
        "buffer-preset-256",
        "buffer-preset-512",
    ];

    for (w, h) in [(1360.0, 860.0), (960.0, 640.0)] {
        let dir = temp_dir(&format!("wf{w:.0}"));
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("run");
        let mut cfg = VoxidConfig::default();
        let mut mic = InputDevice::new("in-1", "Mic 1");
        mic.enabled = true;
        cfg.inputs.push(mic);
        cfg.outputs.push(OutputDevice::new("out-1", "Main"));
        save_config(&cfg_path, &cfg).unwrap();

        let window = cx.open_window(size(px(w), px(h)), |_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        let app = window.root(cx).unwrap();
        vcx.run_until_parked();

        for mode in [CenterPaneMode::Waveform2D, CenterPaneMode::Split] {
            app.update(cx, |this, cx| {
                this.state.center_pane_mode = mode;
                cx.notify();
            });
            vcx.run_until_parked();

            for sel in required_selectors {
                assert!(
                    vcx.debug_bounds(sel).is_some(),
                    "missing `{sel}` in {mode:?} at {w}x{h}"
                );
            }

            // Two-row vertical separation: top row (Channels / Range / Buffer) sits above bottom row (Time Zoom / Amp Zoom).
            let top_el = vcx.debug_bounds("waveform-enabled-only").unwrap();
            let buf_el = vcx.debug_bounds("waveform-buffer-presets").unwrap();
            let time_zoom = vcx.debug_bounds("waveform-time-zoom-out").unwrap();
            let amp_zoom = vcx.debug_bounds("waveform-zoom-out").unwrap();
            assert!(
                top_el.bottom() <= time_zoom.top() + px(1e-3),
                "top row {:?} must be above time zoom row {:?} in {mode:?} at {w}x{h}",
                top_el,
                time_zoom
            );
            assert!(
                buf_el.bottom() <= amp_zoom.top() + px(1e-3),
                "buffer group {:?} must be above amp zoom row {:?} in {mode:?} at {w}x{h}",
                buf_el,
                amp_zoom
            );
            if (w - 1360.0).abs() < 1e-3 {
                let dy_top = (f32::from(top_el.center().y) - f32::from(buf_el.center().y)).abs();
                assert!(
                    dy_top < 1e-3,
                    "top row wrapped at 1360x860 in {mode:?}: top_el={top_el:?}, buf_el={buf_el:?}"
                );
            }
        }

        // BrowserDemo hides waveform-buffer-presets while keeping the other 4 groups.
        let orig_target = app.update(cx, |this, cx| {
            let prev = this.trial_banner.target;
            this.state.center_pane_mode = CenterPaneMode::Waveform2D;
            this.trial_banner.target = RuntimeTarget::BrowserDemo;
            cx.notify();
            prev
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("waveform-buffer-presets").is_none());
        assert!(vcx.debug_bounds("waveform-enabled-only").is_some());
        assert!(vcx.debug_bounds("tb-500ms").is_some());
        assert!(vcx.debug_bounds("waveform-time-zoom-out").is_some());
        assert!(vcx.debug_bounds("waveform-zoom-out").is_some());

        // Buffer switch in progress keeps all preset buttons rendered at the same positions.
        app.update(cx, |this, cx| {
            this.trial_banner.target = orig_target;
            cx.notify();
        });
        vcx.run_until_parked();
        let before_64 = vcx.debug_bounds("buffer-preset-64").unwrap();
        let started = app.update(cx, |this, cx| {
            let ok = this
                .bridge_mut()
                .and_then(|b| b.begin_buffer_frames_switch(128).ok())
                .unwrap_or(false);
            cx.notify();
            ok
        });
        vcx.run_until_parked();
        if started {
            let during_64 = vcx.debug_bounds("buffer-preset-64").unwrap();
            assert!((f32::from(before_64.origin.x) - f32::from(during_64.origin.x)).abs() < 1e-3);
            assert!(
                (f32::from(before_64.size.width) - f32::from(during_64.size.width)).abs() < 1e-3
            );
            for preset in [
                "buffer-preset-64",
                "buffer-preset-128",
                "buffer-preset-256",
                "buffer-preset-512",
            ] {
                assert!(vcx.debug_bounds(preset).is_some());
            }
        }

        // NodeEditor hides waveform-toolbar completely.
        app.update(cx, |this, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("waveform-toolbar").is_none());

        shutdown_app(&app, cx, &dir);
    }
}

#[gpui::test]
fn adr0195_i3_a3_node_editor_toolbar_two_row_labeled_layout(cx: &mut gpui::TestAppContext) {
    let node_render_rs = include_str!("../src/node_editor/render.rs");
    for label in [
        "\"Add Node:\"",
        "\"Group:\"",
        "\"Selection:\"",
        "\"History:\"",
        "\"Layout:\"",
        "\"Chain:\"",
        "\"Zoom:\"",
    ] {
        assert!(
            node_render_rs.contains(label),
            "node_editor/render.rs must include toolbar label {label}"
        );
    }
    assert!(
        !node_render_rs.contains("crate::app::render_zoom_controls"),
        "node_editor/render.rs must call crate::ui::controls::render_zoom_controls directly"
    );
    for chain_btn_id in ["chain-export-open", "chain-import-open"] {
        let start = node_render_rs
            .find(&format!("pill_button(\"{chain_btn_id}\""))
            .unwrap_or_else(|| panic!("missing {chain_btn_id} in node_editor/render.rs"));
        let snippet = &node_render_rs[start..(start + 260).min(node_render_rs.len())];
        assert!(
            !snippet.contains(".px(px(6.0))"),
            "{chain_btn_id} must not override pill padding with .px(px(6.0))"
        );
    }

    let add_node_ids = [
        "add-node-gain",
        "add-node-delay",
        "add-node-gate",
        "add-node-ns",
        "add-node-eq",
        "add-node-comp",
        "add-node-lim",
        "add-node-vc",
        "add-node-vp",
        "add-node-binaural",
        "add-node-reverb",
        "add-node-voice-isolation",
        "add-node-split",
        "add-node-mix",
    ];
    let always_present_ids = [
        "node-editor-toolbar",
        "add-empty-group",
        "graph-undo",
        "graph-redo",
        "auto-align",
        "chain-export-open",
        "chain-import-open",
        "zoom-out",
        "zoom-level-label",
        "zoom-in",
        "zoom-reset",
    ];

    for (w, h) in [(1360.0, 860.0), (960.0, 640.0)] {
        let dir = temp_dir(&format!("ne{w:.0}"));
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("run");
        let mut cfg = VoxidConfig::default();
        let mut mic = InputDevice::new("in-1", "Mic 1");
        mic.enabled = true;
        cfg.inputs.push(mic);
        cfg.outputs.push(OutputDevice::new("out-1", "Main"));
        save_config(&cfg_path, &cfg).unwrap();

        let window = cx.open_window(size(px(w), px(h)), |_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        let app = window.root(cx).unwrap();
        app.update(cx, |this, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.selected_graph_nodes.clear();
            this.pending_wire_from = None;
            this.state.graph_selection = None;
            this.selected_graph_group = None;
            cx.notify();
        });
        vcx.run_until_parked();

        // Unselected & non-wiring state: Selection group buttons are absent.
        for id in add_node_ids.iter().chain(always_present_ids.iter()) {
            assert!(
                vcx.debug_bounds(id).is_some(),
                "missing `{id}` in NodeEditor unselected state at {w}x{h}"
            );
        }
        assert!(vcx.debug_bounds("cancel-wire").is_none());
        assert!(vcx.debug_bounds("group-selected-nodes").is_none());
        assert!(vcx.debug_bounds("delete-graph-sel").is_none());

        // Top row sits above bottom row.
        let top_el = vcx.debug_bounds("add-node-gain").unwrap();
        let history_el = vcx.debug_bounds("graph-undo").unwrap();
        assert!(top_el.bottom() <= history_el.top() + px(1e-3));

        // At standard width 1360x860, all zoom controls stay on a single line (center Y within 1e-3 px).
        if (w - 1360.0).abs() < 1e-3 {
            let zoom_ids = ["zoom-out", "zoom-level-label", "zoom-in", "zoom-reset"];
            let ys: Vec<f32> = zoom_ids
                .iter()
                .map(|id| f32::from(vcx.debug_bounds(id).unwrap().center().y))
                .collect();
            let min_y = ys.iter().copied().fold(f32::INFINITY, f32::min);
            let max_y = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            assert!(
                (max_y - min_y) < 1e-3,
                "zoom controls wrapped at 1360x860: ys={ys:?}"
            );
        }

        // Selected + wiring state: Selection group shows all 3 contextual controls.
        app.update(cx, |this, cx| {
            this.pending_wire_from = Some(GraphPortRef {
                node_id: "in-1".to_string(),
                port: "out".to_string(),
            });
            this.selected_graph_nodes.insert("in-1".to_string());
            this.state.graph_selection = Some(voxid::ui_state::GraphSelectionTarget::GraphNode(
                "in-1".to_string(),
            ));
            cx.notify();
        });
        vcx.run_until_parked();

        for id in [
            "cancel-wire",
            "group-selected-nodes",
            "delete-graph-sel",
            "graph-undo",
            "graph-redo",
            "auto-align",
        ] {
            assert!(
                vcx.debug_bounds(id).is_some(),
                "missing `{id}` in NodeEditor selected+wiring state at {w}x{h}"
            );
        }

        if (w - 1360.0).abs() < 1e-3 {
            let zoom_ids = ["zoom-out", "zoom-level-label", "zoom-in", "zoom-reset"];
            let ys: Vec<f32> = zoom_ids
                .iter()
                .map(|id| f32::from(vcx.debug_bounds(id).unwrap().center().y))
                .collect();
            let min_y = ys.iter().copied().fold(f32::INFINITY, f32::min);
            let max_y = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            assert!(
                (max_y - min_y) < 1e-3,
                "zoom controls wrapped with Selection visible at 1360x860: ys={ys:?}"
            );
        }

        shutdown_app(&app, cx, &dir);
    }
}

#[gpui::test]
fn adr0195_i4_a4_zoom_reset_button_uses_explicit_reset_100_label(cx: &mut gpui::TestAppContext) {
    let controls_rs = include_str!("../src/ui/controls.rs");
    assert!(
        controls_rs.contains(r#"pill_button(ids.reset, "Reset 100%", false)"#),
        "render_zoom_controls must label reset button \"Reset 100%\""
    );

    let dir = temp_dir("zr");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = VoxidConfig::default();
    let mut mic = InputDevice::new("in-1", "Mic 1");
    mic.enabled = true;
    cfg.inputs.push(mic);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let app = window.root(cx).unwrap();
    vcx.run_until_parked();

    // Waveform time zoom (25%..=800%) and amplitude zoom (25%..=400%) label width & reset X stability.
    let mut time_label_ws = Vec::new();
    let mut time_reset_xs = Vec::new();
    for z in [0.25_f32, 0.75, 1.0, 8.0] {
        app.update(cx, |this, cx| {
            this.state.center_pane_mode = CenterPaneMode::Waveform2D;
            this.waveform_time_zoom = z;
            cx.notify();
        });
        vcx.run_until_parked();
        time_label_ws.push(f32::from(
            vcx.debug_bounds("waveform-time-zoom-label")
                .unwrap()
                .size
                .width,
        ));
        time_reset_xs.push(f32::from(
            vcx.debug_bounds("waveform-time-zoom-reset")
                .unwrap()
                .origin
                .x,
        ));
    }
    let spread = |vals: &[f32]| {
        vals.iter().copied().fold(f32::NEG_INFINITY, f32::max)
            - vals.iter().copied().fold(f32::INFINITY, f32::min)
    };
    assert!(
        spread(&time_label_ws) < 1e-3,
        "time zoom label widths drifted: {time_label_ws:?}"
    );
    assert!(
        spread(&time_reset_xs) < 1e-3,
        "time zoom reset X drifted: {time_reset_xs:?}"
    );
    click_selector(&mut vcx, "waveform-time-zoom-reset");
    app.read_with(cx, |this, _| {
        assert!((this.waveform_time_zoom - 1.0).abs() < 1e-6);
    });

    let mut amp_label_ws = Vec::new();
    let mut amp_reset_xs = Vec::new();
    for z in [0.25_f32, 0.75, 1.0, 4.0] {
        app.update(cx, |this, cx| {
            this.waveform_zoom = z;
            cx.notify();
        });
        vcx.run_until_parked();
        amp_label_ws.push(f32::from(
            vcx.debug_bounds("waveform-zoom-label").unwrap().size.width,
        ));
        amp_reset_xs.push(f32::from(
            vcx.debug_bounds("waveform-zoom-reset").unwrap().origin.x,
        ));
    }
    assert!(
        spread(&amp_label_ws) < 1e-3,
        "amp zoom label widths drifted: {amp_label_ws:?}"
    );
    assert!(
        spread(&amp_reset_xs) < 1e-3,
        "amp zoom reset X drifted: {amp_reset_xs:?}"
    );
    click_selector(&mut vcx, "waveform-zoom-reset");
    app.read_with(cx, |this, _| {
        assert!((this.waveform_zoom - 1.0).abs() < 1e-6);
    });

    // Node editor zoom (50%..=200%) label width & reset X stability + pan reset.
    let mut ne_label_ws = Vec::new();
    let mut ne_reset_xs = Vec::new();
    for z in [0.5_f32, 0.73, 1.0, 2.0] {
        app.update(cx, |this, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.graph_zoom = z;
            this.graph_pan = (42.0, -18.0);
            cx.notify();
        });
        vcx.run_until_parked();
        ne_label_ws.push(f32::from(
            vcx.debug_bounds("zoom-level-label").unwrap().size.width,
        ));
        ne_reset_xs.push(f32::from(vcx.debug_bounds("zoom-reset").unwrap().origin.x));
    }
    assert!(
        spread(&ne_label_ws) < 1e-3,
        "node editor zoom label widths drifted: {ne_label_ws:?}"
    );
    assert!(
        spread(&ne_reset_xs) < 1e-3,
        "node editor zoom reset X drifted: {ne_reset_xs:?}"
    );
    click_selector(&mut vcx, "zoom-reset");
    app.read_with(cx, |this, _| {
        assert!((this.graph_zoom - 1.0).abs() < 1e-6);
        assert_eq!(this.graph_pan, (0.0, 0.0));
    });

    shutdown_app(&app, cx, &dir);
}

#[gpui::test]
fn adr0195_i5_a4_catalog_registers_toolbar_route_and_zoom_entries(cx: &mut gpui::TestAppContext) {
    let catalog = UiCatalog::default_catalog();
    for id in ["toolbar-group", "aligned-route-row", "zoom-controls"] {
        assert!(
            catalog.entries.iter().any(|e| e.id == id),
            "UiCatalog must register `{id}`"
        );
    }
    assert!(catalog.all_contrast_pairs_meet_aa());
    assert!(catalog.all_targets_meet_adr0056());

    for (w, h) in [(1360.0, 860.0), (960.0, 640.0)] {
        let window = cx.open_window(size(px(w), px(h)), |_window, _cx| UiCatalogView::new());
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        for state in ALL_CATALOG_STATES {
            window
                .update(&mut vcx, |view, _, cx| {
                    view.select_state(state);
                    cx.notify();
                })
                .unwrap();
            vcx.run_until_parked();
            for preview_id in [
                "cat-toolbar-group",
                "cat-aligned-route-row",
                "cat-zoom-controls",
                "cat-zoom-reset",
                "cat-route-controls-connected",
                "cat-route-controls-disconnected",
            ] {
                let b = vcx.debug_bounds(preview_id).unwrap_or_else(|| {
                    panic!("missing `{preview_id}` in catalog state `{state}` at {w}x{h}")
                });
                assert!(f32::from(b.size.width) > 0.0 && f32::from(b.size.height) > 0.0);
            }
        }
    }
}
