//! Drafts and options of the config profile dialog (root ADR 0240).

/// Input of the config profile dialog and the error of its last operation.
#[derive(Debug, Default)]
pub struct ConfigProfileForm {
    config_profile_id_input: String,
    config_profile_name_input: String,
    config_profile_rename_target: Option<String>,
    config_profile_include_audio: bool,
    config_profile_fallback_inline: bool,
    config_profile_error: Option<String>,
}

impl ConfigProfileForm {
    #[must_use]
    pub fn id_input(&self) -> &str {
        &self.config_profile_id_input
    }

    #[must_use]
    pub fn name_input(&self) -> &str {
        &self.config_profile_name_input
    }

    /// ID of the profile being renamed.
    #[must_use]
    pub fn rename_target(&self) -> Option<&str> {
        self.config_profile_rename_target.as_deref()
    }

    #[must_use]
    pub const fn includes_audio(&self) -> bool {
        self.config_profile_include_audio
    }

    /// Returns `true` when deleting the active profile keeps its settings in the config.
    #[must_use]
    pub const fn falls_back_inline(&self) -> bool {
        self.config_profile_fallback_inline
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.config_profile_error.as_deref()
    }

    pub fn toggle_include_audio(&mut self) {
        self.config_profile_include_audio = !self.config_profile_include_audio;
    }

    pub fn toggle_fallback_inline(&mut self) {
        self.config_profile_fallback_inline = !self.config_profile_fallback_inline;
    }

    /// Starts renaming the profile `id`, with its ID as the draft.
    pub fn start_rename(&mut self, id: impl Into<String>) {
        let id = id.into();
        self.config_profile_id_input.clone_from(&id);
        self.config_profile_rename_target = Some(id);
    }

    /// Ends renaming. The drafted ID stays.
    pub fn stop_rename(&mut self) {
        self.config_profile_rename_target = None;
    }

    /// Clears the drafted ID and name after a profile was saved under them.
    pub fn clear_inputs(&mut self) {
        self.config_profile_id_input.clear();
        self.config_profile_name_input.clear();
    }

    pub fn clear_error(&mut self) {
        self.config_profile_error = None;
    }

    pub fn fail(&mut self, error: impl Into<String>) {
        self.config_profile_error = Some(error.into());
    }

    /// Ends renaming and discards the error when the dialog closes.
    pub fn close(&mut self) {
        self.stop_rename();
        self.clear_error();
    }

    pub fn set_inputs_for_test(&mut self, id: &str, name: &str) {
        self.config_profile_id_input = id.to_string();
        self.config_profile_name_input = name.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0240_a4_closing_keeps_the_options_and_drafts() {
        let mut form = ConfigProfileForm::default();
        form.start_rename("chat");
        form.toggle_include_audio();
        form.toggle_fallback_inline();
        form.fail("exists");
        assert_eq!(form.rename_target(), Some("chat"));

        form.close();
        assert_eq!((form.rename_target(), form.error()), (None, None));
        assert_eq!(form.id_input(), "chat");
        assert!(form.includes_audio() && form.falls_back_inline());

        form.set_inputs_for_test("chat", "Chat");
        form.clear_inputs();
        assert_eq!((form.id_input(), form.name_input()), ("", ""));
    }
}
