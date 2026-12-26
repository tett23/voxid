//! Exclusive UI state types and pure transition rules for `VoxidApp`
//! (root ADR 0178 Phase 4, invariants `I1` and `I3`).

use voxid::config::GraphPortRef;
use voxid::edit::TrackDeck;
use voxid::ui_state::{ChannelId, ConsentPromptState};

use super::AssetTextField;
use crate::chain_ui::ChainImportPreviewState;
use crate::foley_editor::WaveformEditorSession;
use crate::quit_guard::{GuiRestartConfirmationPlan, QuitConfirmationState};
use crate::tray::{ForceRestartConfirmationState, RestartConfirmationState};

/// Centralized focus handles, explicit ring, and nested restore stack for all modals (root ADR 0200).
#[derive(Debug, Clone)]
pub struct ModalFocusHandles {
    pub settings: gpui::FocusHandle,
    pub config_profile_manage: gpui::FocusHandle,
    pub chain_export: gpui::FocusHandle,
    pub chain_import: gpui::FocusHandle,
    pub chain_preview: gpui::FocusHandle,
    pub foley_editor: gpui::FocusHandle,
    pub degraded_diagnosis: gpui::FocusHandle,
    pub group_sync_conflict: gpui::FocusHandle,
    pub consent: gpui::FocusHandle,
    pub onboarding_wizard: gpui::FocusHandle,
    pub restart_confirmation: gpui::FocusHandle,
    pub force_restart_confirmation: gpui::FocusHandle,
    pub quit_confirmation: gpui::FocusHandle,
    pub gui_restart_confirmation: gpui::FocusHandle,
    pub active_focus_ring: Vec<gpui::FocusHandle>,
    pub last_active_overlay: OverlayKind,
    pub focus_restore_stack: Vec<gpui::FocusHandle>,
    pub overlay_restore_stack: Vec<OverlayKind>,
}

impl ModalFocusHandles {
    /// Creates focus handles for every modal overlay in `VoxidApp`.
    #[must_use]
    pub fn new(cx: &mut gpui::App) -> Self {
        Self {
            settings: cx.focus_handle(),
            config_profile_manage: cx.focus_handle(),
            chain_export: cx.focus_handle(),
            chain_import: cx.focus_handle(),
            chain_preview: cx.focus_handle(),
            foley_editor: cx.focus_handle(),
            degraded_diagnosis: cx.focus_handle(),
            group_sync_conflict: cx.focus_handle(),
            consent: cx.focus_handle(),
            onboarding_wizard: cx.focus_handle(),
            restart_confirmation: cx.focus_handle(),
            force_restart_confirmation: cx.focus_handle(),
            quit_confirmation: cx.focus_handle(),
            gui_restart_confirmation: cx.focus_handle(),
            active_focus_ring: Vec::new(),
            last_active_overlay: OverlayKind::None,
            focus_restore_stack: Vec::new(),
            overlay_restore_stack: Vec::new(),
        }
    }

    /// Returns the card [`gpui::FocusHandle`] corresponding to `kind`, if any.
    #[must_use]
    pub fn card_focus_for(&self, kind: OverlayKind) -> Option<&gpui::FocusHandle> {
        match kind {
            OverlayKind::None => None,
            OverlayKind::Settings => Some(&self.settings),
            OverlayKind::ConfigProfileManage => Some(&self.config_profile_manage),
            OverlayKind::ChainExport => Some(&self.chain_export),
            OverlayKind::ChainImport => Some(&self.chain_import),
            OverlayKind::ChainPreview => Some(&self.chain_preview),
            OverlayKind::FoleyEditor => Some(&self.foley_editor),
            OverlayKind::DegradedDiagnosis => Some(&self.degraded_diagnosis),
            OverlayKind::GroupSyncConflict => Some(&self.group_sync_conflict),
            OverlayKind::Consent => Some(&self.consent),
            OverlayKind::OnboardingWizard => Some(&self.onboarding_wizard),
            OverlayKind::RestartConfirmation => Some(&self.restart_confirmation),
            OverlayKind::ForceRestartConfirmation => Some(&self.force_restart_confirmation),
            OverlayKind::QuitConfirmation => Some(&self.quit_confirmation),
            OverlayKind::GuiRestartConfirmation => Some(&self.gui_restart_confirmation),
        }
    }
}

/// Steps keyboard focus within a modal card without allowing focus to escape (root ADR 0200).
pub fn step_modal_focus(
    ring: &[gpui::FocusHandle],
    card_focus: &gpui::FocusHandle,
    reverse: bool,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let rendered: Vec<&gpui::FocusHandle> = ring.iter().filter(|h| h.is_rendered(window)).collect();
    if !rendered.is_empty() {
        let next = if let Some(idx) = rendered.iter().position(|h| h.is_focused(window)) {
            if reverse {
                rendered[idx.checked_sub(1).unwrap_or(rendered.len() - 1)]
            } else {
                rendered[(idx + 1) % rendered.len()]
            }
        } else if reverse {
            rendered[rendered.len() - 1]
        } else {
            rendered[0]
        };
        window.focus(next, cx);
        return;
    }

    if reverse {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
    if !card_focus.contains_focused(window, cx) {
        if !ring.is_empty() {
            let fallback = if reverse {
                &ring[ring.len() - 1]
            } else {
                &ring[0]
            };
            window.focus(fallback, cx);
        } else {
            window.focus(card_focus, cx);
            if !reverse {
                window.focus_next(cx);
                if !card_focus.contains_focused(window, cx) {
                    window.focus(card_focus, cx);
                }
            }
        }
    }
}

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
    OnboardingWizard,
    RestartConfirmation,
    /// Prompt to end a daemon that did not exit (root ADR 0255).
    ForceRestartConfirmation,
    QuitConfirmation,
    /// Restart-GUI-while-recording confirmation (root ADR 0227).
    GuiRestartConfirmation,
}

impl OverlayKind {
    /// Returns `true` when this overlay is a high-priority confirmation modal that blocks
    /// opening other menus or non-confirmation overlays (root ADR 0178, ADR 0174, ADR 0175,
    /// root ADR 0227).
    #[must_use]
    pub const fn is_high_priority_confirmation(self) -> bool {
        matches!(
            self,
            Self::RestartConfirmation
                | Self::ForceRestartConfirmation
                | Self::QuitConfirmation
                | Self::GuiRestartConfirmation
        )
    }

    /// Returns `true` when this overlay represents any confirmation dialog.
    #[must_use]
    pub const fn is_confirmation(self) -> bool {
        matches!(
            self,
            Self::Consent
                | Self::RestartConfirmation
                | Self::ForceRestartConfirmation
                | Self::QuitConfirmation
                | Self::GuiRestartConfirmation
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

/// Active step in the first-run onboarding wizard (root ADR 0202).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnboardingStep {
    #[default]
    WelcomeAndDriver,
    ResidentDaemonOption,
    HealthCheckResult,
}

/// First-run onboarding wizard state (root ADR 0202).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OnboardingWizardState {
    pub step: OnboardingStep,
    pub install_daemon: bool,
    pub in_progress: bool,
    pub health_report: Option<voxid::install::InstallHealthReport>,
    pub last_error: Option<String>,
}

/// Exclusive modal/panel overlay state for `VoxidApp` (root ADR 0178, invariant `I1`).
///
/// A variant holds only the values that are discarded when the overlay closes (root ADR 0246).
///
/// Includes [`OverlayState::DegradedDiagnosis`] from ADR 0192,
/// [`OverlayState::GroupSyncConflict`] from ADR 0196, and
/// [`OverlayState::OnboardingWizard`] from ADR 0202.
#[derive(Debug, Clone, Default)]
pub enum OverlayState {
    #[default]
    None,
    /// The open tab stays in `FormDrafts`, since it is shown when the settings open again.
    Settings,
    ConfigProfileManage,
    /// The drafts stay in `VoxidApp::chain_export`.
    ChainExport,
    /// The draft stays in `VoxidApp::chain_import`.
    ChainImport,
    ChainPreview(Box<ChainImportPreviewState>),
    FoleyEditor(Box<WaveformEditorSession>),
    /// The progress and the result of a recovery stay in `VoxidApp::degraded_diagnosis_modal`,
    /// since they are shown when the modal opens again (ADR 0192).
    DegradedDiagnosis,
    GroupSyncConflict(GroupSyncConflictModalState),
    Consent {
        prompt: ConsentPromptState,
        /// The settings stay behind the prompt and open again when it closes (ADR 0189).
        return_to_settings: bool,
    },
    OnboardingWizard(OnboardingWizardState),
    RestartConfirmation(RestartConfirmationState),
    ForceRestartConfirmation(ForceRestartConfirmationState),
    QuitConfirmation(QuitConfirmationState),
    GuiRestartConfirmation(GuiRestartConfirmationPlan),
}

impl OverlayState {
    /// Returns the zero-allocation [`OverlayKind`] corresponding to this state.
    #[must_use]
    pub const fn kind(&self) -> OverlayKind {
        match self {
            Self::None => OverlayKind::None,
            Self::Settings => OverlayKind::Settings,
            Self::ConfigProfileManage => OverlayKind::ConfigProfileManage,
            Self::ChainExport => OverlayKind::ChainExport,
            Self::ChainImport => OverlayKind::ChainImport,
            Self::ChainPreview(_) => OverlayKind::ChainPreview,
            Self::FoleyEditor(_) => OverlayKind::FoleyEditor,
            Self::DegradedDiagnosis => OverlayKind::DegradedDiagnosis,
            Self::GroupSyncConflict(_) => OverlayKind::GroupSyncConflict,
            Self::Consent { .. } => OverlayKind::Consent,
            Self::OnboardingWizard(_) => OverlayKind::OnboardingWizard,
            Self::RestartConfirmation(_) => OverlayKind::RestartConfirmation,
            Self::ForceRestartConfirmation(_) => OverlayKind::ForceRestartConfirmation,
            Self::QuitConfirmation(_) => OverlayKind::QuitConfirmation,
            Self::GuiRestartConfirmation(_) => OverlayKind::GuiRestartConfirmation,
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
    /// Context menu for an SE pad button (`se-pad-{id}`) (ADR 0208).
    SePad {
        button_id: String,
        x: f32,
        y: f32,
    },
    /// Context menu for a BGM track pill or foley loop row (ADR 0215, ADR 0223).
    DeckTrack {
        deck: TrackDeck,
        track_id: String,
        x: f32,
        y: f32,
    },
    /// Generic progressive-disclosure overflow menu (`chain-menu`, `view-menu`, etc.) (ADR 0201).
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
