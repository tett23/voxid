//! `overlay_state` submodule of `VoxidApp` (root ADR 0178).

use super::*;

impl VoxidApp {
    /// Derives the single active [`OverlayKind`] with strict priority so at most one modal
    /// overlay renders simultaneously (root ADR 0178, invariant `I1`).
    #[must_use]
    pub fn active_overlay_kind(&self) -> OverlayKind {
        if self.quit_confirmation.is_some() {
            return OverlayKind::QuitConfirmation;
        }
        if self.restart_confirmation.is_some() {
            return OverlayKind::RestartConfirmation;
        }
        if self.gui_restart_confirmation.is_some() {
            return OverlayKind::GuiRestartConfirmation;
        }
        if self.state.blocking_reason() == Some(UiBlockingReason::UserConsentRequired)
            && self.state.consent_prompt.is_some()
        {
            return OverlayKind::Consent;
        }
        if self.onboarding_wizard.is_some() {
            return OverlayKind::OnboardingWizard;
        }
        if self.group_sync_conflict_modal.is_some() {
            return OverlayKind::GroupSyncConflict;
        }
        if self.degraded_diagnosis_modal.open {
            return OverlayKind::DegradedDiagnosis;
        }
        if self.foley_editor.is_some() {
            return OverlayKind::FoleyEditor;
        }
        if self.chain_import.preview.is_some() {
            return OverlayKind::ChainPreview;
        }
        if self.chain_import.open {
            return OverlayKind::ChainImport;
        }
        if self.chain_export.open {
            return OverlayKind::ChainExport;
        }
        if self.config_profile_manage_open {
            return OverlayKind::ConfigProfileManage;
        }
        if self.show_settings_panel {
            return OverlayKind::Settings;
        }
        OverlayKind::None
    }

    /// Derives the single active [`OverlayState`] with strict priority (root ADR 0178, `I1`).
    #[must_use]
    pub fn active_overlay(&self) -> OverlayState {
        match self.active_overlay_kind() {
            OverlayKind::None => OverlayState::None,
            OverlayKind::Settings => OverlayState::Settings {
                tab: self.active_settings_tab,
            },
            OverlayKind::ConfigProfileManage => OverlayState::ConfigProfileManage,
            OverlayKind::ChainExport => OverlayState::ChainExport(self.chain_export.clone()),
            OverlayKind::ChainImport => OverlayState::ChainImport(self.chain_import.clone()),
            OverlayKind::ChainPreview => self
                .chain_import
                .preview
                .clone()
                .map_or(OverlayState::None, OverlayState::ChainPreview),
            OverlayKind::FoleyEditor => OverlayState::FoleyEditor,
            OverlayKind::DegradedDiagnosis => OverlayState::DegradedDiagnosis,
            OverlayKind::GroupSyncConflict => self
                .group_sync_conflict_modal
                .clone()
                .map_or(OverlayState::None, OverlayState::GroupSyncConflict),
            OverlayKind::Consent => self
                .state
                .consent_prompt
                .clone()
                .map_or(OverlayState::None, OverlayState::Consent),
            OverlayKind::OnboardingWizard => self
                .onboarding_wizard
                .clone()
                .map_or(OverlayState::None, OverlayState::OnboardingWizard),
            OverlayKind::RestartConfirmation => self
                .restart_confirmation
                .map_or(OverlayState::None, OverlayState::RestartConfirmation),
            OverlayKind::QuitConfirmation => self
                .quit_confirmation
                .clone()
                .map_or(OverlayState::None, OverlayState::QuitConfirmation),
            OverlayKind::GuiRestartConfirmation => self
                .gui_restart_confirmation
                .clone()
                .map_or(OverlayState::None, OverlayState::GuiRestartConfirmation),
        }
    }

    /// Derives the single active [`ContextMenuState`] across all exclusive menus (root ADR 0178, `I1`, ADR 0201).
    #[must_use]
    pub fn active_context_menu(&self) -> Option<ContextMenuState> {
        if self.config_profile_menu_open {
            return Some(ContextMenuState::ConfigProfileMenu);
        }
        if let Some((menu_id, x, y)) = self.overflow_menu {
            return Some(ContextMenuState::Overflow { menu_id, x, y });
        }
        if let Some((x, y)) = self.add_node_palette_menu {
            return Some(ContextMenuState::AddNodePalette { x, y });
        }
        if let Some((id, x, y)) = self.channel_context_menu {
            return Some(ContextMenuState::Channel { id, x, y });
        }
        if let Some((ref node_id, x, y)) = self.node_context_menu {
            return Some(ContextMenuState::Node {
                node_id: node_id.clone(),
                x,
                y,
            });
        }
        if let Some((ref from, ref to, x, y)) = self.edge_context_menu {
            return Some(ContextMenuState::Edge {
                from: from.clone(),
                to: to.clone(),
                x,
                y,
            });
        }
        if let Some((ref group_id, x, y)) = self.group_context_menu {
            return Some(ContextMenuState::Group {
                group_id: group_id.clone(),
                x,
                y,
            });
        }
        if let Some((ref button_id, x, y)) = self.se_pad_context_menu {
            return Some(ContextMenuState::SePad {
                button_id: button_id.clone(),
                x,
                y,
            });
        }
        if let Some((deck, ref track_id, x, y)) = self.deck_track_context_menu {
            return Some(ContextMenuState::DeckTrack {
                deck,
                track_id: track_id.clone(),
                x,
                y,
            });
        }
        None
    }

    pub(crate) fn active_node_context_menu(&self) -> Option<(String, f32, f32)> {
        match self.active_context_menu() {
            Some(ContextMenuState::Node { node_id, x, y }) => Some((node_id, x, y)),
            _ => None,
        }
    }

    pub(crate) fn active_edge_context_menu(
        &self,
    ) -> Option<(GraphPortRef, GraphPortRef, f32, f32)> {
        match self.active_context_menu() {
            Some(ContextMenuState::Edge { from, to, x, y }) => Some((from, to, x, y)),
            _ => None,
        }
    }

    pub(crate) fn active_group_context_menu(&self) -> Option<(String, f32, f32)> {
        match self.active_context_menu() {
            Some(ContextMenuState::Group { group_id, x, y }) => Some((group_id, x, y)),
            _ => None,
        }
    }

    /// Returns `true` when non-confirmation overlays and menus may open.
    #[must_use]
    pub(crate) fn can_open_non_confirmation_overlay(&self) -> bool {
        !self.active_overlay_kind().is_high_priority_confirmation()
    }

    /// Closes all context and overflow menus (including `config_profile_menu_open`, `overflow_menu`, and `add_node_palette_menu`).
    pub fn close_all_context_menus(&mut self) -> bool {
        let mut changed = false;
        if self.config_profile_menu_open {
            self.config_profile_menu_open = false;
            changed = true;
        }
        if self.overflow_menu.take().is_some() {
            changed = true;
        }
        if self.add_node_palette_menu.take().is_some() {
            changed = true;
        }
        if self.channel_context_menu.take().is_some() {
            changed = true;
        }
        if self.node_context_menu.take().is_some() {
            changed = true;
        }
        if self.edge_context_menu.take().is_some() {
            changed = true;
        }
        if self.group_context_menu.take().is_some() {
            changed = true;
        }
        if self.se_pad_context_menu.take().is_some() {
            changed = true;
        }
        if self.deck_track_context_menu.take().is_some() {
            changed = true;
        }
        if self.ui.close_context_menu() {
            changed = true;
        }
        changed
    }

    /// Opens `menu` exclusively, closing any other context menu and active picker.
    pub fn open_context_menu(&mut self, menu: ContextMenuState) -> bool {
        if !self.can_open_non_confirmation_overlay() {
            return false;
        }
        self.close_all_context_menus();
        self.close_picker();
        match &menu {
            ContextMenuState::ConfigProfileMenu => self.config_profile_menu_open = true,
            ContextMenuState::Overflow { menu_id, x, y } => {
                self.overflow_menu = Some((*menu_id, *x, *y));
            }
            ContextMenuState::AddNodePalette { x, y } => {
                self.add_node_palette_menu = Some((*x, *y));
            }
            ContextMenuState::Channel { id, x, y } => {
                self.channel_context_menu = Some((*id, *x, *y));
            }
            ContextMenuState::Node { node_id, x, y } => {
                self.node_context_menu = Some((node_id.clone(), *x, *y));
            }
            ContextMenuState::Edge { from, to, x, y } => {
                self.edge_context_menu = Some((from.clone(), to.clone(), *x, *y));
            }
            ContextMenuState::Group { group_id, x, y } => {
                self.group_context_menu = Some((group_id.clone(), *x, *y));
            }
            ContextMenuState::SePad { button_id, x, y } => {
                self.se_pad_context_menu = Some((button_id.clone(), *x, *y));
            }
            ContextMenuState::DeckTrack {
                deck,
                track_id,
                x,
                y,
            } => {
                self.deck_track_context_menu = Some((*deck, track_id.clone(), *x, *y));
            }
        }
        self.ui.open_context_menu(menu)
    }

    /// Toggles an overflow menu exclusively (ADR 0201).
    pub fn toggle_overflow_menu(&mut self, menu_id: &'static str, x: f32, y: f32) -> bool {
        if matches!(
            self.active_context_menu(),
            Some(ContextMenuState::Overflow { menu_id: cur, .. }) if cur == menu_id
        ) {
            self.close_all_context_menus();
            false
        } else {
            self.open_context_menu(ContextMenuState::Overflow { menu_id, x, y })
        }
    }

    /// Toggles the categorized `+ Add Node` palette menu exclusively (ADR 0201).
    pub fn toggle_add_node_palette_menu(&mut self, x: f32, y: f32) -> bool {
        if matches!(
            self.active_context_menu(),
            Some(ContextMenuState::AddNodePalette { .. })
        ) {
            self.close_all_context_menus();
            false
        } else {
            self.open_context_menu(ContextMenuState::AddNodePalette { x, y })
        }
    }

    pub(crate) fn open_node_context_menu(&mut self, node_id: String, x: f32, y: f32) -> bool {
        self.open_context_menu(ContextMenuState::Node { node_id, x, y })
    }

    pub(crate) fn open_edge_context_menu(
        &mut self,
        from: GraphPortRef,
        to: GraphPortRef,
        x: f32,
        y: f32,
    ) -> bool {
        self.open_context_menu(ContextMenuState::Edge { from, to, x, y })
    }

    pub(crate) fn open_group_context_menu(&mut self, group_id: String, x: f32, y: f32) -> bool {
        self.open_context_menu(ContextMenuState::Group { group_id, x, y })
    }

    pub(crate) fn open_se_pad_context_menu(&mut self, button_id: String, x: f32, y: f32) -> bool {
        self.open_context_menu(ContextMenuState::SePad { button_id, x, y })
    }

    pub(crate) fn open_deck_track_context_menu(
        &mut self,
        deck: TrackDeck,
        track_id: String,
        x: f32,
        y: f32,
    ) -> bool {
        self.open_context_menu(ContextMenuState::DeckTrack {
            deck,
            track_id,
            x,
            y,
        })
    }

    pub(super) fn clear_settings_asset_text_field(&mut self) {
        if matches!(
            self.active_asset_text_field,
            Some(
                AssetTextField::RecordingOutputDir
                    | AssetTextField::AssetLoadDir
                    | AssetTextField::ObsUrl
                    | AssetTextField::ObsPasswordEnv
                    | AssetTextField::ObsPassword
                    | AssetTextField::ObsCrossfadeMs
                    | AssetTextField::ObsFallbackSnapshot
                    | AssetTextField::ObsBindingScene
                    | AssetTextField::ObsBindingSnapshot
                    | AssetTextField::ObsBindingProfile
            )
        ) {
            self.active_asset_text_field = None;
        }
    }

    pub(crate) fn clear_other_overlays_for(&mut self, keep: OverlayKind) {
        if keep != OverlayKind::Settings && self.show_settings_panel {
            self.show_settings_panel = false;
            self.clear_settings_asset_text_field();
        }
        if keep != OverlayKind::ConfigProfileManage {
            self.config_profile_manage_open = false;
            self.config_profile_rename_target = None;
            self.config_profile_error = None;
        }
        if keep != OverlayKind::ChainExport {
            self.chain_export.open = false;
            self.chain_export.error = None;
        }
        if keep != OverlayKind::ChainImport {
            self.chain_import.open = false;
            self.chain_import.error = None;
        }
        if keep != OverlayKind::ChainPreview {
            self.chain_import.preview = None;
        }
        if keep != OverlayKind::FoleyEditor && self.foley_editor.is_some() {
            self.close_foley_editor_force();
        }
        if keep != OverlayKind::DegradedDiagnosis {
            self.degraded_diagnosis_modal.open = false;
        }
        if keep != OverlayKind::GroupSyncConflict {
            self.group_sync_conflict_modal = None;
        }
        if keep != OverlayKind::Consent {
            self.state.consent_prompt = None;
        }
        if keep != OverlayKind::OnboardingWizard {
            self.onboarding_wizard = None;
        }
        if keep.is_high_priority_confirmation() {
            if keep != OverlayKind::RestartConfirmation {
                self.restart_confirmation = None;
            }
            if keep != OverlayKind::QuitConfirmation {
                self.quit_confirmation = None;
            }
            if keep != OverlayKind::GuiRestartConfirmation {
                self.gui_restart_confirmation = None;
            }
        }
        if keep != OverlayKind::None {
            self.close_all_context_menus();
            self.active_picker = None;
            self.active_picker_replace_channel = None;
            let _ = self.ui.set_active_picker(None);
        }
    }

    pub(crate) fn prepare_overlay_transition(&mut self, next: OverlayState) -> bool {
        let kind = next.kind();
        if !kind.is_high_priority_confirmation() && !self.can_open_non_confirmation_overlay() {
            return false;
        }
        self.clear_other_overlays_for(kind);
        self.ui.open_overlay(next)
    }

    /// Explicitly overwrites any open overlay (such as `Settings` or `DegradedDiagnosis`) with
    /// a high-priority confirmation modal (root ADR 0178, ADR 0174, ADR 0175).
    pub(crate) fn open_confirmation_overlay(&mut self, next: OverlayState) {
        let kind = next.kind();
        self.clear_other_overlays_for(kind);
        match &next {
            OverlayState::RestartConfirmation(state) => {
                self.restart_confirmation = Some(*state);
            }
            OverlayState::QuitConfirmation(state) => {
                self.quit_confirmation = Some(state.clone());
            }
            OverlayState::GuiRestartConfirmation(plan) => {
                self.gui_restart_confirmation = Some(plan.clone());
            }
            OverlayState::Consent(prompt) => {
                self.state.consent_prompt = Some(prompt.clone());
            }
            _ => {}
        }
        self.ui.open_confirmation_overlay(next);
    }

    /// Derives the currently focused text input target, including `se_search_focused` and
    /// `eq_freq_input` (root ADR 0178, invariant `I3`).
    #[must_use]
    pub fn active_text_focus(&self) -> Option<TextFocusTarget> {
        if self.inline_rename.is_some() {
            return Some(TextFocusTarget::InlineRename);
        }
        if self.profile_rename.is_some() {
            return Some(TextFocusTarget::ProfileRename);
        }
        if self.stage_rename.is_some() {
            return Some(TextFocusTarget::StageRename);
        }
        if self.group_rename_input.is_some() {
            return Some(TextFocusTarget::GroupRename);
        }
        if self.se_search_focused {
            return Some(TextFocusTarget::SeSearch);
        }
        if self.eq_freq_input.is_some() {
            return Some(TextFocusTarget::EqFreqInput);
        }
        if let Some(field) = self.active_asset_text_field {
            return Some(TextFocusTarget::AssetTextField(field));
        }
        if self.active_picker.is_some() {
            return Some(TextFocusTarget::PickerSearch);
        }
        if self.config_profile_manage_open && self.config_profile_rename_target.is_some() {
            return Some(TextFocusTarget::ConfigProfileField);
        }
        if matches!(self.ui.text_focus, Some(TextFocusTarget::ChainDialogField)) {
            return Some(TextFocusTarget::ChainDialogField);
        }
        None
    }

    pub fn is_text_input_focused(&self) -> bool {
        self.active_text_focus().is_some()
    }

    /// Closes the settings panel and clears settings-scoped text focus.
    pub fn close_settings_panel(&mut self) {
        self.show_settings_panel = false;
        self.clear_settings_asset_text_field();
        if matches!(self.ui.overlay, OverlayState::Settings { .. }) {
            self.ui.close_overlay();
        }
    }

    /// Applies unified `Escape` precedence across confirmations, menus, pickers, text inputs,
    /// and general modal overlays (root ADR 0178, invariants `I1` and `I3`).
    pub fn handle_escape_key(&mut self) -> EscapeOutcome {
        // 1. High-priority confirmation modals always win and return to OverlayState::None.
        if self.cancel_quit_confirmation() {
            return EscapeOutcome::ClosedConfirmation;
        }
        if self.restart_confirmation.take().is_some() {
            self.ui.close_overlay();
            return EscapeOutcome::ClosedConfirmation;
        }
        if self.cancel_gui_restart() {
            return EscapeOutcome::ClosedConfirmation;
        }
        // 2. Context menus (all 5 including ConfigProfileMenu) and device pickers.
        if self.close_all_context_menus() {
            return EscapeOutcome::ClosedContextMenu;
        }
        if self.close_picker() {
            return EscapeOutcome::ClosedPicker;
        }
        // 3. Inline text editing.
        if let Some(target) = self.active_text_focus() {
            match target {
                TextFocusTarget::InlineRename => self.cancel_inline_rename(),
                TextFocusTarget::ProfileRename => self.profile_rename = None,
                TextFocusTarget::StageRename => self.cancel_stage_rename(),
                TextFocusTarget::GroupRename => self.cancel_group_rename(),
                TextFocusTarget::SeSearch => self.se_search_focused = false,
                TextFocusTarget::EqFreqInput => self.cancel_eq_freq_input(),
                TextFocusTarget::AssetTextField(_) => self.active_asset_text_field = None,
                TextFocusTarget::PickerSearch => {
                    self.close_picker();
                }
                TextFocusTarget::ConfigProfileField => {
                    self.config_profile_rename_target = None;
                }
                TextFocusTarget::ChainDialogField => {}
            }
            if self.ui.text_focus == Some(target) {
                self.ui.set_text_focus(None);
            }
            return EscapeOutcome::CancelledTextFocus(target);
        }
        // 4. General modal overlays (including ADR 0196 GroupSyncConflict and ADR 0192 DegradedDiagnosis).
        match self.active_overlay_kind() {
            OverlayKind::GroupSyncConflict => {
                self.close_group_sync_conflict_modal();
                EscapeOutcome::ClosedOverlay
            }
            OverlayKind::DegradedDiagnosis => {
                self.close_degraded_diagnosis_modal();
                EscapeOutcome::ClosedOverlay
            }
            OverlayKind::Consent => {
                self.cancel_consent_prompt();
                EscapeOutcome::ClosedOverlay
            }
            OverlayKind::OnboardingWizard => {
                self.skip_onboarding_wizard();
                EscapeOutcome::ClosedOverlay
            }
            OverlayKind::FoleyEditor => {
                self.request_close_foley_editor();
                EscapeOutcome::ClosedOverlay
            }
            OverlayKind::ChainPreview | OverlayKind::ChainImport => {
                self.close_chain_import_modal();
                EscapeOutcome::ClosedOverlay
            }
            OverlayKind::ChainExport => {
                self.close_chain_export_modal();
                EscapeOutcome::ClosedOverlay
            }
            OverlayKind::ConfigProfileManage => {
                self.close_config_profile_manage_modal();
                EscapeOutcome::ClosedOverlay
            }
            OverlayKind::Settings => {
                self.close_settings_panel();
                EscapeOutcome::ClosedOverlay
            }
            OverlayKind::None
            | OverlayKind::RestartConfirmation
            | OverlayKind::QuitConfirmation
            | OverlayKind::GuiRestartConfirmation => EscapeOutcome::None,
        }
    }

    pub fn is_panning_canvas(&self) -> bool {
        self.panning_canvas.is_some()
    }

    pub fn profiles_snapshot(&self) -> Vec<voxid::config::VoiceProfileConfig> {
        self.bridge
            .as_ref()
            .map(|b| b.profiles().to_vec())
            .unwrap_or_default()
    }

    pub(super) fn apply_send_update(
        &mut self,
        input_cid: ChannelId,
        bus_id: BusId,
        level_db: f32,
        mode: PrePostMode,
        enabled: bool,
    ) {
        let Some(input_id) = self.input_id_for_channel(input_cid) else {
            return;
        };
        let Some(output_id) = self
            .desired_config
            .outputs
            .get(bus_id.0 as usize)
            .map(|o| o.id.clone())
        else {
            return;
        };
        let tap = match mode {
            PrePostMode::PreFader => voxid::config::SendTap::PreFader,
            PrePostMode::PostFader => voxid::config::SendTap::PostFader,
        };
        self.commit_config_live(crate::state_actions::StateAction::SetSend {
            input_id,
            output_id,
            level_db,
            tap,
            enabled,
        });
    }

    pub fn apply_master_bypass(&mut self) {
        let next_bypass = !self.session_audio.master_bypass;
        let _ = self.dispatch_action(AppAction::SetMasterBypass {
            bypass: next_bypass,
        });
    }
}
