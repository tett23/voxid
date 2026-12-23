//! `overlay_state` submodule of `VoxidApp` (root ADR 0178).

use super::*;

impl VoxidApp {
    /// Returns the kind of the shown overlay (root ADR 0178, invariant `I1`).
    ///
    /// Until stage 3 of root ADR 0246, fields of the app hold the settings, the configuration
    /// profiles, and the chain dialogs, and `ui.overlay` holds the others, which go first.
    #[must_use]
    pub fn active_overlay_kind(&self) -> OverlayKind {
        let kind = self.ui.overlay.kind();
        if !kind.is_held_by_app_fields() {
            return kind;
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

    /// Returns the shown overlay (root ADR 0178, `I1`).
    #[must_use]
    pub fn active_overlay(&self) -> OverlayState {
        match self.active_overlay_kind() {
            OverlayKind::None => OverlayState::None,
            OverlayKind::Settings => OverlayState::Settings {
                tab: self.forms.settings_tab(),
            },
            OverlayKind::ConfigProfileManage => OverlayState::ConfigProfileManage,
            OverlayKind::ChainExport => OverlayState::ChainExport(self.chain_export.clone()),
            OverlayKind::ChainImport => OverlayState::ChainImport(self.chain_import.clone()),
            OverlayKind::ChainPreview => self
                .chain_import
                .preview
                .clone()
                .map_or(OverlayState::None, OverlayState::ChainPreview),
            _ => self.ui.overlay.clone(),
        }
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

    /// Closes the overlays that fields of the app hold, except `keep`. Stage 3 of root ADR 0246
    /// moves them to `ui.overlay` and their cleanup to [`Self::clean_up_after_overlay`].
    pub(crate) fn close_overlays_in_fields_except(&mut self, keep: OverlayKind) {
        if keep != OverlayKind::Settings && self.show_settings_panel {
            self.show_settings_panel = false;
            self.clear_settings_asset_text_field();
        }
        if keep != OverlayKind::ConfigProfileManage {
            self.config_profile_manage_open = false;
            self.profile_form.close();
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
    }

    /// Does what closing `closed` needs outside of `ui`, however it was closed (root ADR 0246).
    fn clean_up_after_overlay(&mut self, closed: &OverlayState) {
        if matches!(closed, OverlayState::FoleyEditor(_)) {
            let _ = self.dispatch_effect(BridgeEffect::StopFoleyPreview);
            self.assets.stop_preview();
        }
    }

    /// Opens `next` in place of any other overlay. Returns `false` when a confirmation modal
    /// blocks it.
    pub(crate) fn prepare_overlay_transition(&mut self, next: OverlayState) -> bool {
        let kind = next.kind();
        if !kind.is_high_priority_confirmation() && !self.can_open_non_confirmation_overlay() {
            return false;
        }
        self.close_overlays_in_fields_except(kind);
        self.open_overlay_over_fields(next)
    }

    /// Opens `next` and leaves the overlays in the fields of the app as they are.
    fn open_overlay_over_fields(&mut self, next: OverlayState) -> bool {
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
        self.close_overlays_in_fields_except(next.kind());
        let replaced = self.ui.open_confirmation_overlay(next);
        self.clean_up_after_overlay(&replaced);
    }

    /// Closes the overlay in `ui` when it is of `kind`, and returns it.
    pub(crate) fn close_overlay_of(&mut self, kind: OverlayKind) -> Option<OverlayState> {
        if kind == OverlayKind::None || self.ui.overlay.kind() != kind {
            return None;
        }
        let closed = self.ui.close_overlay();
        self.clean_up_after_overlay(&closed);
        Some(closed)
    }

    /// Opens `prompt`. The settings stay open behind a prompt that they ask for (ADR 0189).
    pub(super) fn open_consent_prompt(&mut self, prompt: ConsentPromptState) {
        let return_to_settings = self.show_settings_panel
            && matches!(
                prompt.action,
                ConsentAction::UninstallDriver | ConsentAction::UninstallApplication { .. }
            );
        let next = OverlayState::Consent {
            prompt,
            return_to_settings,
        };
        if return_to_settings {
            self.close_picker();
            self.open_overlay_over_fields(next);
        } else {
            self.prepare_overlay_transition(next);
        }
    }

    /// Closes the consent prompt, goes back to the settings behind it, and returns it.
    pub(super) fn close_consent_prompt(&mut self) -> Option<ConsentPromptState> {
        let OverlayState::Consent {
            prompt,
            return_to_settings,
        } = self.close_overlay_of(OverlayKind::Consent)?
        else {
            return None;
        };
        if return_to_settings {
            self.open_overlay_over_fields(OverlayState::Settings {
                tab: self.forms.settings_tab(),
            });
        }
        Some(prompt)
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
        if self.config_profile_manage_open && self.profile_form.rename_target().is_some() {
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
