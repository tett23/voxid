use super::{
    BG_CARD, BG_PANEL, BG_WINDOW, InteractiveButtonKind, SE_SEARCH_BOX_MIN_WIDTH_PX, TEXT_MUTED,
    WCAG_AA_MIN_CONTRAST_RATIO, WCAG_TARGET_MIN_PX, button_target_spec, gain_bar_ratio,
    gain_db_from_bar_x, is_settings_shortcut, plan_se_header_layout, resolve_trusted_binary_path,
    vox_monogram_color_at, wcag_contrast_ratio,
};
use crate::ui::tokens::PRIMARY_ACTION_MIN_HEIGHT_PX;
use voxid::ui_state::{MAX_GAIN_DB, MIN_GAIN_DB};

#[test]
fn adr0056_a1_interactive_button_specs_meet_wcag_minimum_sizes() {
    for kind in [
        InteractiveButtonKind::SmallToggle,
        InteractiveButtonKind::SmallIconToggle,
        InteractiveButtonKind::PillButton,
        InteractiveButtonKind::SePadButton,
        InteractiveButtonKind::NodeCardToggle,
    ] {
        let spec = button_target_spec(kind);
        assert!(spec.min_width_px >= WCAG_TARGET_MIN_PX);
        assert!(spec.min_height_px >= WCAG_TARGET_MIN_PX);
    }
    assert!(button_target_spec(InteractiveButtonKind::SmallIconToggle).flex_shrink_zero);
    assert!(
        button_target_spec(InteractiveButtonKind::PillButton).min_height_px
            >= PRIMARY_ACTION_MIN_HEIGHT_PX
    );
}

#[test]
fn adr0056_a2_text_muted_contrast_exceeds_wcag_aa_on_all_backgrounds() {
    for bg in [BG_WINDOW, BG_PANEL, BG_CARD] {
        assert!(wcag_contrast_ratio(TEXT_MUTED, bg) >= WCAG_AA_MIN_CONTRAST_RATIO);
    }
}

#[test]
fn adr0056_i2_se_header_plan_preserves_search_box_width_across_widths() {
    let std_plan = plan_se_header_layout(1280.0, 1, true);
    // In 3-column layout (ADR 0213), se-queues-card is ~566 px wide at 1280 px, so compact mode wraps.
    assert!(std_plan.splits_into_two_rows);
    assert!(std_plan.se_search_box_min_width_px >= SE_SEARCH_BOX_MIN_WIDTH_PX);
    assert!(std_plan.search_box_rendered_width_px >= 160.0);

    let std_non_compact = plan_se_header_layout(1280.0, 1, false);
    assert!(!std_non_compact.splits_into_two_rows);

    let narrow_plan = plan_se_header_layout(760.0, 2, true);
    assert!(narrow_plan.splits_into_two_rows);
    assert!(narrow_plan.se_search_box_flex_shrink_zero);
    assert!(narrow_plan.search_box_rendered_width_px >= 160.0);
}

#[test]
fn vox_monogram_gradient_endpoints_match_svg() {
    assert_eq!(vox_monogram_color_at(12.0, 16.0), 0xF472B6);
    assert_eq!(vox_monogram_color_at(32.0, 32.0), 0x818CF8);
    assert_eq!(vox_monogram_color_at(52.0, 48.0), 0x38BDF8);
}

#[test]
fn gain_bar_mapping_roundtrips_endpoints_and_unity() {
    assert!((gain_bar_ratio(MIN_GAIN_DB) - 0.0).abs() < 1e-6);
    assert!((gain_bar_ratio(MAX_GAIN_DB) - 1.0).abs() < 1e-6);
    assert!((gain_db_from_bar_x(0.0, 120.0) - MIN_GAIN_DB).abs() < 1e-5);
    assert!((gain_db_from_bar_x(120.0, 120.0) - MAX_GAIN_DB).abs() < 1e-5);
    let unity_x = gain_bar_ratio(0.0) * 120.0;
    assert_eq!(gain_db_from_bar_x(unity_x, 120.0), 0.0);
    // Near unity (+/-1.5 dB) snaps cleanly to 0.0 dB without -0.0 sign bit.
    let near_unity_x = gain_bar_ratio(-1.0) * 120.0;
    let snapped = gain_db_from_bar_x(near_unity_x, 120.0);
    assert_eq!(snapped, 0.0);
    assert!(!snapped.is_sign_negative());
}

#[test]
fn adr0052_i1_settings_shortcut_matches_os_modifier_only() {
    let mut primary = gpui::Modifiers::default();
    #[cfg(target_os = "macos")]
    {
        primary.platform = true;
    }
    #[cfg(not(target_os = "macos"))]
    {
        primary.control = true;
    }

    assert!(is_settings_shortcut(&gpui::Keystroke {
        modifiers: primary,
        key: ",".to_string(),
        key_char: Some(",".to_string()),
    }));
    assert!(!is_settings_shortcut(&gpui::Keystroke {
        modifiers: gpui::Modifiers::default(),
        key: ",".to_string(),
        key_char: Some(",".to_string()),
    }));
    let mut with_shift = primary;
    with_shift.shift = true;
    assert!(!is_settings_shortcut(&gpui::Keystroke {
        modifiers: with_shift,
        key: ",".to_string(),
        key_char: Some(",".to_string()),
    }));
    let mut with_alt = primary;
    with_alt.alt = true;
    assert!(!is_settings_shortcut(&gpui::Keystroke {
        modifiers: with_alt,
        key: ",".to_string(),
        key_char: Some(",".to_string()),
    }));
    assert!(!is_settings_shortcut(&gpui::Keystroke {
        modifiers: primary,
        key: ".".to_string(),
        key_char: Some(".".to_string()),
    }));
}

#[test]
fn adr0068_i1_a1_log_freq_mapping_roundtrip_and_clamping() {
    use super::{
        eq_band_handle_norm_pos, eq_curve_drag_params_from_norm, eq_freq_to_norm_x,
        eq_norm_x_to_freq,
    };
    use voxid::config::{EQ_MAX_FREQ_HZ, EQ_MIN_FREQ_HZ, EqBandConfig, EqFilterType};

    // Endpoints and geometric midpoints: 20 -> 0.0, 200 -> 1/3, 2000 -> 2/3, 20000 -> 1.0
    assert!((eq_freq_to_norm_x(20.0) - 0.0).abs() < 1e-6);
    assert!((eq_freq_to_norm_x(200.0) - (1.0 / 3.0)).abs() < 1e-5);
    assert!((eq_freq_to_norm_x(2000.0) - (2.0 / 3.0)).abs() < 1e-5);
    assert!((eq_freq_to_norm_x(20_000.0) - 1.0).abs() < 1e-6);

    // Out-of-range and non-finite clamping
    assert_eq!(eq_freq_to_norm_x(1.0), 0.0);
    assert_eq!(eq_freq_to_norm_x(-100.0), 0.0);
    assert_eq!(eq_freq_to_norm_x(100_000.0), 1.0);
    assert_eq!(eq_freq_to_norm_x(f32::NAN), 0.0);
    assert_eq!(eq_freq_to_norm_x(f32::INFINITY), 0.0);
    assert_eq!(eq_freq_to_norm_x(f32::NEG_INFINITY), 0.0);

    assert_eq!(eq_norm_x_to_freq(-0.5), EQ_MIN_FREQ_HZ);
    assert_eq!(eq_norm_x_to_freq(1.5), EQ_MAX_FREQ_HZ);
    assert_eq!(eq_norm_x_to_freq(f32::NAN), EQ_MIN_FREQ_HZ);
    assert_eq!(eq_norm_x_to_freq(f32::INFINITY), EQ_MIN_FREQ_HZ);
    assert_eq!(eq_norm_x_to_freq(f32::NEG_INFINITY), EQ_MIN_FREQ_HZ);

    // Roundtrip consistency and strict monotonicity
    let mut prev_t = -1.0_f32;
    for &f in &[
        20.0_f32, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0, 20_000.0,
    ] {
        let t = eq_freq_to_norm_x(f);
        assert!(
            t > prev_t,
            "eq_freq_to_norm_x must be strictly increasing at {f}"
        );
        prev_t = t;
        let back = eq_norm_x_to_freq(t);
        assert!(
            (back - f).abs() / f < 1e-5,
            "roundtrip mismatch at {f}: got {back}"
        );
    }

    // Consistency with eq_band_handle_norm_pos, eq_curve_drag_params_from_norm, and sample_eq_curve_columns
    use super::{EqCurveSample, MAX_EQ_CURVE_COLUMNS, sample_eq_curve_columns};
    use voxid::config::ParametricEqConfig;

    let band = EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::Peaking,
        freq_hz: 1000.0,
        gain_db: 3.0,
        q: 1.4,
        ..EqBandConfig::default()
    };
    let (hx, hy) = eq_band_handle_norm_pos(band);
    assert!((hx - eq_freq_to_norm_x(1000.0)).abs() < 1e-6);
    let (drag_f, _, _) =
        eq_curve_drag_params_from_norm(EqFilterType::Peaking, hx, hy, band.gain_db, band.q);
    assert!((drag_f - 1000.0).abs() < 0.05);

    let mut cols = [EqCurveSample::default(); MAX_EQ_CURVE_COLUMNS];
    let count = sample_eq_curve_columns(&ParametricEqConfig::default(), 48_000.0, 200.0, &mut cols);
    assert!(count > 1);
    for (i, sample) in cols.iter().take(count).enumerate() {
        let expected_t = i as f32 / (count - 1) as f32;
        assert!((eq_freq_to_norm_x(sample.freq_hz) - expected_t).abs() < 1e-5);
    }
}

#[test]
fn adr0068_i2_a2_freq_axis_labels_thinning_and_edge_clamping() {
    use super::{
        EQ_AXIS_LABEL_MIN_GAP_PX, EQ_FREQ_AXIS_TICKS, EqAxisLabelAlign, plan_eq_freq_axis_labels,
    };

    // Zero, negative, NaN -> empty
    for bad_w in [0.0_f32, -50.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(
            plan_eq_freq_axis_labels(bad_w).is_empty(),
            "expected empty placements for width {bad_w}"
        );
    }

    // 10.0 px (< 14.0 px for "20") -> empty
    assert!(plan_eq_freq_axis_labels(10.0).is_empty());

    // 36.0 px (< 14.0 + 8.0 + 21.0 = 43.0 px) -> only "20"
    let only_20 = plan_eq_freq_axis_labels(36.0);
    assert_eq!(only_20.len(), 1);
    assert_eq!(only_20[0].label, "20");
    assert_eq!(only_20[0].align, EqAxisLabelAlign::Left);

    // Narrow width 160.0 px -> priority ticks, non-overlapping with >= 8 px gap
    let narrow = plan_eq_freq_axis_labels(160.0);
    assert!(narrow.len() >= 2 && narrow.len() < EQ_FREQ_AXIS_TICKS.len());
    assert_eq!(narrow.first().unwrap().label, "20");
    assert_eq!(narrow.last().unwrap().label, "20k");

    // Normal & wide widths: invariants across all tested widths
    for &w in &[160.0_f32, 320.0, 480.0, 640.0, 1200.0] {
        let placed = plan_eq_freq_axis_labels(w);
        assert!(!placed.is_empty(), "width {w} should place labels");
        assert_eq!(placed.first().unwrap().align, EqAxisLabelAlign::Left);
        assert_eq!(placed.last().unwrap().align, EqAxisLabelAlign::Right);
        for item in &placed {
            assert!(
                item.left_px >= 0.0 && item.right_px <= w,
                "label {} out of bounds [0, {w}]: [{}, {}]",
                item.label,
                item.left_px,
                item.right_px
            );
        }
        for pair in placed.windows(2) {
            assert!(
                pair[0].freq_hz < pair[1].freq_hz,
                "labels not sorted by freq_hz at width {w}"
            );
            assert!(
                pair[0].right_px + EQ_AXIS_LABEL_MIN_GAP_PX <= pair[1].left_px,
                "gap violation between {} and {} at width {w}: {} + {} > {}",
                pair[0].label,
                pair[1].label,
                pair[0].right_px,
                EQ_AXIS_LABEL_MIN_GAP_PX,
                pair[1].left_px
            );
        }
    }

    // 640.0 px and 1200.0 px should display all 10 ticks
    let wide_640 = plan_eq_freq_axis_labels(640.0);
    assert_eq!(wide_640.len(), EQ_FREQ_AXIS_TICKS.len());
    let wide_1200 = plan_eq_freq_axis_labels(1200.0);
    assert_eq!(wide_1200.len(), EQ_FREQ_AXIS_TICKS.len());
}

#[test]
fn adr0071_i4_waveform_toolbar_layout_wraps_without_clipping() {
    use super::{WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX, plan_waveform_toolbar_layout};

    for width in [360.0_f32, 539.0, f32::NAN] {
        let plan = plan_waveform_toolbar_layout(width);
        assert!(plan.wraps);
        assert!(
            plan.wraps_onto_multiple_rows,
            "width {width} should wrap onto multiple rows"
        );
        assert!(plan.button_min_width_px >= WCAG_TARGET_MIN_PX);
        assert!(plan.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
        assert!(plan.buttons_flex_shrink_zero);
        assert_eq!(plan.clipped_button_count, 0);
    }

    for width in [WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX, 540.0_f32, 1280.0] {
        let plan = plan_waveform_toolbar_layout(width);
        assert!(plan.wraps);
        assert!(
            !plan.wraps_onto_multiple_rows,
            "width {width} should fit on a single row"
        );
        assert!(plan.button_min_width_px >= WCAG_TARGET_MIN_PX);
        assert!(plan.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
        assert!(plan.buttons_flex_shrink_zero);
        assert_eq!(plan.clipped_button_count, 0);
    }
}

#[test]
fn adr0082_i3_a3_waveform_toolbar_with_buffer_and_top_bar_layout() {
    use super::{
        WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX,
        WAVEFORM_TOOLBAR_WITH_BUFFER_SINGLE_ROW_MIN_WIDTH_PX, plan_top_bar_layout,
        plan_waveform_toolbar_layout_with_buffer,
    };

    for width in [360.0_f32, 540.0, 759.0, f32::NAN] {
        let plan = plan_waveform_toolbar_layout_with_buffer(width, true);
        assert!(plan.wraps);
        assert!(
            plan.wraps_onto_multiple_rows,
            "with buffer presets, width {width} should wrap onto multiple rows"
        );
        assert!(plan.button_min_width_px >= WCAG_TARGET_MIN_PX);
        assert!(plan.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
        assert!(plan.buttons_flex_shrink_zero);
        assert_eq!(plan.clipped_button_count, 0);
    }

    for width in [
        WAVEFORM_TOOLBAR_WITH_BUFFER_SINGLE_ROW_MIN_WIDTH_PX,
        760.0_f32,
        1280.0,
    ] {
        let plan = plan_waveform_toolbar_layout_with_buffer(width, true);
        assert!(plan.wraps);
        assert!(
            !plan.wraps_onto_multiple_rows,
            "with buffer presets, width {width} should fit on a single row"
        );
        assert!(plan.button_min_width_px >= WCAG_TARGET_MIN_PX);
        assert!(plan.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
        assert!(plan.buttons_flex_shrink_zero);
        assert_eq!(plan.clipped_button_count, 0);
    }

    for width in [360.0_f32, 539.0, f32::NAN] {
        let plan = plan_waveform_toolbar_layout_with_buffer(width, false);
        assert!(plan.wraps_onto_multiple_rows);
        assert_eq!(plan.clipped_button_count, 0);
    }
    for width in [WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX, 1280.0] {
        let plan = plan_waveform_toolbar_layout_with_buffer(width, false);
        assert!(!plan.wraps_onto_multiple_rows);
        assert_eq!(plan.clipped_button_count, 0);
    }

    for width in [360.0_f32, 680.0, 1360.0, f32::NAN] {
        let top = plan_top_bar_layout(width);
        assert!(top.wraps);
        assert!(top.controls_justify_between);
        assert!(top.status_row_justify_start);
        assert!(top.toggle_right_pane_in_left_controls);
        assert!(!top.buffer_presets_in_top_bar);
        assert!(top.button_min_width_px >= WCAG_TARGET_MIN_PX);
        assert!(top.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
        assert!(top.buttons_flex_shrink_zero);
        assert_eq!(top.clipped_button_count, 0);
    }
}

#[test]
fn adr0096_i3_a2_top_bar_layout_plan() {
    use super::plan_top_bar_layout;

    for width in [360.0_f32, 680.0, 1360.0, f32::NAN] {
        let top = plan_top_bar_layout(width);
        assert!(top.wraps);
        assert!(top.controls_justify_between);
        assert!(top.status_row_justify_start);
        assert!(top.toggle_right_pane_in_left_controls);
        assert!(!top.buffer_presets_in_top_bar);
        assert!(top.button_min_width_px >= WCAG_TARGET_MIN_PX);
        assert!(top.button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
        assert!(top.buttons_flex_shrink_zero);
        assert_eq!(top.clipped_button_count, 0);
    }
}

#[test]
fn adr0086_i1_a1_bottom_deck_layout_plan_two_columns_and_wrap() {
    use super::{
        DECK_COLUMN_GAP_PX, DECK_LEFT_COLUMN_WEIGHT, DECK_OUTER_PADDING_X_PX,
        DECK_RIGHT_COLUMN_WEIGHT, DECK_TWO_COLUMN_MIN_WIDTH_PX, plan_bottom_deck_layout,
    };

    let std_plan = plan_bottom_deck_layout(1280.0);
    assert!(std_plan.two_columns);
    assert!(!std_plan.scrolls_outer_cards);
    let expected_content_w = 1280.0 - 2.0 * DECK_OUTER_PADDING_X_PX - DECK_COLUMN_GAP_PX;
    let total_w = DECK_LEFT_COLUMN_WEIGHT + DECK_RIGHT_COLUMN_WEIGHT;
    assert!(
        (std_plan.left_card_width_px - expected_content_w * (DECK_LEFT_COLUMN_WEIGHT / total_w))
            .abs()
            < 0.01
    );
    assert!(
        (std_plan.right_card_width_px - expected_content_w * (DECK_RIGHT_COLUMN_WEIGHT / total_w))
            .abs()
            < 0.01
    );
    assert!(std_plan.left_card_width_px < std_plan.right_card_width_px);

    let boundary = plan_bottom_deck_layout(DECK_TWO_COLUMN_MIN_WIDTH_PX);
    assert!(boundary.two_columns);
    assert!(!boundary.scrolls_outer_cards);
    assert!(boundary.left_card_width_px > 0.0);
    assert!(boundary.right_card_width_px > boundary.left_card_width_px);

    for narrow_w in [919.0_f32, 760.0, 0.0, f32::NAN] {
        let wrap = plan_bottom_deck_layout(narrow_w);
        assert!(
            !wrap.two_columns,
            "width {narrow_w} must wrap into single column"
        );
        assert!(wrap.scrolls_outer_cards);
        assert_eq!(wrap.left_card_width_px, 0.0);
        assert_eq!(wrap.right_card_width_px, 0.0);
    }
}

#[test]
fn adr0086_i2_a2_stream_deck_bridge_presentation_states() {
    use super::stream_deck_bridge_presentation;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    let bound = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 19840);
    let active = stream_deck_bridge_presentation(true, 19840, Some(bound));
    assert!(active.is_active);
    assert_eq!(active.badge_label, "Stream Deck Bridge: ON");
    assert_eq!(active.endpoint_label.as_deref(), Some("127.0.0.1:19840"));

    let inactive = stream_deck_bridge_presentation(true, 19845, None);
    assert!(!inactive.is_active);
    assert_eq!(inactive.badge_label, "Stream Deck Bridge: Inactive");
    assert_eq!(inactive.endpoint_label.as_deref(), Some("127.0.0.1:19845"));

    let disabled = stream_deck_bridge_presentation(false, 19840, None);
    assert!(!disabled.is_active);
    assert_eq!(disabled.badge_label, "Stream Deck Bridge: OFF");
    assert_eq!(disabled.endpoint_label, None);
}

#[test]
fn adr0110_i2_adr0198_i1_a1_on_off_toggle_presentation_matches_enabled_state() {
    let on = super::on_off_toggle_presentation(true);
    assert_eq!(on.label, "ON");
    assert!(on.active);
    assert_eq!(on.bg_color, crate::ui::tokens::BG_SELECTED);
    assert_eq!(on.hover_bg_color, crate::ui::tokens::BG_SELECTED_HOVER);
    assert_eq!(on.border_color, super::ACCENT_BLUE);
    assert_eq!(on.text_color, super::TEXT_ON_ACCENT);
    assert_eq!(super::on_off_toggle_label(true), "ON");

    let off = super::on_off_toggle_presentation(false);
    assert_eq!(off.label, "OFF");
    assert!(!off.active);
    assert_eq!(off.bg_color, 0x262c38);
    assert_eq!(off.hover_bg_color, 0x2d3544);
    assert_eq!(off.border_color, super::BORDER_SUBTLE);
    assert_eq!(off.text_color, super::TEXT_PRIMARY);
    assert_eq!(super::on_off_toggle_label(false), "OFF");
}

#[test]
fn adr0110_i2_adr0198_i1_on_off_toggle_hover_uses_bg_selected_hover() {
    let on = super::on_off_toggle_presentation(true);
    assert_eq!(on.hover_bg_color, crate::ui::tokens::BG_SELECTED_HOVER);

    let off = super::on_off_toggle_presentation(false);
    assert_eq!(off.hover_bg_color, 0x2d3544);
}

#[test]
fn adr0198_i4_sanitize_pasted_single_line_text_strips_controls() {
    assert_eq!(
        super::driver_assets::sanitize_pasted_single_line_text(""),
        ""
    );
    assert_eq!(
        super::driver_assets::sanitize_pasted_single_line_text("ab\r\ncd\x00ef"),
        "abcdef"
    );
    assert_eq!(
        super::driver_assets::sanitize_pasted_single_line_text("p@ss word!\t123\x7f"),
        "p@ss word!123"
    );
}

fn adr0119_temp_dir(label: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::path::PathBuf::from("/tmp").join(format!("vx119-{label}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("runtime")).unwrap();
    dir
}

fn adr0119_sample_config(buffer_frames: u32) -> voxid::config::VoxidConfig {
    let mut cfg = voxid::config::VoxidConfig::default();
    cfg.audio.buffer_frames = buffer_frames;
    cfg.inputs
        .push(voxid::config::InputDevice::new("mic", "Mic"));
    cfg.outputs
        .push(voxid::config::OutputDevice::new("main", "Main"));
    cfg
}

#[gpui::test]
fn adr0119_i4_waveform_toolbar_active_preset_uses_target_or_config(cx: &mut gpui::TestAppContext) {
    let dir = adr0119_temp_dir("i4-preset");
    let cfg_path = dir.join("config.toml");
    let runtime_dir = dir.join("runtime");
    voxid::fs::save_config(&cfg_path, &adr0119_sample_config(256)).unwrap();
    let window = cx.open_window(gpui::size(gpui::px(1280.0), gpui::px(800.0)), |_, cx| {
        super::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            runtime_dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            // 1. Target overrides both bridge config and audio_status
            this.buffer_switch_target_frames = Some(512);
            this.state.audio_status.block_size_frames = 128;
            assert_eq!(this.active_buffer_preset_frames(), 512);

            // 2. Without target, bridge config (256) wins over audio_status (512)
            this.buffer_switch_target_frames = None;
            this.state.audio_status.block_size_frames = 512;
            assert!(
                this.bridge.is_some(),
                "bridge should be Some, last_error={:?}",
                this.last_error
            );
            assert_eq!(this.active_buffer_preset_frames(), 256);

            // 3. Without bridge, falls back to state.audio_status.block_size_frames
            this.bridge = None;
            this.state.audio_status.block_size_frames = 128;
            assert_eq!(this.active_buffer_preset_frames(), 128);
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0119_i5_apply_buffer_frames_short_circuits_only_when_config_and_status_match(
    cx: &mut gpui::TestAppContext,
) {
    let dir = adr0119_temp_dir("i5-short-circuit");
    let cfg_path = dir.join("config.toml");
    let runtime_dir = dir.join("runtime");
    voxid::fs::save_config(&cfg_path, &adr0119_sample_config(256)).unwrap();
    let window = cx.open_window(gpui::size(gpui::px(1280.0), gpui::px(800.0)), |_, cx| {
        super::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            runtime_dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            // Both config (256) and status (256) match -> short-circuits without clearing last_error
            this.state.audio_status.block_size_frames = 256;
            this.last_error = Some("sentinel".to_string());
            this.apply_buffer_frames(256);
            assert!(!this.is_buffer_switch_in_progress());
            assert_eq!(this.buffer_switch_target_frames, None);
            assert_eq!(this.last_error.as_deref(), Some("sentinel"));

            // Config is 256, status is 512 -> does NOT short-circuit (runs bridge path & clears sentinel)
            this.state.audio_status.block_size_frames = 512;
            this.apply_buffer_frames(256);
            assert_eq!(this.last_error, None);
            assert_eq!(this.state.audio_status.block_size_frames, 256);

            // Config is 256, target is 128 -> the attached daemon applies the switch in the
            // background (root ADR 0278); the async worker existed only for the in-process engine
            // (root ADR 0226).
            this.apply_buffer_frames(128);
            assert!(!this.is_buffer_switch_in_progress());
            assert_eq!(this.buffer_switch_target_frames, None);
            assert_eq!(
                this.bridge_for_test().unwrap().config().audio.buffer_frames,
                128,
                "last_error: {:?}",
                this.last_error
            );
        })
        .unwrap();

    // Wait for async worker to finish so temp_dir cleanup is clean
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        let done = window
            .update(&mut vcx, |this, _, _| {
                let _ = this.tick_ui_outcome();
                !this.is_buffer_switch_in_progress()
                    && !this.is_applying_changes()
                    && this.state.audio_status.block_size_frames == 128
            })
            .unwrap();
        if done {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    window
        .read_with(&vcx, |this, _| {
            assert!(!this.is_buffer_switch_in_progress());
            assert_eq!(this.state.audio_status.block_size_frames, 128);
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0143_i1_i2_format_meter_readout_fixed_width_and_label_offsets() {
    let cases = [
        ((-120.0, -120.0), "-120.0 dBTP | -120.0 LUFS"),
        ((-60.0, -60.0), " -60.0 dBTP |  -60.0 LUFS"),
        ((-19.8, -14.2), " -19.8 dBTP |  -14.2 LUFS"),
        ((-1.0, 0.0), "  -1.0 dBTP |    0.0 LUFS"),
        ((6.0, 6.0), "   6.0 dBTP |    6.0 LUFS"),
    ];
    for ((tp, lufs), expected) in cases {
        let actual = super::format_meter_readout(tp, lufs);
        assert_eq!(actual, expected, "tp={tp}, lufs={lufs}");
        assert_eq!(
            actual.len(),
            25,
            "I1: length must be 25 bytes for ({tp}, {lufs})"
        );
        assert_eq!(
            actual.find("dBTP"),
            Some(7),
            "I2: dBTP offset for ({tp}, {lufs})"
        );
        assert_eq!(
            actual.find('|'),
            Some(12),
            "I2: | offset for ({tp}, {lufs})"
        );
        assert_eq!(
            actual.find("LUFS"),
            Some(21),
            "I2: LUFS offset for ({tp}, {lufs})"
        );
    }

    let samples = [-120.0_f32, -60.0, -19.8, -1.0, 0.0, 6.0];
    for &tp in &samples {
        for &lufs in &samples {
            let s = super::format_meter_readout(tp, lufs);
            assert_eq!(
                s.len(),
                25,
                "I1: length must be 25 bytes for ({tp}, {lufs})"
            );
            assert_eq!(
                s.find("dBTP"),
                Some(7),
                "I2: dBTP offset for ({tp}, {lufs})"
            );
            assert_eq!(s.find('|'), Some(12), "I2: | offset for ({tp}, {lufs})");
            assert_eq!(
                s.find("LUFS"),
                Some(21),
                "I2: LUFS offset for ({tp}, {lufs})"
            );
        }
    }
}

#[gpui::test]
fn adr0143_i3_a1_a2_waveform_header_meter_readout_monospace_width_stable(
    cx: &mut gpui::TestAppContext,
) {
    let dir = adr0119_temp_dir("adr0143-meter");
    let cfg_path = dir.join("config.toml");
    let runtime_dir = dir.join("runtime");
    voxid::fs::save_config(&cfg_path, &adr0119_sample_config(256)).unwrap();
    let window = cx.open_window(gpui::size(gpui::px(1280.0), gpui::px(800.0)), |_, cx| {
        super::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            runtime_dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let cid = window
        .read_with(&vcx, |this, _| {
            this.state
                .visible_waveform_channels()
                .first()
                .expect("expected at least one waveform channel")
                .id
        })
        .unwrap();
    assert_eq!(cid.0, 0, "expected first waveform channel to have id 0");
    let selector: &'static str = "meter-readout-0";

    let samples = [
        (-120.0_f32, -120.0_f32),
        (-60.0, -60.0),
        (-19.8, -14.2),
        (-1.0, 0.0),
        (6.0, 6.0),
    ];
    let mut widths = Vec::with_capacity(samples.len());
    for (tp, lufs) in samples {
        window
            .update(&mut vcx, |this, _, cx| {
                let hist = this
                    .state
                    .histories
                    .entry(cid)
                    .or_insert_with(|| super::TrackWaveformHistory::new(cid));
                hist.true_peak_hold_dbtp = tp;
                hist.lufs_display = lufs;
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        let bounds = vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"));
        let width: f32 = bounds.size.width.into();
        assert!(width > 0.0, "meter readout width must be positive");
        widths.push(((tp, lufs), width));
    }

    let baseline = widths[0].1;
    for ((tp, lufs), width) in &widths {
        let diff = (*width - baseline).abs();
        assert!(
            diff < 1e-3,
            "I3/A2: meter readout width changed for ({tp}, {lufs}): width={width}, baseline={baseline}, diff={diff}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0144_i1_clamp_waveform_zoom_handles_bounds_and_non_finite() {
    use voxid::config::{
        UiLayoutConfig, WAVEFORM_ZOOM_DEFAULT, WAVEFORM_ZOOM_MAX, WAVEFORM_ZOOM_MIN,
    };

    assert_eq!(UiLayoutConfig::clamp_waveform_zoom(0.05), WAVEFORM_ZOOM_MIN);
    assert_eq!(UiLayoutConfig::clamp_waveform_zoom(0.25), 0.25);
    assert_eq!(UiLayoutConfig::clamp_waveform_zoom(1.5), 1.5);
    assert_eq!(UiLayoutConfig::clamp_waveform_zoom(4.0), 4.0);
    assert_eq!(UiLayoutConfig::clamp_waveform_zoom(8.0), WAVEFORM_ZOOM_MAX);
    assert_eq!(
        UiLayoutConfig::clamp_waveform_zoom(f32::NAN),
        WAVEFORM_ZOOM_DEFAULT
    );
    assert_eq!(
        UiLayoutConfig::clamp_waveform_zoom(f32::INFINITY),
        WAVEFORM_ZOOM_DEFAULT
    );
    assert_eq!(
        UiLayoutConfig::clamp_waveform_zoom(f32::NEG_INFINITY),
        WAVEFORM_ZOOM_DEFAULT
    );
}

#[test]
fn adr0153_i1_waveform_amplitude_ratio_clamps_bounds_and_non_finite() {
    use super::waveform_amplitude_ratio;

    assert_eq!(waveform_amplitude_ratio(0.0, 4.0), 0.0);
    assert_eq!(waveform_amplitude_ratio(-0.5, 2.0), 0.0);
    assert_eq!(waveform_amplitude_ratio(f32::NAN, 1.0), 0.0);
    assert_eq!(waveform_amplitude_ratio(f32::INFINITY, 1.0), 0.0);
    assert_eq!(waveform_amplitude_ratio(f32::NEG_INFINITY, 4.0), 0.0);

    for linear in [0.0_f32, 0.01, 0.1, 0.5, 1.0, 2.0, f32::MAX] {
        for zoom in [0.05_f32, 0.25, 1.0, 4.0, 8.0, f32::NAN, f32::INFINITY] {
            let ratio = waveform_amplitude_ratio(linear, zoom);
            assert!(
                ratio.is_finite() && (0.0..=1.0).contains(&ratio),
                "ratio={ratio} out of [0, 1] for linear={linear}, zoom={zoom}"
            );
        }
    }
}

#[test]
fn adr0153_i2_i3_waveform_amplitude_ratio_scales_vertically() {
    use super::{shape_waveform_sample, waveform_amplitude_ratio};

    for linear in [0.01_f32, 0.1, 0.25, 0.5, 1.0] {
        assert_eq!(
            waveform_amplitude_ratio(linear, 1.0),
            shape_waveform_sample(linear).clamp(0.0, 1.0)
        );
    }

    let r_1x = waveform_amplitude_ratio(0.1, 1.0);
    let r_4x = waveform_amplitude_ratio(0.1, 4.0);
    assert_eq!(r_1x, shape_waveform_sample(0.1));
    assert_eq!(r_4x, shape_waveform_sample(0.4));
    assert!(r_4x > r_1x && r_4x <= 1.0);

    assert_eq!(waveform_amplitude_ratio(0.5, 4.0), 1.0);

    let r_half_1x = waveform_amplitude_ratio(0.5, 1.0);
    let r_half_quarter = waveform_amplitude_ratio(0.5, 0.25);
    assert_eq!(r_half_quarter, shape_waveform_sample(0.125));
    assert!(r_half_quarter < r_half_1x);
}

#[test]
fn adr0153_i4_a2_waveform_zoom_preserves_timebase_visible_bucket_count() {
    use voxid::ui_state::{MAX_HISTORY_BUCKETS, Timebase};

    assert_eq!(Timebase::Ms100.visible_bucket_count(), 50);
    assert_eq!(Timebase::Ms250.visible_bucket_count(), 125);
    assert_eq!(Timebase::Ms500.visible_bucket_count(), 250);
    assert_eq!(Timebase::Sec2.visible_bucket_count(), 1_000);
    assert_eq!(Timebase::Sec10.visible_bucket_count(), 5_000);
    for tb in [
        Timebase::Ms100,
        Timebase::Ms250,
        Timebase::Ms500,
        Timebase::Sec2,
        Timebase::Sec10,
    ] {
        assert!((1..=MAX_HISTORY_BUCKETS).contains(&tb.visible_bucket_count()));
    }
}

#[test]
fn adr0165_i2_effective_waveform_bucket_count_with_time_zoom() {
    use super::effective_waveform_bucket_count;
    use voxid::ui_state::{MAX_HISTORY_BUCKETS, Timebase};

    assert_eq!(effective_waveform_bucket_count(Timebase::Ms100, 1.0), 50);
    assert_eq!(effective_waveform_bucket_count(Timebase::Ms100, 8.0), 6);
    assert_eq!(
        effective_waveform_bucket_count(Timebase::Sec10, 0.25),
        5_000
    );
    assert_eq!(
        effective_waveform_bucket_count(Timebase::Sec2, f32::NAN),
        Timebase::Sec2.visible_bucket_count()
    );
    assert_eq!(
        effective_waveform_bucket_count(Timebase::Sec2, f32::INFINITY),
        Timebase::Sec2.visible_bucket_count()
    );

    for tb in [
        Timebase::Ms100,
        Timebase::Ms250,
        Timebase::Ms500,
        Timebase::Sec2,
        Timebase::Sec10,
    ] {
        assert_eq!(
            effective_waveform_bucket_count(tb, 1.0),
            tb.visible_bucket_count()
        );
        for zoom in [0.25_f32, 0.5, 1.0, 2.0, 4.0, 8.0, f32::NAN, f32::INFINITY] {
            let count = effective_waveform_bucket_count(tb, zoom);
            assert!(
                (1..=MAX_HISTORY_BUCKETS).contains(&count),
                "count={count} out of range for tb={tb:?}, zoom={zoom}"
            );
        }
    }
}

#[test]
fn adr0165_i3_a2_plan_waveform_render_budget_caps_quads() {
    use super::{
        WAVEFORM_FRAME_QUAD_BUDGET, WAVEFORM_MAX_COLUMNS_PER_TRACK, plan_waveform_render_budget,
    };

    let zero = plan_waveform_render_budget(0.0, 2.0, 1, 200, 1.0);
    assert_eq!(zero.max_cols, 0);

    let p_std = plan_waveform_render_budget(750.0, 1.0, 1, 1_000, 1.0);
    assert_eq!(p_std.step_px, 2.0);
    assert_eq!(p_std.max_cols, 375);
    assert_eq!(p_std.quads_per_col, 4);
    assert!(!p_std.interpolate_envelope);

    let p_detail = plan_waveform_render_budget(750.0, 2.0, 1, 125, 2.0);
    assert_eq!(p_detail.step_px, 1.0);
    assert_eq!(p_detail.max_cols, 750);
    assert_eq!(p_detail.quads_per_col, 6);
    assert!(p_detail.interpolate_envelope);
    assert!(p_detail.max_cols * p_detail.quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET);

    let p_4 = plan_waveform_render_budget(750.0, 1.0, 4, 1_000, 1.0);
    assert_eq!(p_4.step_px, 2.0);
    assert_eq!(p_4.max_cols, 375);
    assert_eq!(p_4.quads_per_col, 2);
    assert!(4 * p_4.max_cols * p_4.quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET);

    let p_8 = plan_waveform_render_budget(750.0, 1.0, 8, 1_000, 1.0);
    assert_eq!(p_8.step_px, 4.0);
    assert_eq!(p_8.max_cols, 188);
    assert_eq!(p_8.quads_per_col, 2);
    assert!(8 * p_8.max_cols * p_8.quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET);

    let p_wide = plan_waveform_render_budget(2_000.0, 2.0, 1, 5_000, 1.0);
    assert!(p_wide.max_cols <= WAVEFORM_MAX_COLUMNS_PER_TRACK);
    assert!(p_wide.max_cols * p_wide.quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET);

    for width in [750.0_f32, 2_000.0] {
        for scale in [1.0_f32, 2.0] {
            for tracks in [1_usize, 2, 4, 8, 16, 30, 2_304] {
                let plan = plan_waveform_render_budget(width, scale, tracks, 1_000, 2.0);
                assert!(plan.max_cols <= WAVEFORM_MAX_COLUMNS_PER_TRACK);
                assert!(matches!(plan.quads_per_col, 2 | 4 | 6));
                assert!(
                    tracks * plan.max_cols * plan.quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET,
                    "budget exceeded for width={width}, scale={scale}, tracks={tracks}, plan={plan:?}"
                );
            }
        }
    }
}

#[test]
fn adr0165_i4_a2_rms_core_and_quad_only_rendering() {
    use super::{WAVE_RMS_L, WAVE_RMS_R, clamp_waveform_rms_height};

    let app_rs = include_str!("views/waveform.rs");
    let start = app_rs
        .find("pub(in crate::app) fn paint_waveform_canvas(")
        .expect("paint_waveform_canvas must exist");
    let end = app_rs[start..]
        .find("\n}\n")
        .expect("paint_waveform_canvas closing brace");
    let body = &app_rs[start..start + end];

    assert!(body.contains("window.paint_quad("));
    assert!(!body.contains("PathBuilder"));
    assert!(!body.contains("paint_path"));
    assert!(body.contains("WAVE_RMS_L"));
    assert!(body.contains("WAVE_RMS_R"));
    assert_eq!(WAVE_RMS_L, 0x0284c7);
    assert_eq!(WAVE_RMS_R, 0x059669);

    // Abnormal input: rms_h > peak_h must be clamped to peak_h <= lane_h.
    let lane_h = 39.0;
    let peak_h = 0.5 * lane_h;
    let rms_h = 0.8 * lane_h;
    let clamped = clamp_waveform_rms_height(rms_h, peak_h, lane_h);
    assert!((0.0..=peak_h).contains(&clamped));
    assert!((clamped - peak_h).abs() < 1e-6);

    assert_eq!(clamp_waveform_rms_height(f32::NAN, peak_h, lane_h), 0.0);
    assert_eq!(clamp_waveform_rms_height(-5.0, peak_h, lane_h), 0.0);
    assert_eq!(clamp_waveform_rms_height(100.0, 100.0, lane_h), lane_h);
}

#[test]
fn adr0144_i3_waveform_scroll_requires_modifier_key() {
    use super::scroll_waveform_zoom;

    assert_eq!(scroll_waveform_zoom(1.0, 24.0, false), None);
    assert_eq!(scroll_waveform_zoom(1.0, -24.0, false), None);
    let zoomed_in = scroll_waveform_zoom(1.0, 24.0, true).expect("positive scroll zooms in");
    assert!((zoomed_in - 1.1).abs() < 1e-4);
    let zoomed_out = scroll_waveform_zoom(1.0, -24.0, true).expect("negative scroll zooms out");
    assert!((zoomed_out - (1.0 / 1.1)).abs() < 1e-4);
    assert_eq!(scroll_waveform_zoom(1.0, 0.005, true), None);
    assert_eq!(scroll_waveform_zoom(1.0, f32::NAN, true), None);
}

#[test]
fn adr0214_i1_i2_i3_classify_waveform_scroll_and_macos_shift_axis() {
    use super::{WaveformScrollIntent, classify_waveform_scroll, primary_waveform_scroll_delta};
    use gpui::{Modifiers, point, px};

    // primary_waveform_scroll_delta selects the dominant axis (ties favor dy).
    assert_eq!(
        primary_waveform_scroll_delta(point(px(12.0), px(24.0))),
        24.0
    );
    assert_eq!(
        primary_waveform_scroll_delta(point(px(-24.0), px(24.0))),
        24.0
    );
    assert_eq!(
        primary_waveform_scroll_delta(point(px(24.0), px(0.0))),
        24.0
    );
    assert_eq!(
        primary_waveform_scroll_delta(point(px(-30.0), px(10.0))),
        -30.0
    );

    let none = Modifiers::default();
    let cmd = Modifiers {
        platform: true,
        ..Default::default()
    };
    let ctrl = Modifiers {
        control: true,
        ..Default::default()
    };
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let cmd_shift = Modifiers {
        platform: true,
        shift: true,
        ..Default::default()
    };
    let ctrl_shift = Modifiers {
        control: true,
        shift: true,
        ..Default::default()
    };

    // I1: Unmodified scroll passes through for vertical, horizontal, and zero deltas.
    for delta in [
        point(px(0.0), px(0.0)),
        point(px(24.0), px(0.0)),
        point(px(0.0), px(-120.0)),
    ] {
        assert_eq!(
            classify_waveform_scroll(delta, none),
            WaveformScrollIntent::VerticalScrollPassThrough
        );
    }

    // I3: Cmd/Ctrl without Shift maps to HorizontalTimeZoom using delta_y only.
    for mods in [cmd, ctrl] {
        assert_eq!(
            classify_waveform_scroll(point(px(0.0), px(24.0)), mods),
            WaveformScrollIntent::HorizontalTimeZoom { delta_y: 24.0 }
        );
        assert_eq!(
            classify_waveform_scroll(point(px(24.0), px(0.0)), mods),
            WaveformScrollIntent::HorizontalTimeZoom { delta_y: 0.0 }
        );
    }

    // I2: Shift (with or without Cmd/Ctrl) maps to VerticalAmplitudeZoom using primary axis delta.
    for mods in [shift, cmd_shift, ctrl_shift] {
        assert_eq!(
            classify_waveform_scroll(point(px(0.0), px(24.0)), mods),
            WaveformScrollIntent::VerticalAmplitudeZoom { delta: 24.0 }
        );
        assert_eq!(
            classify_waveform_scroll(point(px(24.0), px(0.0)), mods),
            WaveformScrollIntent::VerticalAmplitudeZoom { delta: 24.0 }
        );
        assert_eq!(
            classify_waveform_scroll(point(px(-18.0), px(6.0)), mods),
            WaveformScrollIntent::VerticalAmplitudeZoom { delta: -18.0 }
        );
    }
}

fn adr0181_temp_dir(label: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voxid-{label}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn adr0181_extract_fn_body<'a>(src: &'a str, fn_sig: &str) -> &'a str {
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

#[cfg(not(target_family = "wasm"))]
#[gpui::test]
fn adr0181_i1_a1_render_uses_cached_se_queue_status(cx: &mut gpui::TestAppContext) {
    use gpui::{VisualTestContext, px, size};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use voxid::config::{InputDevice, InputSourceKind, OutputDevice, SeQueueConfig, VoxidConfig};
    use voxid::engine::{
        AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, RuntimeLock, RuntimeMode,
        SeQueueStatusEntry, engine_endpoint,
    };
    use voxid::fs::save_config;
    use voxid::ui_state::{ChannelId, SelectionTarget};

    for (src, sig) in [
        (
            include_str!("views/bgm_se.rs"),
            "pub(in crate::app) fn render_se_queues_card(",
        ),
        (
            include_str!("views/sidebar.rs"),
            "pub(in crate::app) fn render_channel_row(",
        ),
        (
            include_str!("views/inspector.rs"),
            "pub(in crate::app) fn render_inspector(",
        ),
    ] {
        let body = adr0181_extract_fn_body(src, sig);
        assert!(
            !body.contains(".se_queue_statuses("),
            "{sig} must not call se_queue_statuses() during render"
        );
        assert!(
            body.contains("cached_se_queue_statuses"),
            "{sig} must read cached_se_queue_statuses"
        );
    }

    let dir = adr0181_temp_dir("i1-a1");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    std::fs::create_dir_all(&rt_dir).unwrap();

    let mut cfg = VoxidConfig::default();
    for i in 0..3 {
        let qid = format!("se-q-{i}");
        let name = format!("Queue {i}");
        cfg.se_queues.push(SeQueueConfig {
            id: qid.clone(),
            name: name.clone(),
            max_queue_len: 8,
        });
        let mut input = InputDevice::new(qid, name);
        input.source_kind = InputSourceKind::SeQueue;
        cfg.inputs.push(input);
    }
    cfg.outputs.push(OutputDevice::new("out-main", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let _daemon_lock = RuntimeLock::acquire(&rt_dir).unwrap();
    let sock_path = engine_endpoint(&rt_dir);
    let server = IpcServer::bind(&sock_path).unwrap();
    // The player answers for the queues (root ADR 0262).
    let _player_lock = RuntimeLock::acquire_player(&rt_dir).unwrap();
    let player = IpcServer::bind(voxid::engine::player_endpoint(&rt_dir)).unwrap();
    let runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let status = runtime.status();
    let entries: Vec<SeQueueStatusEntry> = (0..3)
        .map(|i| SeQueueStatusEntry {
            queue_id: format!("se-q-{i}"),
            name: format!("Queue {i}"),
            active: i,
            queued: i + 1,
            capacity: 8,
            rejected: 0,
        })
        .collect();
    let entries_srv = entries.clone();
    let cfg_srv = cfg;
    let recorded = Arc::new(Mutex::new(Vec::<IpcRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop_flag);

    let srv_handle = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let answer = |req: IpcRequest| {
                recorded_srv.lock().unwrap().push(req.clone());
                match req {
                    IpcRequest::Status => IpcResponse::Status(status.clone()),
                    IpcRequest::GetConfig => IpcResponse::Config(cfg_srv.clone()),
                    IpcRequest::SeQueueStatus { .. } => {
                        IpcResponse::SeQueueStatus(entries_srv.clone())
                    }
                    _ => IpcResponse::Ok,
                }
            };
            let _ = server.poll(answer);
            let _ = player.poll(answer);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    });

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, cx| {
            assert_eq!(
                app.bridge_for_test().unwrap().mode(),
                RuntimeMode::AttachedClient
            );
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while app.deck.cached_se_queue_statuses() != entries {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the counts never arrive"
                );
                app.tick_ui_outcome();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            // A question on its way would be taken for one of the render.
            app.tick_ui_until_answered_for_test();
            app.layout_mut_for_test()
                .edit_for_test(|c| c.se_panel_collapsed = false);
            app.layout_mut_for_test()
                .select_sidebar_tab(super::SidebarTab::Devices);
            app.state.selected_target = Some(SelectionTarget::Channel(ChannelId(0)));
            app.bridge_for_test()
                .unwrap()
                .reset_attached_request_count();
            recorded.lock().unwrap().clear();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, _cx| {
            let count = app.bridge_for_test().unwrap().attached_request_count();
            assert_eq!(
                count, 0,
                "render must issue zero synchronous AttachedClient IPC requests"
            );
            {
                let reqs = recorded.lock().unwrap();
                assert!(
                    reqs.iter()
                        .all(|r| !matches!(r, IpcRequest::SeQueueStatus { .. })),
                    "render must not send SeQueueStatus IPC requests: {reqs:?}"
                );
            }
            // Public method outside render preserves live contract.
            assert_eq!(app.se_queue_statuses(), entries);
        })
        .unwrap();

    stop_flag.store(true, Ordering::Relaxed);
    let _ = srv_handle.join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0181_i2_a2_se_queue_poll_interval_and_dirty_flag(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    use voxid::config::{
        InputDevice, InputSourceKind, OutputDevice, SeButtonConfig, SeQueueConfig, VoxidConfig,
    };
    use voxid::fs::save_config;

    assert_eq!(super::SE_QUEUE_POLL_INTERVAL_MS, 250);

    let dir = adr0181_temp_dir("i2-a2");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = VoxidConfig::default();
    cfg.se_queues.push(SeQueueConfig {
        id: "q-1".to_string(),
        name: "Main SE".to_string(),
        max_queue_len: 8,
    });
    let mut se_in = InputDevice::new("q-1", "Main SE");
    se_in.source_kind = InputSourceKind::SeQueue;
    cfg.inputs.push(se_in);
    cfg.se_buttons.push(SeButtonConfig {
        id: "btn-1".to_string(),
        label: "Chime".to_string(),
        queue_id: "q-1".to_string(),
        asset_path: "missing.wav".to_string(),
        shortcut: None,
    });
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let app = cx
        .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        this.detach_bridge_for_test();
        // Align cache with detached state so baseline t=0 is unchanged.
        let _ = this.refresh_se_queue_statuses();
        this.deck.reset_se_queue_poll_for_test();
        this.se_queue_poll_count_for_test = 0;

        this.set_now_ms_override_for_test(Some(0));
        assert!(!this.tick_ui());
        assert_eq!(this.se_queue_poll_count_for_test, 1);

        this.set_now_ms_override_for_test(Some(100));
        assert!(!this.tick_ui());
        assert_eq!(this.se_queue_poll_count_for_test, 1);

        this.set_now_ms_override_for_test(Some(249));
        assert!(!this.tick_ui());
        assert_eq!(this.se_queue_poll_count_for_test, 1);

        this.set_now_ms_override_for_test(Some(250));
        assert!(!this.tick_ui());
        assert_eq!(this.se_queue_poll_count_for_test, 2);

        // Simulate an external change reflected in cached diff at the next poll interval.
        this.deck
            .cached_se_queue_statuses_mut_for_test()
            .push(voxid::engine::SeQueueStatusEntry {
                queue_id: "q-1".to_string(),
                name: "Main SE".to_string(),
                active: 1,
                queued: 2,
                capacity: 8,
                rejected: 0,
            });
        this.set_now_ms_override_for_test(Some(499));
        assert!(!this.poll_se_queue_statuses(499));
        assert_eq!(this.se_queue_poll_count_for_test, 2);

        this.set_now_ms_override_for_test(Some(500));
        assert!(this.poll_se_queue_statuses(500));
        assert_eq!(this.se_queue_poll_count_for_test, 3);
        assert!(this.deck.cached_se_queue_statuses().is_empty());
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0238_new_connection_is_unknown_until_the_next_tick(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    use voxid::engine::{BgmPlaybackPhase, PlaybackSnapshot};

    let dir = adr0181_temp_dir("adr0238");
    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    let app = cx
        .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        this.set_now_ms_override_for_test(Some(10_000));
        let _ = this.tick_ui_outcome();
        this.deck.show_playback(
            PlaybackSnapshot {
                settled: true,
                bgm_phase: BgmPlaybackPhase::Playing,
                bgm_track_id: Some("old".to_string()),
                foley_playing: Vec::new(),
            },
            &this.desired_config.bgm_deck,
        );

        let bridge = this.bridge.take().unwrap();
        this.apply_reinitialized_bridge(bridge);
        assert_eq!(this.deck.playback().bgm_phase(), None);
        // The clock stands still, so the interval never passes.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while this.deck.playback().bgm_phase().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "the playback state was not read without waiting for the interval; \
                 last_error: {:?}",
                this.last_error
            );
            let _ = this.tick_ui_outcome();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            this.deck.playback().bgm_phase(),
            Some(BgmPlaybackPhase::Stopped)
        );
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_new_engine_resets_the_bgm_settings_and_keeps_the_se_view(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    use voxid::config::BgmTransitionMode;

    let dir = adr0181_temp_dir("adr0240-reinit");
    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    let app = cx
        .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        let configured = this.desired_config.bgm_deck.clone();
        this.deck_mut_for_test()
            .select_bgm_track("gone".to_string());
        this.desired_config.bgm_deck.transition_mode = match configured.transition_mode {
            BgmTransitionMode::Fade => BgmTransitionMode::Instant,
            BgmTransitionMode::Instant => BgmTransitionMode::Fade,
        };
        this.desired_config.bgm_deck.fade_seconds = configured.fade_seconds + 1.0;
        this.deck_mut_for_test().type_se_search_text("kick");
        this.deck.toggle_se_search();
        for _ in 0..3 {
            this.deck.show_next_se_page(9);
        }
        this.assets_mut_for_test()
            .catalog_mut_for_test()
            .entries
            .clear();
        this.assets_mut_for_test().type_search_text("kick");
        this.assets_mut_for_test()
            .set_import_status_for_test("Imported");

        let bridge = this.bridge.take().unwrap();
        this.apply_reinitialized_bridge(bridge);

        assert_eq!(this.deck().selected_bgm_track(), None);
        assert_eq!(this.desired_config.bgm_deck, configured);
        assert_eq!(this.deck().se_search_text(), "kick");
        assert!(this.deck().is_se_search_focused());
        assert_eq!(this.deck().se_page_index(), 3);
        assert_eq!(
            *this.assets().catalog(),
            this.bridge.as_ref().unwrap().scan_audio_assets()
        );
        assert_eq!(this.assets().search_text(), "kick");
        assert_eq!(this.assets().import_status(), Some("Imported"));
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_ended_preview_redraws_once(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;

    let dir = adr0181_temp_dir("adr0240-preview");
    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    let app = cx
        .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        this.detach_bridge_for_test();
        this.set_now_ms_override_for_test(Some(0));
        let _ = this.tick_ui_outcome();
        this.assets_mut_for_test().start_preview("a");
        assert!(!this.tick_ui_outcome().app_dirty);
        this.clear_preview_state();
        assert_eq!(this.assets().previewing(), None);
        assert!(this.tick_ui_outcome().app_dirty);
        assert!(!this.tick_ui_outcome().app_dirty);
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_file_check_that_disappears_lets_the_next_addition_run(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    use voxid::asset_catalog::AudioAssetEntry;
    use voxid::config::AudioAssetCategory;

    let dir = adr0181_temp_dir("adr0251-lost-check");
    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    let app = cx
        .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    let entry = |name: &str| AudioAssetEntry {
        id: name.to_string(),
        name: name.to_string(),
        path: dir.join(name).display().to_string(),
        category: AudioAssetCategory::Sfx,
        is_manual: true,
    };
    app.update(cx, |this, _cx| {
        this.deck
            .set_audio_file_check_for_test(|_| panic!("the check of this test never answers"));
        let ops = this.state.loading_tracker.active_count();
        let wait = |this: &mut super::VoxidApp| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            this.last_error = None;
            while !this.poll_deck_add() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the file check did not end; last_error: {:?}",
                    this.last_error
                );
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert_eq!(
                this.last_error.as_deref(),
                Some("background audio file check ended unexpectedly")
            );
        };
        this.start_add_asset(&entry("first.wav"), super::DeckAddTarget::Bgm);
        this.start_add_asset(&entry("second.wav"), super::DeckAddTarget::Bgm);
        assert!(
            this.is_deck_add_in_progress(),
            "the additions did not start; last_error: {:?}",
            this.last_error
        );
        wait(this);
        assert!(this.is_deck_add_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), ops + 1);
        wait(this);
        assert!(!this.is_deck_add_in_progress());
        assert_eq!(this.state.loading_tracker.active_count(), ops);
        assert!(!this.poll_deck_add());
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// Presses on the name of `from`, drags it to the center of `to`, and leaves the button pressed.
fn adr0251_drag(
    vcx: &mut gpui::VisualTestContext,
    from: &'static str,
    to: &'static str,
) -> gpui::Point<gpui::Pixels> {
    use gpui::{Modifiers, MouseButton, point, px};

    let start = vcx.debug_bounds(from).unwrap().origin + point(px(12.0), px(10.0));
    let end = vcx.debug_bounds(to).unwrap().center();
    vcx.simulate_mouse_move(start, None, Modifiers::none());
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    for position in [start + point(px(10.0), px(10.0)), end] {
        vcx.simulate_mouse_move(position, MouseButton::Left, Modifiers::none());
    }
    end
}

#[gpui::test]
fn adr0251_i1_i2_a1_bgm_drop_returns_before_the_check(cx: &mut gpui::TestAppContext) {
    use gpui::{Modifiers, MouseButton, VisualTestContext, px, size};
    use std::sync::{Mutex, mpsc};
    use std::time::{Duration, Instant};
    use voxid::asset_catalog::AudioAssetEntry;
    use voxid::config::AudioAssetCategory;

    const BUDGET: Duration = Duration::from_millis(100);

    let dir = adr0181_temp_dir("adr0251-drop");
    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    let wav = dir.join("tone.wav");
    let mut bytes = voxid::recording::write_wav_header_bytes(256 * 8).to_vec();
    bytes.extend((0..512).flat_map(|_| 0.2_f32.to_le_bytes()));
    std::fs::write(&wav, bytes).unwrap();
    voxid::fs::save_config(&cfg_path, &voxid::config::VoxidConfig::default()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(1100.0)), |_, cx| {
        super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let (finish, finished) = mpsc::channel();
    let finished = Mutex::new(finished);
    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .select_sidebar_tab(super::SidebarTab::Assets);
            app.assets_mut_for_test().catalog_mut_for_test().entries = vec![AudioAssetEntry {
                id: "tone".to_string(),
                name: "Tone".to_string(),
                path: wav.display().to_string(),
                category: AudioAssetCategory::Bgm,
                is_manual: true,
            }];
            app.deck
                .set_audio_file_check_for_test(move |_| finished.lock().unwrap().recv().unwrap());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let end = adr0251_drag(&mut vcx, "asset-row-tone", "bgm-deck-card");
    let started = Instant::now();
    vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    let drop_time = started.elapsed();
    window
        .update(&mut vcx, |app, _, _| {
            assert!(app.desired_config.bgm_deck.tracks.is_empty());
            assert!(drop_time <= BUDGET, "the drop takes {drop_time:?}");
            let started = Instant::now();
            let _ = app.tick_ui_outcome();
            let tick_time = started.elapsed();
            assert!(tick_time <= BUDGET, "a tick takes {tick_time:?}");
            assert!(app.desired_config.bgm_deck.tracks.is_empty());

            finish.send(Ok(())).unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while app.desired_config.bgm_deck.tracks.is_empty() {
                assert!(Instant::now() < deadline, "{:?}", app.last_error);
                let _ = app.tick_ui_outcome();
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(app.desired_config.bgm_deck.tracks.len(), 1);
            assert_eq!(app.last_error, None);
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_scan_worker_that_disappears_keeps_the_operation(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;

    let dir = adr0181_temp_dir("adr0240-scan-worker");
    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    let app = cx
        .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        this.start_asset_scan();
        *this.assets.scan_rx_mut_for_test() = Some(std::sync::mpsc::channel().1);
        assert!(!this.poll_asset_scan());
        assert!(this.assets.is_scanning() && this.assets.scan_rx_mut_for_test().is_some());
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_recorded_files_are_kept_up_to_the_limit(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;

    let dir = adr0181_temp_dir("adr0240-recorded");
    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    std::fs::write(&cfg_path, "[recording]\noutput_dir = 'recordings'\n").unwrap();
    let app = cx
        .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    let recorded = dir.join("elsewhere");
    std::fs::create_dir_all(&recorded).unwrap();
    app.update(cx, |this, _cx| {
        let path = |n: usize| recorded.join(format!("take-{n}.wav"));
        for n in 0..=super::PENDING_RECORDED_PATHS_LIMIT {
            std::fs::write(path(n), b"").unwrap();
            this.assets.add_recording(path(n));
            this.assets.add_recording(path(n));
        }
        this.start_asset_scan();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !this.poll_asset_scan() {
            assert!(std::time::Instant::now() < deadline, "timed out");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let names: Vec<_> = this
            .assets
            .catalog()
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names.len(), super::PENDING_RECORDED_PATHS_LIMIT);
        assert!(!names.contains(&"take-0"), "the oldest goes");
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0238_playing_summary_follows_the_deck_state(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    use voxid::engine::{BgmPlaybackPhase, PlaybackSnapshot};

    let dir = adr0181_temp_dir("adr0238-summary");
    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    let app = cx
        .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        this.deck.forget_playback();
        assert_eq!(this.deck_playing_summary().label(), None, "unknown state");
        for (phase, foley, expected) in [
            (BgmPlaybackPhase::Stopped, false, None),
            (BgmPlaybackPhase::Playing, false, Some("Playing: BGM")),
            (BgmPlaybackPhase::FadingOut, false, Some("Playing: BGM")),
            (BgmPlaybackPhase::Stopped, true, Some("Playing: Foley")),
        ] {
            this.deck.show_playback(
                PlaybackSnapshot {
                    settled: true,
                    bgm_phase: phase,
                    bgm_track_id: (phase != BgmPlaybackPhase::Stopped).then(|| "bgm-1".to_string()),
                    foley_playing: foley.then(|| "foley-1".to_string()).into_iter().collect(),
                },
                &this.desired_config.bgm_deck,
            );
            assert_eq!(this.deck_playing_summary().label().as_deref(), expected);
        }
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0181_i3_a3_inactive_views_skip_hidden_builders(cx: &mut gpui::TestAppContext) {
    use gpui::{VisualTestContext, px, size};
    use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
    use voxid::fs::save_config;
    use voxid::ui_state::CenterPaneMode;

    let dir = adr0181_temp_dir("i3-a3");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, cx| {
            app.state.center_pane_mode = CenterPaneMode::NodeEditor;
            app.layout_mut_for_test()
                .select_sidebar_tab(super::SidebarTab::Assets);
            app.waveform_track_build_count_for_test.set(0);
            app.channel_row_build_count_for_test.set(0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, cx| {
            assert_eq!(app.waveform_track_build_count_for_test.get(), 0);
            assert_eq!(app.channel_row_build_count_for_test.get(), 0);

            app.state.center_pane_mode = CenterPaneMode::Waveform2D;
            app.layout_mut_for_test()
                .select_sidebar_tab(super::SidebarTab::Devices);
            app.waveform_track_build_count_for_test.set(0);
            app.channel_row_build_count_for_test.set(0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(app.waveform_track_build_count_for_test.get() > 0);
            assert!(app.channel_row_build_count_for_test.get() > 0);
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0181_i4_a4_eq_curve_cache_hit_and_invalidation() {
    use super::{EqCurveCache, EqCurveSample, MAX_EQ_CURVE_COLUMNS, sample_eq_curve_columns};
    use std::sync::Arc;
    use voxid::config::{EqBandConfig, EqFilterType, ParametricEqConfig};
    use voxid::file_source::DecodedAudioClip;
    use voxid::mixer::StereoFrame;

    let mut app_cache = EqCurveCache::new();
    let mut ref_buf = [EqCurveSample::default(); MAX_EQ_CURVE_COLUMNS];

    // 1. Empty bands
    let empty = ParametricEqConfig {
        bypass: false,
        bands: Vec::new(),
    };
    let got = app_cache.get_or_compute(&empty, 48_000.0, 640.0);
    let ref_count = sample_eq_curve_columns(&empty, 48_000.0, 640.0, &mut ref_buf);
    assert_eq!(got, &ref_buf[..ref_count]);
    assert_eq!(app_cache.compute_count(), 1);

    // Repeat with identical inputs: zero recompute.
    let got2 = app_cache.get_or_compute(&empty, 48_000.0, 640.0);
    assert_eq!(got2, &ref_buf[..ref_count]);
    assert_eq!(app_cache.compute_count(), 1);

    // 2. Single band
    let one_band = ParametricEqConfig {
        bypass: false,
        bands: vec![EqBandConfig {
            enabled: true,
            filter_type: EqFilterType::Peaking,
            freq_hz: 1_000.0,
            gain_db: 6.0,
            q: 1.4,
            slope_db_oct: 12,
        }],
    };
    let got = app_cache.get_or_compute(&one_band, 48_000.0, 640.0);
    let ref_count = sample_eq_curve_columns(&one_band, 48_000.0, 640.0, &mut ref_buf);
    assert_eq!(got, &ref_buf[..ref_count]);
    assert_eq!(app_cache.compute_count(), 2);

    // 3. Multi-band, 60 repeated frames -> still 1 compute for this key.
    let mut multi = one_band.clone();
    multi.bands.push(EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::HighShelf,
        freq_hz: 6_000.0,
        gain_db: -3.5,
        q: 0.7,
        slope_db_oct: 12,
    });
    for _ in 0..60 {
        let got = app_cache.get_or_compute(&multi, 48_000.0, 640.0);
        let ref_count = sample_eq_curve_columns(&multi, 48_000.0, 640.0, &mut ref_buf);
        assert_eq!(got, &ref_buf[..ref_count]);
    }
    assert_eq!(app_cache.compute_count(), 3);

    // 4. Bypass toggle invalidates cache.
    let mut bypassed = multi.clone();
    bypassed.bypass = true;
    let got = app_cache.get_or_compute(&bypassed, 48_000.0, 640.0);
    let ref_count = sample_eq_curve_columns(&bypassed, 48_000.0, 640.0, &mut ref_buf);
    assert_eq!(got, &ref_buf[..ref_count]);
    assert_eq!(app_cache.compute_count(), 4);

    // 5. Sample rate change invalidates cache.
    let got = app_cache.get_or_compute(&bypassed, 44_100.0, 640.0);
    let ref_count = sample_eq_curve_columns(&bypassed, 44_100.0, 640.0, &mut ref_buf);
    assert_eq!(got, &ref_buf[..ref_count]);
    assert_eq!(app_cache.compute_count(), 5);

    // 6. Column count (width) change invalidates cache.
    let got = app_cache.get_or_compute(&bypassed, 44_100.0, 320.0);
    let ref_count = sample_eq_curve_columns(&bypassed, 44_100.0, 320.0, &mut ref_buf);
    assert_eq!(got, &ref_buf[..ref_count]);
    assert_eq!(app_cache.compute_count(), 6);

    // 7. WaveformEditorSession holds an independent EqCurveCache.
    let clip = DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(vec![[0.0_f32, 0.0_f32] as StereoFrame; 16]),
    };
    let session = super::WaveformEditorSession::from_clip(
        std::path::PathBuf::from("test.wav"),
        "test.wav".to_string(),
        clip,
    );
    let mut s_cache = session.eq_curve_cache.borrow_mut();
    assert_eq!(s_cache.compute_count(), 0);
    let s_got = s_cache.get_or_compute(&multi, 48_000.0, 640.0);
    let ref_count = sample_eq_curve_columns(&multi, 48_000.0, 640.0, &mut ref_buf);
    assert_eq!(s_got, &ref_buf[..ref_count]);
    assert_eq!(s_cache.compute_count(), 1);
    let _ = s_cache.get_or_compute(&multi, 48_000.0, 640.0);
    assert_eq!(s_cache.compute_count(), 1);
    assert_eq!(app_cache.compute_count(), 6);
}

#[gpui::test]
fn adr0181_i5_a4_graph_render_cache_hit_and_invalidation(cx: &mut gpui::TestAppContext) {
    use crate::node_editor::GraphView;
    use gpui::AppContext;
    use std::rc::Rc;
    use voxid::config::{
        AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
        NodePosition, VoxidConfig,
    };
    use voxid::fs::save_config;

    let dir = adr0181_temp_dir("i5-a4");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &VoxidConfig::default()).unwrap();

    let app = cx
        .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        // Empty graph must not panic and reuses cache.
        let empty_graph = AudioGraphConfig::default();
        let c1 = this
            .get_or_build_graph_render_cache(&empty_graph, GraphView::new((0.0, 0.0), 1.0, 1.0));
        let c2 = this
            .get_or_build_graph_render_cache(&empty_graph, GraphView::new((0.0, 0.0), 1.0, 1.0));
        assert!(Rc::ptr_eq(&c1, &c2));
        assert_eq!(this.node_editor().cache_rebuild_count_for_test(), 1);

        // Single node + revision bump.
        let mut graph = AudioGraphConfig {
            nodes: vec![GraphNodeConfig {
                id: "in-1".to_string(),
                kind: GraphNodeKind::Input,
                label: Some("In 1".to_string()),
                device_id: Some("mic-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 0.0, y: 0.0 },
                params: Default::default(),
            }],
            edges: Vec::new(),
            node_groups: Vec::new(),
        };
        this.bump_graph_revision();
        let single =
            this.get_or_build_graph_render_cache(&graph, GraphView::new((0.0, 0.0), 1.0, 1.0));
        assert_eq!(single.endpoint_rects.len(), 1);
        assert_eq!(this.node_editor().cache_rebuild_count_for_test(), 2);

        // Multiple nodes + obstacle + edge.
        graph.nodes.push(GraphNodeConfig {
            id: "mid-1".to_string(),
            kind: GraphNodeKind::GainPan,
            label: Some("Mid".to_string()),
            device_id: None,
            enabled: true,
            bypass: false,
            position: NodePosition { x: 240.0, y: 0.0 },
            params: Default::default(),
        });
        graph.nodes.push(GraphNodeConfig {
            id: "out-1".to_string(),
            kind: GraphNodeKind::Output,
            label: Some("Out 1".to_string()),
            device_id: Some("out-1".to_string()),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 480.0, y: 0.0 },
            params: Default::default(),
        });
        graph.edges.push(GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "in-1".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "out-1".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        });
        this.bump_graph_revision();
        let g1 = this.get_or_build_graph_render_cache(&graph, GraphView::new((0.0, 0.0), 1.0, 1.0));
        assert_eq!(this.node_editor().cache_rebuild_count_for_test(), 3);
        assert_eq!(g1.routed_edges.len(), 1);

        // Selection-only change reuses cache.
        this.node_editor_mut_for_test()
            .select_edge(graph.edges[0].from.clone(), graph.edges[0].to.clone());
        let g2 = this.get_or_build_graph_render_cache(&graph, GraphView::new((0.0, 0.0), 1.0, 1.0));
        assert!(Rc::ptr_eq(&g1, &g2));
        assert_eq!(this.node_editor().cache_rebuild_count_for_test(), 3);

        // Zoom change invalidates.
        let g3 = this.get_or_build_graph_render_cache(&graph, GraphView::new((0.0, 0.0), 1.5, 1.0));
        assert!(!Rc::ptr_eq(&g1, &g3));
        assert_eq!(this.node_editor().cache_rebuild_count_for_test(), 4);

        // Pan change invalidates.
        let g4 =
            this.get_or_build_graph_render_cache(&graph, GraphView::new((10.0, -5.0), 1.5, 1.0));
        assert!(!Rc::ptr_eq(&g3, &g4));
        assert_eq!(this.node_editor().cache_rebuild_count_for_test(), 5);

        // Revision change invalidates.
        this.bump_graph_revision();
        let g5 =
            this.get_or_build_graph_render_cache(&graph, GraphView::new((10.0, -5.0), 1.5, 1.0));
        assert!(!Rc::ptr_eq(&g4, &g5));
        assert_eq!(this.node_editor().cache_rebuild_count_for_test(), 6);
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0181_i6_a5_cpu_tenths_change_detection() {
    use super::cpu_pct_tenths;

    assert_eq!(cpu_pct_tenths(None), cpu_pct_tenths(Some(f32::NAN)));
    assert_ne!(
        cpu_pct_tenths(Some(1.2)),
        cpu_pct_tenths(Some(f32::INFINITY))
    );
    assert_eq!(cpu_pct_tenths(Some(1.21)), cpu_pct_tenths(Some(1.24)));
    assert_ne!(cpu_pct_tenths(Some(1.24)), cpu_pct_tenths(Some(1.26)));
    assert_eq!(cpu_pct_tenths(Some(-3.0)), Some(0));
    assert_eq!(cpu_pct_tenths(Some(250.0)), Some(1000));

    let app_rs = include_str!("mod.rs");
    // root ADR 0222 moved the tick body into `tick_ui_outcome`; `tick_ui` only wraps it.
    let tick_ui_body = adr0181_extract_fn_body(app_rs, "pub fn tick_ui_outcome(");
    assert!(
        !tick_ui_body.contains("format!"),
        "tick_ui must not allocate via format! for CPU dirty checking"
    );
    assert!(tick_ui_body.contains("cpu_pct_tenths("));
}

#[test]
fn adr0181_i7_a7_waveform_slice_and_decimate_into_reuse() {
    use super::{
        append_trailing_waveform_buckets, decimate_waveform_buckets, decimate_waveform_buckets_into,
    };
    use std::collections::VecDeque;
    use voxid::ui_state::{ChannelId, WaveformBucket};

    let make = |seq: u64| WaveformBucket {
        channel_id: ChannelId(0),
        seq,
        peak_l_linear: ((seq % 100) as f32) / 100.0,
        peak_r_linear: ((seq % 80) as f32) / 80.0,
        rms_l_linear: ((seq % 50) as f32) / 100.0,
        rms_r_linear: ((seq % 40) as f32) / 100.0,
        true_peak_dbtp: -6.0,
        lufs_momentary: -14.0,
        clipped: false,
    };

    // Force wrap-around so VecDeque::as_slices() returns two non-empty slices.
    let mut dq = VecDeque::with_capacity(5_000);
    for i in 0..3_000 {
        dq.push_back(make(i));
    }
    for _ in 0..2_000 {
        dq.pop_front();
    }
    for i in 3_000..7_000 {
        dq.push_back(make(i));
    }
    assert_eq!(dq.len(), 5_000);
    let (head, tail) = dq.as_slices();
    assert!(
        !head.is_empty() && !tail.is_empty(),
        "deque must be wrapped"
    );

    let mut scratch = Vec::new();
    let range = append_trailing_waveform_buckets(&dq, 400, &mut scratch);
    let expected: Vec<WaveformBucket> = dq.iter().skip(4_600).copied().collect();
    assert_eq!(&scratch[range.clone()], expected.as_slice());

    let mut out = Vec::new();
    decimate_waveform_buckets_into(&scratch[range.clone()], 128, &mut out);
    let ref_cols = decimate_waveform_buckets(&scratch[range.clone()], 128);
    assert_eq!(out, ref_cols);
    let cap_after_first = out.capacity();
    let ptr_after_first = out.as_ptr();

    decimate_waveform_buckets_into(&scratch[range], 128, &mut out);
    assert_eq!(out, ref_cols);
    assert_eq!(out.capacity(), cap_after_first);
    assert_eq!(out.as_ptr(), ptr_after_first);
}

#[test]
fn adr0181_i8_a8_grid_step_caps_lines_per_axis() {
    use crate::node_editor::{CANVAS_GRID_MAX_LINES_PER_AXIS, compute_canvas_grid_step};

    assert_eq!(CANVAS_GRID_MAX_LINES_PER_AXIS, 40);
    for (bw, bh) in [(1280.0, 720.0), (2560.0, 1440.0), (3840.0, 2160.0)] {
        for zoom in [1.0, 0.5, 0.25, 0.01, f32::NAN] {
            let step = compute_canvas_grid_step(bw, bh, zoom);
            let v_lines = (bw / step).ceil() as usize;
            let h_lines = (bh / step).ceil() as usize;
            assert!(
                v_lines <= CANVAS_GRID_MAX_LINES_PER_AXIS,
                "v_lines={v_lines} exceeded cap for ({bw}x{bh}, zoom={zoom}, step={step})"
            );
            assert!(
                h_lines <= CANVAS_GRID_MAX_LINES_PER_AXIS,
                "h_lines={h_lines} exceeded cap for ({bw}x{bh}, zoom={zoom}, step={step})"
            );
        }
    }
}

#[test]
fn adr0186_i5_a4_folder_picker_uses_trusted_absolute_paths() {
    let dir = std::env::temp_dir().join(format!("voxid-adr0186-a4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let file = dir.join("fake-zenity");
    std::fs::write(&file, b"").expect("create temp file");
    let missing = dir.join("missing-zenity");
    let dir_str = dir.to_string_lossy().into_owned();
    let file_str = file.to_string_lossy().into_owned();
    let missing_str = missing.to_string_lossy().into_owned();

    assert_eq!(
        resolve_trusted_binary_path(&[missing_str.as_str(), dir_str.as_str()]),
        None
    );
    assert_eq!(
        resolve_trusted_binary_path(&[missing_str.as_str(), dir_str.as_str(), file_str.as_str(),]),
        Some(file_str.as_str())
    );
    for candidate in super::driver_assets::TRUSTED_ZENITY_PATHS {
        assert!(
            candidate.starts_with('/'),
            "trusted zenity candidate must be absolute: {candidate}"
        );
    }

    let src = include_str!("driver_assets.rs");
    let bare_osascript = ["Command::new(\"", "osascript\")"].concat();
    let bare_zenity = ["Command::new(\"", "zenity\")"].concat();
    assert!(
        !src.contains(&bare_osascript),
        "app.rs must not invoke bare osascript"
    );
    assert!(
        !src.contains(&bare_zenity),
        "app.rs must not invoke bare zenity"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// root ADR 0222: waveform redraw isolation and adjustable waveform refresh rate
// ---------------------------------------------------------------------------

fn adr0222_temp_dir(label: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0222-{label}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn adr0222_bucket(
    channel_id: voxid::ui_state::ChannelId,
    seq: u64,
) -> voxid::ui_state::WaveformBucket {
    voxid::ui_state::WaveformBucket {
        channel_id,
        seq,
        peak_l_linear: 0.4,
        peak_r_linear: 0.35,
        rms_l_linear: 0.25,
        rms_r_linear: 0.2,
        true_peak_dbtp: -8.0,
        lufs_momentary: -12.0,
        clipped: false,
    }
}

/// Per-region `AppRegion::render` counts in `[Sidebar, NodeEditor, RightPane, BottomDeck, WaveformTracks]` order.
fn adr0222_region_render_counts(app: &super::VoxidApp, cx: &gpui::App) -> [usize; 5] {
    let regions = app
        .regions
        .as_ref()
        .expect("regions must be created by the first render");
    [
        &regions.sidebar,
        &regions.node_editor,
        &regions.right_pane,
        &regions.bottom_deck,
        &regions.waveform_tracks,
    ]
    .map(|region| region.read(cx).render_count_for_test.get())
}

fn adr0222_reset_counts(app: &super::VoxidApp, cx: &gpui::App) {
    let regions = app
        .regions
        .as_ref()
        .expect("regions must be created by the first render");
    for region in [
        &regions.sidebar,
        &regions.node_editor,
        &regions.right_pane,
        &regions.bottom_deck,
        &regions.waveform_tracks,
    ] {
        region.read(cx).render_count_for_test.set(0);
    }
    app.channel_row_build_count_for_test.set(0);
    app.node_editor_build_count_for_test.set(0);
    app.waveform_track_build_count_for_test.set(0);
}

/// Opens a 1360x860 (`ThreePane`) window in `mode` and returns `(other_region_renders, waveform_region_renders)`
/// after applying a waveform-only tick outcome (root ADR 0222 I1).
fn adr0222_waveform_only_frame(
    cx: &mut gpui::TestAppContext,
    label: &str,
    mode: voxid::ui_state::CenterPaneMode,
    with_channel: bool,
) -> (usize, usize) {
    use gpui::{VisualTestContext, px, size};
    use voxid::config::{InputDevice, VoxidConfig};
    use voxid::fs::save_config;

    let dir = adr0222_temp_dir(label);
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = VoxidConfig::default();
    if with_channel {
        cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    }
    cfg.ui_layout.center_pane_mode = mode;
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    // Settle layout fed back from bounds trackers (e.g. the Split body height) with one full redraw.
    window
        .update(&mut vcx, |_app, _window, cx| cx.notify())
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, cx| {
            assert_eq!(app.state.center_pane_mode, mode);
            adr0222_reset_counts(app, cx);
            app.apply_tick_outcome(
                super::UiTickOutcome {
                    app_dirty: false,
                    waveform_dirty: true,
                },
                cx,
            );
        })
        .unwrap();
    vcx.run_until_parked();

    let counts = window
        .update(&mut vcx, |app, _window, cx| {
            let regions = adr0222_region_render_counts(app, cx);
            let others = regions[..4].iter().sum::<usize>()
                + app.channel_row_build_count_for_test.get()
                + app.node_editor_build_count_for_test.get();
            (others, regions[4])
        })
        .unwrap();
    window
        .update(&mut vcx, |app, _window, _cx| {
            if let Some(bridge) = app.bridge_mut() {
                bridge.shutdown().expect("bridge shutdown");
            }
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    counts
}

#[gpui::test]
fn adr0222_i1_a1_waveform_tick_skips_other_regions(cx: &mut gpui::TestAppContext) {
    use voxid::ui_state::CenterPaneMode;

    let (split_others, split_waveform) =
        adr0222_waveform_only_frame(cx, "i1-split", CenterPaneMode::Split, true);
    let (wf_others, wf_waveform) =
        adr0222_waveform_only_frame(cx, "i1-waveform", CenterPaneMode::Waveform2D, false);
    let total_others = split_others + wf_others;
    println!("ADR0222_OTHER_REGION_RENDERS={total_others}");
    assert_eq!(split_others, 0, "Split: other regions must not rebuild");
    assert_eq!(split_waveform, 1, "Split: WaveformTracks must rebuild once");
    assert_eq!(wf_others, 0, "Waveform2D: other regions must not rebuild");
    assert_eq!(
        wf_waveform, 1,
        "Waveform2D: WaveformTracks must rebuild once"
    );
}

#[gpui::test]
fn adr0222_i2_a1_app_notify_redraws_all_regions(cx: &mut gpui::TestAppContext) {
    use gpui::{VisualTestContext, px, size};
    use voxid::config::{InputDevice, VoxidConfig};
    use voxid::fs::save_config;
    use voxid::ui_state::CenterPaneMode;

    let dir = adr0222_temp_dir("i2");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.ui_layout.center_pane_mode = CenterPaneMode::Split;
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, window, cx| {
            assert_eq!(
                super::plan_shell_reflow_layout(
                    f32::from(window.viewport_size().width),
                    f32::from(window.viewport_size().height)
                )
                .mode,
                super::ReflowMode::ThreePane
            );
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::Split);
            adr0222_reset_counts(app, cx);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, cx| {
            assert_eq!(adr0222_region_render_counts(app, cx), [1, 1, 1, 1, 1]);
            if let Some(bridge) = app.bridge_mut() {
                bridge.shutdown().expect("bridge shutdown");
            }
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0222_i3_tick_ui_matches_outcome(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    use voxid::config::{InputDevice, VoxidConfig};
    use voxid::fs::save_config;
    use voxid::ui_state::{CenterPaneMode, ChannelId};

    #[derive(Clone, Copy, Debug)]
    enum Scenario {
        Idle,
        Fresh,
        Frozen,
    }

    let prepare = |this: &mut super::VoxidApp, scenario: Scenario| {
        this.detach_bridge_for_test();
        this.state.center_pane_mode = CenterPaneMode::Waveform2D;
        this.set_now_ms_override_for_test(Some(0));
        // Baseline tick drains startup state; the CPU sampler records its baseline at t=0.
        let _ = this.tick_ui();
        match scenario {
            Scenario::Idle => {}
            Scenario::Fresh => {
                assert!(this.push_waveform_bucket_for_test(adr0222_bucket(ChannelId(0), 1)));
            }
            Scenario::Frozen => {
                this.state.set_frozen(true);
                assert!(this.push_waveform_bucket_for_test(adr0222_bucket(ChannelId(0), 1)));
            }
        }
    };

    for scenario in [Scenario::Idle, Scenario::Fresh, Scenario::Frozen] {
        let dir = adr0222_temp_dir("i3");
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
        let path_a = dir.join("a").join("config.toml");
        let path_b = dir.join("b").join("config.toml");
        std::fs::create_dir_all(path_a.parent().unwrap()).unwrap();
        std::fs::create_dir_all(path_b.parent().unwrap()).unwrap();
        save_config(&path_a, &cfg).unwrap();
        save_config(&path_b, &cfg).unwrap();
        let rt_a = dir.join("run-a");
        let rt_b = dir.join("run-b");

        let app_a = cx
            .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, path_a, rt_a));
        let app_b = cx
            .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, path_b, rt_b));
        let legacy = app_a.update(cx, |this, _cx| {
            prepare(this, scenario);
            this.tick_ui()
        });
        let outcome = app_b.update(cx, |this, _cx| {
            prepare(this, scenario);
            this.tick_ui_outcome()
        });
        assert_eq!(
            legacy,
            outcome.app_dirty || outcome.waveform_dirty,
            "{scenario:?}: tick_ui() must equal app_dirty || waveform_dirty ({outcome:?})"
        );
        if matches!(scenario, Scenario::Fresh) {
            assert!(
                outcome.waveform_dirty,
                "{scenario:?}: new bucket must mark waveform dirty"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn adr0222_i4_i5_a2_waveform_frame_gate_table() {
    use super::regions::WaveformFrameGate;
    use voxid::config::WaveformRefreshRate;

    fn run(rate: WaveformRefreshRate, ticks: &[(bool, bool)]) -> Vec<bool> {
        let mut gate = WaveformFrameGate::new();
        ticks
            .iter()
            .map(|&(updated, app_dirty)| gate.on_tick(updated, app_dirty, rate))
            .collect()
    }

    assert_eq!(WaveformRefreshRate::Fps30.ticks_per_frame(), 1);
    assert_eq!(WaveformRefreshRate::Fps15.ticks_per_frame(), 2);
    assert_eq!(WaveformRefreshRate::Fps10.ticks_per_frame(), 3);
    assert_eq!(WaveformRefreshRate::Fps30.nominal_fps(), 30);
    assert_eq!(WaveformRefreshRate::Fps15.nominal_fps(), 15);
    assert_eq!(WaveformRefreshRate::Fps10.nominal_fps(), 10);

    let every = [(true, false); 4];
    assert_eq!(
        run(WaveformRefreshRate::Fps30, &every[..3]),
        [true, true, true]
    );
    assert_eq!(
        run(WaveformRefreshRate::Fps15, &every),
        [true, false, true, false]
    );
    assert_eq!(
        run(WaveformRefreshRate::Fps10, &every),
        [true, false, false, true]
    );
    assert_eq!(
        run(WaveformRefreshRate::Fps10, &[(true, true), (false, false)]),
        [false, false]
    );
    assert_eq!(
        run(
            WaveformRefreshRate::Fps15,
            &[(true, false), (false, false), (false, false)]
        ),
        [true, false, false]
    );
    assert_eq!(run(WaveformRefreshRate::Fps10, &[(true, false)]), [true]);

    // Randomized sequences (fixed seed): spacing between frames >= ticks_per_frame (I4),
    // no frame on app_dirty ticks (I4), and pending never survives ticks_per_frame clean ticks (I5).
    let mut seed: u64 = 0x0222_5EED_CAFE_F00D;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for rate in [
        WaveformRefreshRate::Fps30,
        WaveformRefreshRate::Fps15,
        WaveformRefreshRate::Fps10,
    ] {
        let tpf = rate.ticks_per_frame() as usize;
        let ticks: Vec<(bool, bool)> = (0..300)
            .map(|_| {
                let r = next();
                (r & 1 == 1, r % 7 == 0)
            })
            .collect();
        let out = run(rate, &ticks);
        let mut last_frame: Option<usize> = None;
        let mut pending_since: Option<usize> = None;
        let mut clean_pending_ticks = 0usize;
        for (i, (&(updated, app_dirty), &frame)) in ticks.iter().zip(out.iter()).enumerate() {
            if app_dirty {
                assert!(
                    !frame,
                    "{rate:?}: tick {i} with app_dirty must not draw waveform"
                );
            }
            if frame {
                if let Some(prev) = last_frame {
                    assert!(
                        i - prev >= tpf,
                        "{rate:?}: frames {prev} and {i} closer than {tpf}"
                    );
                }
                last_frame = Some(i);
            }
            if updated && pending_since.is_none() {
                pending_since = Some(i);
            }
            if app_dirty || frame {
                pending_since = None;
                clean_pending_ticks = 0;
            } else if pending_since.is_some() {
                clean_pending_ticks += 1;
                assert!(
                    clean_pending_ticks < tpf,
                    "{rate:?}: pending survived {clean_pending_ticks} clean ticks at tick {i}"
                );
            }
        }
    }
}

#[gpui::test]
fn adr0222_i6_frozen_or_hidden_waveform_not_dirty(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    use voxid::config::{InputDevice, VoxidConfig};
    use voxid::fs::save_config;
    use voxid::ui_state::{CenterPaneMode, ChannelId};

    for (label, frozen, mode) in [
        ("frozen", true, CenterPaneMode::Waveform2D),
        ("node-editor", false, CenterPaneMode::NodeEditor),
    ] {
        let dir = adr0222_temp_dir(label);
        let cfg_path = dir.join("config.toml");
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
        save_config(&cfg_path, &cfg).unwrap();
        let app = cx.new(|cx| {
            super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.join("run"))
        });
        app.update(cx, |this, _cx| {
            this.detach_bridge_for_test();
            this.state.center_pane_mode = mode;
            this.set_now_ms_override_for_test(Some(0));
            let _ = this.tick_ui_outcome();
            this.state.set_frozen(frozen);
            assert!(this.push_waveform_bucket_for_test(adr0222_bucket(ChannelId(0), 1)));
            let outcome = this.tick_ui_outcome();
            assert!(
                !outcome.waveform_dirty,
                "{label}: waveform_dirty must be false"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn adr0222_i7_a3_refresh_rate_config_roundtrip() {
    use voxid::config::{UiLayoutConfig, VoxidConfig, WaveformRefreshRate};

    assert_eq!(WaveformRefreshRate::default(), WaveformRefreshRate::Fps30);
    assert_eq!(
        UiLayoutConfig::default().waveform_refresh_rate,
        WaveformRefreshRate::Fps30
    );

    let parse = |body: &str| -> WaveformRefreshRate {
        let toml_src = format!("[ui_layout]\nsplit_ratio = 0.5\n{body}\n");
        let doc: toml::Table = toml::from_str(&toml_src).expect("TOML must parse");
        let layout: UiLayoutConfig = doc["ui_layout"]
            .clone()
            .try_into()
            .expect("ui_layout must deserialize");
        layout.waveform_refresh_rate
    };
    assert_eq!(parse(""), WaveformRefreshRate::Fps30);
    assert_eq!(
        parse("waveform_refresh_rate = \"fps15\""),
        WaveformRefreshRate::Fps15
    );
    assert_eq!(
        parse("waveform_refresh_rate = \"fps10\""),
        WaveformRefreshRate::Fps10
    );
    assert_eq!(
        parse("waveform_refresh_rate = \"fps60\""),
        WaveformRefreshRate::Fps30
    );
    assert_eq!(
        parse("waveform_refresh_rate = 15"),
        WaveformRefreshRate::Fps30
    );

    for rate in [
        WaveformRefreshRate::Fps30,
        WaveformRefreshRate::Fps15,
        WaveformRefreshRate::Fps10,
    ] {
        let mut cfg = VoxidConfig::default();
        cfg.ui_layout.waveform_refresh_rate = rate;
        let text = toml::to_string(&cfg).expect("config must serialize");
        let back: VoxidConfig = toml::from_str(&text).expect("config must parse");
        assert_eq!(back.ui_layout.waveform_refresh_rate, rate);
        assert_eq!(back.ui_layout.clamped().waveform_refresh_rate, rate);
    }
}

#[gpui::test]
fn adr0222_a3_settings_refresh_rate_row(cx: &mut gpui::TestAppContext) {
    use gpui::{Modifiers, VisualTestContext, px, size};
    use voxid::config::{InputDevice, VoxidConfig, WaveformRefreshRate};
    use voxid::fs::{load_config, save_config};

    let dir = adr0222_temp_dir("a3-settings");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        super::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            rt_dir.clone(),
        )
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, cx| {
            assert_eq!(
                app.layout().waveform_refresh_rate(),
                WaveformRefreshRate::Fps30
            );
            app.set_settings_tab(super::SettingsTab::Appearance);
            app.open_settings_panel();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    for id in [
        "waveform-refresh-fps30",
        "waveform-refresh-fps15",
        "waveform-refresh-fps10",
    ] {
        assert!(
            vcx.debug_bounds(id).is_some(),
            "missing `{id}` in Settings -> Appearance tab"
        );
    }

    let fps15 = vcx.debug_bounds("waveform-refresh-fps15").unwrap().center();
    vcx.simulate_click(fps15, Modifiers::default());
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(
                app.layout().waveform_refresh_rate(),
                WaveformRefreshRate::Fps15
            );
            let bridge = app.bridge_mut().expect("bridge must exist");
            assert_eq!(
                bridge.config().ui_layout.waveform_refresh_rate,
                WaveformRefreshRate::Fps15
            );
            bridge.shutdown().unwrap();
        })
        .unwrap();
    let saved = load_config(&cfg_path)
        .expect("config must load")
        .expect("config must exist");
    assert_eq!(
        saved.ui_layout.waveform_refresh_rate,
        WaveformRefreshRate::Fps15
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// root ADR 0237: waveform row of the running recording
// ---------------------------------------------------------------------------

#[gpui::test]
fn root_adr0237_a3_recording_tick_skips_other_regions(cx: &mut gpui::TestAppContext) {
    use gpui::{VisualTestContext, px, size};
    use voxid::config::VoxidConfig;
    use voxid::fs::save_config;
    use voxid::telemetry::RECORDING_CHANNEL_ID;
    use voxid::ui_state::CenterPaneMode;

    for mode in [CenterPaneMode::Split, CenterPaneMode::Waveform2D] {
        let dir = adr0222_temp_dir("adr0237-a3");
        let cfg_path = dir.join("config.toml");
        let mut cfg = VoxidConfig::default();
        cfg.ui_layout.center_pane_mode = mode;
        save_config(&cfg_path, &cfg).unwrap();
        let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
            super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.join("run"))
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        window
            .update(&mut vcx, |app, _window, cx| {
                app.detach_bridge_for_test();
                app.set_now_ms_override_for_test(Some(0));
                app.state.audio_status.recording_active = true;
                // Settle the start of the recording and the first ticks.
                let _ = app.tick_ui_outcome();
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        // Settle layout fed back from bounds trackers with one more full redraw.
        window
            .update(&mut vcx, |_app, _window, cx| cx.notify())
            .unwrap();
        vcx.run_until_parked();

        window
            .update(&mut vcx, |app, _window, cx| {
                adr0222_reset_counts(app, cx);
                assert!(app.push_waveform_bucket_for_test(adr0222_bucket(RECORDING_CHANNEL_ID, 1)));
                let outcome = app.tick_ui_outcome();
                assert_eq!(
                    outcome,
                    super::UiTickOutcome {
                        app_dirty: false,
                        waveform_dirty: true,
                    },
                    "{mode:?}"
                );
                app.apply_tick_outcome(outcome, cx);
            })
            .unwrap();
        vcx.run_until_parked();

        window
            .update(&mut vcx, |app, _window, cx| {
                assert_eq!(
                    adr0222_region_render_counts(app, cx),
                    [0, 0, 0, 0, 1],
                    "{mode:?}"
                );
                assert_eq!(app.waveform_track_build_count_for_test.get(), 1, "{mode:?}");
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ---------------------------------------------------------------------------
// root ADR 0240: pane sizes, zooms, and visibility convert to and from `UiLayoutConfig`
// ---------------------------------------------------------------------------

fn adr0240_layouts() -> Vec<voxid::config::UiLayoutConfig> {
    use voxid::config::{UiLayoutConfig, WaveformRefreshRate};
    use voxid::ui_state::{CenterPaneMode, SidebarTab, Timebase, WaveformScope};

    let extreme = |v: f32| {
        let layout = UiLayoutConfig {
            split_ratio: v,
            eq_panel_height_px: v,
            deck_height_px: v,
            inspector_height_px: v,
            center_pane_mode: CenterPaneMode::Split,
            sidebar_tab: SidebarTab::Assets,
            show_eq_panel: false,
            show_bottom_deck: false,
            se_panel_collapsed: true,
            se_selected_queue_id: Some("se-1".to_string()),
            waveform_scope: WaveformScope::SelectedOnly,
            timebase: Timebase::Sec10,
            graph_zoom: v,
            graph_pan_x: v,
            graph_pan_y: -v,
            waveform_zoom: v,
            waveform_time_zoom: v,
            ui_text_scale: v,
            waveform_refresh_rate: WaveformRefreshRate::Fps10,
            ..UiLayoutConfig::default()
        };
        UiLayoutConfig {
            right_pane_collapsed: false,
            ..layout
        }
        .clamped()
    };
    vec![UiLayoutConfig::default(), extreme(-1e9), extreme(1e9)]
}

fn adr0240_app(cx: &mut gpui::TestAppContext, label: &str) -> gpui::Entity<super::VoxidApp> {
    use gpui::AppContext as _;

    let dir = adr0222_temp_dir(label);
    let cfg_path = dir.join("config.toml");
    voxid::fs::save_config(&cfg_path, &voxid::config::VoxidConfig::default()).unwrap();
    cx.new(|cx| {
        super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.join("run"))
    })
}

fn adr0240_se_queues() -> Vec<voxid::config::SeQueueConfig> {
    vec![voxid::config::SeQueueConfig {
        id: "se-1".to_string(),
        name: "SE 1".to_string(),
        max_queue_len: 8,
    }]
}

#[gpui::test]
fn adr0240_i3_applied_layout_is_saved_unchanged(cx: &mut gpui::TestAppContext) {
    let app = adr0240_app(cx, "i3");
    app.update(cx, |app, _| {
        for layout in adr0240_layouts() {
            app.apply_ui_layout_config(&layout, &adr0240_se_queues());
            app.persist_ui_layout();
            assert_eq!(app.bridge().unwrap().config().ui_layout, layout);

            app.apply_ui_layout_config(&layout, &[]);
            app.persist_ui_layout();
            let expected = voxid::config::UiLayoutConfig {
                se_selected_queue_id: None,
                ..layout
            };
            assert_eq!(app.bridge().unwrap().config().ui_layout, expected);
        }
    });
}

#[gpui::test]
fn adr0240_i4_applying_a_layout_keeps_the_height_drag(cx: &mut gpui::TestAppContext) {
    use super::PaneHeightDragTarget;

    let app = adr0240_app(cx, "i4");
    app.update(cx, |app, _| {
        for layout in adr0240_layouts() {
            app.begin_pane_height_drag(PaneHeightDragTarget::BottomDeckHeight, 500.0);
            let start = app.layout().deck_height_px();
            app.apply_ui_layout_config(&layout, &[]);
            assert!(app.update_pane_height_drag(490.0));
            assert_eq!(
                app.layout().deck_height_px(),
                super::clamp_deck_height(start + 10.0)
            );
            assert!(app.finish_pane_height_drag());
            assert!(!app.finish_pane_height_drag() && !app.update_pane_height_drag(0.0));
        }
    });
}

#[gpui::test]
fn adr0240_applying_a_hidden_deck_releases_its_search_input(cx: &mut gpui::TestAppContext) {
    let app = adr0240_app(cx, "deck");
    app.update(cx, |app, _| {
        let mut layout = voxid::config::UiLayoutConfig::default();
        app.apply_ui_layout_config(&layout, &[]);
        for (shown, focused) in [(true, true), (false, false), (true, true)] {
            if !app.deck().is_se_search_focused() {
                app.deck_mut_for_test().toggle_se_search();
            }
            layout.show_bottom_deck = shown;
            app.apply_ui_layout_config(&layout, &[]);
            assert_eq!(app.deck().is_se_search_focused(), focused);
        }
    });
}

// ---------------------------------------------------------------------------
// root ADR 0240: behavior that moving the waveform and EQ state must keep
// ---------------------------------------------------------------------------

fn adr0240_detached_app(
    cx: &mut gpui::TestAppContext,
    dir: &std::path::Path,
) -> gpui::Entity<super::VoxidApp> {
    use gpui::AppContext;
    use voxid::config::{InputDevice, VoxidConfig};

    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("mic-2", "Mic 2"));
    voxid::fs::save_config(&cfg_path, &cfg).unwrap();
    let app = cx
        .new(|cx| super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |app, _| {
        app.detach_bridge_for_test();
        app.set_now_ms_override_for_test(Some(0));
        let _ = app.tick_ui_outcome();
        app.state.histories.clear();
    });
    app
}

#[gpui::test]
fn adr0240_browser_demo_draws_simulated_waveforms(cx: &mut gpui::TestAppContext) {
    use voxid::ui_state::ChannelId;

    let dir = adr0222_temp_dir("adr0240-demo");
    let app = adr0240_detached_app(cx, &dir);
    app.update(cx, |app, _| {
        assert!(!app.tick_waveform(), "only the browser demo simulates");
        app.trial_banner.target = super::RuntimeTarget::BrowserDemo;
        app.state.channels[1].enabled = false;
        let disabled = app.state.channels[1].id;
        let seqs = |app: &super::VoxidApp, id: ChannelId| -> Vec<u64> {
            app.state
                .histories
                .get(&id)
                .map(|history| history.buckets.iter().map(|b| b.seq).collect())
                .unwrap_or_default()
        };
        assert!(app.tick_waveform() && app.tick_waveform());
        assert_eq!(seqs(app, ChannelId(0)), [1, 2]);
        assert_eq!(seqs(app, disabled), [0_u64; 0]);
        let bucket = *app.state.histories[&ChannelId(0)].buckets.front().unwrap();
        let amp = (0.12_f32.sin() * 0.5 + 0.5) * 0.55 + 0.05;
        assert!((bucket.peak_l_linear - amp).abs() < 1e-6);
        assert!((bucket.rms_l_linear - amp * 0.65).abs() < 1e-6);

        app.state.set_frozen(true);
        assert!(!app.tick_waveform());
        app.state.set_frozen(false);
        assert!(app.tick_waveform());
        assert_eq!(seqs(app, ChannelId(0)), [1, 2, 4], "time goes on");

        // A received bucket takes the place of the simulation.
        assert!(app.push_waveform_bucket_for_test(adr0222_bucket(ChannelId(0), 100)));
        assert!(app.tick_waveform());
        assert_eq!(seqs(app, ChannelId(0)), [1, 2, 4, 100]);
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_ticks_are_thinned_to_the_refresh_rate(cx: &mut gpui::TestAppContext) {
    use voxid::config::WaveformRefreshRate;
    use voxid::ui_state::ChannelId;

    let dir = adr0222_temp_dir("adr0240-rate");
    let app = adr0240_detached_app(cx, &dir);
    app.update(cx, |app, _| {
        for (rate, expected) in [
            (WaveformRefreshRate::Fps30, [true, true, true, true]),
            (WaveformRefreshRate::Fps15, [true, false, true, false]),
            (WaveformRefreshRate::Fps10, [true, false, false, true]),
        ] {
            app.set_waveform_refresh_rate(rate);
            for _ in 0..4 {
                let _ = app.tick_ui_outcome();
            }
            let drawn = [0, 1, 2, 3].map(|seq| {
                assert!(app.push_waveform_bucket_for_test(adr0222_bucket(ChannelId(0), seq)));
                let outcome = app.tick_ui_outcome();
                assert!(!outcome.app_dirty);
                outcome.waveform_dirty
            });
            assert_eq!(drawn, expected, "{rate:?}");
        }
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_eq_band_selection_follows_added_and_removed_bands(cx: &mut gpui::TestAppContext) {
    let dir = adr0222_temp_dir("adr0240-eq-band");
    let app = adr0240_detached_app(cx, &dir);
    app.update(cx, |app, _| {
        assert_eq!(app.eq.selected_band(), 0);
        assert!(app.add_active_eq_band());
        assert_eq!(app.eq.selected_band(), 0, "the first use fills four bands");
        assert_eq!(app.active_eq_config().bands.len(), 4);
        assert!(app.add_active_eq_band());
        assert_eq!(app.eq.selected_band(), 4);
        assert!(app.remove_active_eq_band(0));
        assert_eq!(app.eq.selected_band(), 3);
        assert!(!app.remove_active_eq_band(4));
        app.eq.select_band(1);
        assert!(app.remove_active_eq_band(3));
        assert_eq!(app.eq.selected_band(), 1);
        while app.remove_active_eq_band(0) {}
        assert_eq!(app.eq.selected_band(), 0);
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_eq_frequency_input_takes_digits(cx: &mut gpui::TestAppContext) {
    use gpui::{KeyDownEvent, Keystroke, VisualTestContext, px, size};

    let dir = adr0222_temp_dir("adr0240-eq-freq");
    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    let window = cx.open_window(size(px(1360.0), px(860.0)), |_, cx| {
        super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |app, window, cx| {
            let press =
                |app: &mut super::VoxidApp, key: &'static str, cx: &mut gpui::Context<_>| {
                    let mut keystroke = Keystroke::parse(key).unwrap();
                    if key.len() == 1 {
                        keystroke.key_char = Some(key.to_string());
                    }
                    let event = KeyDownEvent {
                        keystroke,
                        is_held: false,
                        prefer_character_input: false,
                    };
                    app.handle_eq_freq_input_key_down(&event, cx);
                };
            let text = |app: &super::VoxidApp| {
                app.eq
                    .freq_input()
                    .map(|(band, text, _)| (band, text.to_string()))
            };
            app.add_active_eq_band();
            press(app, "1", cx);
            assert_eq!(text(app), None);
            app.begin_eq_freq_input(2, 1234.6, window, cx);
            assert_eq!(text(app), Some((2, "1235".to_string())));
            assert_eq!(
                app.active_text_focus(),
                Some(super::TextFocusTarget::EqFreqInput)
            );
            for key in ["backspace", "backspace", "x", ".", "5", "cmd-5"] {
                press(app, key, cx);
            }
            assert_eq!(text(app), Some((2, "12.5".to_string())));
            press(app, "backspace", cx);
            press(app, "backspace", cx);
            press(app, "0", cx);
            press(app, "enter", cx);
            assert_eq!(text(app), None);
            assert_eq!(app.active_eq_config().bands[2].freq_hz, 120.0);

            app.begin_eq_freq_input(2, 120.0, window, cx);
            press(app, "9", cx);
            press(app, "escape", cx);
            assert_eq!(text(app), None);
            assert_eq!(app.active_eq_config().bands[2].freq_hz, 120.0);
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_eq_curve_drag_moves_the_nearest_band(cx: &mut gpui::TestAppContext) {
    use gpui::{
        Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, VisualTestContext,
        point, px, size,
    };

    let dir = adr0222_temp_dir("adr0240-eq-drag");
    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    let window = cx.open_window(size(px(1360.0), px(860.0)), |_, cx| {
        let mut app =
            super::VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir);
        app.layout_mut_for_test()
            .edit_for_test(|c| c.show_eq_panel = true);
        app.add_active_eq_band();
        app
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let start = window
        .read_with(&vcx, |app, _| {
            let bounds = app
                .eq
                .curve_bounds()
                .borrow()
                .expect("the curve was painted");
            let (x, y) = super::eq_band_handle_norm_pos(app.active_eq_config().bands[2]);
            point(
                bounds.origin.x + bounds.size.width * x,
                bounds.origin.y + bounds.size.height * y,
            )
        })
        .unwrap();
    let state = |vcx: &VisualTestContext| {
        window
            .read_with(vcx, |app, _| {
                let freq = app.active_eq_config().bands[2].freq_hz;
                (app.eq.selected_band(), app.eq.dragging_band(), freq)
            })
            .unwrap()
    };
    let press = |vcx: &mut VisualTestContext| {
        vcx.simulate_event(MouseDownEvent {
            position: start,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });
        vcx.run_until_parked();
    };
    let drag = |vcx: &mut VisualTestContext, dx: f32, pressed_button| {
        vcx.simulate_event(MouseMoveEvent {
            position: point(start.x + px(dx), start.y),
            modifiers: Modifiers::none(),
            pressed_button,
        });
        vcx.run_until_parked();
    };

    drag(&mut vcx, 10.0, Some(MouseButton::Left));
    let (_, dragging, initial) = state(&vcx);
    assert_eq!(dragging, None);

    press(&mut vcx);
    let (selected, dragging, _) = state(&vcx);
    assert_eq!((selected, dragging), (2, Some(2)));
    drag(&mut vcx, 20.0, Some(MouseButton::Left));
    let (_, dragging, moved) = state(&vcx);
    assert_eq!(dragging, Some(2));
    assert!(moved > initial, "{moved} > {initial}");
    vcx.simulate_event(MouseUpEvent {
        position: start,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    vcx.run_until_parked();
    assert_eq!(state(&vcx), (2, None, moved));
    drag(&mut vcx, 40.0, Some(MouseButton::Left));
    assert_eq!(state(&vcx), (2, None, moved));

    // The button was released outside of the window.
    press(&mut vcx);
    let (_, _, pressed) = state(&vcx);
    drag(&mut vcx, 40.0, None);
    let (_, dragging, after) = state(&vcx);
    assert_eq!((dragging, after), (None, pressed));
    let _ = std::fs::remove_dir_all(&dir);
}

mod adr0246 {
    use super::super::*;

    fn adr0246_app(
        cx: &mut gpui::TestAppContext,
        label: &str,
    ) -> (std::path::PathBuf, gpui::Entity<VoxidApp>) {
        use gpui::AppContext as _;
        let dir = std::env::temp_dir().join(format!("vxg-0246-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");
        let config = super::adr0119_sample_config(256);
        voxid::fs::save_config(&cfg_path, &config).unwrap();
        let app = cx.new(|cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone())
        });
        (dir, app)
    }

    #[gpui::test]
    fn adr0246_i2_a1_settings_open_after_failed_quit(cx: &mut gpui::TestAppContext) {
        let (dir, app) = adr0246_app(cx, "failed-quit");
        app.update(cx, |app, _| {
            let outcome = app.request_quit_with_predicates(
                QuitRequestSource::CmdQ,
                &[|_| Some(QuitGuardReason::RecordingActive { elapsed_ms: 1 })],
            );
            assert!(matches!(outcome, QuitRequestOutcome::ShowConfirmation(_)));
            app.open_settings_panel();
            assert_eq!(
                app.active_overlay_kind(),
                OverlayKind::QuitConfirmation,
                "a confirmation blocks the settings"
            );

            // Nothing is recording, so stopping the recording fails and the quit is given up.
            let outcome = app.resolve_quit_confirmation(QuitConfirmationChoice::StopActiveAndQuit);
            assert_eq!(outcome, QuitRequestOutcome::Ignored);
            assert!(app.last_error.is_some());
            assert_eq!(app.active_overlay_kind(), OverlayKind::None);

            app.open_settings_panel();
            assert_eq!(app.active_overlay_kind(), OverlayKind::Settings);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn adr0246_i6_settings_backed_consent_returns_to_settings(cx: &mut gpui::TestAppContext) {
        let (dir, app) = adr0246_app(cx, "consent");
        app.update(cx, |app, _| {
            let settings = |app: &VoxidApp| match app.active_overlay() {
                OverlayState::Settings => Some(app.forms.settings_tab()),
                _ => None,
            };
            app.open_settings_panel();

            app.set_settings_tab(SettingsTab::Driver);
            app.request_uninstall_driver_consent();
            assert_eq!(app.active_overlay_kind(), OverlayKind::Consent);
            app.cancel_consent_prompt();
            assert_eq!(settings(app), Some(SettingsTab::Driver));

            // Confirming this one only shows a notice.
            app.set_settings_tab(SettingsTab::Advanced);
            app.request_uninstall_application_consent();
            assert_eq!(app.active_overlay_kind(), OverlayKind::Consent);
            app.confirm_consent_prompt();
            assert_eq!(settings(app), Some(SettingsTab::Advanced));

            // Closing the settings under the consent leaves nothing to return to.
            app.request_uninstall_application_consent();
            app.toggle_settings_panel();
            assert_eq!(app.active_overlay_kind(), OverlayKind::Consent);
            app.cancel_consent_prompt();
            assert_eq!(app.active_overlay_kind(), OverlayKind::None);

            // The consents that do not come from the settings close them.
            let channel = app.state.channels[0].id;
            for settings_open in [false, true] {
                if settings_open {
                    app.open_settings_panel();
                }
                app.request_delete_channel_consent(channel);
                assert_eq!(app.active_overlay_kind(), OverlayKind::Consent);
                app.cancel_consent_prompt();
                assert_eq!(app.active_overlay_kind(), OverlayKind::None);
            }
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn adr0246_drafts_stay_and_errors_go_however_an_overlay_closes(cx: &mut gpui::TestAppContext) {
        let (dir, app) = adr0246_app(cx, "cleanup");
        app.update(cx, |app, _| {
            let closers: [fn(&mut VoxidApp); 3] = [
                |app| {
                    app.handle_escape_key();
                },
                VoxidApp::open_degraded_diagnosis_modal,
                |app| {
                    app.request_quit_with_predicates(
                        QuitRequestSource::CmdQ,
                        &[|_| Some(QuitGuardReason::RecordingActive { elapsed_ms: 1 })],
                    );
                },
            ];
            app.chain_export.name = "Mine".to_string();
            app.chain_import.raw_input = "draft".to_string();
            for (index, close) in closers.into_iter().enumerate() {
                let close_after = |app: &mut VoxidApp| {
                    close(app);
                    app.cancel_quit_confirmation();
                    app.close_degraded_diagnosis_modal();
                    assert_eq!(app.active_overlay_kind(), OverlayKind::None, "{index}");
                };

                app.open_chain_export_modal();
                app.chain_export.error = Some("export".to_string());
                close_after(app);
                assert_eq!(app.chain_export.error, None, "{index}");
                assert_eq!(app.chain_export.name, "Mine");

                app.open_chain_import_modal();
                app.chain_import.error = Some("import".to_string());
                close_after(app);
                assert_eq!(app.chain_import.error, None, "{index}");
                assert_eq!(app.chain_import.raw_input, "draft");

                app.open_config_profile_manage_modal();
                app.profile_form.fail("profile");
                close_after(app);
                assert_eq!(app.profile_form.error(), None, "{index}");
            }

            // Editing in the settings ends with them, and not while they are behind a consent.
            app.open_settings_panel();
            app.set_settings_tab(SettingsTab::Obs);
            app.forms.start_editing(AssetTextField::ObsUrl);
            app.request_uninstall_application_consent();
            assert_eq!(app.forms.editing(), Some(AssetTextField::ObsUrl));
            app.cancel_consent_prompt();
            assert_eq!(app.forms.editing(), Some(AssetTextField::ObsUrl));
            app.request_uninstall_application_consent();
            app.open_degraded_diagnosis_modal();
            assert_eq!(app.forms.editing(), None);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn adr0246_preview_stops_however_the_foley_editor_closes(cx: &mut gpui::TestAppContext) {
        let (dir, app) = adr0246_app(cx, "foley");
        app.update(cx, |app, _| {
            let closers: [fn(&mut VoxidApp); 4] = [
                VoxidApp::close_foley_editor_force,
                VoxidApp::open_settings_panel,
                |app| {
                    app.request_quit_with_predicates(
                        QuitRequestSource::CmdQ,
                        &[|_| Some(QuitGuardReason::RecordingActive { elapsed_ms: 1 })],
                    );
                },
                |app| {
                    app.handle_escape_key();
                },
            ];
            for (index, close) in closers.into_iter().enumerate() {
                app.cancel_quit_confirmation();
                app.close_settings_panel();
                let session = WaveformEditorSession::from_clip(
                    "sample.wav".into(),
                    "sample.wav".to_string(),
                    voxid::file_source::DecodedAudioClip {
                        sample_rate_hz: 48_000,
                        frames: std::sync::Arc::from(vec![[0.1_f32, 0.1_f32]; 16]),
                    },
                );
                app.prepare_overlay_transition(OverlayState::FoleyEditor(Box::new(session)));
                app.assets.start_preview("asset-1".to_string());
                close(app);
                assert!(app.ui.foley_editor().is_none(), "closer {index}");
                assert_eq!(app.assets.stop_preview(), None, "closer {index}");
            }
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
