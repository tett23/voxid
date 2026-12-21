//! Integration tests for root ADR 0231: the waveform meter row fits its `In` / `Out` labels
//! (docs/adr/0231-node-frame-on-state-and-meter-label-clipping.md).

use std::fs;

use gpui::{Bounds, Pixels, VisualTestContext, px, size};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::{
    METER_FIXED_CHROME_PX, METER_IO_LABEL_FONT_PX, METER_SCALE_LABEL_COUNT,
    METER_SCALE_LABEL_FONT_PX, VoxidApp, waveform_meter_row_height_px,
};
use voxid_gui::ui::tokens::LINE_HEIGHT_MIN_RATIO;

fn debug_bounds_dyn(vcx: &mut VisualTestContext, selector: String) -> Bounds<Pixels> {
    let leaked: &'static str = Box::leak(selector.into_boxed_str());
    vcx.debug_bounds(leaked)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{leaked}`"))
}

#[test]
fn adr0231_i1_a1_meter_row_height_fits_labels() {
    for step in 0..=10_u8 {
        let scale = 1.0 + f32::from(step) * 0.1;
        let content = METER_FIXED_CHROME_PX
            + scale
                * LINE_HEIGHT_MIN_RATIO
                * (METER_SCALE_LABEL_COUNT as f32 * METER_SCALE_LABEL_FONT_PX
                    + METER_IO_LABEL_FONT_PX);
        let height = waveform_meter_row_height_px(scale);
        assert!(
            height + 1e-3 >= content,
            "scale {scale}: row {height} px is shorter than its content {content} px"
        );
    }

    for (scale, expected) in [
        (1.0, 102.0),
        (1.1, 114.0),
        (2.0, 193.0),
        (0.5, 102.0),
        (3.0, 193.0),
        (f32::NAN, 102.0),
    ] {
        assert_eq!(
            waveform_meter_row_height_px(scale),
            expected,
            "scale {scale}"
        );
    }
}

#[gpui::test]
async fn adr0231_i2_a1_io_labels_stay_inside_meter_box(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("voxid-adr0231-gui-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = VoxidConfig::default();
    let mut mic = InputDevice::new("in-0", "Mic");
    mic.enabled = true;
    cfg.inputs.push(mic);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(cx).unwrap();
    let cid = app.read_with(cx, |this, _| this.state.visible_waveform_channels()[0].id.0);

    for scale in [1.0_f32, 1.1, 2.0] {
        app.update(cx, |this, cx| {
            this.state.center_pane_mode = CenterPaneMode::Waveform2D;
            this.set_ui_text_scale(scale);
            cx.notify();
        });
        vcx.run_until_parked();

        let labels = debug_bounds_dyn(&mut vcx, format!("meter-io-labels-{cid}"));
        let meter = debug_bounds_dyn(&mut vcx, format!("meter-box-{cid}"));
        assert!(
            labels.size.height > px(0.0) && labels.bottom() <= meter.bottom(),
            "scale {scale}: In/Out labels {labels:?} overflow the meter box {meter:?}"
        );
    }

    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir);
}
