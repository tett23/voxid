//! Master-only bottom EQ panel and legacy device.eq compatibility tests for ADR 0073 (I1, I2, A1, A2)
//! (docs/adr/0073-remove-device-eq-panel-tab.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext;
use voxid::config::{
    EqBandConfig, EqFilterType, InputDevice, OutputDevice, ParametricEqConfig, VoxidConfig,
};
use voxid::fs::save_config;
use voxid::ui_state::{ChannelId, SelectionTarget};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::OUTPUT_CHANNEL_ID_OFFSET;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0073-gui-{label}-{}-{n}",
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
fn adr0073_i1_a1_bottom_eq_panel_has_no_device_tab_and_targets_master_only(
    cx: &mut gpui::TestAppContext,
) {
    let app_rs = include_str!("../src/app/views/eq.rs");
    assert!(
        !app_rs.contains("EqTargetTab"),
        "EqTargetTab must be removed from app/views/eq.rs"
    );
    let panel_fn = extract_fn_body(app_rs, "pub(in crate::app) fn render_eq_panel(");
    assert!(
        !panel_fn.contains("\"eq-tab-device\""),
        "render_eq_panel must not contain eq-tab-device"
    );
    assert!(
        !panel_fn.contains("\"eq-tab-master\""),
        "render_eq_panel must not contain eq-tab-master"
    );
    assert!(
        panel_fn.contains("\"Master EQ\""),
        "render_eq_panel must display fixed Master EQ heading"
    );

    let dir = temp_dir("a1");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));
    app.update(cx, |this, _cx| {
        // Select input channel and edit band 0 -> updates master_eq only.
        this.state.selected_target = Some(SelectionTarget::Channel(ChannelId(0)));
        this.update_active_eq_band(0, |b| {
            b.enabled = true;
            b.filter_type = EqFilterType::LowShelf;
            b.freq_hz = 120.0;
            b.gain_db = 4.5;
            b.q = 0.8;
        });
        let snap = this.config_snapshot();
        assert_eq!(snap.master_eq.bands[0].gain_db, 4.5);
        assert!(snap.inputs[0].eq.is_default());
        assert!(snap.outputs[0].eq.is_default());

        // Select output channel, toggle bypass and add a band -> updates master_eq only.
        this.state.selected_target = Some(SelectionTarget::Channel(ChannelId(
            OUTPUT_CHANNEL_ID_OFFSET,
        )));
        this.toggle_active_eq_bypass();
        assert!(this.config_snapshot().master_eq.bypass);
        assert!(this.add_active_eq_band());
        let snap = this.config_snapshot();
        assert_eq!(snap.master_eq.bands.len(), 5);
        assert!(snap.inputs[0].eq.is_default());
        assert!(snap.outputs[0].eq.is_default());

        // Clear selection and remove band -> updates master_eq only.
        this.state.selected_target = None;
        assert!(this.remove_active_eq_band(4));
        let snap = this.config_snapshot();
        assert_eq!(snap.master_eq.bands.len(), 4);
        assert!(snap.inputs[0].eq.is_default());
        assert!(snap.outputs[0].eq.is_default());
    });
}

#[gpui::test]
fn adr0073_i2_a2_legacy_device_eq_config_loads_and_stays_isolated_from_panel(
    cx: &mut gpui::TestAppContext,
) {
    let mut legacy_cfg = VoxidConfig::default();
    let mut mic = InputDevice::new("in-1", "Mic 1");
    mic.eq = ParametricEqConfig {
        bypass: false,
        bands: vec![EqBandConfig {
            enabled: true,
            filter_type: EqFilterType::HighPass,
            freq_hz: 90.0,
            gain_db: 0.0,
            q: 0.707,
            slope_db_oct: 24,
        }],
    };
    let mut out = OutputDevice::new("out-1", "Main");
    out.eq = ParametricEqConfig {
        bypass: false,
        bands: vec![EqBandConfig {
            enabled: true,
            filter_type: EqFilterType::Peaking,
            freq_hz: 3200.0,
            gain_db: -2.5,
            q: 1.4,
            slope_db_oct: 12,
        }],
    };
    legacy_cfg.inputs.push(mic);
    legacy_cfg.outputs.push(out);

    let legacy_toml = legacy_cfg.to_toml_string().unwrap();
    let parsed =
        VoxidConfig::from_toml_str(&legacy_toml).expect("legacy device.eq TOML must parse");
    parsed
        .validate()
        .expect("legacy device.eq config must validate");

    let dir = temp_dir("a2");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &parsed).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));
    app.update(cx, |this, _cx| {
        // Select input channel and edit Master EQ via bottom panel.
        this.state.selected_target = Some(SelectionTarget::Channel(ChannelId(0)));
        this.update_active_eq_band(0, |b| {
            b.enabled = true;
            b.filter_type = EqFilterType::Peaking;
            b.freq_hz = 1000.0;
            b.gain_db = 3.0;
            b.q = 1.0;
        });

        // Switch to output channel and edit Master EQ again.
        this.state.selected_target = Some(SelectionTarget::Channel(ChannelId(
            OUTPUT_CHANNEL_ID_OFFSET,
        )));
        this.update_active_eq_band(1, |b| {
            b.enabled = true;
            b.filter_type = EqFilterType::HighShelf;
            b.freq_hz = 6000.0;
            b.gain_db = -1.5;
            b.q = 0.7;
        });

        let snap = this.config_snapshot();
        assert_eq!(snap.master_eq.bands[0].freq_hz, 1000.0);
        assert_eq!(snap.master_eq.bands[0].gain_db, 3.0);
        assert_eq!(snap.master_eq.bands[1].freq_hz, 6000.0);
        assert_eq!(snap.master_eq.bands[1].gain_db, -1.5);

        // Legacy device.eq bands remain untouched.
        assert_eq!(snap.inputs[0].eq.bands.len(), 1);
        assert_eq!(snap.inputs[0].eq.bands[0].freq_hz, 90.0);
        assert_eq!(snap.inputs[0].eq.bands[0].slope_db_oct, 24);
        assert_eq!(snap.outputs[0].eq.bands.len(), 1);
        assert_eq!(snap.outputs[0].eq.bands[0].freq_hz, 3200.0);
        assert_eq!(snap.outputs[0].eq.bands[0].gain_db, -2.5);
    });
}
