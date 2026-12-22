//! Drafts of the asset registration form and the settings tabs, and which of their text fields is
//! being edited (root ADR 0240).

#[cfg(not(target_family = "wasm"))]
use std::sync::mpsc::{Receiver, TryRecvError};

use gpui::FocusHandle;
use voxid::config::{
    AudioAssetCategory, DEFAULT_OBS_CROSSFADE_MS, DEFAULT_OBS_WS_URL, ObsWebSocketConfig,
    RecordingTarget, VoxidConfig, is_recording_target_active,
};
use voxid::ui_state::OperationId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Recording,
    Audio,
    Assets,
    Obs,
    Driver,
    Appearance,
    Advanced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetTextField {
    SearchQuery,
    ManualName,
    ManualPath,
    RecordingOutputDir,
    AssetLoadDir,
    ObsUrl,
    ObsPasswordEnv,
    ObsPassword,
    ObsCrossfadeMs,
    ObsFallbackSnapshot,
    ObsBindingScene,
    ObsBindingSnapshot,
    ObsBindingProfile,
}

impl AssetTextField {
    /// Returns `true` for the fields of the settings panel, which stop being edited with it.
    #[must_use]
    pub const fn is_in_settings(self) -> bool {
        !matches!(
            self,
            Self::SearchQuery | Self::ManualName | Self::ManualPath
        )
    }
}

/// Finished folder dialog: the loading operation to finish and the chosen folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderPickerCompletion {
    pub op_id: Option<OperationId>,
    /// `None` when the dialog was cancelled or ended without an answer.
    pub chosen: Option<String>,
}

/// Unsaved input of the asset registration form and the settings tabs.
///
/// `obs_password_input` holds a secret, so this type has no `Debug`.
pub struct FormDrafts {
    show_manual_asset_form: bool,
    manual_asset_name: String,
    manual_asset_path: String,
    manual_asset_category: AudioAssetCategory,
    active_asset_text_field: Option<AssetTextField>,
    asset_text_focus: FocusHandle,
    active_settings_tab: SettingsTab,
    settings_asset_category: AudioAssetCategory,
    asset_dir_input: String,
    asset_settings_error: Option<String>,
    asset_folder_picker_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    asset_folder_picker_rx: Option<Receiver<Option<String>>>,
    recording_dir_input: String,
    recording_target_draft: RecordingTarget,
    recording_settings_error: Option<String>,
    recording_folder_picker_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    recording_folder_picker_rx: Option<Receiver<Option<String>>>,
    obs_url_input: String,
    obs_password_env_input: String,
    obs_password_input: String,
    obs_crossfade_ms_input: String,
    obs_fallback_snapshot_input: String,
    obs_binding_scene_input: String,
    obs_binding_snapshot_input: String,
    obs_binding_profile_input: String,
    obs_settings_error: Option<String>,
}

impl FormDrafts {
    #[must_use]
    pub fn new(
        focus: FocusHandle,
        recording_dir: String,
        recording_target: RecordingTarget,
    ) -> Self {
        Self {
            show_manual_asset_form: false,
            manual_asset_name: String::new(),
            manual_asset_path: String::new(),
            manual_asset_category: AudioAssetCategory::Bgm,
            active_asset_text_field: None,
            asset_text_focus: focus,
            active_settings_tab: SettingsTab::default(),
            settings_asset_category: AudioAssetCategory::Bgm,
            asset_dir_input: String::new(),
            asset_settings_error: None,
            asset_folder_picker_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            asset_folder_picker_rx: None,
            recording_dir_input: recording_dir,
            recording_target_draft: recording_target,
            recording_settings_error: None,
            recording_folder_picker_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            recording_folder_picker_rx: None,
            obs_url_input: DEFAULT_OBS_WS_URL.to_string(),
            obs_password_env_input: String::new(),
            obs_password_input: String::new(),
            obs_crossfade_ms_input: format!("{DEFAULT_OBS_CROSSFADE_MS:.1}"),
            obs_fallback_snapshot_input: String::new(),
            obs_binding_scene_input: String::new(),
            obs_binding_snapshot_input: String::new(),
            obs_binding_profile_input: String::new(),
            obs_settings_error: None,
        }
    }

    // Text fields

    /// Keyboard focus shared by every text field of the forms.
    #[must_use]
    pub const fn text_focus(&self) -> &FocusHandle {
        &self.asset_text_focus
    }

    /// Text field that receives key input.
    #[must_use]
    pub const fn editing(&self) -> Option<AssetTextField> {
        self.active_asset_text_field
    }

    #[must_use]
    pub fn is_editing(&self, field: AssetTextField) -> bool {
        self.active_asset_text_field == Some(field)
    }

    pub fn start_editing(&mut self, field: AssetTextField) {
        self.active_asset_text_field = Some(field);
    }

    pub fn stop_editing(&mut self) {
        self.active_asset_text_field = None;
    }

    /// Stops editing when the field belongs to the settings panel.
    pub fn stop_editing_settings(&mut self) {
        if self
            .active_asset_text_field
            .is_some_and(AssetTextField::is_in_settings)
        {
            self.stop_editing();
        }
    }

    /// Draft of `field`. Empty for [`AssetTextField::SearchQuery`], which is not a draft.
    #[must_use]
    pub fn text(&self, field: AssetTextField) -> &str {
        match field {
            AssetTextField::SearchQuery => "",
            AssetTextField::ManualName => &self.manual_asset_name,
            AssetTextField::ManualPath => &self.manual_asset_path,
            AssetTextField::RecordingOutputDir => &self.recording_dir_input,
            AssetTextField::AssetLoadDir => &self.asset_dir_input,
            AssetTextField::ObsUrl => &self.obs_url_input,
            AssetTextField::ObsPasswordEnv => &self.obs_password_env_input,
            AssetTextField::ObsPassword => &self.obs_password_input,
            AssetTextField::ObsCrossfadeMs => &self.obs_crossfade_ms_input,
            AssetTextField::ObsFallbackSnapshot => &self.obs_fallback_snapshot_input,
            AssetTextField::ObsBindingScene => &self.obs_binding_scene_input,
            AssetTextField::ObsBindingSnapshot => &self.obs_binding_snapshot_input,
            AssetTextField::ObsBindingProfile => &self.obs_binding_profile_input,
        }
    }

    fn text_mut(&mut self, field: AssetTextField) -> Option<&mut String> {
        Some(match field {
            AssetTextField::SearchQuery => return None,
            AssetTextField::ManualName => &mut self.manual_asset_name,
            AssetTextField::ManualPath => &mut self.manual_asset_path,
            AssetTextField::RecordingOutputDir => &mut self.recording_dir_input,
            AssetTextField::AssetLoadDir => &mut self.asset_dir_input,
            AssetTextField::ObsUrl => &mut self.obs_url_input,
            AssetTextField::ObsPasswordEnv => &mut self.obs_password_env_input,
            AssetTextField::ObsPassword => &mut self.obs_password_input,
            AssetTextField::ObsCrossfadeMs => &mut self.obs_crossfade_ms_input,
            AssetTextField::ObsFallbackSnapshot => &mut self.obs_fallback_snapshot_input,
            AssetTextField::ObsBindingScene => &mut self.obs_binding_scene_input,
            AssetTextField::ObsBindingSnapshot => &mut self.obs_binding_snapshot_input,
            AssetTextField::ObsBindingProfile => &mut self.obs_binding_profile_input,
        })
    }

    /// Appends typed or pasted text to the draft of `field`.
    pub fn type_text(&mut self, field: AssetTextField, text: &str) {
        if let Some(draft) = self.text_mut(field) {
            draft.push_str(text);
        }
    }

    /// Removes the last character of the draft of `field`.
    pub fn delete_last_char(&mut self, field: AssetTextField) {
        if let Some(draft) = self.text_mut(field) {
            draft.pop();
        }
    }

    // Asset registration form

    #[must_use]
    pub const fn is_manual_asset_form_shown(&self) -> bool {
        self.show_manual_asset_form
    }

    #[must_use]
    pub const fn manual_asset_category(&self) -> AudioAssetCategory {
        self.manual_asset_category
    }

    pub fn show_manual_asset_form(&mut self) {
        self.show_manual_asset_form = true;
    }

    pub fn toggle_manual_asset_form(&mut self) {
        self.show_manual_asset_form = !self.show_manual_asset_form;
    }

    pub fn choose_manual_asset_category(&mut self, category: AudioAssetCategory) {
        self.manual_asset_category = category;
    }

    /// Clears and closes the form after its asset was registered. The category stays.
    pub fn finish_manual_asset(&mut self) {
        self.manual_asset_name.clear();
        self.manual_asset_path.clear();
        self.show_manual_asset_form = false;
        self.stop_editing();
    }

    // Settings panel

    #[must_use]
    pub const fn settings_tab(&self) -> SettingsTab {
        self.active_settings_tab
    }

    /// Shows `tab`. Changing the tab stops editing the fields of the settings panel.
    pub fn select_settings_tab(&mut self, tab: SettingsTab) {
        if self.active_settings_tab != tab {
            self.stop_editing_settings();
        }
        self.active_settings_tab = tab;
    }

    /// Discards what the settings panel does not load from the config when it opens. A scene
    /// binding that was not added yet stays.
    pub fn reset_unsaved_settings(&mut self) {
        self.recording_settings_error = None;
        self.asset_dir_input.clear();
        self.asset_settings_error = None;
        self.obs_settings_error = None;
    }

    // Asset folders

    /// Category whose folders the settings show.
    #[must_use]
    pub const fn settings_asset_category(&self) -> AudioAssetCategory {
        self.settings_asset_category
    }

    #[must_use]
    pub fn asset_settings_error(&self) -> Option<&str> {
        self.asset_settings_error.as_deref()
    }

    pub fn select_settings_asset_category(&mut self, category: AudioAssetCategory) {
        self.settings_asset_category = category;
        self.asset_settings_error = None;
    }

    /// Clears the draft of a folder that was added.
    pub fn finish_asset_dir_added(&mut self) {
        self.asset_dir_input.clear();
        self.asset_settings_error = None;
        if self.is_editing(AssetTextField::AssetLoadDir) {
            self.stop_editing();
        }
    }

    pub fn finish_asset_dir_removed(&mut self) {
        self.asset_settings_error = None;
    }

    pub fn fail_asset_dirs(&mut self, error: impl Into<String>) {
        self.asset_settings_error = Some(error.into());
    }

    #[must_use]
    pub const fn is_asset_folder_picker_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.asset_folder_picker_op_id.is_some() || self.asset_folder_picker_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.asset_folder_picker_op_id.is_some()
        }
    }

    /// Tracks a folder dialog that answers through `rx`. Returns the operation that it replaces,
    /// which the caller finishes.
    #[cfg(not(target_family = "wasm"))]
    pub fn begin_asset_folder_picker(
        &mut self,
        op_id: OperationId,
        rx: Receiver<Option<String>>,
    ) -> Option<OperationId> {
        self.asset_folder_picker_rx = Some(rx);
        self.asset_folder_picker_op_id.replace(op_id)
    }

    /// Returns the finished folder dialog once. The caller adds the chosen folder.
    #[cfg(not(target_family = "wasm"))]
    pub fn poll_asset_folder_picker(&mut self) -> Option<FolderPickerCompletion> {
        let chosen = poll_folder_picker(&mut self.asset_folder_picker_rx)?;
        Some(FolderPickerCompletion {
            op_id: self.asset_folder_picker_op_id.take(),
            chosen,
        })
    }

    // Recording

    #[must_use]
    pub const fn recording_target(&self) -> &RecordingTarget {
        &self.recording_target_draft
    }

    #[must_use]
    pub fn recording_settings_error(&self) -> Option<&str> {
        self.recording_settings_error.as_deref()
    }

    /// Replaces the recording drafts with the saved settings.
    pub fn load_recording(&mut self, dir: String, target: RecordingTarget) {
        self.recording_dir_input = dir;
        self.recording_target_draft = target;
    }

    pub fn choose_recording_target(&mut self, target: RecordingTarget) {
        self.recording_target_draft = target;
    }

    /// Falls back to the monitor output when `config` no longer has the drafted target.
    pub fn drop_missing_recording_target(&mut self, config: &VoxidConfig) {
        if !is_recording_target_active(config, &self.recording_target_draft) {
            self.recording_target_draft = RecordingTarget::MonitorOutput;
        }
    }

    /// Ends editing after the recording drafts were saved.
    pub fn finish_recording_saved(&mut self) {
        self.stop_editing();
        self.recording_settings_error = None;
    }

    /// Clears the folder draft after the default folder was saved.
    pub fn finish_recording_dir_reset(&mut self) {
        self.recording_dir_input.clear();
        self.recording_settings_error = None;
    }

    pub fn fail_recording(&mut self, error: impl Into<String>) {
        self.recording_settings_error = Some(error.into());
    }

    #[must_use]
    pub const fn is_recording_folder_picker_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.recording_folder_picker_op_id.is_some()
                || self.recording_folder_picker_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.recording_folder_picker_op_id.is_some()
        }
    }

    /// Tracks a folder dialog that answers through `rx`. Returns the operation that it replaces,
    /// which the caller finishes.
    #[cfg(not(target_family = "wasm"))]
    pub fn begin_recording_folder_picker(
        &mut self,
        op_id: OperationId,
        rx: Receiver<Option<String>>,
    ) -> Option<OperationId> {
        self.recording_folder_picker_rx = Some(rx);
        self.recording_folder_picker_op_id.replace(op_id)
    }

    /// Returns the finished folder dialog once, with the chosen folder already in the draft.
    #[cfg(not(target_family = "wasm"))]
    pub fn poll_recording_folder_picker(&mut self) -> Option<FolderPickerCompletion> {
        let chosen = poll_folder_picker(&mut self.recording_folder_picker_rx)?;
        if let Some(dir) = &chosen {
            self.recording_dir_input.clone_from(dir);
            self.recording_settings_error = None;
        }
        Some(FolderPickerCompletion {
            op_id: self.recording_folder_picker_op_id.take(),
            chosen,
        })
    }

    // OBS

    #[must_use]
    pub fn obs_settings_error(&self) -> Option<&str> {
        self.obs_settings_error.as_deref()
    }

    /// Replaces the OBS drafts with the saved settings. A drafted scene binding stays.
    pub fn load_obs(&mut self, obs: &ObsWebSocketConfig) {
        self.obs_url_input.clone_from(&obs.url);
        self.obs_password_env_input = obs.password_env.clone().unwrap_or_default();
        self.obs_password_input = obs.password.clone().unwrap_or_default();
        self.obs_crossfade_ms_input = format!("{:.1}", obs.crossfade_ms);
        self.obs_fallback_snapshot_input = obs.fallback_snapshot.clone().unwrap_or_default();
    }

    /// Returns `saved` with the drafts applied.
    ///
    /// # Errors
    ///
    /// Returns a message when the crossfade is not a number.
    pub fn obs_config(&self, mut saved: ObsWebSocketConfig) -> Result<ObsWebSocketConfig, String> {
        saved.url = self.obs_url_input.trim().to_string();
        let env = self.obs_password_env_input.trim();
        saved.password_env = (!env.is_empty()).then(|| env.to_string());
        saved.password =
            (!self.obs_password_input.is_empty()).then(|| self.obs_password_input.clone());
        saved.crossfade_ms = self
            .obs_crossfade_ms_input
            .trim()
            .parse::<f32>()
            .map_err(|_| "crossfade_ms must be a valid number".to_string())?;
        saved.fallback_snapshot = self.obs_fallback_snapshot();
        Ok(saved)
    }

    /// Drafted fallback snapshot, or `None` when it is blank.
    #[must_use]
    pub fn obs_fallback_snapshot(&self) -> Option<String> {
        let snapshot = self.obs_fallback_snapshot_input.trim();
        (!snapshot.is_empty()).then(|| snapshot.to_string())
    }

    /// Shows the error of an OBS settings change, or clears it, and returns `result`.
    ///
    /// # Errors
    ///
    /// Returns the error of `result`.
    pub fn record_obs_result(&mut self, result: Result<(), String>) -> Result<(), String> {
        self.obs_settings_error = result.as_ref().err().cloned();
        result
    }

    /// Clears the drafts of a scene binding that was added.
    pub fn clear_obs_binding(&mut self) {
        self.obs_binding_scene_input.clear();
        self.obs_binding_snapshot_input.clear();
        self.obs_binding_profile_input.clear();
    }

    /// Returns bullets masking the inline password draft so plaintext never renders in GUI.
    #[must_use]
    pub fn obs_password_masked(&self) -> String {
        "•".repeat(self.obs_password_input.chars().count().min(32))
    }

    /// Replaces the draft of `field` without key events.
    pub fn set_text_for_test(&mut self, field: AssetTextField, text: impl Into<String>) {
        if let Some(draft) = self.text_mut(field) {
            *draft = text.into();
        }
    }
}

/// Outer `None` while the dialog is open; an ended sender counts as a cancelled dialog.
#[cfg(not(target_family = "wasm"))]
fn poll_folder_picker(slot: &mut Option<Receiver<Option<String>>>) -> Option<Option<String>> {
    let chosen = match slot.as_ref()?.try_recv() {
        Ok(chosen) => chosen,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => None,
    };
    *slot = None;
    Some(chosen)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use gpui::TestAppContext;

    use super::*;

    fn drafts(cx: &mut TestAppContext) -> FormDrafts {
        let focus = cx.update(|cx| cx.focus_handle());
        FormDrafts::new(focus, "/rec".to_string(), RecordingTarget::MonitorOutput)
    }

    #[gpui::test]
    fn adr0240_a4_folder_picker_fills_the_draft_unless_cancelled(cx: &mut TestAppContext) {
        let mut forms = drafts(cx);
        forms.fail_recording("read only");
        let (tx, rx) = channel();
        assert_eq!(forms.begin_recording_folder_picker(1, rx), None);
        assert_eq!(forms.poll_recording_folder_picker(), None);
        tx.send(None).unwrap();
        assert_eq!(
            forms.poll_recording_folder_picker(),
            Some(FolderPickerCompletion {
                op_id: Some(1),
                chosen: None,
            })
        );
        assert_eq!(forms.text(AssetTextField::RecordingOutputDir), "/rec");
        assert_eq!(forms.recording_settings_error(), Some("read only"));

        let (_old_tx, old_rx) = channel();
        forms.begin_recording_folder_picker(2, old_rx);
        let (tx, rx) = channel();
        assert_eq!(forms.begin_recording_folder_picker(3, rx), Some(2));
        tx.send(Some("/new".to_string())).unwrap();
        assert_eq!(forms.poll_recording_folder_picker().unwrap().op_id, Some(3));
        assert_eq!(forms.text(AssetTextField::RecordingOutputDir), "/new");
        assert_eq!(forms.recording_settings_error(), None);
        assert!(!forms.is_recording_folder_picker_in_progress());
    }

    #[gpui::test]
    fn adr0240_a4_only_settings_fields_end_with_the_tab(cx: &mut TestAppContext) {
        let mut forms = drafts(cx);
        for (field, kept) in [
            (AssetTextField::SearchQuery, true),
            (AssetTextField::ManualPath, true),
            (AssetTextField::ObsBindingProfile, false),
        ] {
            forms.select_settings_tab(SettingsTab::Recording);
            forms.start_editing(field);
            forms.select_settings_tab(SettingsTab::Recording);
            assert!(forms.is_editing(field));
            forms.select_settings_tab(SettingsTab::Obs);
            assert_eq!(forms.is_editing(field), kept);
        }
    }

    #[gpui::test]
    fn adr0240_a4_obs_drafts_round_trip_and_hide_the_password(cx: &mut TestAppContext) {
        let mut forms = drafts(cx);
        let saved = ObsWebSocketConfig {
            password: Some("p".repeat(40)),
            fallback_snapshot: Some("calm".to_string()),
            ..ObsWebSocketConfig::default()
        };
        forms.load_obs(&saved);
        assert_eq!(forms.obs_config(saved.clone()), Ok(saved.clone()));
        assert_eq!(forms.obs_password_masked(), "•".repeat(32));

        forms.set_text_for_test(AssetTextField::ObsPassword, "");
        forms.set_text_for_test(AssetTextField::ObsFallbackSnapshot, "  ");
        let next = forms.obs_config(saved.clone()).unwrap();
        assert_eq!((next.password, next.fallback_snapshot), (None, None));
        assert_eq!(forms.obs_password_masked(), "");

        forms.type_text(AssetTextField::ObsCrossfadeMs, "x");
        assert!(forms.obs_config(saved.clone()).is_err());
        forms.delete_last_char(AssetTextField::ObsCrossfadeMs);
        assert!(forms.obs_config(saved).is_ok());
    }

    #[gpui::test]
    fn adr0240_a4_search_text_is_not_a_draft(cx: &mut TestAppContext) {
        let mut forms = drafts(cx);
        forms.type_text(AssetTextField::SearchQuery, "bgm");
        assert_eq!(forms.text(AssetTextField::SearchQuery), "");
    }
}
