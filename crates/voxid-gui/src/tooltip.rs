//! Delayed hover tooltip state machine, abbreviated label table, and viewport clamping (ADR 0081).

/// Hover duration in milliseconds before a tooltip becomes visible.
pub const TOOLTIP_HOVER_DELAY_MS: u64 = 450;
/// Horizontal cursor offset in pixels from the anchor point to the tooltip card.
pub const TOOLTIP_CURSOR_OFFSET_X_PX: f32 = 12.0;
/// Vertical cursor offset in pixels from the anchor point to the tooltip card.
pub const TOOLTIP_CURSOR_OFFSET_Y_PX: f32 = 18.0;
/// Minimum margin in pixels from any viewport edge.
pub const TOOLTIP_EDGE_MARGIN_PX: f32 = 4.0;
/// Maximum tooltip card width in pixels.
pub const TOOLTIP_MAX_WIDTH_PX: f32 = 280.0;

/// Title and description rendered inside a tooltip overlay card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooltipContent {
    pub title: String,
    pub description: String,
}

impl TooltipContent {
    fn new(title: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            description: description.into(),
        }
    }
}

/// Phase of the delayed hover tooltip state machine.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum TooltipPhase {
    #[default]
    Hidden,
    Pending {
        target_id: String,
        content: TooltipContent,
        anchor_x: f32,
        anchor_y: f32,
        started_at_ms: u64,
    },
    Visible {
        target_id: String,
        content: TooltipContent,
        anchor_x: f32,
        anchor_y: f32,
    },
}

/// Manages hover delay timing and visibility transitions for GUI tooltips.
#[derive(Debug, Clone, Default)]
pub struct TooltipState {
    phase: TooltipPhase,
}

impl TooltipState {
    /// Returns the current tooltip phase.
    #[must_use]
    pub fn phase(&self) -> &TooltipPhase {
        &self.phase
    }

    /// Returns `(content, anchor_x, anchor_y)` when a tooltip is currently visible.
    #[must_use]
    pub fn visible_tooltip(&self) -> Option<(&TooltipContent, f32, f32)> {
        match &self.phase {
            TooltipPhase::Visible {
                content,
                anchor_x,
                anchor_y,
                ..
            } => Some((content, *anchor_x, *anchor_y)),
            TooltipPhase::Hidden | TooltipPhase::Pending { .. } => None,
        }
    }

    /// Starts or updates hover tracking for `target_id`.
    ///
    /// Returns `true` only when a visible tooltip is dismissed or replaced,
    /// requiring a redraw.
    pub fn begin_hover(
        &mut self,
        target_id: impl Into<String>,
        content: Option<TooltipContent>,
        anchor_x: f32,
        anchor_y: f32,
        now_ms: u64,
    ) -> bool {
        let Some(content) = content else {
            return self.dismiss();
        };

        let target_id = target_id.into();
        match &self.phase {
            TooltipPhase::Pending {
                target_id: existing,
                ..
            }
            | TooltipPhase::Visible {
                target_id: existing,
                ..
            } if existing == &target_id => false,
            _ => {
                let was_visible = matches!(self.phase, TooltipPhase::Visible { .. });
                self.phase = TooltipPhase::Pending {
                    target_id,
                    content,
                    anchor_x,
                    anchor_y,
                    started_at_ms: now_ms,
                };
                was_visible
            }
        }
    }

    /// Ends hover tracking when the pointer leaves `target_id`.
    ///
    /// Returns `true` only when transitioning from `Visible` to `Hidden`.
    pub fn end_hover(&mut self, target_id: &str) -> bool {
        match &self.phase {
            TooltipPhase::Pending {
                target_id: existing,
                ..
            } if existing == target_id => {
                self.phase = TooltipPhase::Hidden;
                false
            }
            TooltipPhase::Visible {
                target_id: existing,
                ..
            } if existing == target_id => {
                self.phase = TooltipPhase::Hidden;
                true
            }
            _ => false,
        }
    }

    /// Immediately hides any pending or visible tooltip.
    ///
    /// Returns `true` only when a visible tooltip was hidden.
    pub fn dismiss(&mut self) -> bool {
        let was_visible = matches!(self.phase, TooltipPhase::Visible { .. });
        self.phase = TooltipPhase::Hidden;
        was_visible
    }

    /// Advances the hover delay timer using monotonic timestamp `now_ms`.
    ///
    /// Returns `true` only on the transition from `Pending` to `Visible`.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        match &self.phase {
            TooltipPhase::Pending {
                target_id,
                content,
                anchor_x,
                anchor_y,
                started_at_ms,
            } if now_ms.saturating_sub(*started_at_ms) >= TOOLTIP_HOVER_DELAY_MS => {
                self.phase = TooltipPhase::Visible {
                    target_id: target_id.clone(),
                    content: content.clone(),
                    anchor_x: *anchor_x,
                    anchor_y: *anchor_y,
                };
                true
            }
            _ => false,
        }
    }
}

/// Resolves an unambiguous abbreviated control label to its full title and description.
///
/// Non-abbreviated labels return `None`.
#[must_use]
pub fn abbreviated_control_tooltip(label: &str) -> Option<TooltipContent> {
    let (title, description) = match label {
        "S" => ("Solo", "Solo this channel or group in the monitor output"),
        "D" => (
            "Sidechain Ducking",
            "Toggle sidechain ducking rules for this channel",
        ),
        "M" => ("Mute", "Mute or unmute this channel"),
        "EN" => ("Enable", "Enable or disable this processing node"),
        "ON" | "OFF" => ("Active State", "Toggle active state (ON / OFF)"),
        "BYP" => (
            "Bypass",
            "Pass audio straight through without node processing",
        ),
        "Del" => ("Delete", "Delete this item"),
        "MON" => (
            "Output Monitor",
            "Route this output bus to the physical monitor device",
        ),
        "Pre" => (
            "Pre-Fader Send",
            "Tap send signal before the channel volume fader",
        ),
        "Post" => (
            "Post-Fader Send",
            "Tap send signal after the channel volume fader",
        ),
        "L" => ("Pan Left", "Shift stereo balance toward the left channel"),
        "R" => ("Pan Right", "Shift stereo balance toward the right channel"),
        "REC" | "● REC" => (
            "Record Foley Audio",
            "Start recording foley audio to the configured folder",
        ),
        "REC (Desktop Only)" => (
            "Record Foley (Desktop Only)",
            "Audio recording requires the native desktop build",
        ),
        "FL" => (
            "Front-Left (-45°)",
            "Position sound source to front-left azimuth (-45°)",
        ),
        "FR" => (
            "Front-Right (+45°)",
            "Position sound source to front-right azimuth (+45°)",
        ),
        "BL" => (
            "Back-Left (-135°)",
            "Position sound source to back-left azimuth (-135°)",
        ),
        "BR" => (
            "Back-Right (+135°)",
            "Position sound source to back-right azimuth (+135°)",
        ),
        "Mic 0°" => (
            "Reset Mic Front (0°)",
            "Reset microphone front reference yaw offset to 0°",
        ),
        "Q-" | "Q+" => ("EQ Q Factor", "Decrease or increase filter resonance (Q)"),
        "Freq-" | "Freq+" => ("Center Frequency", "Decrease or increase band frequency"),
        "Gain-" | "Gain+" => ("Band Gain", "Decrease or increase band gain (dB)"),
        "-A" | "+A" => (
            "Ducking Attack",
            "Decrease or increase ducking attack time (ms)",
        ),
        "-H" | "+H" => (
            "Ducking Hold",
            "Decrease or increase ducking hold time (ms)",
        ),
        "-:" | "+:" => (
            "Ducking Ratio",
            "Decrease or increase ducking compression ratio",
        ),
        _ => return None,
    };
    Some(TooltipContent::new(title, description))
}

/// Resolves an abbreviated control label using element ID context for disambiguation.
///
/// Falls back to [`abbreviated_control_tooltip`] when no element-specific rule applies.
#[must_use]
pub fn context_abbreviated_tooltip(element_id: &str, label: &str) -> Option<TooltipContent> {
    if matches!(label, "-R" | "+R") {
        if element_id.starts_with("insp-duck-rgm") || element_id.starts_with("insp-duck-rgp") {
            return Some(TooltipContent::new(
                "Ducking Range",
                "Decrease or increase ducking attenuation range (dB)",
            ));
        }
        if element_id.starts_with("insp-duck-rlm") || element_id.starts_with("insp-duck-rlp") {
            return Some(TooltipContent::new(
                "Ducking Release",
                "Decrease or increase ducking release time (ms)",
            ));
        }
        return None;
    }

    if label == "BYP" && element_id.starts_with("group-byp-") {
        return Some(TooltipContent::new(
            "Node Group Bypass",
            "Pass audio straight through without processing the group",
        ));
    }

    if matches!(label, "ON" | "OFF") {
        if element_id.starts_with("ch-en-") {
            return Some(TooltipContent::new(
                "Channel Active",
                "Enable or disable this channel",
            ));
        }
        if element_id.starts_with("grp-en-") || element_id == "insp-grp-en" {
            return Some(TooltipContent::new(
                "Group Active",
                "Enable or disable this channel group",
            ));
        }
        if element_id.starts_with("group-en-") {
            return Some(TooltipContent::new(
                "Node Group Active",
                "Enable or disable this node group",
            ));
        }
        if element_id.starts_with("card-en-")
            || element_id == "inline-node-en"
            || element_id == "node-en"
        {
            return Some(TooltipContent::new(
                "Node Enable",
                "Enable or disable this processing node",
            ));
        }
    }

    if label == "S" {
        if element_id.starts_with("ch-solo-") {
            return Some(TooltipContent::new(
                "Channel Solo",
                "Solo this channel in the monitor output",
            ));
        }
        if element_id.starts_with("grp-solo-") {
            return Some(TooltipContent::new(
                "Group Solo",
                "Solo this channel group in the monitor output",
            ));
        }
    }

    if label == "Del" {
        if element_id.starts_with("prof-del-") {
            return Some(TooltipContent::new(
                "Delete Profile",
                "Delete this voice profile",
            ));
        }
        if element_id.starts_with("ch-del-") {
            return Some(TooltipContent::new(
                "Delete Channel",
                "Remove this channel from the mixer",
            ));
        }
        if element_id.starts_with("grp-del-") {
            return Some(TooltipContent::new(
                "Delete Group",
                "Remove this channel group",
            ));
        }
    }

    abbreviated_control_tooltip(label)
}

/// Returns a tooltip showing `full_text` only when the text overflows `available_width_px`.
#[must_use]
pub fn truncated_text_tooltip(
    full_text: &str,
    text_width_px: f32,
    available_width_px: f32,
) -> Option<TooltipContent> {
    if full_text.trim().is_empty()
        || !text_width_px.is_finite()
        || !available_width_px.is_finite()
        || available_width_px <= 0.0
        || text_width_px <= available_width_px
    {
        return None;
    }

    Some(TooltipContent::new(full_text, ""))
}

/// Estimates rendered text width in pixels when font shaping metrics are unavailable.
#[must_use]
pub fn estimate_text_width_px(text: &str, font_size_px: f32) -> f32 {
    let size = font_size_px.max(0.0);
    text.chars()
        .map(|ch| if ch.is_ascii() { 0.58 * size } else { size })
        .sum()
}

/// Computes tooltip top-left coordinates clamped within viewport edges,
/// flipping left/above when overflowing the right/bottom bounds.
#[must_use]
pub fn clamp_tooltip_position(
    anchor_x: f32,
    anchor_y: f32,
    tooltip_w: f32,
    tooltip_h: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    let margin = TOOLTIP_EDGE_MARGIN_PX;
    let w = tooltip_w.max(0.0);
    let h = tooltip_h.max(0.0);

    let max_x = (viewport_w - w - margin).max(margin);
    let right_x = anchor_x + TOOLTIP_CURSOR_OFFSET_X_PX;
    let raw_x = if right_x + w > viewport_w - margin {
        let left_x = anchor_x - w - TOOLTIP_CURSOR_OFFSET_X_PX;
        if left_x >= margin { left_x } else { right_x }
    } else {
        right_x
    };
    let x = raw_x.clamp(margin, max_x);

    let max_y = (viewport_h - h - margin).max(margin);
    let below_y = anchor_y + TOOLTIP_CURSOR_OFFSET_Y_PX;
    let raw_y = if below_y + h > viewport_h - margin {
        let above_y = anchor_y - h - 8.0;
        if above_y >= margin { above_y } else { below_y }
    } else {
        below_y
    };
    let y = raw_y.clamp(margin, max_y);

    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0081_i1_a1_abbreviated_control_table_and_non_abbreviated_exclusion() {
        for label in [
            "S",
            "D",
            "M",
            "EN",
            "ON",
            "OFF",
            "BYP",
            "Del",
            "MON",
            "Pre",
            "Post",
            "L",
            "R",
            "REC",
            "● REC",
            "REC (Desktop Only)",
            "FL",
            "FR",
            "BL",
            "BR",
            "Mic 0°",
            "Q-",
            "Q+",
            "Freq-",
            "Freq+",
            "Gain-",
            "Gain+",
            "-A",
            "+A",
            "-H",
            "+H",
            "-:",
            "+:",
        ] {
            let tip = abbreviated_control_tooltip(label)
                .unwrap_or_else(|| panic!("expected tooltip for abbreviated label {label:?}"));
            assert!(!tip.title.is_empty());
            assert!(!tip.description.is_empty());
        }

        let range_tip = context_abbreviated_tooltip("insp-duck-rgm-r1", "-R")
            .expect("ducking range -R should resolve");
        assert_eq!(range_tip.title, "Ducking Range");

        let release_tip = context_abbreviated_tooltip("insp-duck-rlm-r1", "-R")
            .expect("ducking release -R should resolve");
        assert_eq!(release_tip.title, "Ducking Release");
        assert_ne!(range_tip, release_tip);

        assert_eq!(
            context_abbreviated_tooltip("ch-en-1", "ON")
                .expect("ch-en-1 ON")
                .title,
            "Channel Active"
        );
        assert_eq!(
            context_abbreviated_tooltip("grp-solo-2", "S")
                .expect("grp-solo-2 S")
                .title,
            "Group Solo"
        );
        assert_eq!(
            context_abbreviated_tooltip("prof-del-p1", "Del")
                .expect("prof-del-p1 Del")
                .title,
            "Delete Profile"
        );

        for non_abbr in [
            "Settings",
            "Save",
            "Cancel",
            "Reset",
            "Rename",
            "Remove",
            "Delete Node",
            "Auto Align",
            "Play",
            "Stop",
            "Trigger",
            "Front",
            "Back",
            "Left",
            "Right",
            "",
        ] {
            assert_eq!(
                abbreviated_control_tooltip(non_abbr),
                None,
                "non-abbreviated label {non_abbr:?} must not produce a tooltip"
            );
            assert_eq!(
                context_abbreviated_tooltip("btn-generic", non_abbr),
                None,
                "non-abbreviated label {non_abbr:?} must not produce a context tooltip"
            );
        }
    }

    #[test]
    fn adr0081_i1_a1_truncated_text_tooltip_boundary() {
        assert_eq!(truncated_text_tooltip("Main Microphone", 90.0, 120.0), None);
        assert_eq!(truncated_text_tooltip("Exact Fit", 120.0, 120.0), None);
        let tip = truncated_text_tooltip("Very Long Channel Name", 180.0, 120.0)
            .expect("overflowing text must return tooltip");
        assert_eq!(tip.title, "Very Long Channel Name");

        assert_eq!(truncated_text_tooltip("   ", 180.0, 120.0), None);
        assert_eq!(truncated_text_tooltip("Channel", 180.0, 0.0), None);
        assert_eq!(truncated_text_tooltip("Channel", 180.0, -10.0), None);
    }

    #[test]
    fn adr0081_i1_i3_a2_tooltip_state_450ms_delay_cancel_and_zero_idle_tick() {
        let mut state = TooltipState::default();
        assert_eq!(state.phase(), &TooltipPhase::Hidden);
        assert!(!state.tick(0));
        assert!(!state.tick(1000));

        // Non-abbreviated (None) input must not enter Pending.
        assert!(!state.begin_hover("settings", None, 10.0, 20.0, 1000));
        assert_eq!(state.phase(), &TooltipPhase::Hidden);
        assert!(!state.tick(2000));

        // Hover abbreviated control at t = 1000 ms.
        let solo = abbreviated_control_tooltip("S");
        assert!(!state.begin_hover("ch-solo-1", solo.clone(), 50.0, 60.0, 1000));
        assert!(matches!(state.phase(), TooltipPhase::Pending { .. }));
        assert_eq!(state.visible_tooltip(), None);

        // Before 450 ms: stays Pending and tick returns false.
        assert!(!state.tick(1449));
        assert!(matches!(state.phase(), TooltipPhase::Pending { .. }));
        assert_eq!(state.visible_tooltip(), None);

        // Re-hovering the same target does not reset the timer.
        assert!(!state.begin_hover("ch-solo-1", solo.clone(), 52.0, 62.0, 1400));

        // At 450 ms: transitions to Visible and tick returns true.
        assert!(state.tick(1450));
        let (content, ax, ay) = state.visible_tooltip().expect("visible at 450 ms");
        assert_eq!(content.title, "Solo");
        assert_eq!((ax, ay), (50.0, 60.0));

        // Subsequent steady ticks while Visible return false.
        assert!(!state.tick(1483));
        assert!(!state.tick(2000));

        // Switching from Visible to a different target returns true (hides old) and enters Pending.
        let duck = abbreviated_control_tooltip("D");
        assert!(state.begin_hover("ch-duck-1", duck, 80.0, 90.0, 2100));
        assert!(matches!(state.phase(), TooltipPhase::Pending { .. }));
        assert_eq!(state.visible_tooltip(), None);

        // Leaving before 450 ms cancels silently (returns false) and stays Hidden.
        assert!(!state.end_hover("ch-duck-1"));
        assert_eq!(state.phase(), &TooltipPhase::Hidden);
        assert!(!state.tick(2600));
        assert_eq!(state.visible_tooltip(), None);

        // Visible tooltip dismissed by click/drag returns true.
        assert!(!state.begin_hover("ch-solo-1", solo, 10.0, 10.0, 3000));
        assert!(state.tick(3450));
        assert!(state.dismiss());
        assert_eq!(state.phase(), &TooltipPhase::Hidden);
        assert!(!state.dismiss());
    }

    #[test]
    fn adr0081_i2_a2_clamp_tooltip_position_bounds() {
        // Standard position: offset by (+12, +18).
        assert_eq!(
            clamp_tooltip_position(100.0, 100.0, 240.0, 52.0, 1280.0, 720.0),
            (112.0, 118.0)
        );

        // Near right/bottom edge: flips left and above, clamped within [4, viewport - size - 4].
        let (x_rb, y_rb) = clamp_tooltip_position(1260.0, 700.0, 240.0, 52.0, 1280.0, 720.0);
        assert!((4.0..=1036.0).contains(&x_rb), "x_rb={x_rb}");
        assert!((4.0..=664.0).contains(&y_rb), "y_rb={y_rb}");

        // Negative coordinates clamp to >= 4.0 (and (4.0, 4.0) when offset stays below margin).
        assert_eq!(
            clamp_tooltip_position(-20.0, -20.0, 240.0, 52.0, 1280.0, 720.0),
            (4.0, 4.0)
        );
        let (x_neg, y_neg) = clamp_tooltip_position(-10.0, -5.0, 240.0, 52.0, 1280.0, 720.0);
        assert!(x_neg >= 4.0 && y_neg >= 4.0);

        // Tiny viewport: lower bound takes precedence without inverting range.
        assert_eq!(
            clamp_tooltip_position(50.0, 20.0, 240.0, 52.0, 160.0, 40.0),
            (4.0, 4.0)
        );
    }
}
