//! Integration tests for WCAG 2.2 target size, contrast ratio, and SE header layout (ADR 0056).

mod deck_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext as _;
use voxid::config::{
    InputDevice, InputSourceKind, OutputDevice, SeButtonConfig, SeQueueConfig, VoxidConfig,
};
use voxid::fs::save_config;
use voxid_gui::app::{VoxidApp, plan_se_header_layout};
use voxid_gui::ui::accessibility::{
    InteractiveButtonKind, button_target_spec, wcag_contrast_ratio,
};
use voxid_gui::ui::tokens::{
    BG_CARD, BG_PANEL, BG_WINDOW, PRIMARY_ACTION_MIN_HEIGHT_PX, SE_SEARCH_BOX_MIN_WIDTH_PX,
    TEXT_MUTED, WCAG_AA_MIN_CONTRAST_RATIO, WCAG_TARGET_MIN_PX,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0056-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn config_with_se_queues(queue_count: usize, se_button_count: usize) -> VoxidConfig {
    let se_queues = (0..queue_count)
        .map(|i| SeQueueConfig {
            id: format!("q-{i}"),
            name: format!("Queue {i}"),
            max_queue_len: 16,
        })
        .collect();
    let inputs = (0..queue_count)
        .map(|i| {
            let mut input = InputDevice::new(format!("q-{i}"), format!("SE Queue {i}"));
            input.source_kind = InputSourceKind::SeQueue;
            input
        })
        .collect();
    let se_buttons = if queue_count > 0 {
        (0..se_button_count)
            .map(|i| SeButtonConfig {
                id: format!("se-{i:03}"),
                label: format!("SFX {i:03}"),
                queue_id: format!("q-{}", i % queue_count),
                asset_path: format!("sfx_{i:03}.wav"),
                shortcut: None,
            })
            .collect()
    } else {
        Vec::new()
    };

    VoxidConfig {
        outputs: vec![OutputDevice::new("main", "Main")],
        se_queues,
        inputs,
        se_buttons,
        ..Default::default()
    }
}

#[test]
fn adr0056_i1_all_interactive_buttons_meet_wcag_target_size_and_contrast() {
    let all_kinds = [
        InteractiveButtonKind::SmallToggle,
        InteractiveButtonKind::SmallIconToggle,
        InteractiveButtonKind::PillButton,
        InteractiveButtonKind::SePadButton,
        InteractiveButtonKind::NodeCardToggle,
    ];

    for kind in all_kinds {
        let spec = button_target_spec(kind);
        assert!(
            spec.min_width_px >= WCAG_TARGET_MIN_PX,
            "{kind:?} min_width_px ({}) must be >= {WCAG_TARGET_MIN_PX}",
            spec.min_width_px
        );
        assert!(
            spec.min_height_px >= WCAG_TARGET_MIN_PX,
            "{kind:?} min_height_px ({}) must be >= {WCAG_TARGET_MIN_PX}",
            spec.min_height_px
        );
    }

    // Single icon button (`small_icon_toggle`, 10x10 icon) enforces >= 24x24 and flex_shrink_0.
    let icon_spec = button_target_spec(InteractiveButtonKind::SmallIconToggle);
    assert!(icon_spec.min_width_px >= 24.0);
    assert!(icon_spec.min_height_px >= 24.0);
    assert!(icon_spec.flex_shrink_zero);

    // Primary action button (`pill_button`) enforces >= 28.0 px height.
    let pill_spec = button_target_spec(InteractiveButtonKind::PillButton);
    assert!(pill_spec.min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
    assert!(pill_spec.min_height_px >= 28.0);

    // TEXT_MUTED must achieve >= 4.5:1 against BG_WINDOW, BG_PANEL, and BG_CARD.
    for (bg_name, bg_hex) in [
        ("BG_WINDOW", BG_WINDOW),
        ("BG_PANEL", BG_PANEL),
        ("BG_CARD", BG_CARD),
    ] {
        let ratio = wcag_contrast_ratio(TEXT_MUTED, bg_hex);
        assert!(
            ratio >= WCAG_AA_MIN_CONTRAST_RATIO,
            "TEXT_MUTED contrast against {bg_name} was {ratio:.2}:1 (< 4.5:1)"
        );
    }
}

#[test]
fn adr0056_i2_se_header_two_region_layout_preserves_search_box_width() {
    // 1 queue at standard width (1280 px): in 3-column bottom deck (ADR 0213), se-queues-card is
    // ~566 px wide, so compact toolbar wraps into 2 rows to protect search box >= 160 px.
    let standard = plan_se_header_layout(1280.0, 1, true);
    assert!(standard.left_region_wraps);
    assert!(standard.right_region_flex_shrink_zero);
    assert!(standard.se_search_box_flex_shrink_zero);
    assert!(standard.se_search_box_min_width_px >= SE_SEARCH_BOX_MIN_WIDTH_PX);
    assert!(standard.se_search_box_min_width_px >= 160.0);
    assert!(standard.search_box_rendered_width_px >= 160.0);
    assert!(standard.splits_into_two_rows);

    let standard_non_compact = plan_se_header_layout(1280.0, 1, false);
    assert!(!standard_non_compact.splits_into_two_rows);

    // Narrow viewport (< 800 px): wraps into 2 rows while keeping search box >= 160 px.
    let narrow = plan_se_header_layout(760.0, 1, true);
    assert!(narrow.left_region_wraps);
    assert!(narrow.right_region_flex_shrink_zero);
    assert!(narrow.se_search_box_flex_shrink_zero);
    assert!(narrow.splits_into_two_rows);
    assert!(narrow.search_box_rendered_width_px >= 160.0);

    // Many queues (>= 8) at 1280 px: wraps left queue filter / splits row without crushing search box.
    let many_queues = plan_se_header_layout(1280.0, 8, true);
    assert!(many_queues.left_region_wraps);
    assert!(many_queues.right_region_flex_shrink_zero);
    assert!(many_queues.se_search_box_flex_shrink_zero);
    assert!(many_queues.splits_into_two_rows);
    assert!(many_queues.search_box_rendered_width_px >= 160.0);
}

#[gpui::test]
fn adr0056_i1_i2_empty_and_many_queue_app_state_with_se_filter(cx: &mut gpui::TestAppContext) {
    // Case: Empty (0 SE buttons, 0 queues)
    let empty_dir = temp_dir("empty");
    let empty_cfg = empty_dir.join("config.toml");
    let empty_rt = empty_dir.join("run");
    deck_support::save_files(&empty_cfg, &config_with_se_queues(0, 0));

    let empty_app =
        cx.new(|ctx| VoxidApp::new_with_config_and_runtime_dir_for_test(ctx, empty_cfg, empty_rt));
    empty_app.update(cx, |this, _| {
        assert!(this.se_queue_statuses().is_empty());
        assert!(!this.is_se_compact_mode());
        let plan = plan_se_header_layout(1280.0, 0, false);
        assert!(plan.se_search_box_min_width_px >= 160.0);
    });

    // Case: Many queues (8 queues) + compact SE mode (40 buttons)
    let many_dir = temp_dir("many-queues");
    let many_cfg = many_dir.join("config.toml");
    let many_rt = many_dir.join("run");
    deck_support::save_files(&many_cfg, &config_with_se_queues(8, 40));

    let many_app =
        cx.new(|ctx| VoxidApp::new_with_config_and_runtime_dir_for_test(ctx, many_cfg, many_rt));
    many_app.update(cx, |this, _| {
        let statuses = this.se_queue_statuses();
        assert_eq!(statuses.len(), 8);
        assert!(this.is_se_compact_mode());

        let plan_narrow = plan_se_header_layout(720.0, statuses.len(), this.is_se_compact_mode());
        assert!(plan_narrow.splits_into_two_rows);
        assert!(plan_narrow.search_box_rendered_width_px >= 160.0);

        this.deck_mut_for_test().type_se_search_text("SFX 00");
        let (filtered, _, _) = this.visible_se_buttons();
        assert!(!filtered.is_empty());
        assert!(filtered.len() < 40);
    });
}
