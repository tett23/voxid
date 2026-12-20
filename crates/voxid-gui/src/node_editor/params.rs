//! `params` submodule of the node editor (root ADR 0178).

use super::*;

pub(crate) fn node_param_f64(node: &GraphNodeConfig, key: &str, default: f64) -> f64 {
    node.params
        .get(key)
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

pub(super) fn node_voice_mode(node: &GraphNodeConfig) -> VoiceTuningMode {
    match node.params.get("voice_tuning_mode") {
        Some(toml::Value::String(s)) => {
            VoiceTuningMode::parse(s).unwrap_or(VoiceTuningMode::Manual)
        }
        Some(toml::Value::Float(f)) => VoiceTuningMode::from_param_f32(*f as f32),
        Some(toml::Value::Integer(i)) => VoiceTuningMode::from_param_f32(*i as f32),
        _ => VoiceTuningMode::Manual,
    }
}

pub(super) fn node_voice_latency_mode(node: &GraphNodeConfig) -> VoiceConversionLatencyMode {
    match node.params.get("latency_mode") {
        Some(toml::Value::String(s)) => {
            VoiceConversionLatencyMode::parse(s).unwrap_or(VoiceConversionLatencyMode::Standard)
        }
        Some(toml::Value::Float(f)) => VoiceConversionLatencyMode::from_param_f32(*f as f32),
        Some(toml::Value::Integer(i)) => VoiceConversionLatencyMode::from_param_f32(*i as f32),
        _ => VoiceConversionLatencyMode::Standard,
    }
}

pub(super) fn node_binaural_mode(node: &GraphNodeConfig) -> BinauralMode {
    match node.params.get("binaural_mode") {
        Some(toml::Value::String(s)) => BinauralMode::parse(s).unwrap_or(BinauralMode::ItdIld),
        Some(toml::Value::Float(f)) => BinauralMode::from_param_f32(*f as f32),
        Some(toml::Value::Integer(i)) => BinauralMode::from_param_f32(*i as f32),
        _ => BinauralMode::ItdIld,
    }
}

/// Converts local 2D pad coordinates `(local_x, local_y)` into `(azimuth_deg, distance_m)`.
#[must_use]
pub fn binaural_pad_pos_to_polar(
    local_x: f32,
    local_y: f32,
    width: f32,
    height: f32,
) -> (f32, f32) {
    let w = width.max(1.0);
    let h = height.max(1.0);
    let cx = w * 0.5;
    let cy = h * 0.5;
    let r_max = (0.44 * w.min(h)).max(1.0);
    let dx = local_x - cx;
    let dy = cy - local_y;
    let az = if dx == 0.0 && dy == 0.0 {
        0.0
    } else {
        wrap_azimuth_deg(dx.atan2(dy) * 180.0 / PI)
    };
    let r_norm = (dx.hypot(dy) / r_max).clamp(0.0, 1.0);
    let dist = (BINAURAL_MIN_DISTANCE_M
        * (BINAURAL_MAX_DISTANCE_M / BINAURAL_MIN_DISTANCE_M).powf(r_norm))
    .clamp(BINAURAL_MIN_DISTANCE_M, BINAURAL_MAX_DISTANCE_M);
    (az, dist)
}

/// Converts `(azimuth_deg, distance_m)` into normalized 2D pad coordinates `(norm_x, norm_y)` in `0..=1`.
#[must_use]
pub fn binaural_polar_to_pad_norm(azimuth_deg: f32, distance_m: f32) -> (f32, f32) {
    let az_rad = wrap_azimuth_deg(azimuth_deg) * (PI / 180.0);
    let d = distance_m.clamp(BINAURAL_MIN_DISTANCE_M, BINAURAL_MAX_DISTANCE_M);
    let r_norm = ((d / BINAURAL_MIN_DISTANCE_M).ln()
        / (BINAURAL_MAX_DISTANCE_M / BINAURAL_MIN_DISTANCE_M).ln())
    .clamp(0.0, 1.0);
    let nx = (0.5 + 0.44 * r_norm * az_rad.sin()).clamp(0.0, 1.0);
    let ny = (0.5 - 0.44 * r_norm * az_rad.cos()).clamp(0.0, 1.0);
    (nx, ny)
}

pub(super) fn paint_binaural_pad(
    bounds: Bounds<Pixels>,
    az_deg: f32,
    dist_m: f32,
    yaw_deg: f32,
    window: &mut Window,
) {
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let cx = x0 + w * 0.5;
    let cy = y0 + h * 0.5;
    let r_max = 0.44 * w.min(h);

    // Concentric distance rings at 1 m, 5 m, 20 m
    for ring_dist in [1.0_f32, 5.0, 20.0] {
        let r_norm = ((ring_dist / BINAURAL_MIN_DISTANCE_M).ln()
            / (BINAURAL_MAX_DISTANCE_M / BINAURAL_MIN_DISTANCE_M).ln())
        .clamp(0.0, 1.0);
        let radius = r_max * r_norm;
        let mut pb = PathBuilder::stroke(px(1.0));
        const SEGMENTS: usize = 36;
        for s in 0..=SEGMENTS {
            let ang = (s as f32 / SEGMENTS as f32) * 2.0 * PI;
            let pt = point(px(cx + radius * ang.sin()), px(cy - radius * ang.cos()));
            if s == 0 {
                pb.move_to(pt);
            } else {
                pb.line_to(pt);
            }
        }
        if let Ok(path) = pb.build() {
            window.paint_path(path, rgb(BINAURAL_RING_COLOR));
        }
    }

    // Diagonal & cardinal guide lines
    for deg in [0.0_f32, 45.0, 90.0, 135.0] {
        let rad = deg * (PI / 180.0);
        let dx = r_max * rad.sin();
        let dy = r_max * rad.cos();
        let mut pb = PathBuilder::stroke(px(1.0));
        pb.move_to(point(px(cx - dx), px(cy + dy)));
        pb.line_to(point(px(cx + dx), px(cy - dy)));
        if let Ok(path) = pb.build() {
            window.paint_path(path, rgb(BINAURAL_GUIDE_COLOR));
        }
    }

    // Microphone front reference ray
    let yaw_rad = wrap_azimuth_deg(yaw_deg) * (PI / 180.0);
    let mut ref_pb = PathBuilder::stroke(px(1.5));
    ref_pb.move_to(point(px(cx), px(cy)));
    ref_pb.line_to(point(
        px(cx + r_max * yaw_rad.sin()),
        px(cy - r_max * yaw_rad.cos()),
    ));
    if let Ok(path) = ref_pb.build() {
        window.paint_path(path, rgb(ACCENT_GREEN));
    }

    // Listener head center dot
    window.paint_quad(quad(
        Bounds::new(point(px(cx - 4.0), px(cy - 4.0)), size(px(8.0), px(8.0))),
        px(4.0),
        rgb(TEXT_MUTED),
        px(0.0),
        rgb(0),
        gpui::BorderStyle::Solid,
    ));

    // Source position line & dot
    let (nx, ny) = binaural_polar_to_pad_norm(az_deg, dist_m);
    let sx = x0 + nx * w;
    let sy = y0 + ny * h;
    let mut src_pb = PathBuilder::stroke(px(1.5));
    src_pb.move_to(point(px(cx), px(cy)));
    src_pb.line_to(point(px(sx), px(sy)));
    if let Ok(path) = src_pb.build() {
        window.paint_path(path, rgb(ACCENT_BLUE));
    }
    window.paint_quad(quad(
        Bounds::new(point(px(sx - 5.0), px(sy - 5.0)), size(px(10.0), px(10.0))),
        px(5.0),
        rgb(ACCENT_AMBER),
        px(1.0),
        rgb(0xffffff),
        gpui::BorderStyle::Solid,
    ));
}

pub(super) fn paint_binaural_elev_bar(bounds: Bounds<Pixels>, elev_deg: f32, window: &mut Window) {
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();

    // Horizon (0°) center tick
    let mid_y = y0 + h * 0.5;
    let mut mid_pb = PathBuilder::stroke(px(1.0));
    mid_pb.move_to(point(px(x0 + 2.0), px(mid_y)));
    mid_pb.line_to(point(px(x0 + w - 2.0), px(mid_y)));
    if let Ok(path) = mid_pb.build() {
        window.paint_path(path, rgb(BORDER_SUBTLE));
    }

    // Current elevation knob
    let norm_y = (0.5 - (elev_deg.clamp(-90.0, 90.0) / 180.0)).clamp(0.0, 1.0);
    let ky = y0 + norm_y * h;
    window.paint_quad(quad(
        Bounds::new(
            point(px(x0 + 3.0), px((ky - 4.0).clamp(y0 + 1.0, y0 + h - 9.0))),
            size(px((w - 6.0).max(4.0)), px(8.0)),
        ),
        px(3.0),
        rgb(ACCENT_AMBER),
        px(0.0),
        rgb(0),
        gpui::BorderStyle::Solid,
    ));
}

pub(super) fn dsp_node_param_range_opt(kind: GraphNodeKind, key: &str) -> Option<(f64, f64)> {
    match (kind, key) {
        (GraphNodeKind::GainPan, "gain_db") => Some((-120.0, 24.0)),
        (GraphNodeKind::GainPan, "pan") => Some((-1.0, 1.0)),
        (GraphNodeKind::Delay, "delay_ms") => Some((0.0, 500.0)),
        (GraphNodeKind::Compressor, "threshold_db") => Some((-60.0, 0.0)),
        (GraphNodeKind::Compressor, "ratio") => Some((1.0, 20.0)),
        (GraphNodeKind::Compressor, "attack_ms") => Some((0.1, 200.0)),
        (GraphNodeKind::Compressor, "release_ms") => Some((5.0, 1000.0)),
        (GraphNodeKind::Compressor, "makeup_db") => Some((-12.0, 24.0)),
        (GraphNodeKind::Limiter, "ceiling_db") => Some((-24.0, 0.0)),
        (GraphNodeKind::Limiter, "release_ms") => Some((5.0, 500.0)),
        (GraphNodeKind::NoiseGate, "threshold_db") => Some((-90.0, 0.0)),
        (GraphNodeKind::NoiseGate, "attack_ms") => Some((0.1, 100.0)),
        (GraphNodeKind::NoiseGate, "release_ms") => Some((5.0, 1000.0)),
        (GraphNodeKind::Equalizer, "low_gain_db" | "mid_gain_db" | "high_gain_db") => {
            Some((-18.0, 18.0))
        }
        (GraphNodeKind::NoiseSuppressor, "strength") => Some((0.0, 1.0)),
        (GraphNodeKind::NoiseSuppressor, "threshold_db") => Some((-90.0, 0.0)),
        (GraphNodeKind::VoiceConversion, "pitch_semitones" | "formant_shift_st") => {
            Some((-12.0, 12.0))
        }
        (GraphNodeKind::VoiceConversion, "stereo_width_pct") => Some((0.0, 200.0)),
        (GraphNodeKind::VoiceConversion, "mix_pct" | "breathiness_pct") => Some((0.0, 100.0)),
        (GraphNodeKind::VoiceConversion, "spectral_tilt_db") => Some((-6.0, 6.0)),
        (GraphNodeKind::BinauralPanner, "azimuth_deg" | "reference_yaw_deg") => {
            Some((-180.0, 180.0))
        }
        (GraphNodeKind::BinauralPanner, "elevation_deg") => Some((-90.0, 90.0)),
        (GraphNodeKind::BinauralPanner, "distance_m") => Some((0.2, 20.0)),
        (GraphNodeKind::Reverb, "room_size" | "damping" | "stereo_width") => Some((0.0, 1.0)),
        (GraphNodeKind::Reverb, "pre_delay_ms") => Some((0.0, 200.0)),
        (GraphNodeKind::Reverb, "low_cut_hz") => Some((20.0, 500.0)),
        (GraphNodeKind::Reverb, "mix_pct") => Some((0.0, 100.0)),
        (
            GraphNodeKind::VoiceIsolation,
            "ns_strength" | "aec_strength" | "residual_echo_suppression",
        ) => Some((0.0, 1.0)),
        (GraphNodeKind::VoiceIsolation, "aec_delay_ms") => Some((0.0, 200.0)),
        (GraphNodeKind::VoiceIsolation, "voice_gate_threshold_db") => Some((-90.0, -20.0)),
        _ => None,
    }
}

/// Returns the valid `(min, max)` parameter range for a DSP node parameter (ADR 0066).
#[must_use]
pub fn dsp_node_param_range(kind: GraphNodeKind, key: &str) -> (f64, f64) {
    dsp_node_param_range_opt(kind, key).unwrap_or((0.0, 1.0))
}

/// Returns the slider drag step size for a DSP node parameter (ADR 0066).
#[must_use]
pub fn dsp_param_slider_step(kind: GraphNodeKind, key: &str) -> f64 {
    match (kind, key) {
        (GraphNodeKind::GainPan, "gain_db") => 0.5,
        (GraphNodeKind::GainPan, "pan") => 0.01,
        (GraphNodeKind::Delay, "delay_ms") => 1.0,
        (GraphNodeKind::Compressor, "threshold_db") => 1.0,
        (GraphNodeKind::Compressor, "ratio") => 0.1,
        (GraphNodeKind::Compressor, "attack_ms") => 0.1,
        (GraphNodeKind::Compressor, "release_ms") => 1.0,
        (GraphNodeKind::Compressor, "makeup_db") => 0.1,
        (GraphNodeKind::Limiter, "ceiling_db") => 0.1,
        (GraphNodeKind::Limiter, "release_ms") => 1.0,
        (GraphNodeKind::NoiseGate, "threshold_db") => 1.0,
        (GraphNodeKind::NoiseGate, "attack_ms") => 0.1,
        (GraphNodeKind::NoiseGate, "release_ms") => 1.0,
        (GraphNodeKind::Equalizer, "low_gain_db" | "mid_gain_db" | "high_gain_db") => 0.1,
        (GraphNodeKind::NoiseSuppressor, "strength") => 0.01,
        (GraphNodeKind::NoiseSuppressor, "threshold_db") => 1.0,
        (GraphNodeKind::VoiceConversion, "pitch_semitones" | "formant_shift_st") => 0.1,
        (GraphNodeKind::VoiceConversion, "stereo_width_pct" | "mix_pct" | "breathiness_pct") => 1.0,
        (GraphNodeKind::VoiceConversion, "spectral_tilt_db") => 0.1,
        (GraphNodeKind::BinauralPanner, "azimuth_deg" | "elevation_deg" | "reference_yaw_deg") => {
            1.0
        }
        (GraphNodeKind::BinauralPanner, "distance_m") => 0.1,
        (GraphNodeKind::Reverb, "room_size" | "damping" | "stereo_width") => 0.01,
        (GraphNodeKind::Reverb, "pre_delay_ms" | "mix_pct") => 1.0,
        (GraphNodeKind::Reverb, "low_cut_hz") => 5.0,
        (
            GraphNodeKind::VoiceIsolation,
            "ns_strength" | "aec_strength" | "residual_echo_suppression",
        ) => 0.01,
        (GraphNodeKind::VoiceIsolation, "aec_delay_ms" | "voice_gate_threshold_db") => 1.0,
        _ => 0.01,
    }
}

/// Converts a parameter value in `[min, max]` to a normalized ratio in `[0.0, 1.0]` (ADR 0066).
#[must_use]
pub fn param_value_to_ratio(value: f64, min: f64, max: f64) -> f64 {
    if !value.is_finite() || !min.is_finite() || !max.is_finite() || max <= min {
        return 0.0;
    }
    ((value - min) / (max - min)).clamp(0.0, 1.0)
}

/// Converts a normalized ratio in `[0.0, 1.0]` to a parameter value in `[min, max]`, snapped to `step` (ADR 0066).
#[must_use]
pub fn ratio_to_param_value(ratio: f64, min: f64, max: f64, step: f64) -> f64 {
    if !min.is_finite() || !max.is_finite() {
        return 0.0;
    }
    if max <= min || !ratio.is_finite() {
        return min;
    }
    let r = ratio.clamp(0.0, 1.0);
    let raw = min + (max - min) * r;
    let out = if step.is_finite() && step > 0.0 {
        if r <= 0.0 {
            min
        } else if r >= 1.0 {
            max
        } else {
            ((raw / step).round() * step).clamp(min, max)
        }
    } else {
        raw.clamp(min, max)
    };
    if out == 0.0 { 0.0 } else { out }
}

/// Clamps a DSP node parameter to its valid ADR 0037 / ADR 0064 / ADR 0066 range.
#[must_use]
pub fn clamp_dsp_node_param(kind: GraphNodeKind, key: &str, value: f64) -> f64 {
    let v = if value.is_finite() { value } else { 0.0 };
    if kind == GraphNodeKind::BinauralPanner && matches!(key, "azimuth_deg" | "reference_yaw_deg") {
        return f64::from(wrap_azimuth_deg(v as f32));
    }
    match dsp_node_param_range_opt(kind, key) {
        Some((min, max)) => v.clamp(min, max),
        None => v,
    }
}

/// Formats a concise parameter summary badge for DSP node cards (ADR 0037).
#[must_use]
pub fn dsp_node_param_summary(node: &GraphNodeConfig) -> Option<String> {
    match node.kind {
        GraphNodeKind::Compressor => {
            let thresh = node_param_f64(node, "threshold_db", -18.0);
            let ratio = node_param_f64(node, "ratio", 4.0);
            let ratio_str = if (ratio - ratio.round()).abs() < 0.05 {
                format!("{:.0}", ratio.round())
            } else {
                format!("{ratio:.1}")
            };
            Some(format!("{thresh:.0}dB {ratio_str}:1"))
        }
        GraphNodeKind::Limiter => {
            let ceiling = node_param_f64(node, "ceiling_db", -1.0);
            Some(format!("{ceiling:.1}dB"))
        }
        GraphNodeKind::NoiseGate => {
            let thresh = node_param_f64(node, "threshold_db", -40.0);
            Some(format!("{thresh:.0}dB"))
        }
        GraphNodeKind::Equalizer => {
            let fmt_band = |val: f64| -> String {
                let r = val.round() as i32;
                if r == 0 {
                    "0".to_string()
                } else {
                    format!("{r:+}")
                }
            };
            let low = fmt_band(node_param_f64(node, "low_gain_db", 0.0));
            let mid = fmt_band(node_param_f64(node, "mid_gain_db", 0.0));
            let high = fmt_band(node_param_f64(node, "high_gain_db", 0.0));
            Some(format!("L{low}/M{mid}/H{high}"))
        }
        GraphNodeKind::NoiseSuppressor => {
            let strength = node_param_f64(node, "strength", 0.7);
            let thresh = node_param_f64(node, "threshold_db", -35.0);
            Some(format!("{:.0}% {thresh:.0}dB", strength * 100.0))
        }
        GraphNodeKind::VoiceConversion => {
            let mode = match node_voice_mode(node) {
                VoiceTuningMode::Manual => "Manual",
                VoiceTuningMode::Sampled => "Sampled",
                VoiceTuningMode::LiveDynamic => "Live",
            };
            let pitch = node_param_f64(node, "pitch_semitones", 0.0);
            Some(format!("{mode} {pitch:+.1}st"))
        }
        GraphNodeKind::VoiceProfile => {
            let summary = node
                .params
                .get("profile_name")
                .and_then(toml::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| {
                    node.params
                        .get("profile_id")
                        .and_then(toml::Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|id| {
                            BuiltInVoicePreset::parse(id)
                                .map_or_else(|| id.to_string(), |p| p.display_name().to_string())
                        })
                })
                .unwrap_or_else(|| "(none)".to_string());
            Some(summary)
        }
        GraphNodeKind::BinauralPanner => {
            let mode_tag = match node_binaural_mode(node) {
                BinauralMode::ItdIld => "ITD",
                BinauralMode::Hrtf => "HRTF",
            };
            let az = node_param_f64(node, "azimuth_deg", 0.0) as f32;
            let yaw = node_param_f64(node, "reference_yaw_deg", 0.0) as f32;
            let dist = node_param_f64(node, "distance_m", 1.0);
            let eff = effective_binaural_azimuth_deg(az, yaw);
            let dir = BinauralDirectionPreset::from_effective_azimuth(eff).short_label();
            Some(format!("{mode_tag} {dir} {dist:.1}m"))
        }
        GraphNodeKind::Reverb => {
            let room_size = node_param_f64(node, "room_size", 0.5);
            let mix_pct = node_param_f64(node, "mix_pct", 25.0);
            Some(format!("R{:.0}% M{:.0}%", room_size * 100.0, mix_pct))
        }
        GraphNodeKind::VoiceIsolation => Some(format_voice_isolation_summary(node, false)),
        _ => None,
    }
}

/// Returns `true` if `node_id` has an enabled incoming edge targeting its `ref_in` port.
#[must_use]
pub fn node_has_ref_in_edge(graph: &AudioGraphConfig, node_id: &str) -> bool {
    graph
        .edges
        .iter()
        .any(|e| e.enabled && e.to.node_id == node_id && e.to.port == "ref_in")
}

/// Graph-aware parameter summary badge that reflects `ref_in` wiring for `VoiceIsolation`.
#[must_use]
pub fn dsp_node_param_summary_for_graph(
    node: &GraphNodeConfig,
    graph: &AudioGraphConfig,
) -> Option<String> {
    if node.kind == GraphNodeKind::VoiceIsolation {
        let ref_connected = node_has_ref_in_edge(graph, &node.id);
        return Some(format_voice_isolation_summary(node, ref_connected));
    }
    dsp_node_param_summary(node)
}

pub(super) fn node_voice_isolation_preset(node: &GraphNodeConfig) -> VoiceIsolationPreset {
    match node.params.get("preset") {
        Some(toml::Value::String(s)) => {
            VoiceIsolationPreset::parse(s).unwrap_or(VoiceIsolationPreset::Standard)
        }
        Some(val) => {
            let v = match val {
                toml::Value::Integer(i) => *i as f32,
                toml::Value::Float(f) => *f as f32,
                _ => return VoiceIsolationPreset::Standard,
            };
            VoiceIsolationPreset::from_param_f32(v)
        }
        None => VoiceIsolationPreset::Standard,
    }
}

pub(super) fn node_param_bool(node: &GraphNodeConfig, key: &str, default: bool) -> bool {
    match node.params.get(key) {
        Some(toml::Value::Boolean(b)) => *b,
        Some(toml::Value::Integer(0)) => false,
        Some(toml::Value::Integer(1)) => true,
        _ => default,
    }
}

pub(super) fn format_voice_isolation_summary(
    node: &GraphNodeConfig,
    ref_connected: bool,
) -> String {
    let preset = node_voice_isolation_preset(node);
    let defaults = preset.defaults();
    let ns_enabled = node_param_bool(node, "ns_enabled", defaults.ns_enabled);
    let aec_enabled = node_param_bool(node, "aec_enabled", defaults.aec_enabled);
    let ns_pct = (node_param_f64(node, "ns_strength", f64::from(defaults.ns_strength)) * 100.0)
        .round() as i32;
    let aec_pct = (node_param_f64(node, "aec_strength", f64::from(defaults.aec_strength)) * 100.0)
        .round() as i32;
    let mut parts = vec![preset.short_label().to_string()];
    if ns_enabled {
        parts.push(format!("NS{ns_pct}%"));
    }
    if aec_enabled && ref_connected {
        parts.push(format!("AEC{aec_pct}%"));
    }
    parts.push("10ms".to_string());
    parts.join(" ")
}

pub(super) fn kind_slug(kind: GraphNodeKind) -> &'static str {
    match kind {
        GraphNodeKind::Input => "input",
        GraphNodeKind::Output => "output",
        GraphNodeKind::GainPan => "gain",
        GraphNodeKind::Delay => "delay",
        GraphNodeKind::VoiceConversion => "vc",
        GraphNodeKind::VoiceProfile => "vp",
        GraphNodeKind::BinauralPanner => "binaural",
        GraphNodeKind::Reverb => "reverb",
        GraphNodeKind::VoiceIsolation => "voice-isolation",
        GraphNodeKind::NoiseGate => "gate",
        GraphNodeKind::NoiseSuppressor => "ns",
        GraphNodeKind::Equalizer => "eq",
        GraphNodeKind::Compressor => "comp",
        GraphNodeKind::Limiter => "lim",
        GraphNodeKind::Splitter => "split",
        GraphNodeKind::Mixer => "mix",
    }
}
