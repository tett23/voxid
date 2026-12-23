//! Exclusive UI chrome: the open overlay, context menu, and device picker
//! (root ADR 0178 Phase 4, root ADR 0246).

use voxid::ui_state::ChannelId;

use super::PickerKind;
use super::state::{ContextMenuState, OverlayState, TextFocusTarget};

/// Open device picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevicePicker {
    pub kind: PickerKind,
    /// Channel whose device the picked one replaces. `None` adds a channel.
    pub replace_channel: Option<ChannelId>,
}

/// Single source of the open context menu and device picker (root ADR 0246).
///
/// Until stage 3 of root ADR 0246, `overlay` is still a copy of the fields of the app that hold
/// the open overlay.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceUiState {
    pub overlay: OverlayState,
    context_menu: Option<ContextMenuState>,
    picker: Option<DevicePicker>,
    pub text_focus: Option<TextFocusTarget>,
}

impl WorkspaceUiState {
    /// Transitions to `overlay` unless a high-priority confirmation modal is active.
    ///
    /// Opening any non-`None` overlay clears open context menus and device pickers.
    pub fn open_overlay(&mut self, overlay: OverlayState) -> bool {
        if self.overlay.is_high_priority_confirmation() && !overlay.is_high_priority_confirmation()
        {
            return false;
        }
        let closing_popups = !overlay.is_none();
        self.overlay = overlay;
        if closing_popups {
            self.context_menu = None;
            self.picker = None;
        }
        true
    }

    /// Explicitly overwrites any existing overlay with a confirmation modal and clears menus/pickers.
    pub fn open_confirmation_overlay(&mut self, overlay: OverlayState) {
        debug_assert!(
            overlay.is_confirmation(),
            "open_confirmation_overlay expects a confirmation variant"
        );
        self.overlay = overlay;
        self.context_menu = None;
        self.picker = None;
    }

    /// Closes the current overlay back to [`OverlayState::None`].
    pub fn close_overlay(&mut self) -> bool {
        let was_open = !self.overlay.is_none();
        self.overlay = OverlayState::None;
        was_open
    }

    #[must_use]
    pub const fn context_menu(&self) -> Option<&ContextMenuState> {
        self.context_menu.as_ref()
    }

    /// Opens `menu` unless a high-priority confirmation modal is active, replacing any open menu
    /// or device picker.
    pub fn open_context_menu(&mut self, menu: ContextMenuState) -> bool {
        if self.overlay.is_high_priority_confirmation() {
            return false;
        }
        self.replace_popups_with_menu(menu);
        true
    }

    /// Opens `menu` without looking at `overlay`, which may be out of date until stage 2 of
    /// root ADR 0246. The caller checks that no confirmation is shown.
    pub(super) fn replace_popups_with_menu(&mut self, menu: ContextMenuState) {
        self.picker = None;
        self.context_menu = Some(menu);
    }

    /// Closes any open context menu.
    pub fn close_context_menu(&mut self) -> bool {
        self.context_menu.take().is_some()
    }

    #[must_use]
    pub const fn picker(&self) -> Option<DevicePicker> {
        self.picker
    }

    /// Kind of the open device picker.
    #[must_use]
    pub fn picker_kind(&self) -> Option<PickerKind> {
        self.picker.map(|picker| picker.kind)
    }

    /// Channel whose device the open picker replaces.
    #[must_use]
    pub fn picker_replace_channel(&self) -> Option<ChannelId> {
        self.picker.and_then(|picker| picker.replace_channel)
    }

    /// Opens `picker` unless a high-priority confirmation modal is active, replacing any open menu
    /// or device picker.
    pub fn open_picker(&mut self, picker: DevicePicker) -> bool {
        if self.overlay.is_high_priority_confirmation() {
            return false;
        }
        self.replace_popups_with_picker(picker);
        true
    }

    /// Opens `picker` without looking at `overlay`, like [`Self::replace_popups_with_menu`].
    pub(super) fn replace_popups_with_picker(&mut self, picker: DevicePicker) {
        self.context_menu = None;
        self.picker = Some(picker);
    }

    /// Closes the open device picker.
    pub fn close_picker(&mut self) -> bool {
        self.picker.take().is_some()
    }

    /// Sets or clears the active text input focus target.
    pub fn set_text_focus(&mut self, target: Option<TextFocusTarget>) {
        self.text_focus = target;
    }

    /// Returns `true` when any text input target holds focus (root ADR 0178, invariant `I3`).
    #[must_use]
    pub const fn is_text_input_focused(&self) -> bool {
        self.text_focus.is_some()
    }
}
