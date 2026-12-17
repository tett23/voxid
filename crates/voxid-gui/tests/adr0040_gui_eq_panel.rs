//! GUI EQ panel, paint_quad frequency curve, and pipeline stage management tests for ADR 0040 (I3, A3)
//! (docs/adr/0040-device-and-master-eq-panel-and-denoiser.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext;
use voxid::config::{
    EqBandConfig, EqFilterType, GraphNodeKind, InputDevice, OutputDevice, ParametricEqConfig,
    VoxidConfig,
};
use voxid::fs::save_config;
use voxid::ui_state::{ChannelId, SelectionTarget};
use voxid_gui::app::{
    EqCurveSample, EqTargetTab, MAX_EQ_CURVE_COLUMNS, VoxidApp, sample_eq_curve_columns,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0040-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn extract_fn_body<'a>(src: &'a str, fn_sig: &str) -> &'a str {
    let start = src
        .find(fn_sig)
        .unwrap_or_else(|| panic!("missing function signature `{fn_sig}`"));
    let rest = &src[start..];
    let brace_open = rest.find('{').expect("missing opening brace");
    let mut depth = 0_usize;
    for (idx, ch) in rest[brace_open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &rest[..=brace_open + idx];
                }
            }
            _ => {}
        }
    }
    panic!("unclosed function body for `{fn_sig}`");
}

#[gpui::test]
fn adr0040_i3_a3_gui_device_master_eq_switch_and_pipeline_reorder(cx: &mut gpui::TestAppContext) {
    // 1. Structural check (I3, A3): EQ curve painter uses window.paint_quad only (no PathBuilder/paint_path).
    let app_rs = include_str!("../src/app.rs");
    let eq_paint_fn = extract_fn_body(app_rs, "fn paint_eq_curve_canvas(");
    assert!(
        eq_paint_fn.contains("window.paint_quad("),
        "paint_eq_curve_canvas must render using window.paint_quad"
    );
    assert!(
        !eq_paint_fn.contains("PathBuilder") && !eq_paint_fn.contains("paint_path"),
        "paint_eq_curve_canvas must not use PathBuilder or paint_path"
    );

    // 2. Fixed-column curve sampling check.
    let sample_eq = ParametricEqConfig {
        bypass: false,
        bands: vec![EqBandConfig {
            enabled: true,
            filter_type: EqFilterType::Peaking,
            freq_hz: 1000.0,
            gain_db: 8.0,
            q: 1.0,
            ..EqBandConfig::default()
        }],
    };
    let mut cols: [EqCurveSample; MAX_EQ_CURVE_COLUMNS] =
        [EqCurveSample::default(); MAX_EQ_CURVE_COLUMNS];
    let count = sample_eq_curve_columns(&sample_eq, 48_000.0, 640.0, &mut cols);
    assert!(count > 0 && count <= MAX_EQ_CURVE_COLUMNS);
    assert!(cols[..count].iter().all(|c| c.gain_db.is_finite()));
    assert!(cols[..count].iter().any(|c| c.gain_db > 5.0));

    // 3. Runtime state & config sync test in GPUI TestAppContext.
    let dir = temp_dir("a3");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, dir));
    app.update(cx, |this, _cx| {
        this.state.selected_target = Some(SelectionTarget::Channel(ChannelId(0)));
        this.set_eq_target_tab(EqTargetTab::SelectedDevice);
        this.update_active_eq_band(0, |b| {
            b.enabled = true;
            b.filter_type = EqFilterType::LowShelf;
            b.freq_hz = 120.0;
            b.gain_db = 4.5;
            b.q = 0.8;
        });
        assert_eq!(this.config_snapshot().inputs[0].eq.bands[0].gain_db, 4.5);

        // Switch to Master EQ tab and modify band 0
        this.set_eq_target_tab(EqTargetTab::Master);
        this.update_active_eq_band(0, |b| {
            b.enabled = true;
            b.filter_type = EqFilterType::Peaking;
            b.freq_hz = 2500.0;
            b.gain_db = -3.0;
            b.q = 1.5;
        });
        assert_eq!(this.config_snapshot().master_eq.bands[0].gain_db, -3.0);
        assert_eq!(this.config_snapshot().inputs[0].eq.bands[0].gain_db, 4.5);

        // Node graph stage management via bridge API: add nodes, move position, toggle bypass
        let bridge = this.bridge_mut().expect("bridge must be initialized");
        bridge.ensure_graph().unwrap();
        let eq_id = "node-eq-1".to_string();
        let ns_id = "node-ns-1".to_string();
        let comp_id = "node-comp-1".to_string();
        for (id, kind, x) in [
            (&eq_id, GraphNodeKind::Equalizer, 200.0),
            (&ns_id, GraphNodeKind::NoiseSuppressor, 360.0),
            (&comp_id, GraphNodeKind::Compressor, 520.0),
        ] {
            bridge
                .add_graph_node(voxid::config::GraphNodeConfig {
                    id: id.clone(),
                    kind,
                    label: Some(kind.display_name().to_string()),
                    device_id: None,
                    enabled: true,
                    bypass: false,
                    position: voxid::config::NodePosition { x, y: 120.0 },
                    params: std::collections::BTreeMap::new(),
                })
                .unwrap();
        }

        // Move NoiseSuppressor node position
        bridge
            .move_graph_node(&ns_id, voxid::config::NodePosition { x: 240.0, y: 160.0 })
            .unwrap();

        // Toggle bypass on NoiseSuppressor and verify VoxidConfig matches
        bridge.set_graph_node_bypass(&ns_id, true).unwrap();
        let graph = this.config_snapshot().graph.expect("graph must exist");
        let ns_node = graph.nodes.iter().find(|n| n.id == ns_id).unwrap();
        assert!(ns_node.bypass);
        assert_eq!(ns_node.position.x, 240.0);
        assert_eq!(ns_node.position.y, 160.0);
    });
}
