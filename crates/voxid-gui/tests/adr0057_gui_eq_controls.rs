//! GUI EQ direct type/slope/preset controls and HPF/LPF drag tests for ADR 0057 (I2, A3)
//! (docs/adr/0057-eq-steep-hpf-lpf-slope-and-direct-controls.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext;
use voxid::config::{
    EQ_MAX_FREQ_HZ, EQ_MAX_GAIN_DB, EQ_MAX_Q, EQ_MIN_FREQ_HZ, EQ_MIN_Q, EqBandConfig, EqFilterType,
    InputDevice, OutputDevice, VoxidConfig,
};
use voxid::fs::save_config;
use voxid::ui_state::{ChannelId, SelectionTarget};
use voxid_gui::app::{
    EqTargetTab, VoxidApp, eq_band_handle_norm_pos, eq_band_uses_q_vertical_axis,
    eq_curve_drag_params_from_norm, parse_eq_freq_input,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0057-gui-{label}-{}-{n}",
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

#[test]
fn adr0057_i2_hpf_lpf_drag_maps_vertical_to_q_and_preserves_gain() {
    assert!(eq_band_uses_q_vertical_axis(EqFilterType::HighPass));
    assert!(eq_band_uses_q_vertical_axis(EqFilterType::LowPass));
    assert!(!eq_band_uses_q_vertical_axis(EqFilterType::Peaking));
    assert!(!eq_band_uses_q_vertical_axis(EqFilterType::LowShelf));
    assert!(!eq_band_uses_q_vertical_axis(EqFilterType::HighShelf));

    // HPF / LPF: dragging from center (0.5, 0.5) to top-right (0.9, 0.1) increases freq and q, leaves gain_db untouched.
    for ft in [EqFilterType::HighPass, EqFilterType::LowPass] {
        let initial_gain = 3.5_f32;
        let initial_q = 1.0_f32;
        let (f_mid, g_mid, q_mid) =
            eq_curve_drag_params_from_norm(ft, 0.5, 0.5, initial_gain, initial_q);
        let (f_top_right, g_top_right, q_top_right) =
            eq_curve_drag_params_from_norm(ft, 0.9, 0.1, initial_gain, initial_q);

        assert!(f_top_right > f_mid);
        assert!(q_top_right > q_mid && q_top_right <= EQ_MAX_Q);
        assert!(q_mid >= EQ_MIN_Q);
        assert_eq!(g_mid, initial_gain);
        assert_eq!(g_top_right, initial_gain);

        // Handle position round-trips with drag coordinates.
        let band = EqBandConfig {
            enabled: true,
            filter_type: ft,
            freq_hz: f_top_right,
            gain_db: g_top_right,
            q: q_top_right,
            slope_db_oct: 24,
        };
        let (hx, hy) = eq_band_handle_norm_pos(band);
        assert!((hx - 0.9).abs() < 1e-4, "hx={hx}");
        assert!((hy - 0.1).abs() < 1e-4, "hy={hy}");
    }

    // Peaking / Shelf: dragging from center (0.5, 0.5) to top (0.5, 0.1) increases gain_db, leaves q untouched.
    for ft in [
        EqFilterType::Peaking,
        EqFilterType::LowShelf,
        EqFilterType::HighShelf,
    ] {
        let initial_q = 1.4_f32;
        let (_, g_mid, q_mid) = eq_curve_drag_params_from_norm(ft, 0.5, 0.5, 0.0, initial_q);
        let (_, g_top, q_top) = eq_curve_drag_params_from_norm(ft, 0.5, 0.1, 0.0, initial_q);
        assert!(g_top > g_mid && g_top <= EQ_MAX_GAIN_DB);
        assert_eq!(q_mid, initial_q);
        assert_eq!(q_top, initial_q);
    }

    // Frequency direct text input parser clamps and rejects invalid inputs.
    assert_eq!(parse_eq_freq_input("200"), Some(200.0));
    assert_eq!(parse_eq_freq_input(" 120.5 "), Some(120.5));
    assert_eq!(parse_eq_freq_input("5"), Some(EQ_MIN_FREQ_HZ));
    assert_eq!(parse_eq_freq_input("99999"), Some(EQ_MAX_FREQ_HZ));
    assert_eq!(parse_eq_freq_input(""), None);
    assert_eq!(parse_eq_freq_input("abc"), None);
}

#[gpui::test]
fn adr0057_i2_a3_gui_direct_type_slope_preset_and_ui_structure(cx: &mut gpui::TestAppContext) {
    // 1. Structural verification of render_eq_panel controls.
    let app_rs = include_str!("../src/app.rs");
    let panel_fn = extract_fn_body(app_rs, "fn render_eq_panel(");
    for expected_id in [
        "eq-type-hpf",
        "eq-type-low",
        "eq-type-peak",
        "eq-type-high",
        "eq-type-lpf",
        "eq-slope-12",
        "eq-slope-24",
        "eq-slope-48",
        "eq-freq-preset-80",
        "eq-freq-preset-120",
        "eq-freq-preset-200",
        "eq-freq-edit-btn",
        "eq-freq-input",
        "eq_band_uses_q_vertical_axis",
        "eq_curve_drag_params_from_norm",
    ] {
        assert!(
            panel_fn.contains(expected_id),
            "render_eq_panel must contain `{expected_id}`"
        );
    }
    assert!(
        !panel_fn.contains("\"eq-band-type\""),
        "legacy cycling button `eq-band-type` must be removed"
    );

    // 2. Runtime state & config updates via VoxidApp direct control methods.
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

        // Select HPF, 48 dB/oct, 200 Hz preset.
        this.set_active_eq_band_type(0, EqFilterType::HighPass);
        this.set_active_eq_band_slope(0, 48);
        this.set_active_eq_band_freq(0, 200.0);

        let b0 = this.config_snapshot().inputs[0].eq.bands[0];
        assert_eq!(b0.filter_type, EqFilterType::HighPass);
        assert_eq!(b0.slope_db_oct, 48);
        assert_eq!(b0.freq_hz, 200.0);

        // Switching away to Peaking preserves slope_db_oct, and invalid slope normalizes.
        this.set_active_eq_band_type(0, EqFilterType::Peaking);
        assert_eq!(
            this.config_snapshot().inputs[0].eq.bands[0].slope_db_oct,
            48
        );
        this.set_active_eq_band_type(0, EqFilterType::HighPass);
        this.set_active_eq_band_slope(0, 96);
        assert_eq!(
            this.config_snapshot().inputs[0].eq.bands[0].slope_db_oct,
            48
        );
        this.set_active_eq_band_slope(0, 24);
        assert_eq!(
            this.config_snapshot().inputs[0].eq.bands[0].slope_db_oct,
            24
        );
    });
}
