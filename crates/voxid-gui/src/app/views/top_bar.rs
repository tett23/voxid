//! `views/top_bar` submodule of `VoxidApp` (root ADR 0178).

use gpui::rems;

use crate::app::*;
use crate::cpu_usage::CompactAudioStatus;

/// Pure layout plan for the top bar (ADR 0082, ADR 0096).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopBarLayoutPlan {
    pub wraps: bool,
    pub controls_justify_between: bool,
    pub status_row_justify_start: bool,
    pub toggle_right_pane_in_left_controls: bool,
    pub buffer_presets_in_top_bar: bool,
    pub button_min_width_px: f32,
    pub button_min_height_px: f32,
    pub buttons_flex_shrink_zero: bool,
    pub clipped_button_count: usize,
}

/// Computes the top bar layout plan for a given window width (ADR 0082, ADR 0096).
#[must_use]
pub fn plan_top_bar_layout(_available_width_px: f32) -> TopBarLayoutPlan {
    let spec = button_target_spec(InteractiveButtonKind::PillButton);
    TopBarLayoutPlan {
        wraps: true,
        controls_justify_between: true,
        status_row_justify_start: true,
        toggle_right_pane_in_left_controls: true,
        buffer_presets_in_top_bar: false,
        button_min_width_px: spec.min_width_px,
        button_min_height_px: spec.min_height_px,
        buttons_flex_shrink_zero: true,
        clipped_button_count: 0,
    }
}

/// Visual state classification for the top-bar recording button (ADR 0047).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingToggleStyle {
    IdleOutlined,
    RecordingFilled,
    BrowserDemoDisabled,
    /// The stop was pressed and waits for audio files to load (root ADR 0263).
    StopHeld,
}

/// Pure presentation model for the top-bar recording toggle button (ADR 0047, ADR 0075, ADR 0179).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingTogglePresentation {
    pub icon: Option<IconKind>,
    pub label: String,
    pub style: RecordingToggleStyle,
    pub bg_color: u32,
    pub border_color: u32,
    pub text_color: u32,
    pub hover_bg_color: u32,
    pub hover_border_color: u32,
    pub active_bg_color: u32,
    pub active_border_color: u32,
}

/// Computes icon, label, and colors for `recording-toggle` from runtime mode and recording state (ADR 0047, ADR 0075, ADR 0179).
#[must_use]
pub fn recording_toggle_presentation(
    is_browser_demo: bool,
    recording_active: bool,
    elapsed_ms: u64,
) -> RecordingTogglePresentation {
    if is_browser_demo {
        return RecordingTogglePresentation {
            icon: None,
            label: "REC (Desktop Only)".to_string(),
            style: RecordingToggleStyle::BrowserDemoDisabled,
            bg_color: BG_CARD,
            border_color: BORDER_REC_DEMO,
            text_color: TEXT_REC_DEMO,
            hover_bg_color: BG_CARD,
            hover_border_color: BORDER_REC_DEMO,
            active_bg_color: BG_CARD,
            active_border_color: BORDER_REC_DEMO,
        };
    }
    if recording_active {
        return RecordingTogglePresentation {
            icon: Some(IconKind::StopSquare),
            label: format!("Stop ({})", VoxidApp::format_recording_elapsed(elapsed_ms)),
            style: RecordingToggleStyle::RecordingFilled,
            bg_color: BG_REC_ACTIVE_HOVER,
            border_color: BORDER_DANGER_HOVER,
            text_color: TEXT_ON_ACCENT,
            hover_bg_color: BG_DANGER_HOVER,
            hover_border_color: TEXT_REC_IDLE,
            active_bg_color: BG_DANGER,
            active_border_color: ACCENT_RED,
        };
    }
    RecordingTogglePresentation {
        icon: Some(IconKind::RecordDot),
        label: "REC".to_string(),
        style: RecordingToggleStyle::IdleOutlined,
        bg_color: BG_CARD,
        border_color: ACCENT_RED,
        text_color: TEXT_REC_IDLE,
        hover_bg_color: BG_REC_IDLE_HOVER,
        hover_border_color: BORDER_DANGER_HOVER,
        active_bg_color: BG_REC_IDLE_ACTIVE,
        active_border_color: ACCENT_RED,
    }
}

/// Shows on the recording button that its stop waits for audio files to load (root ADR 0263).
fn recording_stopping_presentation(elapsed_ms: u64) -> RecordingTogglePresentation {
    RecordingTogglePresentation {
        icon: None,
        label: format!(
            "Stopping recording... ({})",
            VoxidApp::format_recording_elapsed(elapsed_ms)
        ),
        style: RecordingToggleStyle::StopHeld,
        ..recording_toggle_presentation(true, true, elapsed_ms)
    }
}

/// Formats a compact top-bar summary label for the active `RecordingTarget` (ADR 0047).
#[must_use]
pub fn recording_target_summary(target: &RecordingTarget) -> String {
    match target {
        RecordingTarget::MonitorOutput => "Target: Monitor".to_string(),
        RecordingTarget::Input { id } => format!("Target: In {id}"),
        RecordingTarget::OutputBus { id } => format!("Target: Bus {id}"),
    }
}

/// 16 ms tick の `animation_frame` に応じて回転するローディングスピナーを描画する。
pub(in crate::app) fn render_loading_spinner(frame: u64, size_px: f32) -> impl IntoElement {
    div().size(px(size_px)).child(
        canvas(
            move |_, _, _| {},
            move |bounds, _, window, _| {
                let w: f32 = bounds.size.width.into();
                let h: f32 = bounds.size.height.into();
                let r = (w.min(h) * 0.5 - 1.5).max(2.0);
                let cx_pos: f32 = bounds.origin.x.into();
                let cy_pos: f32 = bounds.origin.y.into();
                let center_x = cx_pos + w * 0.5;
                let center_y = cy_pos + h * 0.5;

                let base_angle = (frame % 36) as f32 * (std::f32::consts::TAU / 36.0);
                const SEGMENTS: usize = 8;
                let sweep = std::f32::consts::TAU * 0.65;
                let mut pb = gpui::PathBuilder::stroke(px(1.75));
                for i in 0..=SEGMENTS {
                    let angle = base_angle + sweep * (i as f32 / SEGMENTS as f32);
                    let p = point(
                        px(center_x + r * angle.cos()),
                        px(center_y + r * angle.sin()),
                    );
                    if i == 0 {
                        pb.move_to(p);
                    } else {
                        pb.line_to(p);
                    }
                }
                if let Ok(path) = pb.build() {
                    window.paint_path(path, rgb(ACCENT_BLUE));
                }
            },
        )
        .size_full(),
    )
}

/// Interpolates the VOX Monogram linear gradient (`#F472B6` -> `#818CF8` -> `#38BDF8`)
/// along the SVG gradient vector `(12, 16) -> (52, 48)` in 64x64 viewBox space.
pub(in crate::app) fn vox_monogram_color_at(x: f32, y: f32) -> u32 {
    const X1: f32 = 12.0;
    const Y1: f32 = 16.0;
    const DX: f32 = 40.0;
    const DY: f32 = 32.0;
    const LEN_SQ: f32 = DX * DX + DY * DY;

    let t = (((x - X1) * DX + (y - Y1) * DY) / LEN_SQ).clamp(0.0, 1.0);
    let (c0, c1, local_t) = if t <= 0.5 {
        ((0xF4, 0x72, 0xB6), (0x81, 0x8C, 0xF8), t * 2.0)
    } else {
        ((0x81, 0x8C, 0xF8), (0x38, 0xBD, 0xF8), (t - 0.5) * 2.0)
    };
    let lerp = |a: u8, b: u8| -> u32 {
        (f32::from(a) + (f32::from(b) - f32::from(a)) * local_t).round() as u32
    };
    (lerp(c0.0, c1.0) << 16) | (lerp(c0.1, c1.1) << 8) | lerp(c0.2, c1.2)
}

/// Renders the `assets/icon.svg` VOX Monogram mark using `gpui::canvas` for both Native and WASM.
pub(in crate::app) fn render_vox_monogram_icon(size_px: f32) -> impl IntoElement {
    div()
        .size(px(size_px))
        .flex_shrink_0()
        .rounded(px(size_px * 14.0 / 64.0))
        .bg(rgb(0x090D16))
        .overflow_hidden()
        .child(
            canvas(
                move |_, _, _| {},
                move |bounds, _, window, _| {
                    let w: f32 = bounds.size.width.into();
                    let h: f32 = bounds.size.height.into();
                    let scale = w.min(h) / 64.0;
                    let stroke_w = (4.5 * scale).max(1.25);

                    const SEGMENTS: [((f32, f32), (f32, f32)); 4] = [
                        ((14.0, 18.0), (24.0, 46.0)),
                        ((24.0, 46.0), (34.0, 18.0)),
                        ((34.0, 18.0), (50.0, 46.0)),
                        ((50.0, 18.0), (34.0, 46.0)),
                    ];
                    const STEPS: usize = 6;

                    for ((x0, y0), (x1, y1)) in SEGMENTS {
                        for step in 0..STEPS {
                            let t0 = step as f32 / STEPS as f32;
                            let t1 = (step + 1) as f32 / STEPS as f32;
                            let sx0 = x0 + (x1 - x0) * t0;
                            let sy0 = y0 + (y1 - y0) * t0;
                            let sx1 = x0 + (x1 - x0) * t1;
                            let sy1 = y0 + (y1 - y0) * t1;
                            let color = vox_monogram_color_at((sx0 + sx1) * 0.5, (sy0 + sy1) * 0.5);

                            let mut pb = gpui::PathBuilder::stroke(px(stroke_w));
                            pb.move_to(bounds.origin + point(px(sx0 * scale), px(sy0 * scale)));
                            pb.line_to(bounds.origin + point(px(sx1 * scale), px(sy1 * scale)));
                            if let Ok(path) = pb.build() {
                                window.paint_path(path, rgb(color));
                            }
                        }
                    }
                },
            )
            .size_full(),
        )
}

pub(in crate::app) fn gain_bar_ratio(gain_db: f32) -> f32 {
    if !gain_db.is_finite() {
        return gain_bar_ratio(0.0);
    }
    let span = MAX_GAIN_DB - MIN_GAIN_DB;
    ((gain_db - MIN_GAIN_DB) / span).clamp(0.0, 1.0)
}

pub(in crate::app) fn gain_db_from_bar_x(x_rel: f32, width: f32) -> f32 {
    if !width.is_finite() || width <= 1.0 || !x_rel.is_finite() {
        return 0.0;
    }
    let ratio = (x_rel / width).clamp(0.0, 1.0);
    let raw = MIN_GAIN_DB + ratio * (MAX_GAIN_DB - MIN_GAIN_DB);
    if raw.abs() <= 1.5 {
        return 0.0;
    }
    // Round to 0.5 dB steps for clean, predictable adjustment.
    let snapped = ((raw * 2.0).round() * 0.5).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
    if snapped == 0.0 { 0.0 } else { snapped }
}

/// Shows `number` right-aligned in the width of `widest`, so that a new value moves nothing.
fn fixed_width_number(number: String, widest: &'static str) -> gpui::Div {
    let digits_of_one_width = gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]));
    let width: SharedString = if number.len() > widest.len() {
        number.clone().into()
    } else {
        widest.into()
    };
    div()
        .relative()
        .flex_none()
        .font_features(digits_of_one_width)
        .child(div().invisible().child(width))
        .child(div().absolute().inset_0().text_right().child(number))
}

/// Same text as `format_compact_audio_status_label`, which may wrap between its fields.
fn render_compact_audio_status(texts: CompactAudioStatus) -> gpui::Div {
    let field = || div().flex().flex_none().gap(rems(0.25));
    div()
        .min_w_0()
        .flex()
        .flex_wrap()
        .gap_x(rems(0.25))
        .child(div().min_w_0().child(texts.lead))
        .child(
            field()
                .child("|")
                .child(crate::cpu_usage::ESTIMATED_LATENCY_LABEL),
        )
        .child(match texts.latency_ms {
            Some(value) => field()
                .child(fixed_width_number(value, "888.8"))
                .child("ms"),
            None => field().child("—"),
        })
        .when_some(texts.cpu_pct, |row, pct| {
            row.child(
                field().child("| CPU:").child(
                    div()
                        .flex()
                        .child(fixed_width_number(pct, "888.8"))
                        .child("%"),
                ),
            )
        })
}

impl VoxidApp {
    /// Projects the current engine status into the text and numbers shown in the top bar.
    #[must_use]
    pub fn compact_audio_status(&self) -> CompactAudioStatus {
        CompactAudioStatus::with_latency_status(
            self.audio_status_state_label(),
            &self.state.audio_status,
            self.live_latency_status(),
            self.state.cpu_usage_pct,
        )
    }

    pub(in crate::app) fn render_top_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot_label = format!("Snapshot: {}", self.state.active_snapshot.0);
        let profile_label = format!(
            "Profile: {}",
            self.bridge
                .as_ref()
                .and_then(|b| b.active_profile_id())
                .unwrap_or("(none)")
        );
        let config_profile_label = format!("Config: {}", self.config_profile_label());
        let bypass_active = self.session_audio.master_bypass;
        let status = &self.state.audio_status;
        let lm = status.latency_metrics;
        let is_degraded = self.is_top_bar_degraded();
        let (os_mute_label, os_mute_active) = self.os_output_mute_presentation();
        let latency_status = self.live_latency_status();
        let status_texts = self.compact_audio_status();
        let status_label = status_texts.label();
        let status_details = crate::cpu_usage::format_live_audio_status_details(latency_status);
        let high_latency_warning = if lm.is_high_output_device_latency(status.sample_rate_hz) {
            let dev_ms = f64::from(lm.device_latency_frames) * 1000.0
                / f64::from(status.sample_rate_hz.max(1));
            Some(format!(
                "High monitor latency: {} frames ({:.1} ms). Switch to a wired output device and match input/output devices to enable FullDuplexCallback.",
                lm.device_latency_frames, dev_ms
            ))
        } else {
            None
        };
        let (right_icon, right_label) =
            right_pane_toggle_presentation(self.state.right_pane_collapsed);

        let is_browser_demo = self.trial_banner.target == RuntimeTarget::BrowserDemo;
        let source_label = match &self.trial_banner.active_source {
            DemoAudioSource::Microphone => "Source: Mic",
            DemoAudioSource::BundledSample { .. } => "Source: Sample",
        };
        let audio_ctx_running = self.trial_banner.audio_context_running;
        let banner_notice = self.trial_banner.banner_notice();

        let guard_label = self.state.howling_mode_label();
        let guard_tripped = self.state.audio_status.howling_tripped;
        let guard_badge = self.state.howling_tripped_badge_label();

        // Always-visible primary controls: 11 default (8 left, 2 right, 1 status row),
        // up to 14 with conditional items (root ADR 0204).
        let mut left_controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(render_vox_monogram_icon(24.0))
                    .child(div().text_sm().text_color(rgb(TEXT_PRIMARY)).child("voxid")),
            )
            .child(
                pill_button("snapshot-cycle", snapshot_label, false)
                    .px(px(6.0))
                    .flex_shrink_0()
                    .debug_selector(|| "snapshot-cycle".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_snapshot();
                        cx.notify();
                    })),
            )
            .child(
                pill_button("profile-cycle", profile_label, false)
                    .px(px(6.0))
                    .flex_shrink_0()
                    .debug_selector(|| "profile-cycle".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_profile();
                        cx.notify();
                    })),
            )
            .child(
                pill_button(
                    "config-profile-selector",
                    config_profile_label,
                    self.is_config_profile_menu_open(),
                )
                .px(px(6.0))
                .flex_shrink_0()
                .debug_selector(|| "config-profile-selector".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_config_profile_menu();
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "master-bypass",
                    if bypass_active {
                        "Bypass: ON"
                    } else {
                        "Bypass: OFF"
                    },
                    bypass_active,
                )
                .px(px(6.0))
                .flex_shrink_0()
                .debug_selector(|| "master-bypass".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.apply_master_bypass();
                    cx.notify();
                })),
            )
            .child(
                pill_button("os-output-mute-toggle", os_mute_label, os_mute_active)
                    .px(px(6.0))
                    .flex_shrink_0()
                    .debug_selector(|| "os-output-mute-toggle".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_os_output_mute();
                        cx.notify();
                    })),
            )
            .child(
                pill_button("howling-guard-mode", guard_label, guard_tripped)
                    .px(px(6.0))
                    .flex_shrink_0()
                    .debug_selector(|| "howling-guard-mode".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.apply_howling_protection_mode();
                        cx.notify();
                    })),
            )
            .when_some(guard_badge, |row, badge| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(rgb(BG_CARD))
                        .border_1()
                        .border_color(rgb(ACCENT_RED))
                        .text_xs()
                        .text_color(rgb(TEXT_DANGER))
                        .child(badge),
                )
                .child(
                    pill_button("howling-guard-reset", "Reset", true)
                        .flex_shrink_0()
                        .debug_selector(|| "howling-guard-reset".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.apply_reset_howling_guard();
                            cx.notify();
                        })),
                )
            })
            .child(
                pill_button_with_icon(
                    "settings-toggle",
                    render_svg_icon(
                        IconKind::Settings,
                        ICON_SIZE_SM_PX,
                        if self.ui.is_settings_shown() {
                            TEXT_ON_ACCENT
                        } else {
                            TEXT_PRIMARY
                        },
                    ),
                    "Settings",
                    self.ui.is_settings_shown(),
                )
                .px(px(6.0))
                .flex_shrink_0()
                .debug_selector(|| "settings-toggle".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_settings_panel();
                    cx.notify();
                })),
            )
            .child(
                pill_button_with_icon(
                    "toggle-right-pane",
                    render_svg_icon(right_icon, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                    right_label,
                    false,
                )
                .px(px(6.0))
                .flex_shrink_0()
                .debug_selector(|| "toggle-right-pane".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.toggle_right_pane();
                    this.persist_ui_layout();
                    cx.notify();
                })),
            );

        if is_browser_demo {
            left_controls = left_controls
                .child(
                    div()
                        .flex_shrink_0()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(rgb(BG_CARD))
                        .border_1()
                        .border_color(rgb(ACCENT_AMBER))
                        .text_xs()
                        .text_color(rgb(ACCENT_AMBER))
                        .child("ブラウザ試用モード"),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(banner_notice),
                );
        }

        let rec_presentation = if self.is_recording_stop_held() {
            recording_stopping_presentation(status.recording_elapsed_ms)
        } else {
            recording_toggle_presentation(
                is_browser_demo,
                status.recording_active,
                status.recording_elapsed_ms,
            )
        };
        let target_summary = recording_target_summary(&self.current_recording_target());
        let latest_path = (!is_browser_demo && !status.recording_active)
            .then(|| status.recording_output_path.clone())
            .flatten();
        let link_palette = control_visual_palette(ControlVisualKind::MenuItem);
        let recording_transport = div()
            .id("recording-transport")
            .debug_selector(|| "recording-transport".to_string())
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .child(if is_browser_demo {
                pill_button(
                    "demo-audio-toggle",
                    if audio_ctx_running {
                        "Audio Running"
                    } else {
                        "Start Audio"
                    },
                    audio_ctx_running,
                )
                .flex_shrink_0()
                .debug_selector(|| "demo-audio-toggle".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    let next = !this.trial_banner.audio_context_running;
                    this.trial_banner.set_audio_context_running(next);
                    cx.notify();
                }))
                .into_any_element()
            } else {
                with_abbreviated_tooltip(
                    {
                        let rec_btn = apply_control_height(div(), 1.0)
                            .id("recording-toggle")
                            .debug_selector(|| "recording-toggle".to_string())
                            .role(gpui::Role::Button)
                            .accessibility_id("recording-toggle")
                            .aria_label(rec_presentation.label.clone())
                            .flex_shrink_0()
                            .min_w(px(WCAG_TARGET_MIN_PX))
                            .px_3()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(rec_presentation.border_color))
                            .bg(rgb(rec_presentation.bg_color))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(rec_presentation.text_color))
                            .when_some(rec_presentation.icon, |btn, icon| {
                                btn.child(render_svg_icon(
                                    icon,
                                    ICON_SIZE_SM_PX,
                                    rec_presentation.text_color,
                                ))
                            })
                            .child(rec_presentation.label.clone())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_recording();
                                cx.notify();
                            }));
                        let rec_palette = ControlVisualPalette {
                            default: ControlVisualStyle {
                                bg_color: rec_presentation.bg_color,
                                border_color: Some(rec_presentation.border_color),
                                text_color: rec_presentation.text_color,
                            },
                            hover: ControlVisualStyle {
                                bg_color: rec_presentation.hover_bg_color,
                                border_color: Some(rec_presentation.hover_border_color),
                                text_color: rec_presentation.text_color,
                            },
                            active: ControlVisualStyle {
                                bg_color: rec_presentation.active_bg_color,
                                border_color: Some(rec_presentation.active_border_color),
                                text_color: rec_presentation.text_color,
                            },
                            is_disabled: false,
                        };
                        apply_interactive_feedback(rec_btn, rec_palette)
                    },
                    "recording-toggle",
                    rec_presentation.label,
                    cx,
                )
                .into_any_element()
            })
            .child(apply_interactive_feedback(
                apply_control_height(div(), 1.0)
                    .id("recording-target-link")
                    .debug_selector(|| "recording-target-link".to_string())
                    .role(gpui::Role::Link)
                    .accessibility_id("recording-target-link")
                    .aria_label(target_summary.clone())
                    .flex_shrink_0()
                    .min_w(px(WCAG_TARGET_MIN_PX))
                    .px_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(link_palette
                        .default
                        .border_color
                        .unwrap_or(BORDER_SUBTLE)))
                    .bg(rgb(link_palette.default.bg_color))
                    .text_xs()
                    .text_color(rgb(link_palette.default.text_color))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(target_summary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_settings_tab(SettingsTab::Recording);
                        this.open_settings_panel();
                        cx.notify();
                    })),
                link_palette,
            ))
            .when_some(latest_path, |row, path| {
                row.child(
                    pill_button("rec-edit-latest", "Edit Latest", false)
                        .px(px(6.0))
                        .flex_shrink_0()
                        .debug_selector(|| "rec-edit-latest".to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_foley_editor_for_path(std::path::Path::new(&path), None);
                            cx.notify();
                        })),
                )
            })
            .when(is_browser_demo, |row| {
                row.child(
                    pill_button("demo-source-toggle", source_label, false)
                        .px(px(6.0))
                        .flex_shrink_0()
                        .debug_selector(|| "demo-source-toggle".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            let next = match this.trial_banner.active_source {
                                DemoAudioSource::Microphone => DemoAudioSource::BundledSample {
                                    preset_id: DEFAULT_BUNDLED_PRESET_ID.to_string(),
                                },
                                DemoAudioSource::BundledSample { .. } => {
                                    DemoAudioSource::Microphone
                                }
                            };
                            this.trial_banner.set_active_source(next);
                            cx.notify();
                        })),
                )
            })
            .when_some(self.recording_status_notice.clone(), |row, notice| {
                row.child(div().text_xs().text_color(rgb(ACCENT_AMBER)).child(notice))
            });

        div()
            .id("top-bar")
            .debug_selector(|| "top-bar".to_string())
            .min_h(px(44.0))
            .w_full()
            .px_3()
            .py_1()
            .flex()
            .flex_col()
            .gap_1()
            .bg(rgb(BG_PANEL))
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE))
            .child(
                div()
                    .id("top-bar-controls")
                    .debug_selector(|| "top-bar-controls".to_string())
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(left_controls)
                    .child(recording_transport),
            )
            .child(
                div()
                    .id("top-bar-status-row")
                    .debug_selector(|| "top-bar-status-row".to_string())
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_start()
                    .gap_2()
                    .when_some(self.render_loading_indicator(cx), |row, indicator| {
                        row.child(indicator)
                    })
                    .child({
                        let is_healthy_pill = status.running && !is_degraded;
                        let pill_palette = audio_status_pill_palette(status.running, is_degraded);
                        let (tooltip_title, tooltip_body) = if !status.running {
                            (
                                "Audio Status: Stopped",
                                "Click to inspect status and restart audio I/O.",
                            )
                        } else if is_degraded {
                            (
                                "Audio Status: Degraded",
                                "Click to inspect why audio I/O is degraded and run recovery actions.",
                            )
                        } else {
                            (
                                "Audio Status: Active",
                                "Click to inspect audio I/O mode, driver status, and diagnostic summary.",
                            )
                        };
                        let tooltip_body_with_details = format!("{tooltip_body}\n{status_details}");
                        let pill = apply_control_height(div(), 1.0)
                            .id("audio-status-label")
                            .debug_selector(|| "audio-status-label".to_string())
                            .role(gpui::Role::Button)
                            .accessibility_id("audio-status-label")
                            .aria_label(status_label.clone())
                            .max_w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .px_1p5()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(pill_palette
                                .default
                                .border_color
                                .unwrap_or(if is_healthy_pill {
                                    BORDER_SUBTLE
                                } else {
                                    ACCENT_AMBER
                                })))
                            .bg(rgb(pill_palette.default.bg_color))
                            .text_xs()
                            .text_color(rgb(pill_palette.default.text_color))
                            .when(!is_healthy_pill, |el| {
                                el.child(render_svg_icon(
                                    IconKind::Warning,
                                    ICON_SIZE_SM_PX,
                                    pill_palette.default.text_color,
                                ))
                            })
                            .child(render_compact_audio_status(status_texts))
                            .when(!is_healthy_pill, |el| {
                                el.child(
                                    div()
                                        .id("audio-status-fix-cue")
                                        .debug_selector(|| "audio-status-fix-cue".to_string())
                                        .flex()
                                        .items_center()
                                        .gap_0p5()
                                        .flex_shrink_0()
                                        .child("Fix")
                                        .child(render_svg_icon(
                                            IconKind::ChevronRight,
                                            ICON_SIZE_XS_PX,
                                            pill_palette.default.text_color,
                                        )),
                                )
                            })
                            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                                let changed = if *hovered {
                                    let pos = window.mouse_position();
                                    let content = Some(crate::tooltip::TooltipContent {
                                        title: tooltip_title.to_string(),
                                        description: tooltip_body_with_details.clone(),
                                    });
                                    this.begin_tooltip_hover(
                                        "audio-status-label",
                                        content,
                                        pos.x.into(),
                                        pos.y.into(),
                                    )
                                } else {
                                    this.end_tooltip_hover("audio-status-label")
                                };
                                if changed {
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(|this, _ev: &ClickEvent, window, cx| {
                                this.open_degraded_diagnosis_modal();
                                window.focus(&this.modal_focus.degraded_diagnosis, cx);
                                cx.notify();
                            }));
                        apply_interactive_feedback(pill, pill_palette)
                    })
                    .when(self.group_sync_conflict_count() > 0, |row| {
                        let count = self.group_sync_conflict_count();
                        row.child(
                            apply_control_height(div(), 1.0)
                                .id("group-sync-conflict-badge")
                                .debug_selector(|| "group-sync-conflict-badge".to_string())
                                .flex()
                                .items_center()
                                .gap_1()
                                .px_1p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .border_1()
                                .border_color(rgb(ACCENT_AMBER))
                                .bg(rgb(BG_WARN_SURFACE))
                                .text_xs()
                                .text_color(rgb(TEXT_WARN))
                                .child(render_svg_icon(
                                    IconKind::Warning,
                                    ICON_SIZE_XS_PX,
                                    TEXT_WARN,
                                ))
                                .child(format!("Group Sync: {count}"))
                                .on_click(cx.listener(|this, _ev: &ClickEvent, window, cx| {
                                    this.open_group_sync_conflict_modal();
                                    window.focus(&this.modal_focus.group_sync_conflict, cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .when_some(high_latency_warning, |row, warn_msg| {
                        row.child(
                            div()
                                .id("top-bar-high-latency-warning")
                                .debug_selector(|| "top-bar-high-latency-warning".to_string())
                                .text_xs()
                                .text_color(rgb(ACCENT_AMBER))
                                .child(warn_msg),
                        )
                    })
                    .when_some(self.last_error.clone(), |row, err_msg| {
                        row.child(
                            div()
                                .id("top-bar-error-banner")
                                .debug_selector(|| "top-bar-error-banner".to_string())
                                .text_xs()
                                .text_color(rgb(ACCENT_RED))
                                .child(err_msg),
                        )
                    }),
            )
    }

    pub(in crate::app) fn render_gain_bar(
        &self,
        bar_id: String,
        cid: ChannelId,
        gain_db: f32,
        height_px: f32,
        fill_color: u32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ratio = gain_bar_ratio(gain_db);
        let unity_ratio = gain_bar_ratio(0.0);
        let bounds_map = Rc::clone(&self.fader_bounds_map);
        let bounds_map_down = Rc::clone(&self.fader_bounds_map);
        let dbg_bar_id = bar_id.clone();
        let bar_id_paint = bar_id.clone();
        let bar_id_down = bar_id.clone();
        let visual_track_height_px = height_px.max(1.0);
        let hit_height_px = visual_track_height_px.max(WCAG_TARGET_MIN_PX);

        div()
            .id(SharedString::from(bar_id))
            .debug_selector(move || dbg_bar_id.clone())
            .flex()
            .flex_1()
            .min_w(px(40.0))
            .h(px(hit_height_px))
            .min_h(px(WCAG_TARGET_MIN_PX))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if this.layout.pane_height_drag().is_some() {
                        return;
                    }
                    if event.click_count >= 2 {
                        this.dragging_fader = None;
                        this.drag_start_config_snapshot = None;
                        this.apply_channel_gain_db_with_undo(cid, 0.0);
                        cx.notify();
                        return;
                    }
                    if let Some(&(left_x, width)) = bounds_map_down.borrow().get(&bar_id_down) {
                        this.dismiss_tooltip();
                        let pos_x: f32 = event.position.x.into();
                        let db = gain_db_from_bar_x(pos_x - left_x, width);
                        this.drag_start_config_snapshot = Some(this.desired_config.clone());
                        this.dragging_fader = Some((cid, left_x, width));
                        this.apply_channel_gain_db(cid, db);
                        cx.notify();
                    }
                }),
            )
            .child(
                canvas(
                    move |_, _, _| {},
                    move |bounds, _, window, _| {
                        let origin_x: f32 = bounds.origin.x.into();
                        let origin_y: f32 = bounds.origin.y.into();
                        let w: f32 = bounds.size.width.into();
                        let h: f32 = bounds.size.height.into();
                        bounds_map
                            .borrow_mut()
                            .insert(bar_id_paint.clone(), (origin_x, w));

                        let track_h = visual_track_height_px.min(h.max(1.0));
                        let track_y = origin_y + (h - track_h) * 0.5;

                        // Visual track background & border centered inside the 24 px hit target (root ADR 0199).
                        window.paint_quad(quad(
                            Bounds::new(point(px(origin_x), px(track_y)), size(px(w), px(track_h))),
                            gpui::Corners::all(px(4.0)),
                            rgb(BG_WINDOW),
                            gpui::Edges::all(px(1.0)),
                            rgb(BORDER_SUBTLE),
                            gpui::BorderStyle::Solid,
                        ));

                        let fill_w = (w * ratio).clamp(0.0, w);
                        if fill_w > 0.5 {
                            window.paint_quad(quad(
                                Bounds::new(
                                    point(px(origin_x), px(track_y)),
                                    size(px(fill_w), px(track_h)),
                                ),
                                gpui::Corners::default(),
                                rgb(fill_color),
                                gpui::Edges::default(),
                                rgb(fill_color),
                                gpui::BorderStyle::Solid,
                            ));
                        }

                        // 0 dB unity reference tick
                        let unity_x = origin_x + (w * unity_ratio);
                        window.paint_quad(quad(
                            Bounds::new(
                                point(px(unity_x), px(track_y)),
                                size(px(1.5), px(track_h)),
                            ),
                            gpui::Corners::default(),
                            rgba(0xffffff66),
                            gpui::Edges::default(),
                            rgba(0xffffff66),
                            gpui::BorderStyle::Solid,
                        ));

                        // Thumb handle (ADR 0198: 6 px wide, white inner fill with 1 px dark outer border)
                        let thumb_w = 6.0;
                        let thumb_x = (origin_x + fill_w - thumb_w * 0.5)
                            .clamp(origin_x, origin_x + (w - thumb_w).max(0.0));
                        window.paint_quad(quad(
                            Bounds::new(
                                point(px(thumb_x), px(track_y)),
                                size(px(thumb_w), px(track_h)),
                            ),
                            gpui::Corners::default(),
                            rgb(TEXT_ON_ACCENT),
                            gpui::Edges::all(px(1.0)),
                            rgb(TEXT_ON_BRIGHT),
                            gpui::BorderStyle::Solid,
                        ));
                    },
                )
                .size_full(),
            )
    }

    /// 500 ms 以上経過した非ブロッキング操作があるときのみ上部バーにスピナーを描画する (ADR 0018 A3, A4)。
    pub(in crate::app) fn render_loading_indicator(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let now_ms = self.now_ms();
        if !self.state.loading_tracker.is_spinner_visible(now_ms) {
            return None;
        }
        let visible = self.state.loading_tracker.visible_operations(now_ms);
        let first = visible.first()?;
        let label = if visible.len() > 1 {
            format!("{} (+{})", first.label, visible.len() - 1)
        } else {
            first.label.clone()
        };
        let cancel_id = first.cancellable.then_some(first.id);
        let frame = self.state.loading_tracker.animation_frame();

        Some(
            div()
                .id("nonblocking-loading-indicator")
                .px_2()
                .py(px(2.0))
                .rounded_sm()
                .bg(rgb(BG_CARD))
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .items_center()
                .gap_2()
                .child(render_loading_spinner(frame, 12.0))
                .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(label))
                .when_some(cancel_id, |row, op_id| {
                    row.child(
                        small_icon_toggle(
                            "loading-cancel-btn",
                            render_svg_icon(IconKind::Close, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                            "Cancel Loading",
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.loading_tracker.finish(op_id);
                            cx.notify();
                        })),
                    )
                }),
        )
    }

    /// Returns the display label for the top bar `Config:` selector (`(inline)` when unset).
    #[must_use]
    pub fn config_profile_label(&self) -> String {
        self.bridge.as_ref().map_or_else(
            || "(inline)".to_string(),
            |b| b.active_config_profile_label(),
        )
    }
}
