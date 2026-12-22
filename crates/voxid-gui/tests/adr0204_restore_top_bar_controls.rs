//! Integration tests for root ADR 0204: remove `top-bar-more` and restore top-bar controls
//! directly into `left_controls` and the borderless `recording-transport` container.

#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, VisualTestContext, px, size};
use voxid::config::{
    AudioGraphConfig, ChannelGroup, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    GroupKind, InputDevice, NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::web_trial::RuntimeTarget;
use voxid_gui::app::{SettingsTab, VoxidApp};
use voxid_gui::cpu_usage::format_compact_audio_status_label;
use voxid_gui::ui::ia::{REGION_DENSITY_BUDGETS, UiRegionId, region_density_budget};
use voxid_gui::ui::tokens::WCAG_TARGET_MIN_PX;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0204-{label}-{}-{}",
        std::process::id(),
        n
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    x: f32,
    y: f32,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

fn edge_cfg(from_node: &str, from_port: &str, to_node: &str, to_port: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from_node.to_string(),
            port: from_port.to_string(),
        },
        to: GraphPortRef {
            node_id: to_node.to_string(),
            port: to_port.to_string(),
        },
        enabled: true,
    }
}

fn base_config() -> VoxidConfig {
    VoxidConfig {
        inputs: vec![InputDevice::new("in-1", "Mic 1")],
        outputs: vec![OutputDevice::new("out-1", "Main Out")],
        graph: Some(AudioGraphConfig {
            nodes: vec![
                node_cfg("in-1", GraphNodeKind::Input, Some("in-1"), 40.0, 60.0),
                node_cfg("gain-1", GraphNodeKind::GainPan, None, 280.0, 60.0),
                node_cfg("out-1", GraphNodeKind::Output, Some("out-1"), 520.0, 60.0),
            ],
            edges: vec![
                edge_cfg("in-1", "out", "gain-1", "in"),
                edge_cfg("gain-1", "out", "out-1", "in"),
            ],
            node_groups: Vec::new(),
        }),
        ..VoxidConfig::default()
    }
    .normalized()
}

fn conflicted_config() -> VoxidConfig {
    let mut cg_out = ChannelGroup::new("out-grp-1", "Out Group 1", GroupKind::Output);
    cg_out.member_ids = vec!["out-1".to_string(), "out-2".to_string()];
    cg_out.enabled = false;

    let mut cg_mic = ChannelGroup::new("grp-1", "Mic", GroupKind::Dca);
    cg_mic.member_ids = vec!["in-1".to_string()];
    cg_mic.enabled = true;

    VoxidConfig {
        inputs: vec![
            InputDevice::new("in-1", "Mic 1"),
            InputDevice::new("in-2", "Mic 2"),
        ],
        outputs: vec![
            OutputDevice::new("out-1", "Virtual Out 1"),
            OutputDevice::new("out-2", "Virtual Out 2"),
        ],
        groups: vec![cg_out, cg_mic],
        graph: Some(AudioGraphConfig {
            nodes: vec![
                node_cfg("in-1", GraphNodeKind::Input, Some("in-1"), 40.0, 60.0),
                node_cfg("in-2", GraphNodeKind::Input, Some("in-2"), 40.0, 180.0),
                node_cfg("n-gain", GraphNodeKind::GainPan, None, 320.0, 120.0),
                node_cfg("out-1", GraphNodeKind::Output, Some("out-1"), 600.0, 60.0),
                node_cfg("out-2", GraphNodeKind::Output, Some("out-2"), 600.0, 180.0),
            ],
            edges: vec![
                edge_cfg("grp-3", "out", "grp-1", "in"),
                edge_cfg("grp-1", "out", "grp-4", "in"),
            ],
            node_groups: vec![
                NodeGroupConfig {
                    id: "grp-1".to_string(),
                    name: "Mic".to_string(),
                    node_ids: vec!["n-gain".to_string()],
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 300.0, y: 60.0 },
                },
                NodeGroupConfig {
                    id: "grp-3".to_string(),
                    name: "Group 4".to_string(),
                    node_ids: vec!["in-1".to_string()],
                    enabled: false,
                    bypass: false,
                    position: NodePosition { x: 20.0, y: 10.0 },
                },
                NodeGroupConfig {
                    id: "grp-4".to_string(),
                    name: "Group 4".to_string(),
                    node_ids: vec!["out-1".to_string(), "out-2".to_string()],
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 580.0, y: 10.0 },
                },
            ],
        }),
        ..VoxidConfig::default()
    }
    .normalized()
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

const LEFT_CONTROLS_ORDER: &[&str] = &[
    "snapshot-cycle",
    "profile-cycle",
    "config-profile-selector",
    "master-bypass",
    "os-output-mute-toggle",
    "howling-guard-mode",
    "settings-toggle",
    "toggle-right-pane",
];

/// All static interactive candidates in `TopBar` (excluding transient `loading-cancel-btn`).
const TOP_BAR_CANDIDATES: &[&str] = &[
    "snapshot-cycle",
    "profile-cycle",
    "config-profile-selector",
    "master-bypass",
    "os-output-mute-toggle",
    "howling-guard-mode",
    "howling-guard-reset",
    "settings-toggle",
    "toggle-right-pane",
    "recording-toggle",
    "demo-audio-toggle",
    "recording-target-link",
    "rec-edit-latest",
    "demo-source-toggle",
    "audio-status-label",
    "group-sync-conflict-badge",
];

fn visible_selectors(vcx: &mut VisualTestContext, ids: &[&'static str]) -> Vec<&'static str> {
    ids.iter()
        .copied()
        .filter(|id| vcx.debug_bounds(id).is_some())
        .collect()
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing selector `{selector}`"));
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
}

#[gpui::test]
async fn adr0204_i1_i2_a1_a2_top_bar_controls_restored_without_more_or_double_border(
    cx: &mut gpui::TestAppContext,
) {
    // Structural checks on top_bar.rs and app/mod.rs.
    let top_bar_rs = include_str!("../src/app/views/top_bar.rs");
    let app_mod_rs = include_str!("../src/app/mod.rs");
    assert!(
        !top_bar_rs.contains("top-bar-more"),
        "top_bar.rs must not reference top-bar-more"
    );
    assert!(
        !top_bar_rs.contains("render_top_bar_more_menu"),
        "top_bar.rs must remove render_top_bar_more_menu"
    );
    assert!(
        !app_mod_rs.contains("top-bar-more-menu"),
        "app/mod.rs must remove top-bar-more-menu dispatch"
    );
    assert!(
        top_bar_rs.contains("\"Edit Latest\""),
        "rec-edit-latest must use shortened label \"Edit Latest\""
    );
    assert!(
        !top_bar_rs.contains("\"Edit Latest Recording\""),
        "rec-edit-latest must not use \"Edit Latest Recording\""
    );

    let top_bar_fn = extract_fn_body(top_bar_rs, "pub(in crate::app) fn render_top_bar(");
    assert!(
        top_bar_fn.contains("justify_between"),
        "top-bar-controls must retain justify_between"
    );
    let rt_start = top_bar_fn
        .find("let recording_transport = div()")
        .expect("missing recording_transport definition");
    let rt_first_child = top_bar_fn[rt_start..]
        .find(".child(")
        .expect("missing recording_transport first .child(");
    let rt_container = &top_bar_fn[rt_start..rt_start + rt_first_child];
    for forbidden in [
        ".border_1()",
        ".border_color(rgb(BORDER_SUBTLE))",
        ".bg(rgb(BG_TRACK))",
        ".rounded_md()",
        ".px_2()",
        ".py(px(3.0))",
    ] {
        assert!(
            !rt_container.contains(forbidden),
            "recording-transport container must remain borderless and must not contain `{forbidden}`"
        );
    }

    // Ensure recording-target-link inside render_top_bar does not use w_full() and keeps WCAG target size & feedback.
    let link_pos = top_bar_fn
        .find("\"recording-target-link\"")
        .expect("render_top_bar must contain recording-target-link");
    let link_slice = &top_bar_fn[link_pos..(link_pos + 1200).min(top_bar_fn.len())];
    assert!(
        !link_slice.contains(".w_full()"),
        "inline recording-target-link must not use .w_full()"
    );
    assert!(
        link_slice.contains("Role::Link")
            && link_slice.contains("WCAG_TARGET_MIN_PX")
            && link_slice.contains("apply_interactive_feedback(")
            || top_bar_fn[link_pos.saturating_sub(200)..link_pos]
                .contains("apply_interactive_feedback("),
        "recording-target-link must keep Role::Link, WCAG_TARGET_MIN_PX, and apply_interactive_feedback"
    );

    // Runtime verification at desktop standard 1360x860.
    let dir = temp_dir("restored");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &base_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("top-bar-more").is_none());
    assert!(vcx.debug_bounds("top-bar-more-menu").is_none());

    // left_controls 8 items strictly ordered left-to-right.
    let mut prev_right: Option<f32> = None;
    for sel in LEFT_CONTROLS_ORDER {
        let b = vcx
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("expected `{sel}` to be always visible"));
        let left = f32::from(b.left());
        let right = f32::from(b.right());
        if let Some(prev) = prev_right {
            assert!(
                left >= prev - 1.0,
                "`{sel}` (left={left}) must appear to the right of previous control (right={prev})"
            );
        }
        prev_right = Some(right);
    }

    // recording-transport right-aligned with recording-toggle and recording-target-link.
    let controls_b = vcx.debug_bounds("top-bar-controls").unwrap();
    let transport_b = vcx.debug_bounds("recording-transport").unwrap();
    let rec_b = vcx.debug_bounds("recording-toggle").unwrap();
    let target_b = vcx.debug_bounds("recording-target-link").unwrap();
    assert!(
        (f32::from(controls_b.right()) - f32::from(transport_b.right())).abs() < 1.0,
        "recording-transport must be right-aligned in top-bar-controls"
    );
    assert!(transport_b.contains(&rec_b.center()));
    assert!(transport_b.contains(&target_b.center()));
    assert!(rec_b.right() <= target_b.left());
    assert!(f32::from(target_b.size.width) >= WCAG_TARGET_MIN_PX);
    assert!(f32::from(target_b.size.height) >= WCAG_TARGET_MIN_PX);

    // Direct click config-profile-selector -> opens config-profile-menu.
    click_selector(&mut vcx, "config-profile-selector");
    assert!(vcx.debug_bounds("config-profile-menu").is_some());
    window
        .update(&mut vcx, |app, _, cx| {
            app.config_profile_menu_open = false;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Direct click recording-target-link -> opens Settings -> Recording.
    click_selector(&mut vcx, "recording-target-link");
    window
        .read_with(&vcx, |app, _| {
            assert!(app.show_settings_panel);
            assert_eq!(app.forms().settings_tab(), SettingsTab::Recording);
        })
        .unwrap();

    // Close settings and verify post-recording rec-edit-latest appears inside recording-transport.
    window
        .update(&mut vcx, |app, _, cx| {
            app.show_settings_panel = false;
            app.state.audio_status.recording_active = false;
            app.state.audio_status.recording_output_path = Some("/tmp/latest.wav".to_string());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let transport_b = vcx.debug_bounds("recording-transport").unwrap();
    let edit_latest_b = vcx
        .debug_bounds("rec-edit-latest")
        .expect("rec-edit-latest must be visible after recording stops");
    assert!(transport_b.contains(&edit_latest_b.center()));

    // BrowserDemo mode: demo-audio-toggle, recording-target-link, demo-source-toggle inside recording-transport.
    window
        .update(&mut vcx, |app, _, cx| {
            app.trial_banner.target = RuntimeTarget::BrowserDemo;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let transport_b = vcx.debug_bounds("recording-transport").unwrap();
    let demo_audio_b = vcx
        .debug_bounds("demo-audio-toggle")
        .expect("demo-audio-toggle must be visible in BrowserDemo");
    let target_b = vcx
        .debug_bounds("recording-target-link")
        .expect("recording-target-link must be visible in BrowserDemo");
    let demo_source_b = vcx
        .debug_bounds("demo-source-toggle")
        .expect("demo-source-toggle must be visible in BrowserDemo");
    assert!(vcx.debug_bounds("recording-toggle").is_none());
    assert!(vcx.debug_bounds("rec-edit-latest").is_none());
    assert!(transport_b.contains(&demo_audio_b.center()));
    assert!(transport_b.contains(&target_b.center()));
    assert!(transport_b.contains(&demo_source_b.center()));

    // Narrow viewports 680x720 and 960x640 wrap without horizontal overflow.
    for (w, h) in [(680.0_f32, 720.0_f32), (960.0_f32, 640.0_f32)] {
        let narrow_win = cx.open_window(size(px(w), px(h)), |_w, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
        });
        let mut nvcx = VisualTestContext::from_window(narrow_win.into(), cx);
        nvcx.run_until_parked();

        let top_bar_b = nvcx.debug_bounds("top-bar").expect("top-bar must exist");
        let vis = visible_selectors(&mut nvcx, TOP_BAR_CANDIDATES);
        assert_eq!(
            vis.len(),
            11,
            "expected 11 visible top-bar controls at {w}x{h}: {vis:?}"
        );
        for sel in vis {
            let b = nvcx.debug_bounds(sel).unwrap();
            assert!(
                b.left() >= top_bar_b.left() - px(1.0) && b.right() <= top_bar_b.right() + px(1.0),
                "`{sel}` overflows horizontally at {w}x{h}: {b:?} vs {top_bar_b:?}"
            );
        }
    }
}

#[gpui::test]
async fn adr0204_i3_a3_top_bar_density_budget_11_normal_and_14_with_bonus(
    cx: &mut gpui::TestAppContext,
) {
    assert_eq!(REGION_DENSITY_BUDGETS.len(), UiRegionId::ALL.len());
    let top_budget = region_density_budget(UiRegionId::TopBar);
    assert_eq!(top_budget.max_always_visible_controls, 11);
    assert_eq!(top_budget.max_abnormal_bonus, 3);
    assert_eq!(top_budget.max_selection_bonus, 0);
    assert_eq!(top_budget.overflow_target, "settings-toggle");

    // Verify other 7 regions are untouched.
    assert_eq!(
        region_density_budget(UiRegionId::SidebarHeader).max_always_visible_controls,
        4
    );
    assert_eq!(
        region_density_budget(UiRegionId::CenterToolbar).max_always_visible_controls,
        5
    );
    assert_eq!(
        region_density_budget(UiRegionId::WaveformToolbar).max_always_visible_controls,
        8
    );
    let ne = region_density_budget(UiRegionId::NodeEditorToolbar);
    assert_eq!(ne.max_always_visible_controls, 8);
    assert_eq!(ne.max_selection_bonus, 3);
    assert_eq!(
        region_density_budget(UiRegionId::BgmDeckHeader).max_always_visible_controls,
        5
    );
    assert_eq!(
        region_density_budget(UiRegionId::SeQueuesHeader).max_always_visible_controls,
        2
    );
    let modal = region_density_budget(UiRegionId::ModalPrimaryActions);
    assert_eq!(modal.max_always_visible_controls, 3);
    assert_eq!(modal.max_abnormal_bonus, 1);

    let dir = temp_dir("budget");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &base_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // 1. Desktop normal: 11 controls.
    let normal_vis = visible_selectors(&mut vcx, TOP_BAR_CANDIDATES);
    assert_eq!(normal_vis.len(), 11, "desktop normal: {normal_vis:?}");
    assert!(normal_vis.len() <= top_budget.max_always_visible_controls);

    // Compact audio-status-label invariant (ADR 0201 I3) remains intact.
    window
        .read_with(&vcx, |app, _| {
            let label = format_compact_audio_status_label(
                "ACTIVE",
                &app.state.audio_status,
                app.state.cpu_usage_pct,
            );
            for forbidden in ["buf:", "dev:", "safe:", "graph:", "in_dev:", "asrc:"] {
                assert!(
                    !label.contains(forbidden),
                    "compact audio-status-label must not contain `{forbidden}`: {label}"
                );
            }
        })
        .unwrap();

    // 2. Transient loading-cancel-btn is excluded from TopBar density count.
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.loading_tracker.start("Scanning", 0, true);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let vis_with_loading = visible_selectors(&mut vcx, TOP_BAR_CANDIDATES);
    assert_eq!(
        vis_with_loading.len(),
        11,
        "loading-cancel-btn must be excluded from TopBar count: {vis_with_loading:?}"
    );

    // 3. Desktop post-recording: 12 controls.
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.audio_status.recording_active = false;
            app.state.audio_status.recording_output_path = Some("/tmp/post.wav".to_string());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let post_rec_vis = visible_selectors(&mut vcx, TOP_BAR_CANDIDATES);
    assert_eq!(post_rec_vis.len(), 12, "post-recording: {post_rec_vis:?}");
    assert!(
        post_rec_vis.len()
            <= top_budget.max_always_visible_controls + top_budget.max_abnormal_bonus
    );

    // 4. BrowserDemo normal: 12 controls.
    window
        .update(&mut vcx, |app, _, cx| {
            app.trial_banner.target = RuntimeTarget::BrowserDemo;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let demo_vis = visible_selectors(&mut vcx, TOP_BAR_CANDIDATES);
    assert_eq!(demo_vis.len(), 12, "BrowserDemo normal: {demo_vis:?}");
    assert!(
        demo_vis.len() <= top_budget.max_always_visible_controls + top_budget.max_abnormal_bonus
    );

    // 5. Max 3-condition overlap (desktop and BrowserDemo): 14 controls (<= 11 + 3).
    let conflict_dir = temp_dir("budget-conflict");
    let conflict_cfg_path = conflict_dir.join("config.toml");
    vfs::save_config(&conflict_cfg_path, &conflicted_config()).unwrap();
    let conflict_win = cx.open_window(size(px(1360.0), px(860.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            conflict_cfg_path.clone(),
            conflict_dir.clone(),
        )
    });
    let mut cvcx = VisualTestContext::from_window(conflict_win.into(), cx);
    conflict_win
        .update(&mut cvcx, |app, _, cx| {
            app.state.audio_status.howling_tripped = true;
            app.state.audio_status.recording_active = false;
            app.state.audio_status.recording_output_path = Some("/tmp/latest.wav".to_string());
            cx.notify();
        })
        .unwrap();
    cvcx.run_until_parked();

    let desktop_max = visible_selectors(&mut cvcx, TOP_BAR_CANDIDATES);
    assert_eq!(
        desktop_max.len(),
        14,
        "desktop 3-condition overlap must render 14 controls: {desktop_max:?}"
    );
    assert!(
        desktop_max.len() <= top_budget.max_always_visible_controls + top_budget.max_abnormal_bonus
    );

    conflict_win
        .update(&mut cvcx, |app, _, cx| {
            app.trial_banner.target = RuntimeTarget::BrowserDemo;
            cx.notify();
        })
        .unwrap();
    cvcx.run_until_parked();

    let demo_max = visible_selectors(&mut cvcx, TOP_BAR_CANDIDATES);
    assert_eq!(
        demo_max.len(),
        14,
        "BrowserDemo 3-condition overlap must render 14 controls: {demo_max:?}"
    );
    assert!(
        demo_max.len() <= top_budget.max_always_visible_controls + top_budget.max_abnormal_bonus
    );
}
