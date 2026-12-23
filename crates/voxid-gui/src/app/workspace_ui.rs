//! Exclusive UI chrome: the open overlay, context menu, and device picker
//! (root ADR 0178 Phase 4, root ADR 0246).

use voxid::ui_state::{ChannelId, ConsentPromptState};

use super::PickerKind;
use super::state::{
    ContextMenuState, GroupSyncConflictModalState, OnboardingWizardState, OverlayState,
    TextFocusTarget,
};
use crate::foley_editor::WaveformEditorSession;
use crate::quit_guard::{GuiRestartConfirmationPlan, QuitConfirmationState};
use crate::tray::RestartConfirmationState;

/// Open device picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevicePicker {
    pub kind: PickerKind,
    /// Channel whose device the picked one replaces. `None` adds a channel.
    pub replace_channel: Option<ChannelId>,
}

/// The overlay did not open, since a high-priority confirmation modal is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayBlocked;

/// Single source of the open overlay, context menu, and device picker (root ADR 0246).
///
/// Until stage 3 of root ADR 0246, `overlay` is only a copy for the settings, the configuration
/// profiles, and the chain dialogs, which fields of the app hold.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceUiState {
    pub overlay: OverlayState,
    context_menu: Option<ContextMenuState>,
    picker: Option<DevicePicker>,
    pub text_focus: Option<TextFocusTarget>,
}

impl WorkspaceUiState {
    /// Opens `overlay` and returns the one it replaces, unless a high-priority confirmation modal
    /// is active.
    ///
    /// Opening any non-`None` overlay clears open context menus and device pickers.
    pub fn open_overlay(&mut self, overlay: OverlayState) -> Result<OverlayState, OverlayBlocked> {
        if self.overlay.is_high_priority_confirmation() && !overlay.is_high_priority_confirmation()
        {
            return Err(OverlayBlocked);
        }
        if !overlay.is_none() {
            self.context_menu = None;
            self.picker = None;
        }
        Ok(std::mem::replace(&mut self.overlay, overlay))
    }

    /// Replaces any overlay with a confirmation modal, clears menus/pickers, and returns the
    /// replaced overlay.
    pub fn open_confirmation_overlay(&mut self, overlay: OverlayState) -> OverlayState {
        debug_assert!(
            overlay.is_confirmation(),
            "open_confirmation_overlay expects a confirmation variant"
        );
        self.context_menu = None;
        self.picker = None;
        std::mem::replace(&mut self.overlay, overlay)
    }

    /// Closes the current overlay back to [`OverlayState::None`] and returns it.
    pub fn close_overlay(&mut self) -> OverlayState {
        std::mem::take(&mut self.overlay)
    }

    #[must_use]
    pub const fn quit_confirmation(&self) -> Option<&QuitConfirmationState> {
        match &self.overlay {
            OverlayState::QuitConfirmation(state) => Some(state),
            _ => None,
        }
    }

    #[must_use]
    pub const fn restart_confirmation(&self) -> Option<RestartConfirmationState> {
        match self.overlay {
            OverlayState::RestartConfirmation(state) => Some(state),
            _ => None,
        }
    }

    #[must_use]
    pub const fn gui_restart_confirmation(&self) -> Option<&GuiRestartConfirmationPlan> {
        match &self.overlay {
            OverlayState::GuiRestartConfirmation(plan) => Some(plan),
            _ => None,
        }
    }

    #[must_use]
    pub const fn consent_prompt(&self) -> Option<&ConsentPromptState> {
        match &self.overlay {
            OverlayState::Consent { prompt, .. } => Some(prompt),
            _ => None,
        }
    }

    pub const fn consent_prompt_mut(&mut self) -> Option<&mut ConsentPromptState> {
        match &mut self.overlay {
            OverlayState::Consent { prompt, .. } => Some(prompt),
            _ => None,
        }
    }

    /// Returns `true` when the settings are behind the open consent prompt.
    #[must_use]
    pub const fn is_consent_over_settings(&self) -> bool {
        matches!(
            self.overlay,
            OverlayState::Consent {
                return_to_settings: true,
                ..
            }
        )
    }

    /// Closes the settings behind the open consent prompt, which stays open.
    pub const fn close_settings_behind_consent(&mut self) {
        if let OverlayState::Consent {
            return_to_settings, ..
        } = &mut self.overlay
        {
            *return_to_settings = false;
        }
    }

    #[must_use]
    pub const fn onboarding_wizard(&self) -> Option<&OnboardingWizardState> {
        match &self.overlay {
            OverlayState::OnboardingWizard(wizard) => Some(wizard),
            _ => None,
        }
    }

    pub const fn onboarding_wizard_mut(&mut self) -> Option<&mut OnboardingWizardState> {
        match &mut self.overlay {
            OverlayState::OnboardingWizard(wizard) => Some(wizard),
            _ => None,
        }
    }

    #[must_use]
    pub const fn group_sync_conflict(&self) -> Option<&GroupSyncConflictModalState> {
        match &self.overlay {
            OverlayState::GroupSyncConflict(modal) => Some(modal),
            _ => None,
        }
    }

    pub const fn group_sync_conflict_mut(&mut self) -> Option<&mut GroupSyncConflictModalState> {
        match &mut self.overlay {
            OverlayState::GroupSyncConflict(modal) => Some(modal),
            _ => None,
        }
    }

    #[must_use]
    pub fn foley_editor(&self) -> Option<&WaveformEditorSession> {
        match &self.overlay {
            OverlayState::FoleyEditor(session) => Some(session),
            _ => None,
        }
    }

    pub fn foley_editor_mut(&mut self) -> Option<&mut WaveformEditorSession> {
        match &mut self.overlay {
            OverlayState::FoleyEditor(session) => Some(session),
            _ => None,
        }
    }

    #[must_use]
    pub const fn is_degraded_diagnosis_open(&self) -> bool {
        matches!(self.overlay, OverlayState::DegradedDiagnosis)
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
        self.picker = None;
        self.context_menu = Some(menu);
        true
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
        self.context_menu = None;
        self.picker = Some(picker);
        true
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
