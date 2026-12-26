//! `overlay_state` submodule of `VoxidApp` (root ADR 0178).

use super::*;

impl VoxidApp {
    /// Returns the kind of the open overlay (root ADR 0178, invariant `I1`).
    #[must_use]
    pub const fn active_overlay_kind(&self) -> OverlayKind {
        self.ui.overlay().kind()
    }

    /// Returns the open overlay (root ADR 0178, `I1`).
    #[must_use]
    pub const fn active_overlay(&self) -> &OverlayState {
        self.ui.overlay()
    }

    /// Returns the open menu (root ADR 0178, `I1`, ADR 0201).
    #[must_use]
    pub fn active_context_menu(&self) -> Option<ContextMenuState> {
        self.ui.context_menu().cloned()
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

    /// Closes the open context or overflow menu.
    pub fn close_all_context_menus(&mut self) -> bool {
        self.ui.close_context_menu()
    }

    /// Closes the menu of a node, an edge, or a group, and leaves other menus open.
    pub(crate) fn close_graph_context_menu(&mut self) {
        if matches!(
            self.ui.context_menu(),
            Some(
                ContextMenuState::Node { .. }
                    | ContextMenuState::Edge { .. }
                    | ContextMenuState::Group { .. }
            )
        ) {
            self.ui.close_context_menu();
        }
    }

    /// Opens `menu` exclusively, closing any other context menu and active picker.
    pub fn open_context_menu(&mut self, menu: ContextMenuState) -> bool {
        if !self.can_open_non_confirmation_overlay() {
            return false;
        }
        self.close_picker();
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
        self.forms.stop_editing_settings();
    }

    /// Does what closing `closed` needs outside of `ui`, however it was closed (root ADR 0246).
    fn clean_up_after_overlay(&mut self, closed: &OverlayState) {
        match closed {
            // The settings may still be behind a consent prompt, or shown again after it.
            OverlayState::Settings
            | OverlayState::Consent {
                return_to_settings: true,
                ..
            } if !self.ui.is_settings_shown() => self.clear_settings_asset_text_field(),
            OverlayState::ConfigProfileManage => self.profile_form.close(),
            OverlayState::ForceRestartConfirmation(_) => self.unfinished_restart = None,
            OverlayState::ChainExport => self.chain_export.error = None,
            OverlayState::ChainImport => self.chain_import.error = None,
            OverlayState::FoleyEditor(_) => {
                let _ = self.dispatch_effect(BridgeEffect::StopFoleyPreview);
                self.assets.stop_preview();
            }
            _ => {}
        }
    }

    /// Opens `next` in place of any other overlay. Returns `false` when a confirmation modal
    /// blocks it.
    pub(crate) fn prepare_overlay_transition(&mut self, next: OverlayState) -> bool {
        let kind = next.kind();
        let Ok(replaced) = self.ui.open_overlay(next) else {
            return false;
        };
        if replaced.kind() != kind {
            self.clean_up_after_overlay(&replaced);
        }
        true
    }

    /// Explicitly overwrites any open overlay (such as `Settings` or `DegradedDiagnosis`) with
    /// a high-priority confirmation modal (root ADR 0178, ADR 0174, ADR 0175).
    pub(crate) fn open_confirmation_overlay(&mut self, next: OverlayState) {
        let replaced = self.ui.open_confirmation_overlay(next);
        self.clean_up_after_overlay(&replaced);
    }

    /// Closes the open overlay when it is of `kind`, and returns it.
    pub(crate) fn close_overlay_of(&mut self, kind: OverlayKind) -> Option<OverlayState> {
        if kind == OverlayKind::None || self.active_overlay_kind() != kind {
            return None;
        }
        let closed = self.ui.close_overlay();
        self.clean_up_after_overlay(&closed);
        Some(closed)
    }

    /// Opens `prompt`. The settings stay open behind a prompt that they ask for (ADR 0189).
    pub(super) fn open_consent_prompt(&mut self, prompt: ConsentPromptState) {
        let return_to_settings = self.ui.is_settings_shown()
            && matches!(
                prompt.action,
                ConsentAction::UninstallDriver | ConsentAction::UninstallApplication { .. }
            );
        self.prepare_overlay_transition(OverlayState::Consent {
            prompt,
            return_to_settings,
        });
    }

    /// Closes the consent prompt, goes back to the settings behind it, and returns it.
    pub(super) fn close_consent_prompt(&mut self) -> Option<ConsentPromptState> {
        match self.close_overlay_of(OverlayKind::Consent)? {
            OverlayState::Consent { prompt, .. } => Some(prompt),
            _ => None,
        }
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
        if self.node_editor.group_rename().is_some() {
            return Some(TextFocusTarget::GroupRename);
        }
        if self.deck.is_se_search_focused() {
            return Some(TextFocusTarget::SeSearch);
        }
        if self.eq.freq_input().is_some() {
            return Some(TextFocusTarget::EqFreqInput);
        }
        if let Some(field) = self.forms.editing() {
            return Some(TextFocusTarget::AssetTextField(field));
        }
        if self.ui.picker().is_some() {
            return Some(TextFocusTarget::PickerSearch);
        }
        if self.active_overlay_kind() == OverlayKind::ConfigProfileManage
            && self.profile_form.rename_target().is_some()
        {
            return Some(TextFocusTarget::ConfigProfileField);
        }
        if matches!(
            self.ui.text_focus(),
            Some(TextFocusTarget::ChainDialogField)
        ) {
            return Some(TextFocusTarget::ChainDialogField);
        }
        None
    }

    pub fn is_text_input_focused(&self) -> bool {
        self.active_text_focus().is_some()
    }

    /// Closes the settings panel and clears settings-scoped text focus.
    pub fn close_settings_panel(&mut self) {
        self.clear_settings_asset_text_field();
        self.close_overlay_of(OverlayKind::Settings);
        self.ui.close_settings_behind_consent();
    }

    /// Applies unified `Escape` precedence across confirmations, menus, pickers, text inputs,
    /// and general modal overlays (root ADR 0178, invariants `I1` and `I3`).
    pub fn handle_escape_key(&mut self) -> EscapeOutcome {
        // 1. High-priority confirmation modals always win and return to OverlayState::None.
        if self.cancel_quit_confirmation() {
            return EscapeOutcome::ClosedConfirmation;
        }
        if self
            .close_overlay_of(OverlayKind::RestartConfirmation)
            .is_some()
        {
            return EscapeOutcome::ClosedConfirmation;
        }
        if self.cancel_force_restart() {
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
                TextFocusTarget::SeSearch => self.deck.end_se_search(),
                TextFocusTarget::EqFreqInput => self.cancel_eq_freq_input(),
                TextFocusTarget::AssetTextField(_) => self.forms.stop_editing(),
                TextFocusTarget::PickerSearch => {
                    self.close_picker();
                }
                TextFocusTarget::ConfigProfileField => {
                    self.profile_form.stop_rename();
                }
                TextFocusTarget::ChainDialogField => {}
            }
            if self.ui.text_focus() == Some(target) {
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
            | OverlayKind::ForceRestartConfirmation
            | OverlayKind::QuitConfirmation
            | OverlayKind::GuiRestartConfirmation => EscapeOutcome::None,
        }
    }

    pub fn is_panning_canvas(&self) -> bool {
        self.node_editor.is_panning()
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
