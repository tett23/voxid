//! Exclusive UI state types and pure transition rules for `VoxidApp`
//! (root ADR 0178 Phase 4, invariants `I1` and `I3`).

use voxid::config::GraphPortRef;
use voxid::ui_state::{ChannelId, ConsentPromptState};

use super::{AssetTextField, PickerKind, SettingsTab};
use crate::chain_ui::{ChainExportDialogState, ChainImportDialogState, ChainImportPreviewState};
use crate::quit_guard::QuitConfirmationState;
use crate::tray::RestartConfirmationState;

/// Zero-allocation discriminant mirroring [`OverlayState`] for frame rendering and transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayKind {
    #[default]
    None,
    Settings,
    ConfigProfileManage,
    ChainExport,
    ChainImport,
    ChainPreview,
    FoleyEditor,
    DegradedDiagnosis,
    GroupSyncConflict,
    Consent,
    RestartConfirmation,
    QuitConfirmation,
}

impl OverlayKind {
    /// Returns `true` when this overlay is a high-priority confirmation modal that blocks
    /// opening other menus or non-confirmation overlays (root ADR 0178, ADR 0174, ADR 0175).
    #[must_use]
    pub const fn is_high_priority_confirmation(self) -> bool {
        matches!(self, Self::RestartConfirmation | Self::QuitConfirmation)
    }

    /// Returns `true` when this overlay represents any confirmation dialog.
    #[must_use]
    pub const fn is_confirmation(self) -> bool {
        matches!(
            self,
            Self::Consent | Self::RestartConfirmation | Self::QuitConfirmation
        )
    }
}

/// UI state for the endpoint group conflict resolution modal (root ADR 0196).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GroupSyncConflictModalState {
    pub conflicts: Vec<voxid::group_sync::GroupSyncConflict>,
    pub per_conflict_choices:
        std::collections::BTreeMap<String, voxid::group_sync::ConflictResolution>,
    pub error: Option<String>,
}

/// Exclusive modal/panel overlay state for `VoxidApp` (root ADR 0178, invariant `I1`).
///
/// Includes [`OverlayState::DegradedDiagnosis`] from ADR 0192 and
/// [`OverlayState::GroupSyncConflict`] from ADR 0196.
#[derive(Debug, Clone, Default)]
pub enum OverlayState {
    #[default]
    None,
    Settings {
        tab: SettingsTab,
    },
    ConfigProfileManage,
    ChainExport(ChainExportDialogState),
    ChainImport(ChainImportDialogState),
    ChainPreview(ChainImportPreviewState),
    FoleyEditor,
    DegradedDiagnosis,
    GroupSyncConflict(GroupSyncConflictModalState),
    Consent(ConsentPromptState),
    RestartConfirmation(RestartConfirmationState),
    QuitConfirmation(QuitConfirmationState),
}

impl OverlayState {
    /// Returns the zero-allocation [`OverlayKind`] corresponding to this state.
    #[must_use]
    pub const fn kind(&self) -> OverlayKind {
        match self {
            Self::None => OverlayKind::None,
            Self::Settings { .. } => OverlayKind::Settings,
            Self::ConfigProfileManage => OverlayKind::ConfigProfileManage,
            Self::ChainExport(_) => OverlayKind::ChainExport,
            Self::ChainImport(_) => OverlayKind::ChainImport,
            Self::ChainPreview(_) => OverlayKind::ChainPreview,
            Self::FoleyEditor => OverlayKind::FoleyEditor,
            Self::DegradedDiagnosis => OverlayKind::DegradedDiagnosis,
            Self::GroupSyncConflict(_) => OverlayKind::GroupSyncConflict,
            Self::Consent(_) => OverlayKind::Consent,
            Self::RestartConfirmation(_) => OverlayKind::RestartConfirmation,
            Self::QuitConfirmation(_) => OverlayKind::QuitConfirmation,
        }
    }

    /// Returns `true` when no modal overlay is open.
    #[must_use]
    pub const fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// Returns `true` when this overlay is a high-priority confirmation modal.
    #[must_use]
    pub const fn is_high_priority_confirmation(&self) -> bool {
        self.kind().is_high_priority_confirmation()
    }

    /// Returns `true` when this overlay represents any confirmation dialog.
    #[must_use]
    pub const fn is_confirmation(&self) -> bool {
        self.kind().is_confirmation()
    }
}

/// Exclusive floating context menu or dropdown state (root ADR 0178, invariant `I1`).
#[derive(Debug, Clone, PartialEq)]
pub enum ContextMenuState {
    ConfigProfileMenu,
    Channel {
        id: ChannelId,
        x: f32,
        y: f32,
    },
    Node {
        node_id: String,
        x: f32,
        y: f32,
    },
    Edge {
        from: GraphPortRef,
        to: GraphPortRef,
        x: f32,
        y: f32,
    },
    Group {
        group_id: String,
        x: f32,
        y: f32,
    },
    /// Generic progressive-disclosure overflow menu (`top-bar-more`, `chain-menu`, `view-menu`, etc.) (ADR 0201).
    Overflow {
        menu_id: &'static str,
        x: f32,
        y: f32,
    },
    /// Categorized `+ Add Node` palette popover menu (ADR 0201).
    AddNodePalette {
        x: f32,
        y: f32,
    },
}

/// Exclusive inline text input focus target blocking destructive root shortcuts
/// (root ADR 0178, invariant `I3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFocusTarget {
    InlineRename,
    ProfileRename,
    StageRename,
    GroupRename,
    SeSearch,
    EqFreqInput,
    AssetTextField(AssetTextField),
    PickerSearch,
    ChainDialogField,
    ConfigProfileField,
}

/// Result of handling an `Escape` keypress under unified precedence
/// (confirmation modal > context menu / picker > inline text edit > general modal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeOutcome {
    None,
    ClosedConfirmation,
    ClosedContextMenu,
    ClosedPicker,
    CancelledTextFocus(TextFocusTarget),
    ClosedOverlay,
}

/// Exclusive UI chrome state container for `VoxidApp` (root ADR 0178 Phase 4).
#[derive(Debug, Clone, Default)]
pub struct WorkspaceUiState {
    pub overlay: OverlayState,
    pub context_menu: Option<ContextMenuState>,
    pub text_focus: Option<TextFocusTarget>,
    pub active_picker: Option<PickerKind>,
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
            self.active_picker = None;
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
        self.active_picker = None;
    }

    /// Closes the current overlay back to [`OverlayState::None`].
    pub fn close_overlay(&mut self) -> bool {
        let was_open = !self.overlay.is_none();
        self.overlay = OverlayState::None;
        was_open
    }

    /// Opens `menu` unless a high-priority confirmation modal is active, replacing any open menu
    /// or device picker.
    pub fn open_context_menu(&mut self, menu: ContextMenuState) -> bool {
        if self.overlay.is_high_priority_confirmation() {
            return false;
        }
        self.active_picker = None;
        self.context_menu = Some(menu);
        true
    }

    /// Closes any open context menu.
    pub fn close_context_menu(&mut self) -> bool {
        self.context_menu.take().is_some()
    }

    /// Updates `active_picker`, rejecting opens while a high-priority confirmation modal is active
    /// and closing any open context menu when opening a picker.
    pub fn set_active_picker(&mut self, picker: Option<PickerKind>) -> bool {
        if picker.is_some() && self.overlay.is_high_priority_confirmation() {
            return false;
        }
        if picker.is_some() {
            self.context_menu = None;
        }
        self.active_picker = picker;
        true
    }

    /// Closes transient popups (context menus and device pickers).
    pub fn close_transient_popups(&mut self) -> bool {
        let closed_menu = self.context_menu.take().is_some();
        let closed_picker = self.active_picker.take().is_some();
        if closed_picker && matches!(self.text_focus, Some(TextFocusTarget::PickerSearch)) {
            self.text_focus = None;
        }
        closed_menu || closed_picker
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

    /// Applies unified `Escape` precedence:
    /// high-priority confirmation modal > context menu > picker > inline text focus > general modal.
    pub fn handle_escape(&mut self) -> EscapeOutcome {
        if self.overlay.is_high_priority_confirmation() {
            self.overlay = OverlayState::None;
            return EscapeOutcome::ClosedConfirmation;
        }
        if self.context_menu.take().is_some() {
            return EscapeOutcome::ClosedContextMenu;
        }
        if self.active_picker.take().is_some() {
            if matches!(self.text_focus, Some(TextFocusTarget::PickerSearch)) {
                self.text_focus = None;
            }
            return EscapeOutcome::ClosedPicker;
        }
        if let Some(target) = self.text_focus.take() {
            return EscapeOutcome::CancelledTextFocus(target);
        }
        if !self.overlay.is_none() {
            self.overlay = OverlayState::None;
            return EscapeOutcome::ClosedOverlay;
        }
        EscapeOutcome::None
    }
}
