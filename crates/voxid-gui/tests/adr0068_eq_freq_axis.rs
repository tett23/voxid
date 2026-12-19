//! GUI EQ frequency axis strip, curve bounds preservation, and paint_quad grid tests for ADR 0068 (I3, A3)
//! (docs/adr/0068-eq-panel-frequency-axis-labels.md).

use gpui::{Bounds, point, px, size};
use voxid::config::{EqBandConfig, EqFilterType};
use voxid_gui::app::{
    VoxidApp, eq_band_handle_norm_pos, eq_curve_drag_params_from_norm, eq_freq_to_norm_x,
};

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
fn adr0068_i3_a3_eq_panel_axis_strip_preserves_curve_bounds_and_paint_quad(
    _cx: &mut gpui::TestAppContext,
) {
    let app_rs = include_str!("../src/app/views/eq.rs");

    // 1. render_eq_panel places eq-freq-axis outside eq-curve-box using plan_eq_freq_axis_labels.
    let render_fn = extract_fn_body(app_rs, "pub(in crate::app) fn render_eq_panel(");
    assert!(
        render_fn.contains("\"eq-curve-box\""),
        "render_eq_panel must contain `eq-curve-box`"
    );
    assert!(
        render_fn.contains("\"eq-freq-axis\""),
        "render_eq_panel must contain `eq-freq-axis`"
    );
    assert!(
        render_fn.contains("plan_eq_freq_axis_labels"),
        "render_eq_panel must call `plan_eq_freq_axis_labels`"
    );
    let curve_box_pos = render_fn
        .find("\"eq-curve-box\"")
        .expect("eq-curve-box present");
    let band_pills_pos = render_fn
        .find("let mut band_pills")
        .expect("band_pills present");
    let axis_pos = render_fn
        .find("\"eq-freq-axis\"")
        .expect("eq-freq-axis present");
    assert!(
        axis_pos > curve_box_pos && axis_pos > band_pills_pos,
        "eq-freq-axis must be constructed outside eq-curve-box"
    );

    // 2. paint_eq_curve_canvas uses EQ_FREQ_AXIS_TICKS and eq_freq_to_norm_x with window.paint_quad only.
    let paint_fn = extract_fn_body(app_rs, "pub(in crate::app) fn paint_eq_curve_canvas(");
    assert!(
        paint_fn.contains("EQ_FREQ_AXIS_TICKS"),
        "paint_eq_curve_canvas must reference EQ_FREQ_AXIS_TICKS"
    );
    assert!(
        paint_fn.contains("eq_freq_to_norm_x"),
        "paint_eq_curve_canvas must use eq_freq_to_norm_x"
    );
    assert!(
        paint_fn.contains("window.paint_quad("),
        "paint_eq_curve_canvas must paint via window.paint_quad"
    );
    assert!(
        !paint_fn.contains("PathBuilder") && !paint_fn.contains("paint_path"),
        "paint_eq_curve_canvas must not use PathBuilder or paint_path"
    );

    // 3. Coordinate roundtrip on Bounds<Pixels> matches eq_curve_norm_from_pos and eq_band_handle_norm_pos.
    let bounds = Bounds {
        origin: point(px(100.0), px(200.0)),
        size: size(px(500.0), px(120.0)),
    };
    let band = EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::Peaking,
        freq_hz: 1000.0,
        gain_db: 6.0,
        q: 1.5,
        ..EqBandConfig::default()
    };
    let (hx, hy) = eq_band_handle_norm_pos(band);
    assert!((hx - eq_freq_to_norm_x(1000.0)).abs() < 1e-6);

    let px_pos = point(px(100.0 + hx * 500.0), px(200.0 + hy * 120.0));
    let (tx, ty) = VoxidApp::eq_curve_norm_from_pos(bounds, px_pos).expect("valid bounds");
    assert!((tx - hx).abs() < 1e-5);
    assert!((ty - hy).abs() < 1e-5);

    let (drag_freq, drag_gain, _) =
        eq_curve_drag_params_from_norm(band.filter_type, tx, ty, band.gain_db, band.q);
    assert!((drag_freq - band.freq_hz).abs() < 0.05);
    assert!((drag_gain - band.gain_db).abs() < 1e-3);
}
