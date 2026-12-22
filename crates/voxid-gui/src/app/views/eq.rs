//! `views/eq` submodule of `VoxidApp` (root ADR 0178).

use crate::app::*;

/// Visual specification for EQ band handles to avoid color-only selection cues (root ADR 0198).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqBandHandleVisualSpec {
    pub diameter_px: f32,
    pub fill_color: u32,
    pub outer_border_width_px: f32,
    pub outer_border_color: Option<u32>,
    pub inner_border_width_px: f32,
    pub inner_border_color: Option<u32>,
}

/// Returns the size, fill, and double-border specification for an EQ band handle (root ADR 0198).
#[must_use]
pub const fn eq_band_handle_visual_spec(selected: bool) -> EqBandHandleVisualSpec {
    if selected {
        EqBandHandleVisualSpec {
            diameter_px: 12.0,
            fill_color: ACCENT_AMBER,
            outer_border_width_px: 2.0,
            outer_border_color: Some(TEXT_ON_ACCENT),
            inner_border_width_px: 1.0,
            inner_border_color: Some(TEXT_ON_BRIGHT),
        }
    } else {
        EqBandHandleVisualSpec {
            diameter_px: 8.0,
            fill_color: 0xe2e8f0,
            outer_border_width_px: 0.0,
            outer_border_color: None,
            inner_border_width_px: 0.0,
            inner_border_color: None,
        }
    }
}

/// Minimum height of the EQ curve canvas container when paired with the frequency axis strip (ADR 0068).
pub const EQ_CURVE_MIN_HEIGHT_PX: f32 = 48.0;

/// Fixed height of the logarithmic frequency axis label strip below `eq-curve-box` (ADR 0068).
pub const EQ_FREQ_AXIS_HEIGHT_PX: f32 = 16.0;

/// Estimated character advance in CSS px for `text_xs()` EQ axis labels (ADR 0068).
pub const EQ_AXIS_CHAR_WIDTH_PX: f32 = 7.0;

/// Minimum horizontal gap in CSS px between adjacent visible EQ axis labels (ADR 0068).
pub const EQ_AXIS_LABEL_MIN_GAP_PX: f32 = 8.0;

/// Horizontal anchor alignment for an EQ frequency axis label (ADR 0068).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqAxisLabelAlign {
    Left,
    Center,
    Right,
}

/// Static specification of a logarithmic EQ frequency tick (ADR 0068).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqFreqTickSpec {
    pub freq_hz: f32,
    pub label: &'static str,
    pub is_major: bool,
    pub priority: u8,
    pub align: EqAxisLabelAlign,
}

/// Visible EQ frequency axis label placement for a given axis pixel width (ADR 0068).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqAxisTickPlacement {
    pub freq_hz: f32,
    pub label: &'static str,
    pub norm_x: f32,
    pub align: EqAxisLabelAlign,
    pub left_px: f32,
    pub right_px: f32,
    pub is_major: bool,
}

/// Canonical 1-2-5 logarithmic frequency ticks across `20 Hz..=20 kHz` (ADR 0068).
pub const EQ_FREQ_AXIS_TICKS: [EqFreqTickSpec; 10] = [
    EqFreqTickSpec {
        freq_hz: 20.0,
        label: "20",
        is_major: true,
        priority: 0,
        align: EqAxisLabelAlign::Left,
    },
    EqFreqTickSpec {
        freq_hz: 50.0,
        label: "50",
        is_major: false,
        priority: 2,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 100.0,
        label: "100",
        is_major: true,
        priority: 1,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 200.0,
        label: "200",
        is_major: false,
        priority: 3,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 500.0,
        label: "500",
        is_major: false,
        priority: 2,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 1000.0,
        label: "1k",
        is_major: true,
        priority: 1,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 2000.0,
        label: "2k",
        is_major: false,
        priority: 3,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 5000.0,
        label: "5k",
        is_major: false,
        priority: 2,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 10_000.0,
        label: "10k",
        is_major: true,
        priority: 1,
        align: EqAxisLabelAlign::Center,
    },
    EqFreqTickSpec {
        freq_hz: 20_000.0,
        label: "20k",
        is_major: true,
        priority: 0,
        align: EqAxisLabelAlign::Right,
    },
];

/// Maps a frequency in Hz to a normalized logarithmic X coordinate in `0.0..=1.0` (ADR 0068).
#[must_use]
pub fn eq_freq_to_norm_x(freq_hz: f32) -> f32 {
    if !freq_hz.is_finite() {
        return 0.0;
    }
    let clamped = freq_hz.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ);
    let min_log = EQ_MIN_FREQ_HZ.ln();
    let max_log = EQ_MAX_FREQ_HZ.ln();
    ((clamped.ln() - min_log) / (max_log - min_log)).clamp(0.0, 1.0)
}

/// Plans visible logarithmic frequency axis labels for `axis_width_px` with `ui_text_scale`
/// and optional WCAG `1.4.12` spacing expansion (ADR 0068, root ADR 0199).
#[must_use]
pub fn plan_eq_freq_axis_labels_scaled(
    axis_width_px: f32,
    text_scale: f32,
    spacing: Option<crate::ui::TextSpacingSpec>,
) -> Vec<EqAxisTickPlacement> {
    if !axis_width_px.is_finite() || axis_width_px <= 0.0 {
        return Vec::new();
    }
    let scale = crate::ui::normalize_text_scale(text_scale);
    let expand = spacing.map_or(1.0, crate::ui::TextSpacingSpec::char_width_expansion_factor);
    let char_w = EQ_AXIS_CHAR_WIDTH_PX * scale * expand;
    let min_gap = EQ_AXIS_LABEL_MIN_GAP_PX * scale;

    let left_spec = EQ_FREQ_AXIS_TICKS[0];
    let w_left = left_spec.label.len() as f32 * char_w;
    if w_left > axis_width_px {
        return Vec::new();
    }

    let mut placed = vec![EqAxisTickPlacement {
        freq_hz: left_spec.freq_hz,
        label: left_spec.label,
        norm_x: eq_freq_to_norm_x(left_spec.freq_hz),
        align: left_spec.align,
        left_px: 0.0,
        right_px: w_left,
        is_major: left_spec.is_major,
    }];

    let right_spec = EQ_FREQ_AXIS_TICKS[EQ_FREQ_AXIS_TICKS.len() - 1];
    let w_right = right_spec.label.len() as f32 * char_w;
    let right_left_px = axis_width_px - w_right;
    if w_left + min_gap > right_left_px {
        return placed;
    }
    placed.push(EqAxisTickPlacement {
        freq_hz: right_spec.freq_hz,
        label: right_spec.label,
        norm_x: eq_freq_to_norm_x(right_spec.freq_hz),
        align: right_spec.align,
        left_px: right_left_px,
        right_px: axis_width_px,
        is_major: right_spec.is_major,
    });

    for priority in 1..=3_u8 {
        for tick in EQ_FREQ_AXIS_TICKS
            .iter()
            .filter(|t| t.priority == priority && t.align == EqAxisLabelAlign::Center)
        {
            let norm_x = eq_freq_to_norm_x(tick.freq_hz);
            let cx = norm_x * axis_width_px;
            let lw = tick.label.len() as f32 * char_w;
            let left_px = cx - lw * 0.5;
            let right_px = cx + lw * 0.5;
            if left_px < 0.0 || right_px > axis_width_px {
                continue;
            }
            let fits = placed.iter().all(|other| {
                other.right_px + min_gap <= left_px || right_px + min_gap <= other.left_px
            });
            if fits {
                placed.push(EqAxisTickPlacement {
                    freq_hz: tick.freq_hz,
                    label: tick.label,
                    norm_x,
                    align: tick.align,
                    left_px,
                    right_px,
                    is_major: tick.is_major,
                });
            }
        }
    }

    placed.sort_by(|a, b| a.freq_hz.total_cmp(&b.freq_hz));
    placed
}

/// Plans visible logarithmic frequency axis labels for `axis_width_px` at `1.0x` scale (ADR 0068).
#[must_use]
pub fn plan_eq_freq_axis_labels(axis_width_px: f32) -> Vec<EqAxisTickPlacement> {
    plan_eq_freq_axis_labels_scaled(axis_width_px, 1.0, None)
}

/// Returns `true` when the EQ curve canvas maps vertical drag/handle position to `q` instead of `gain_db` (ADR 0057).
#[must_use]
pub const fn eq_band_uses_q_vertical_axis(filter_type: EqFilterType) -> bool {
    matches!(filter_type, EqFilterType::HighPass | EqFilterType::LowPass)
}

/// Maps normalized canvas coordinates `(tx, ty)` in `0.0..=1.0` to `(freq_hz, gain_db, q)` (ADR 0057).
#[must_use]
pub fn eq_curve_drag_params_from_norm(
    filter_type: EqFilterType,
    tx: f32,
    ty: f32,
    current_gain_db: f32,
    current_q: f32,
) -> (f32, f32, f32) {
    let tx = tx.clamp(0.0, 1.0);
    let ty = ty.clamp(0.0, 1.0);
    let freq_hz = eq_norm_x_to_freq(tx);
    if eq_band_uses_q_vertical_axis(filter_type) {
        let min_q_log = EQ_MIN_Q.ln();
        let max_q_log = EQ_MAX_Q.ln();
        let q = (max_q_log - ty * (max_q_log - min_q_log))
            .exp()
            .clamp(EQ_MIN_Q, EQ_MAX_Q);
        (freq_hz, current_gain_db, q)
    } else {
        let gain_db = (EQ_MAX_GAIN_DB - ty * (EQ_MAX_GAIN_DB - EQ_MIN_GAIN_DB))
            .clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
        (freq_hz, gain_db, current_q)
    }
}

/// Computes normalized `(tx, ty)` handle coordinates in `0.0..=1.0` for an EQ band (ADR 0057).
#[must_use]
pub fn eq_band_handle_norm_pos(band: EqBandConfig) -> (f32, f32) {
    let b = band.clamped();
    let tx = eq_freq_to_norm_x(b.freq_hz);
    let ty = if eq_band_uses_q_vertical_axis(b.filter_type) {
        let min_q_log = EQ_MIN_Q.ln();
        let max_q_log = EQ_MAX_Q.ln();
        ((max_q_log - b.q.ln()) / (max_q_log - min_q_log)).clamp(0.0, 1.0)
    } else {
        ((EQ_MAX_GAIN_DB - b.gain_db) / (EQ_MAX_GAIN_DB - EQ_MIN_GAIN_DB)).clamp(0.0, 1.0)
    };
    (tx, ty)
}

/// Parses a user-entered EQ frequency string (e.g. `"200"` or `"120.5"`) into a clamped Hz value (ADR 0057).
#[must_use]
pub fn parse_eq_freq_input(text: &str) -> Option<f32> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let val: f32 = trimmed.parse().ok()?;
    if !val.is_finite() {
        return None;
    }
    Some(val.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ))
}

pub(in crate::app) fn paint_eq_curve_canvas(
    bounds: Bounds<Pixels>,
    eq: &ParametricEqConfig,
    sample_rate_hz: f32,
    selected_band: usize,
    cache: &mut EqCurveCache,
    window: &mut Window,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if w <= 2.0 || h <= 2.0 {
        return;
    }
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let mid_y = y0 + h * 0.5;
    let db_to_y = |db: f32| -> f32 {
        let clamped = db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
        let norm = (EQ_MAX_GAIN_DB - clamped) / (EQ_MAX_GAIN_DB - EQ_MIN_GAIN_DB);
        y0 + norm * h
    };

    // Horizontal dB grid lines (+12, 0, -12 dB)
    for db in [12.0_f32, 0.0, -12.0] {
        let gy = db_to_y(db);
        let color = if db == 0.0 {
            BORDER_SUBTLE
        } else {
            EQ_GRID_MINOR
        };
        window.paint_quad(quad(
            Bounds {
                origin: point(px(x0), px(gy)),
                size: size(px(w), px(1.0)),
            },
            gpui::Corners::default(),
            rgb(color),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
    }

    // Vertical logarithmic frequency grid lines (internal 1-2-5 ticks, excluding 20 Hz and 20 kHz edges)
    for tick in EQ_FREQ_AXIS_TICKS
        .iter()
        .filter(|t| t.align == EqAxisLabelAlign::Center)
    {
        let gx = x0 + eq_freq_to_norm_x(tick.freq_hz) * w;
        let color = if tick.is_major {
            BORDER_SUBTLE
        } else {
            EQ_GRID_MINOR
        };
        window.paint_quad(quad(
            Bounds {
                origin: point(px(gx), px(y0)),
                size: size(px(1.0), px(h)),
            },
            gpui::Corners::default(),
            rgb(color),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
    }

    // Sample combined EQ magnitude response via cache and paint columns via paint_quad (ADR 0181).
    let samples = cache.get_or_compute(eq, sample_rate_hz, w);
    let count = samples.len();
    let col_w = (w / count as f32).max(1.0);
    let curve_color = if eq.bypass {
        EQ_CURVE_BYPASS
    } else {
        EQ_CURVE_ACTIVE
    };
    let fill_color = if eq.bypass {
        EQ_CURVE_BYPASS_FILL
    } else {
        EQ_CURVE_ACTIVE_FILL
    };

    for (i, sample) in samples.iter().enumerate() {
        let cx = x0 + i as f32 * col_w;
        let cy = db_to_y(sample.gain_db);
        let (fill_top, fill_h) = if cy <= mid_y {
            (cy, (mid_y - cy).max(1.0))
        } else {
            (mid_y, (cy - mid_y).max(1.0))
        };
        window.paint_quad(quad(
            Bounds {
                origin: point(px(cx), px(fill_top)),
                size: size(px(col_w), px(fill_h)),
            },
            gpui::Corners::default(),
            rgba(fill_color),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
        window.paint_quad(quad(
            Bounds {
                origin: point(px(cx), px((cy - 1.0).clamp(y0, y0 + h - 2.0))),
                size: size(px(col_w), px(2.0)),
            },
            gpui::Corners::default(),
            rgb(curve_color),
            gpui::Edges::default(),
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
    }

    // Paint band handles as small quads (selected bands use enlarged diameter + double ring per ADR 0198).
    for (idx, band) in eq.bands.iter().take(MAX_EQ_BANDS).enumerate() {
        if !band.enabled {
            continue;
        }
        let spec = eq_band_handle_visual_spec(idx == selected_band);
        let half = spec.diameter_px / 2.0;
        let (ntx, nty) = eq_band_handle_norm_pos(*band);
        let hx = (x0 + ntx * w - half).clamp(x0, x0 + w - spec.diameter_px);
        let hy = (y0 + nty * h - half).clamp(y0, y0 + h - spec.diameter_px);
        if spec.outer_border_width_px > 0.0
            && let Some(outer_color) = spec.outer_border_color
        {
            let ow = spec.outer_border_width_px;
            let outer_d = spec.diameter_px + ow * 2.0;
            window.paint_quad(quad(
                Bounds {
                    origin: point(px(hx - ow), px(hy - ow)),
                    size: size(px(outer_d), px(outer_d)),
                },
                gpui::Corners::all(px(outer_d / 2.0)),
                rgb(outer_color),
                gpui::Edges::default(),
                gpui::transparent_black(),
                gpui::BorderStyle::Solid,
            ));
        }
        let (inner_bw, inner_bc) = if spec.inner_border_width_px > 0.0 {
            (
                spec.inner_border_width_px,
                spec.inner_border_color
                    .map_or_else(gpui::transparent_black, |c| rgb(c).into()),
            )
        } else {
            (0.0, gpui::transparent_black())
        };
        window.paint_quad(quad(
            Bounds {
                origin: point(px(hx), px(hy)),
                size: size(px(spec.diameter_px), px(spec.diameter_px)),
            },
            gpui::Corners::all(px(half)),
            rgb(spec.fill_color),
            gpui::Edges::all(px(inner_bw)),
            inner_bc,
            gpui::BorderStyle::Solid,
        ));
    }
}

impl VoxidApp {
    /// Applies an updated [`ParametricEqConfig`] to Master EQ and the engine (ADR 0040, ADR 0073).
    pub fn apply_active_eq_config(&mut self, eq: ParametricEqConfig) {
        self.commit_config_live(crate::state_actions::StateAction::SetMasterEq { eq });
    }

    /// Updates a specific band (initializing default 4-band EQ if empty) and syncs to config/runtime (ADR 0040).
    pub fn update_active_eq_band(&mut self, band_idx: usize, f: impl FnOnce(&mut EqBandConfig)) {
        if band_idx >= MAX_EQ_BANDS {
            return;
        }
        let mut eq = self.active_eq_config();
        if eq.bands.is_empty() {
            eq = ParametricEqConfig::default_4band();
        }
        while eq.bands.len() <= band_idx && eq.bands.len() < MAX_EQ_BANDS {
            eq.bands.push(EqBandConfig::default());
        }
        if let Some(band) = eq.bands.get_mut(band_idx) {
            f(band);
            *band = band.clamped();
        }
        self.apply_active_eq_config(eq);
    }

    /// Toggles bypass on the active EQ (ADR 0040).
    pub fn toggle_active_eq_bypass(&mut self) {
        let mut eq = self.active_eq_config();
        eq.bypass = !eq.bypass;
        self.apply_active_eq_config(eq);
    }

    /// Appends a new peaking band (up to `MAX_EQ_BANDS`) to the active EQ (ADR 0040).
    pub fn add_active_eq_band(&mut self) -> bool {
        let mut eq = self.active_eq_config();
        if eq.bands.is_empty() {
            eq = ParametricEqConfig::default_4band();
            self.apply_active_eq_config(eq);
            return true;
        }
        if eq.bands.len() >= MAX_EQ_BANDS {
            return false;
        }
        eq.bands.push(EqBandConfig::default());
        self.eq_selected_band = eq.bands.len() - 1;
        self.apply_active_eq_config(eq);
        true
    }

    /// Removes the specified band from the active EQ (ADR 0040).
    pub fn remove_active_eq_band(&mut self, band_idx: usize) -> bool {
        let mut eq = self.active_eq_config();
        if band_idx >= eq.bands.len() {
            return false;
        }
        eq.bands.remove(band_idx);
        if self.eq_selected_band >= eq.bands.len() {
            self.eq_selected_band = eq.bands.len().saturating_sub(1);
        }
        self.apply_active_eq_config(eq);
        true
    }

    /// Returns the active `VoiceConversion` node for the right-pane Voice Conversion panel (ADR 0046).
    #[must_use]
    pub fn active_voice_conversion_node(&self) -> Option<voxid::config::GraphNodeConfig> {
        let cfg = self.config_snapshot();
        let graph = cfg.graph.as_ref()?;
        let ordered = graph
            .validate_and_sort(&cfg.inputs, &cfg.outputs)
            .unwrap_or_else(|_| graph.nodes.iter().map(|n| n.id.clone()).collect());
        resolve_active_voice_conversion_node(graph, self.state.graph_selection.as_ref(), &ordered)
            .cloned()
    }

    pub(in crate::app) fn render_eq_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = plan_shell_reflow_layout(
            self.layout.last_viewport_size().0,
            self.layout.last_viewport_size().1,
        )
        .mode
            == ReflowMode::SinglePane;
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_RENDER_EQ_PANEL);
        let eq = self.active_eq_config();
        let sr = self.state.audio_status.sample_rate_hz.max(1) as f32;
        let selected_band = self.eq_selected_band.min(eq.bands.len().saturating_sub(1));

        let legacy_eq_count = self.active_legacy_device_eq_count();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Master EQ"),
                    )
                    .when(legacy_eq_count > 0, |el| {
                        el.child(
                            div()
                                .id("eq-legacy-device-badge")
                                .debug_selector(|| "eq-legacy-device-badge".to_string())
                                .px_1()
                                .rounded_sm()
                                .bg(rgb(BG_WARN_SURFACE))
                                .border_1()
                                .border_color(rgb(ACCENT_AMBER))
                                .text_xs()
                                .text_color(rgb(TEXT_WARN))
                                .child(format!("Device EQ Active ({legacy_eq_count})")),
                        )
                        .child(
                            small_toggle("eq-legacy-device-clear", "Clear", false)
                                .debug_selector(|| "eq-legacy-device-clear".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_all_legacy_device_eq_with_undo();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        small_toggle("eq-bypass", "Bypass", eq.bypass).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.toggle_active_eq_bypass();
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        small_toggle_with_icon(
                            "eq-add-band",
                            render_svg_icon(IconKind::Plus, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                            "Band",
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.add_active_eq_band();
                            cx.notify();
                        })),
                    )
                    .child(
                        small_toggle_with_icon(
                            "eq-rem-band",
                            render_svg_icon(IconKind::Minus, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                            "Band",
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_active_eq_band(selected_band);
                            cx.notify();
                        })),
                    ),
            );

        let eq_for_canvas = eq.clone();
        let eq_curve_cache = Rc::clone(&self.eq_curve_cache);
        let bounds_cell_paint = Rc::clone(&self.eq_curve_bounds);
        let curve_box = div()
            .id("eq-curve-box")
            .w_full()
            .flex_1()
            .min_h(px(EQ_CURVE_MIN_HEIGHT_PX))
            .rounded_sm()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(0x10131a))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    if this.layout.pane_height_drag().is_some() {
                        return;
                    }
                    let Some(bounds) = *this.eq_curve_bounds.borrow() else {
                        return;
                    };
                    let eq_now = this.active_eq_config();
                    if eq_now.bands.is_empty() {
                        return;
                    }
                    let w: f32 = bounds.size.width.into();
                    let h: f32 = bounds.size.height.into();
                    if w <= 2.0 || h <= 2.0 {
                        return;
                    }
                    let x0: f32 = bounds.origin.x.into();
                    let y0: f32 = bounds.origin.y.into();
                    let mx: f32 = event.position.x.into();
                    let my: f32 = event.position.y.into();
                    let mut best_idx = this.eq_selected_band.min(eq_now.bands.len() - 1);
                    let mut best_dist = f32::MAX;
                    for (idx, b) in eq_now.bands.iter().enumerate() {
                        let (ntx, nty) = eq_band_handle_norm_pos(*b);
                        let bx = x0 + ntx * w;
                        let by = y0 + nty * h;
                        let d2 = (mx - bx) * (mx - bx) + (my - by) * (my - by);
                        if d2 < best_dist {
                            best_dist = d2;
                            best_idx = idx;
                        }
                    }
                    this.eq_selected_band = best_idx;
                    this.eq_dragging_band = Some(best_idx);
                    if let Some((tx, ty)) = Self::eq_curve_norm_from_pos(bounds, event.position) {
                        this.update_active_eq_band(best_idx, |b| {
                            let (freq, gain, q) = eq_curve_drag_params_from_norm(
                                b.filter_type,
                                tx,
                                ty,
                                b.gain_db,
                                b.q,
                            );
                            b.freq_hz = freq;
                            b.gain_db = gain;
                            b.q = q;
                        });
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    if this.layout.pane_height_drag().is_some() {
                        return;
                    }
                    let Some(band_idx) = this.eq_dragging_band else {
                        return;
                    };
                    if event.pressed_button != Some(MouseButton::Left) {
                        this.eq_dragging_band = None;
                        return;
                    }
                    let Some(bounds) = *this.eq_curve_bounds.borrow() else {
                        return;
                    };
                    if let Some((tx, ty)) = Self::eq_curve_norm_from_pos(bounds, event.position) {
                        this.update_active_eq_band(band_idx, |b| {
                            let (freq, gain, q) = eq_curve_drag_params_from_norm(
                                b.filter_type,
                                tx,
                                ty,
                                b.gain_db,
                                b.q,
                            );
                            b.freq_hz = freq;
                            b.gain_db = gain;
                            b.q = q;
                        });
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.eq_dragging_band = None;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.eq_dragging_band = None;
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        *bounds_cell_paint.borrow_mut() = Some(bounds);
                        paint_eq_curve_canvas(
                            bounds,
                            &eq_for_canvas,
                            sr,
                            selected_band,
                            &mut eq_curve_cache.borrow_mut(),
                            window,
                        );
                    },
                )
                .size_full(),
            );

        let mut band_pills = div().flex().items_center().gap_1().flex_wrap();
        if eq.bands.is_empty() {
            band_pills = band_pills.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("Flat (click + Band to initialize 4-band EQ)"),
            );
        } else {
            for (idx, band) in eq.bands.iter().enumerate() {
                let label = format!("B{} {:.0}Hz", idx + 1, band.freq_hz);
                band_pills = band_pills.child(
                    pill_button(
                        SharedString::from(format!("eq-band-sel-{idx}")),
                        label,
                        idx == selected_band,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.eq_selected_band = idx;
                        cx.notify();
                    })),
                );
            }
        }

        let band_controls = if let Some(band) = eq.bands.get(selected_band).copied() {
            let mut type_buttons = div().flex().items_center().gap_1();
            for (id, label, ft) in [
                ("eq-type-hpf", "HPF", EqFilterType::HighPass),
                ("eq-type-low", "Low", EqFilterType::LowShelf),
                ("eq-type-peak", "Peak", EqFilterType::Peaking),
                ("eq-type-high", "High", EqFilterType::HighShelf),
                ("eq-type-lpf", "LPF", EqFilterType::LowPass),
            ] {
                type_buttons =
                    type_buttons.child(pill_button(id, label, band.filter_type == ft).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.set_active_eq_band_type(selected_band, ft);
                            cx.notify();
                        }),
                    ));
            }

            let slope_controls = if eq_band_uses_q_vertical_axis(band.filter_type) {
                let active_slope = normalize_eq_slope(band.slope_db_oct);
                let mut slope_row = div().flex().items_center().gap_1();
                for (id, label, slope) in [
                    ("eq-slope-12", "12dB", 12_u8),
                    ("eq-slope-24", "24dB", 24_u8),
                    ("eq-slope-48", "48dB", 48_u8),
                ] {
                    slope_row =
                        slope_row.child(pill_button(id, label, active_slope == slope).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.set_active_eq_band_slope(selected_band, slope);
                                cx.notify();
                            }),
                        ));
                }
                Some(slope_row)
            } else {
                None
            };

            let freq_value_widget = if let Some((edit_idx, ref buf, ref focus_handle)) =
                self.eq_freq_input
                && edit_idx == selected_band
            {
                apply_control_height(div(), 1.0)
                    .id("eq-freq-input")
                    .debug_selector(|| "eq-freq-input".to_string())
                    .role(gpui::Role::TextInput)
                    .accessibility_id("eq-freq-input")
                    .aria_label("EQ Frequency Hz")
                    .aria_value(buf.clone())
                    .px_2()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .rounded_sm()
                    .bg(rgb(BG_TRACK))
                    .border_1()
                    .border_color(rgb(ACCENT_BLUE))
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .track_focus(focus_handle)
                    .on_scroll(cx.listener(|this, _, _, cx| {
                        if this.dismiss_tooltip() {
                            cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        this.handle_eq_freq_input_key_down(event, cx);
                    }))
                    .child(format!("{buf}|"))
                    .into_any_element()
            } else {
                apply_control_height(div(), 1.0)
                    .id("eq-freq-edit-btn")
                    .debug_selector(|| "eq-freq-edit-btn".to_string())
                    .min_w(px(WCAG_TARGET_MIN_PX))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.begin_eq_freq_input(selected_band, band.freq_hz, window, cx);
                        cx.notify();
                    }))
                    .child(format!("{:.0} Hz", band.freq_hz))
                    .into_any_element()
            };

            let mut freq_presets = div().flex().items_center().gap_1();
            for (id, label, preset_hz) in [
                ("eq-freq-preset-80", "80Hz", 80.0_f32),
                ("eq-freq-preset-120", "120Hz", 120.0_f32),
                ("eq-freq-preset-200", "200Hz", 200.0_f32),
            ] {
                let active = (band.freq_hz - preset_hz).abs() < 0.5;
                freq_presets = freq_presets.child(pill_button(id, label, active).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.set_active_eq_band_freq(selected_band, preset_hz);
                        cx.notify();
                    }),
                ));
            }

            div()
                .flex()
                .items_center()
                .gap_2()
                .flex_wrap()
                .child(
                    small_toggle(
                        "eq-band-en",
                        if band.enabled { "On" } else { "Off" },
                        band.enabled,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_active_eq_band(selected_band, |b| b.enabled = !b.enabled);
                        cx.notify();
                    })),
                )
                .child(type_buttons)
                .children(slope_controls)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-freq-dn", "Freq-", false)
                                .debug_selector(|| "eq-freq-dn".to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.freq_hz = (b.freq_hz * 0.85)
                                            .clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ);
                                    });
                                    cx.notify();
                                })),
                            "eq-freq-dn",
                            "Freq-",
                            cx,
                        ))
                        .child(freq_value_widget)
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-freq-up", "Freq+", false)
                                .debug_selector(|| "eq-freq-up".to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.freq_hz = (b.freq_hz * 1.18)
                                            .clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ);
                                    });
                                    cx.notify();
                                })),
                            "eq-freq-up",
                            "Freq+",
                            cx,
                        ))
                        .child(freq_presets),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-gain-dn", "Gain-", false)
                                .debug_selector(|| "eq-gain-dn".to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.gain_db =
                                            (b.gain_db - 1.5).clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
                                    });
                                    cx.notify();
                                })),
                            "eq-gain-dn",
                            "Gain-",
                            cx,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(format!("{:+.1} dB", band.gain_db)),
                        )
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-gain-up", "Gain+", false)
                                .debug_selector(|| "eq-gain-up".to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.gain_db =
                                            (b.gain_db + 1.5).clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB);
                                    });
                                    cx.notify();
                                })),
                            "eq-gain-up",
                            "Gain+",
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-q-dn", "Q-", false)
                                .debug_selector(|| "eq-q-dn".to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.q = (b.q * 0.8).clamp(EQ_MIN_Q, EQ_MAX_Q);
                                    });
                                    cx.notify();
                                })),
                            "eq-q-dn",
                            "Q-",
                            cx,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(format!("Q {:.2}", band.q)),
                        )
                        .child(with_abbreviated_tooltip(
                            small_toggle("eq-q-up", "Q+", false)
                                .debug_selector(|| "eq-q-up".to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_active_eq_band(selected_band, |b| {
                                        b.q = (b.q * 1.25).clamp(EQ_MIN_Q, EQ_MAX_Q);
                                    });
                                    cx.notify();
                                })),
                            "eq-q-up",
                            "Q+",
                            cx,
                        )),
                )
                .into_any_element()
        } else {
            div().into_any_element()
        };

        let desired_h = clamp_eq_panel_height(self.layout.eq_panel_height_px());
        let effective_h = match *self.layout.center_pane_bounds().borrow() {
            Some(b) => effective_panel_height(
                desired_h,
                EQ_PANEL_HEIGHT_MIN_PX,
                (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0),
                MAIN_PANE_MIN_HEIGHT_PX,
            ),
            None => desired_h,
        };

        let axis_width_px = if let Some(bounds) = *self.eq_curve_bounds.borrow() {
            f32::from(bounds.size.width)
        } else if let Some(center_bounds) = *self.layout.center_pane_bounds().borrow() {
            (f32::from(center_bounds.size.width) - 18.0).max(0.0)
        } else {
            320.0
        };
        let mut axis_inner = div()
            .id("eq-freq-axis-inner")
            .debug_selector(|| "eq-freq-axis-inner".to_string())
            .relative()
            .w_full()
            .min_h(gpui::rems(0.75 * crate::ui::tokens::LINE_HEIGHT_MIN_RATIO));
        for p in plan_eq_freq_axis_labels_scaled(
            axis_width_px,
            self.layout.ui_text_scale(),
            Some(crate::ui::TextSpacingSpec::wcag_minimum()),
        ) {
            let label_el = match p.align {
                EqAxisLabelAlign::Left => div()
                    .absolute()
                    .left(px(0.0))
                    .top_0()
                    .text_xs()
                    .line_height(gpui::relative(crate::ui::tokens::LINE_HEIGHT_MIN_RATIO))
                    .text_color(rgb(TEXT_MUTED))
                    .child(p.label),
                EqAxisLabelAlign::Right => div()
                    .absolute()
                    .right(px(0.0))
                    .top_0()
                    .text_xs()
                    .line_height(gpui::relative(crate::ui::tokens::LINE_HEIGHT_MIN_RATIO))
                    .text_color(rgb(TEXT_MUTED))
                    .child(p.label),
                EqAxisLabelAlign::Center => div()
                    .absolute()
                    .left(px(p.left_px))
                    .top_0()
                    .w(px(p.right_px - p.left_px))
                    .flex()
                    .justify_center()
                    .text_xs()
                    .line_height(gpui::relative(crate::ui::tokens::LINE_HEIGHT_MIN_RATIO))
                    .text_color(rgb(TEXT_MUTED))
                    .child(p.label),
            };
            axis_inner = axis_inner.child(label_el);
        }
        let freq_axis = div()
            .id("eq-freq-axis")
            .debug_selector(|| "eq-freq-axis".to_string())
            .w_full()
            .min_h(gpui::rems(1.5))
            .flex_shrink_0()
            .px(px(1.0))
            .py(px(2.0))
            .child(axis_inner);
        let curve_section = div()
            .w_full()
            .flex_1()
            .min_h(px(64.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(curve_box)
            .child(freq_axis);

        let panel = div()
            .id("eq-panel")
            .debug_selector(|| "eq-panel".to_string())
            .w_full()
            .flex_shrink_0()
            .border_t_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_PANEL))
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(header)
            .child(curve_section)
            .child(band_pills)
            .child(band_controls);
        if narrow {
            panel.min_h(px(EQ_PANEL_HEIGHT_MIN_PX))
        } else {
            panel.h(px(effective_h)).overflow_hidden()
        }
    }
}
