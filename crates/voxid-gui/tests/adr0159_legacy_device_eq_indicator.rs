//! Surface active legacy device EQ indicators and one-click clear tests for ADR 0159.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{
    EqBandConfig, EqFilterType, InputDevice, OutputDevice, ParametricEqConfig, VoxidConfig,
};
use voxid::fs::save_config;
use voxid::ui_state::{ChannelId, SelectionTarget};
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0159-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[gpui::test]
fn adr0159_active_legacy_device_eq_displays_badges_and_clears_without_rebuild(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("badges");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();

    let mut inp = InputDevice::new("in-1", "System Audio");
    inp.eq = ParametricEqConfig {
        bypass: false,
        bands: vec![EqBandConfig {
            enabled: true,
            filter_type: EqFilterType::LowShelf,
            freq_hz: 200.0,
            gain_db: -23.5,
            q: 0.707,
            slope_db_oct: 24,
        }],
    };
    cfg.inputs.push(inp);

    let mut out = OutputDevice::new("out-1", "Main Out");
    out.eq = ParametricEqConfig {
        bypass: false,
        bands: vec![EqBandConfig {
            enabled: true,
            filter_type: EqFilterType::HighPass,
            freq_hz: 120.0,
            gain_db: 0.0,
            q: 0.707,
            slope_db_oct: 12,
        }],
    };
    cfg.outputs.push(out);
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.selected_target = Some(SelectionTarget::Channel(ChannelId(0)));
            this.layout_mut_for_test()
                .edit_for_test(|c| c.show_eq_panel = true);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("sb-eq-badge-0").is_some());
    assert!(vcx.debug_bounds("sb-eq-badge-10000").is_some());
    assert!(vcx.debug_bounds("insp-clear-device-eq").is_some());
    assert!(vcx.debug_bounds("eq-legacy-device-badge").is_some());
    assert!(vcx.debug_bounds("eq-legacy-device-clear").is_some());

    let initial_rebuilds = window
        .read_with(&vcx, |this, _| {
            assert_eq!(this.active_legacy_device_eq_count(), 2);
            this.bridge().unwrap().structural_graph_swap_count()
        })
        .unwrap();

    // Clear input channel EQ from inspector helper (live SetInputEq, no rebuild).
    window
        .update(&mut vcx, |this, _, cx| {
            assert!(this.clear_channel_legacy_eq_with_undo(ChannelId(0)));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("sb-eq-badge-0").is_none());
    assert!(vcx.debug_bounds("insp-clear-device-eq").is_none());
    assert!(vcx.debug_bounds("eq-legacy-device-badge").is_some());

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(this.active_legacy_device_eq_count(), 1);
            assert!(!VoxidApp::has_active_legacy_eq(
                &this.desired_config.inputs[0].eq
            ));
            assert_eq!(
                this.bridge().unwrap().structural_graph_swap_count(),
                initial_rebuilds
            );
        })
        .unwrap();

    // Clear remaining output EQ from Master EQ header helper.
    window
        .update(&mut vcx, |this, _, cx| {
            assert!(this.clear_all_legacy_device_eq_with_undo());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("eq-legacy-device-badge").is_none());
    assert!(vcx.debug_bounds("eq-legacy-device-clear").is_none());

    window
        .update(&mut vcx, |this, _, cx| {
            assert_eq!(this.active_legacy_device_eq_count(), 0);
            assert_eq!(
                this.bridge().unwrap().structural_graph_swap_count(),
                initial_rebuilds
            );
            // Undo restores output EQ.
            assert!(this.undo_config());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("eq-legacy-device-badge").is_some());
    let _ = fs::remove_dir_all(&dir);
}
