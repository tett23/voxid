//! State of the Master EQ panel: the selected band, the drag on the curve, the frequency being
//! typed, and the cached curve (root ADR 0240).

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Bounds, FocusHandle, Pixels};

use crate::features::foley_editor::EqCurveCache;

/// State of the panel that is not part of the EQ configuration.
pub struct EqPanelState {
    eq_selected_band: usize,
    eq_dragging_band: Option<usize>,
    eq_freq_input: Option<(usize, String, FocusHandle)>,
    eq_curve_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    eq_curve_cache: Rc<RefCell<EqCurveCache>>,
}

impl Default for EqPanelState {
    fn default() -> Self {
        Self::new()
    }
}

impl EqPanelState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            eq_selected_band: 0,
            eq_dragging_band: None,
            eq_freq_input: None,
            eq_curve_bounds: Rc::new(RefCell::new(None)),
            eq_curve_cache: Rc::new(RefCell::new(EqCurveCache::new())),
        }
    }

    /// Index of the selected band. The EQ may have fewer bands after a change from outside of
    /// the panel; see [`Self::selected_band_of`].
    #[must_use]
    pub const fn selected_band(&self) -> usize {
        self.eq_selected_band
    }

    /// Index of the selected band, limited to an EQ with `band_count` bands.
    #[must_use]
    pub fn selected_band_of(&self, band_count: usize) -> usize {
        self.eq_selected_band.min(band_count.saturating_sub(1))
    }

    pub const fn select_band(&mut self, band_idx: usize) {
        self.eq_selected_band = band_idx;
    }

    /// Keeps the selection on a band after a removal left `band_count` bands.
    pub fn limit_selection(&mut self, band_count: usize) {
        self.eq_selected_band = self.selected_band_of(band_count);
    }

    /// Band that follows the mouse on the curve.
    #[must_use]
    pub const fn dragging_band(&self) -> Option<usize> {
        self.eq_dragging_band
    }

    /// Selects a band and lets it follow the mouse.
    pub const fn start_drag(&mut self, band_idx: usize) {
        self.eq_selected_band = band_idx;
        self.eq_dragging_band = Some(band_idx);
    }

    pub const fn end_drag(&mut self) {
        self.eq_dragging_band = None;
    }

    /// Band, text, and focus of the frequency being typed.
    #[must_use]
    pub fn freq_input(&self) -> Option<(usize, &str, &FocusHandle)> {
        self.eq_freq_input
            .as_ref()
            .map(|(band_idx, text, focus)| (*band_idx, text.as_str(), focus))
    }

    /// Starts typing the frequency of a band, from its present value.
    pub fn start_freq_input(&mut self, band_idx: usize, freq_hz: f32, focus: FocusHandle) {
        self.eq_freq_input = Some((band_idx, format!("{freq_hz:.0}"), focus));
    }

    pub fn type_freq_text(&mut self, text: &str) {
        if let Some((_, buf, _)) = &mut self.eq_freq_input {
            buf.push_str(text);
        }
    }

    pub fn delete_last_freq_char(&mut self) {
        if let Some((_, buf, _)) = &mut self.eq_freq_input {
            buf.pop();
        }
    }

    /// Ends typing and returns the band and the text.
    pub fn finish_freq_input(&mut self) -> Option<(usize, String)> {
        self.eq_freq_input
            .take()
            .map(|(band_idx, text, _)| (band_idx, text))
    }

    /// Ends typing without a result.
    pub fn cancel_freq_input(&mut self) {
        self.eq_freq_input = None;
    }

    /// Area of the curve, written when it is painted.
    #[must_use]
    pub const fn curve_bounds(&self) -> &Rc<RefCell<Option<Bounds<Pixels>>>> {
        &self.eq_curve_bounds
    }

    #[must_use]
    pub(crate) const fn curve_cache(&self) -> &Rc<RefCell<EqCurveCache>> {
        &self.eq_curve_cache
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_stays_on_an_existing_band() {
        let mut eq = EqPanelState::new();
        eq.select_band(3);
        assert_eq!((eq.selected_band_of(2), eq.selected_band()), (1, 3));
        eq.limit_selection(5);
        assert_eq!(eq.selected_band(), 3);
        eq.limit_selection(3);
        assert_eq!(eq.selected_band(), 2);
        eq.limit_selection(0);
        assert_eq!(eq.selected_band(), 0);
    }

    #[test]
    fn dragging_selects_the_band() {
        let mut eq = EqPanelState::new();
        eq.start_drag(2);
        assert_eq!((eq.selected_band(), eq.dragging_band()), (2, Some(2)));
        eq.end_drag();
        assert_eq!((eq.selected_band(), eq.dragging_band()), (2, None));
    }

    #[gpui::test]
    fn typed_frequency_is_returned_once(cx: &mut gpui::TestAppContext) {
        let mut eq = EqPanelState::new();
        eq.type_freq_text("1");
        assert!(eq.freq_input().is_none());
        eq.start_freq_input(1, 99.6, cx.update(|cx| cx.focus_handle()));
        eq.delete_last_freq_char();
        eq.type_freq_text("20");
        assert_eq!(
            eq.freq_input().map(|(band, text, _)| (band, text)),
            Some((1, "1020"))
        );
        assert_eq!(eq.finish_freq_input(), Some((1, "1020".to_string())));
        assert_eq!(eq.finish_freq_input(), None);
    }
}
