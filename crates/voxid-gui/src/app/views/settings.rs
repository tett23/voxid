//! `views/settings` submodule of `VoxidApp` (root ADR 0178).

use crate::app::*;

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

impl VoxidApp {
    pub fn open_settings_panel(&mut self) {
        if !self.show_settings_panel {
            self.toggle_settings_panel();
        }
    }

    pub(in crate::app) fn current_recording_target(&self) -> RecordingTarget {
        self.bridge
            .as_ref()
            .map(|b| resolve_effective_recording_target(b.config()).0)
            .unwrap_or_else(|| self.recording_target_draft.clone())
    }

    pub fn toggle_settings_panel(&mut self) {
        if self.show_settings_panel {
            self.close_settings_panel();
            return;
        }
        if !self.prepare_overlay_transition(OverlayState::Settings {
            tab: self.active_settings_tab,
        }) {
            return;
        }
        self.show_settings_panel = true;
        if let Some(bridge) = &self.bridge {
            self.recording_dir_input = bridge
                .config()
                .recording
                .output_dir
                .clone()
                .unwrap_or_default();
            self.recording_target_draft = resolve_effective_recording_target(bridge.config()).0;
            self.sync_obs_drafts_from_bridge();
        }
        self.recording_settings_error = None;
        self.asset_dir_input.clear();
        self.asset_settings_error = None;
        self.obs_settings_error = None;
    }

    pub fn set_settings_tab(&mut self, tab: SettingsTab) {
        if self.active_settings_tab != tab
            && matches!(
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
            )
        {
            self.active_asset_text_field = None;
        }
        if tab == SettingsTab::Obs {
            self.sync_obs_drafts_from_bridge();
        } else if tab == SettingsTab::Driver {
            self.refresh_preflight();
        }
        self.active_settings_tab = tab;
    }

    pub fn sync_obs_drafts_from_bridge(&mut self) {
        if let Some(bridge) = &self.bridge {
            let obs = &bridge.config().obs_websocket;
            self.obs_url_input = obs.url.clone();
            self.obs_password_env_input = obs.password_env.clone().unwrap_or_default();
            self.obs_password_input = obs.password.clone().unwrap_or_default();
            self.obs_crossfade_ms_input = format!("{:.1}", obs.crossfade_ms);
            self.obs_fallback_snapshot_input = obs.fallback_snapshot.clone().unwrap_or_default();
        }
    }

    /// Returns bullets masking the inline password draft so plaintext never renders in GUI.
    #[must_use]
    pub fn obs_password_display_masked(&self) -> String {
        if self.obs_password_input.is_empty() {
            String::new()
        } else {
            "•".repeat(self.obs_password_input.chars().count().min(32))
        }
    }

    /// Returns `true` when the drafted OBS WebSocket URL targets a non-loopback host.
    #[must_use]
    pub fn obs_url_is_non_loopback(&self) -> bool {
        voxid::config::parse_obs_ws_url(&self.obs_url_input).is_ok_and(|p| !p.is_loopback)
    }

    /// Returns the OBS WebSocket connection lifecycle label reported by the bridge.
    #[must_use]
    pub fn obs_connection_state_label(&self) -> &'static str {
        self.bridge
            .as_ref()
            .map_or("Disabled", |b| b.obs_connection_state_label())
    }

    /// Returns `"set"` / `"unset"` status for `obs_password_env_input` without reading its value into UI.
    #[must_use]
    pub fn obs_password_env_status(&self) -> &'static str {
        let var_name = self.obs_password_env_input.trim();
        if var_name.is_empty() {
            return "not configured";
        }
        match std::env::var_os(var_name) {
            Some(v) if !v.is_empty() => "set",
            _ => "unset",
        }
    }

    pub fn save_obs_settings(&mut self) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        let mut next = bridge.config().obs_websocket.clone();
        next.url = self.obs_url_input.trim().to_string();
        let env_trimmed = self.obs_password_env_input.trim();
        next.password_env = (!env_trimmed.is_empty()).then(|| env_trimmed.to_string());
        next.password =
            (!self.obs_password_input.is_empty()).then(|| self.obs_password_input.clone());
        let crossfade = self
            .obs_crossfade_ms_input
            .trim()
            .parse::<f32>()
            .map_err(|_| "crossfade_ms must be a valid number".to_string())?;
        next.crossfade_ms = crossfade;
        let fb_trimmed = self.obs_fallback_snapshot_input.trim();
        next.fallback_snapshot = (!fb_trimmed.is_empty()).then(|| fb_trimmed.to_string());
        match bridge.update_obs_websocket_config(next) {
            Ok(()) => {
                self.obs_settings_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.obs_settings_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn set_obs_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        let mut next = bridge.config().obs_websocket.clone();
        next.enabled = enabled;
        match bridge.update_obs_websocket_config(next) {
            Ok(()) => {
                self.obs_settings_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.obs_settings_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn set_obs_on_disconnect(
        &mut self,
        policy: voxid::config::ObsDisconnectPolicy,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        let mut next = bridge.config().obs_websocket.clone();
        next.on_disconnect = policy;
        let fb_trimmed = self.obs_fallback_snapshot_input.trim();
        if !fb_trimmed.is_empty() {
            next.fallback_snapshot = Some(fb_trimmed.to_string());
        }
        match bridge.update_obs_websocket_config(next) {
            Ok(()) => {
                self.obs_settings_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.obs_settings_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn add_obs_scene_binding(
        &mut self,
        scene_name: &str,
        snapshot_id: Option<&str>,
        profile_id: Option<&str>,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        let mut next = bridge.config().obs_websocket.clone();
        let binding = voxid::config::ObsSceneBinding {
            scene_name: scene_name.trim().to_string(),
            config_profile_id: None,
            snapshot_id: snapshot_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            profile_id: profile_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
        };
        next.scene_bindings.push(binding);
        match bridge.update_obs_websocket_config(next) {
            Ok(()) => {
                self.obs_binding_scene_input.clear();
                self.obs_binding_snapshot_input.clear();
                self.obs_binding_profile_input.clear();
                self.obs_settings_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.obs_settings_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn remove_obs_scene_binding(&mut self, scene_name: &str) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        let mut next = bridge.config().obs_websocket.clone();
        next.scene_bindings.retain(|b| b.scene_name != scene_name);
        match bridge.update_obs_websocket_config(next) {
            Ok(()) => {
                self.obs_settings_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.obs_settings_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn set_settings_asset_category(&mut self, category: AudioAssetCategory) {
        self.settings_asset_category = category;
        self.asset_settings_error = None;
    }

    pub fn add_asset_load_dir(&mut self, raw_dir: &str) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let next = match voxid::edit::add_asset_dir(
            bridge.config(),
            self.settings_asset_category,
            raw_dir,
        ) {
            Ok(cfg) => cfg,
            Err(err) => {
                self.asset_settings_error = Some(err.to_string());
                return;
            }
        };
        match bridge.save_asset_dirs(next.assets.asset_dirs) {
            Ok(()) => {
                self.asset_dir_input.clear();
                self.asset_settings_error = None;
                if self.active_asset_text_field == Some(AssetTextField::AssetLoadDir) {
                    self.active_asset_text_field = None;
                }
                self.asset_catalog = bridge.scan_audio_assets();
            }
            Err(err) => {
                self.asset_settings_error = Some(err.to_string());
            }
        }
    }

    pub fn remove_asset_load_dir(&mut self, dir: &str) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let next =
            match voxid::edit::remove_asset_dir(bridge.config(), self.settings_asset_category, dir)
            {
                Ok(cfg) => cfg,
                Err(err) => {
                    self.asset_settings_error = Some(err.to_string());
                    return;
                }
            };
        match bridge.save_asset_dirs(next.assets.asset_dirs) {
            Ok(()) => {
                self.asset_settings_error = None;
                self.asset_catalog = bridge.scan_audio_assets();
            }
            Err(err) => {
                self.asset_settings_error = Some(err.to_string());
            }
        }
    }

    /// アセット読み込みフォルダ選択ダイアログが進行中であるとき `true` を返す (ADR 0128)。
    #[must_use]
    pub fn is_asset_folder_picker_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.asset_folder_picker_op_id.is_some() || self.asset_folder_picker_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.asset_folder_picker_op_id.is_some()
        }
    }

    pub fn choose_asset_folder(&mut self) {
        if self.is_asset_folder_picker_in_progress() {
            return;
        }
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Choosing asset folder", now_ms, false);
        self.asset_folder_picker_op_id = Some(op_id);

        #[cfg(not(target_family = "wasm"))]
        {
            let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
            self.asset_folder_picker_rx = Some(rx);
            std::thread::spawn(move || {
                let chosen = pick_directory_via_system_dialog("Select Asset Directory");
                let _ = tx.send(chosen);
            });
        }

        #[cfg(target_family = "wasm")]
        if let Some(op_id) = self.asset_folder_picker_op_id.take() {
            self.state.loading_tracker.finish(op_id);
        }
    }

    pub(crate) fn poll_asset_folder_picker(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.asset_folder_picker_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(chosen) => {
                    self.asset_folder_picker_rx = None;
                    if let Some(op_id) = self.asset_folder_picker_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    if let Some(dir) = chosen {
                        self.add_asset_load_dir(&dir);
                    }
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.asset_folder_picker_rx = None;
                    if let Some(op_id) = self.asset_folder_picker_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    true
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// 録音出力フォルダ選択ダイアログが進行中であるとき `true` を返す。
    #[must_use]
    pub fn is_recording_folder_picker_in_progress(&self) -> bool {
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

    pub fn choose_recording_folder(&mut self) {
        if self.is_recording_folder_picker_in_progress() {
            return;
        }
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Choosing recording folder", now_ms, false);
        self.recording_folder_picker_op_id = Some(op_id);

        #[cfg(not(target_family = "wasm"))]
        {
            let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
            self.recording_folder_picker_rx = Some(rx);
            std::thread::spawn(move || {
                let chosen = pick_directory_via_system_dialog("Select Recording Output Directory");
                let _ = tx.send(chosen);
            });
        }

        #[cfg(target_family = "wasm")]
        if let Some(op_id) = self.recording_folder_picker_op_id.take() {
            self.state.loading_tracker.finish(op_id);
        }
    }

    pub(crate) fn poll_recording_folder_picker(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.recording_folder_picker_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(chosen) => {
                    self.recording_folder_picker_rx = None;
                    if let Some(op_id) = self.recording_folder_picker_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    if let Some(dir) = chosen {
                        self.recording_dir_input = dir;
                        self.recording_settings_error = None;
                    }
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.recording_folder_picker_rx = None;
                    if let Some(op_id) = self.recording_folder_picker_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    true
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    pub(in crate::app) fn persist_recording_settings(
        &mut self,
        output_dir: Option<String>,
        clear_input: bool,
    ) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let effective_target =
            if is_recording_target_active(bridge.config(), &self.recording_target_draft) {
                self.recording_target_draft.clone()
            } else {
                RecordingTarget::MonitorOutput
            };
        self.recording_target_draft = effective_target.clone();
        match bridge.save_recording_settings(output_dir, effective_target) {
            Ok(()) => {
                if clear_input {
                    self.recording_dir_input.clear();
                } else {
                    self.active_asset_text_field = None;
                }
                self.recording_settings_error = None;
                self.asset_catalog = bridge.scan_audio_assets();
            }
            Err(err) => {
                self.recording_settings_error = Some(err.to_string());
            }
        }
    }

    pub fn reset_recording_dir_default(&mut self) {
        self.persist_recording_settings(None, true);
    }

    pub fn save_recording_settings(&mut self) {
        let output_dir = if self.recording_dir_input.is_empty() {
            None
        } else {
            Some(self.recording_dir_input.clone())
        };
        self.persist_recording_settings(output_dir, false);
    }

    pub(in crate::app) fn render_settings_recording_tab(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let effective_dir = self.bridge.as_ref().map_or_else(
            || "recordings".to_string(),
            |b| b.effective_recording_dir().display().to_string(),
        );
        let dir_focused = self.active_asset_text_field == Some(AssetTextField::RecordingOutputDir);
        let candidates = if let Some(bridge) = self.bridge.as_ref() {
            if !is_recording_target_active(bridge.config(), &self.recording_target_draft) {
                self.recording_target_draft = RecordingTarget::MonitorOutput;
            }
            eligible_recording_targets(bridge.config())
        } else {
            vec![voxid::config::RecordingTargetCandidate {
                target: RecordingTarget::MonitorOutput,
                label: "Monitor Output".to_string(),
            }]
        };

        let mut target_row = div().flex().flex_wrap().gap_1();
        let mut input_idx = 0usize;
        let mut bus_idx = 0usize;
        for candidate in candidates {
            let (elem_id, selector) = match &candidate.target {
                RecordingTarget::MonitorOutput => (
                    "rec-target-monitor".to_string(),
                    "rec-target-monitor".to_string(),
                ),
                RecordingTarget::Input { .. } => {
                    let id = format!("rec-target-in-{input_idx}");
                    input_idx += 1;
                    (id.clone(), id)
                }
                RecordingTarget::OutputBus { .. } => {
                    let id = format!("rec-target-bus-{bus_idx}");
                    bus_idx += 1;
                    (id.clone(), id)
                }
            };
            let target = candidate.target;
            let active = self.recording_target_draft == target;
            target_row = target_row.child(
                pill_button(elem_id, candidate.label, active)
                    .debug_selector(move || selector.clone())
                    .flex_shrink_0()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.recording_target_draft = target.clone();
                        cx.notify();
                    })),
            );
        }

        div()
            .id("settings-pane-recording")
            .debug_selector(|| "settings-pane-recording".to_string())
            .min_w(px(0.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(format!("Effective Output Dir: {effective_dir}")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        apply_control_height(div(), 1.0)
                            .id("recording-dir-input")
                            .debug_selector(|| "recording-dir-input".to_string())
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .px_2()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if dir_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.recording_dir_input.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.recording_dir_input.is_empty() {
                                "Default OS Downloads directory".to_string()
                            } else {
                                self.recording_dir_input.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field =
                                    Some(AssetTextField::RecordingOutputDir);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_with_icon(
                            "recording-choose-folder",
                            render_svg_icon(IconKind::Folder, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            "Browse...",
                            false,
                        )
                        .debug_selector(|| "recording-choose-folder".to_string())
                        .flex_shrink_0()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.choose_recording_folder();
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Recording Target"),
                    )
                    .child(target_row),
            )
            .when_some(self.recording_settings_error.clone(), |panel, err| {
                panel.child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child(err),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        pill_button("recording-reset-default", "Reset Default", false)
                            .debug_selector(|| "recording-reset-default".to_string())
                            .flex_shrink_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reset_recording_dir_default();
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button("recording-save-settings", "Save", true)
                            .debug_selector(|| "recording-save-settings".to_string())
                            .flex_shrink_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_recording_settings();
                                cx.notify();
                            })),
                    ),
            )
    }

    pub(in crate::app) fn render_settings_assets_tab(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_cat = self.settings_asset_category;
        let dir_focused = self.active_asset_text_field == Some(AssetTextField::AssetLoadDir);
        let dirs: Vec<String> = self.bridge.as_ref().map_or_else(Vec::new, |b| {
            let asset_dirs = &b.config().assets.asset_dirs;
            match active_cat {
                AudioAssetCategory::Bgm => asset_dirs.bgm.clone(),
                AudioAssetCategory::Sfx => asset_dirs.sfx.clone(),
                AudioAssetCategory::Recorded => asset_dirs.recorded.clone(),
            }
        });

        let category_row = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                pill_button(
                    "settings-assets-cat-bgm",
                    "BGM",
                    active_cat == AudioAssetCategory::Bgm,
                )
                .debug_selector(|| "settings-assets-cat-bgm".to_string())
                .flex_shrink_0()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_asset_category(AudioAssetCategory::Bgm);
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "settings-assets-cat-sfx",
                    "SFX",
                    active_cat == AudioAssetCategory::Sfx,
                )
                .debug_selector(|| "settings-assets-cat-sfx".to_string())
                .flex_shrink_0()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_asset_category(AudioAssetCategory::Sfx);
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "settings-assets-cat-recorded",
                    "Recorded",
                    active_cat == AudioAssetCategory::Recorded,
                )
                .debug_selector(|| "settings-assets-cat-recorded".to_string())
                .flex_shrink_0()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_asset_category(AudioAssetCategory::Recorded);
                    cx.notify();
                })),
            );

        let mut dir_list = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .bg(rgb(BG_WINDOW))
            .border_1()
            .border_color(rgb(BORDER_SUBTLE));

        if dirs.is_empty() {
            dir_list = dir_list.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("No directories configured for this category."),
            );
        } else {
            for (index, dir) in dirs.into_iter().enumerate() {
                let remove_id = format!("settings-assets-dir-remove-{index}");
                let remove_selector = remove_id.clone();
                let dir_for_remove = dir.clone();
                dir_list = dir_list.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(dir),
                        )
                        .child(
                            pill_button(remove_id, "Remove", false)
                                .debug_selector(move || remove_selector.clone())
                                .flex_shrink_0()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_asset_load_dir(&dir_for_remove);
                                    cx.notify();
                                })),
                        ),
                );
            }
        }

        let add_button = if self.asset_dir_input.trim().is_empty() {
            pill_button_disabled("settings-assets-add-path", "Add")
                .debug_selector(|| "settings-assets-add-path".to_string())
                .flex_shrink_0()
        } else {
            pill_button("settings-assets-add-path", "Add", true)
                .debug_selector(|| "settings-assets-add-path".to_string())
                .flex_shrink_0()
                .on_click(cx.listener(|this, _, _, cx| {
                    let raw = this.asset_dir_input.clone();
                    this.add_asset_load_dir(&raw);
                    cx.notify();
                }))
        };

        div()
            .id("settings-pane-assets")
            .debug_selector(|| "settings-pane-assets".to_string())
            .min_w(px(0.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Asset Directories"),
                    )
                    .child(category_row),
            )
            .child(dir_list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        apply_control_height(div(), 1.0)
                            .id("settings-assets-dir-input")
                            .debug_selector(|| "settings-assets-dir-input".to_string())
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .px_2()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if dir_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.asset_dir_input.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.asset_dir_input.is_empty() {
                                "Enter asset directory path...".to_string()
                            } else {
                                self.asset_dir_input.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field = Some(AssetTextField::AssetLoadDir);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(add_button)
                    .child(
                        pill_button_with_icon(
                            "settings-assets-add-folder",
                            render_svg_icon(IconKind::Folder, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            "+ Add Folder",
                            false,
                        )
                        .debug_selector(|| "settings-assets-add-folder".to_string())
                        .flex_shrink_0()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.choose_asset_folder();
                            cx.notify();
                        })),
                    ),
            )
            .when_some(self.asset_settings_error.clone(), |panel, err| {
                panel.child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child(err),
                )
            })
    }

    pub(in crate::app) fn render_settings_obs_tab(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let obs_cfg = self
            .bridge
            .as_ref()
            .map(|b| b.config().obs_websocket.clone())
            .unwrap_or_default();
        let status_label = self.obs_connection_state_label();
        let env_status = self.obs_password_env_status();
        let masked_pwd = self.obs_password_display_masked();
        let is_non_loopback = self.obs_url_is_non_loopback();
        let status_color = match status_label {
            "Connected" => ACCENT_GREEN,
            "AuthFailed" => ACCENT_RED,
            "Connecting" => ACCENT_BLUE,
            _ => TEXT_MUTED,
        };

        let url_focused = self.active_asset_text_field == Some(AssetTextField::ObsUrl);
        let env_focused = self.active_asset_text_field == Some(AssetTextField::ObsPasswordEnv);
        let pwd_focused = self.active_asset_text_field == Some(AssetTextField::ObsPassword);
        let fade_focused = self.active_asset_text_field == Some(AssetTextField::ObsCrossfadeMs);
        let fb_focused = self.active_asset_text_field == Some(AssetTextField::ObsFallbackSnapshot);
        let b_scene_focused = self.active_asset_text_field == Some(AssetTextField::ObsBindingScene);
        let b_snap_focused =
            self.active_asset_text_field == Some(AssetTextField::ObsBindingSnapshot);
        let b_prof_focused =
            self.active_asset_text_field == Some(AssetTextField::ObsBindingProfile);

        let bindings_list = obs_cfg.scene_bindings.iter().cloned().enumerate().fold(
            div().flex().flex_col().gap_1(),
            |col, (idx, b)| {
                let scene_for_remove = b.scene_name.clone();
                let target_summary = match (&b.snapshot_id, &b.profile_id) {
                    (Some(s), Some(p)) => format!("snapshot={s}, profile={p}"),
                    (Some(s), None) => format!("snapshot={s}"),
                    (None, Some(p)) => format!("profile={p}"),
                    (None, None) => "(none)".to_string(),
                };
                col.child(
                    div()
                        .w_full()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(rgb(BG_WINDOW))
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(format!("{} -> {target_summary}", b.scene_name)),
                        )
                        .child(
                            pill_button(
                                format!("settings-obs-binding-remove-{idx}"),
                                "Remove",
                                false,
                            )
                            .debug_selector(move || format!("settings-obs-binding-remove-{idx}"))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let _ = this.remove_obs_scene_binding(&scene_for_remove);
                                    cx.notify();
                                },
                            )),
                        ),
                )
            },
        );

        div()
            .id("settings-pane-obs")
            .debug_selector(|| "settings-pane-obs".to_string())
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("OBS WebSocket v5"),
                    )
                    .child(
                        div()
                            .id("settings-obs-status")
                            .debug_selector(|| "settings-obs-status".to_string())
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(status_color))
                            .text_xs()
                            .text_color(rgb(status_color))
                            .child(status_label),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        pill_button(
                            "settings-obs-enabled-toggle",
                            if obs_cfg.enabled {
                                "Enabled"
                            } else {
                                "Disabled"
                            },
                            obs_cfg.enabled,
                        )
                        .debug_selector(|| "settings-obs-enabled-toggle".to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.set_obs_enabled(!obs_cfg.enabled);
                            cx.notify();
                        })),
                    )
                    .child(
                        pill_button("settings-obs-save", "Apply", false)
                            .debug_selector(|| "settings-obs-save".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.save_obs_settings();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("WebSocket URL"),
                    )
                    .child(
                        apply_control_height(div(), 1.0)
                            .id("settings-obs-url-input")
                            .debug_selector(|| "settings-obs-url-input".to_string())
                            .px_2()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if url_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(self.obs_url_input.clone())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field = Some(AssetTextField::ObsUrl);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .when(is_non_loopback, |panel| {
                panel.child(
                    div()
                        .id("settings-obs-remote-warning")
                        .debug_selector(|| "settings-obs-remote-warning".to_string())
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(rgb(BG_WINDOW))
                        .border_1()
                        .border_color(rgb(ACCENT_RED))
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child("Warning: non-loopback OBS WebSocket endpoint. Remote ws:// requires allow_insecure_remote = true; remote wss:// TLS is not supported in this build."),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(format!("password_env (recommended) — {env_status}")),
                    )
                    .child(
                        apply_control_height(div(), 1.0)
                            .id("settings-obs-password-env-input")
                            .debug_selector(|| "settings-obs-password-env-input".to_string())
                            .px_2()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if env_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.obs_password_env_input.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.obs_password_env_input.is_empty() {
                                "VOXID_OBS_WS_PASSWORD".to_string()
                            } else {
                                self.obs_password_env_input.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field =
                                    Some(AssetTextField::ObsPasswordEnv);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Password (masked fallback / keychain ref)"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                apply_control_height(div(), 1.0)
                                    .id("settings-obs-password-input")
                                    .debug_selector(|| "settings-obs-password-input".to_string())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .px_2()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .rounded_sm()
                                    .bg(rgb(BG_WINDOW))
                                    .border_1()
                                    .border_color(rgb(if pwd_focused {
                                        ACCENT_BLUE
                                    } else {
                                        BORDER_SUBTLE
                                    }))
                                    .text_xs()
                                    .text_color(rgb(if masked_pwd.is_empty() {
                                        TEXT_MUTED
                                    } else {
                                        TEXT_PRIMARY
                                    }))
                                    .child(if masked_pwd.is_empty() {
                                        "(unset)".to_string()
                                    } else {
                                        masked_pwd
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.active_asset_text_field =
                                            Some(AssetTextField::ObsPassword);
                                        this.asset_text_focus.focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button("settings-obs-password-paste", "Paste", false)
                                    .flex_shrink_0()
                                    .debug_selector(|| "settings-obs-password-paste".to_string())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.paste_clipboard_into_asset_field(
                                            AssetTextField::ObsPassword,
                                            window,
                                            cx,
                                        );
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("crossfade_ms (0..500)"),
                    )
                    .child(
                        apply_control_height(div(), 1.0)
                            .id("settings-obs-crossfade-input")
                            .debug_selector(|| "settings-obs-crossfade-input".to_string())
                            .w(px(80.0))
                            .px_2()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if fade_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(self.obs_crossfade_ms_input.clone())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field =
                                    Some(AssetTextField::ObsCrossfadeMs);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("On disconnect policy"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                pill_button(
                                    "settings-obs-disconnect-keep",
                                    "Keep Current",
                                    obs_cfg.on_disconnect
                                        == voxid::config::ObsDisconnectPolicy::KeepCurrent,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.set_obs_on_disconnect(
                                        voxid::config::ObsDisconnectPolicy::KeepCurrent,
                                    );
                                    cx.notify();
                                })),
                            )
                            .child(
                                pill_button(
                                    "settings-obs-disconnect-fallback",
                                    "Fallback Snapshot",
                                    obs_cfg.on_disconnect
                                        == voxid::config::ObsDisconnectPolicy::FallbackSnapshot,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.set_obs_on_disconnect(
                                        voxid::config::ObsDisconnectPolicy::FallbackSnapshot,
                                    );
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        apply_control_height(div(), 1.0)
                            .id("settings-obs-fallback-input")
.debug_selector(|| "settings-obs-fallback-input".to_string())
                            .px_2()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .rounded_sm()
                            .bg(rgb(BG_WINDOW))
                            .border_1()
                            .border_color(rgb(if fb_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.obs_fallback_snapshot_input.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.obs_fallback_snapshot_input.is_empty() {
                                "Fallback snapshot id (opt-in)...".to_string()
                            } else {
                                self.obs_fallback_snapshot_input.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field =
                                    Some(AssetTextField::ObsFallbackSnapshot);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(format!("Scene bindings ({})", obs_cfg.scene_bindings.len())),
                    )
                    .child(bindings_list)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                apply_control_height(div(), 1.0)
                                    .id("settings-obs-binding-scene")
.debug_selector(|| "settings-obs-binding-scene".to_string())
                                    .flex_1()
                                    .px_2()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .rounded_sm()
                                    .bg(rgb(BG_WINDOW))
                                    .border_1()
                                    .border_color(rgb(if b_scene_focused {
                                        ACCENT_BLUE
                                    } else {
                                        BORDER_SUBTLE
                                    }))
                                    .text_xs()
                                    .text_color(rgb(if self.obs_binding_scene_input.is_empty() {
                                        TEXT_MUTED
                                    } else {
                                        TEXT_PRIMARY
                                    }))
                                    .child(if self.obs_binding_scene_input.is_empty() {
                                        "Scene".to_string()
                                    } else {
                                        self.obs_binding_scene_input.clone()
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.active_asset_text_field =
                                            Some(AssetTextField::ObsBindingScene);
                                        this.asset_text_focus.focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                apply_control_height(div(), 1.0)
                                    .id("settings-obs-binding-snapshot")
.debug_selector(|| "settings-obs-binding-snapshot".to_string())
                                    .flex_1()
                                    .px_2()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .rounded_sm()
                                    .bg(rgb(BG_WINDOW))
                                    .border_1()
                                    .border_color(rgb(if b_snap_focused {
                                        ACCENT_BLUE
                                    } else {
                                        BORDER_SUBTLE
                                    }))
                                    .text_xs()
                                    .text_color(rgb(
                                        if self.obs_binding_snapshot_input.is_empty() {
                                            TEXT_MUTED
                                        } else {
                                            TEXT_PRIMARY
                                        },
                                    ))
                                    .child(if self.obs_binding_snapshot_input.is_empty() {
                                        "Snapshot".to_string()
                                    } else {
                                        self.obs_binding_snapshot_input.clone()
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.active_asset_text_field =
                                            Some(AssetTextField::ObsBindingSnapshot);
                                        this.asset_text_focus.focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                apply_control_height(div(), 1.0)
                                    .id("settings-obs-binding-profile")
.debug_selector(|| "settings-obs-binding-profile".to_string())
                                    .flex_1()
                                    .px_2()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .rounded_sm()
                                    .bg(rgb(BG_WINDOW))
                                    .border_1()
                                    .border_color(rgb(if b_prof_focused {
                                        ACCENT_BLUE
                                    } else {
                                        BORDER_SUBTLE
                                    }))
                                    .text_xs()
                                    .text_color(rgb(if self.obs_binding_profile_input.is_empty() {
                                        TEXT_MUTED
                                    } else {
                                        TEXT_PRIMARY
                                    }))
                                    .child(if self.obs_binding_profile_input.is_empty() {
                                        "Profile".to_string()
                                    } else {
                                        self.obs_binding_profile_input.clone()
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.active_asset_text_field =
                                            Some(AssetTextField::ObsBindingProfile);
                                        this.asset_text_focus.focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button("settings-obs-binding-add", "+ Add", false)
                                    .debug_selector(|| "settings-obs-binding-add".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let scene = this.obs_binding_scene_input.clone();
                                        let snap = this.obs_binding_snapshot_input.clone();
                                        let prof = this.obs_binding_profile_input.clone();
                                        let _ = this.add_obs_scene_binding(
                                            &scene,
                                            (!snap.trim().is_empty()).then_some(snap.trim()),
                                            (!prof.trim().is_empty()).then_some(prof.trim()),
                                        );
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .when_some(self.obs_settings_error.clone(), |panel, err| {
                panel.child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child(err),
                )
            })
    }

    pub(in crate::app) fn render_settings_driver_tab(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let op_in_progress = self.is_driver_operation_in_progress();
        let compat = self.driver.status().compatibility;
        let installed_info = match &self.driver.status().install {
            DriverInstallState::Installed(info) => Some(info),
            DriverInstallState::NotInstalled | DriverInstallState::NotApplicable => None,
        };
        let (status_label, status_color, status_detail) = match compat {
            Compatibility::NotInstalled => (
                "Not Installed",
                ACCENT_AMBER,
                "Virtual audio driver is not installed yet.".to_string(),
            ),
            Compatibility::ProtocolMismatch { driver, engine } => (
                "Protocol Mismatch",
                ACCENT_RED,
                match installed_info {
                    Some(info) => format!(
                        "Installed version {} (protocol {driver}) does not match engine protocol {engine}.",
                        info.version
                    ),
                    None => format!(
                        "Installed protocol {driver} does not match engine protocol {engine}."
                    ),
                },
            ),
            Compatibility::Compatible => (
                "Installed (Compatible)",
                ACCENT_GREEN,
                match installed_info {
                    Some(info) => format!(
                        "Installed version {} (protocol {}).",
                        info.version, info.protocol_version
                    ),
                    None => format!(
                        "Protocol {} is compatible with engine {}.",
                        self.driver.status().engine_protocol_version,
                        self.driver.status().engine_protocol_version
                    ),
                },
            ),
            Compatibility::NotApplicable => (
                "Not Applicable",
                TEXT_MUTED,
                "No system driver is required on this platform.".to_string(),
            ),
        };

        let mut actions = div().flex().flex_wrap().gap_2();
        match compat {
            Compatibility::NotInstalled => {
                let install_btn = if op_in_progress {
                    pill_button_disabled("settings-driver-install-btn", "Install Driver")
                        .debug_selector(|| "settings-driver-install-btn".to_string())
                } else {
                    pill_button("settings-driver-install-btn", "Install Driver", true)
                        .debug_selector(|| "settings-driver-install-btn".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.handle_install_or_update_driver();
                            cx.notify();
                        }))
                };
                actions = actions
                    .child(install_btn)
                    .child(
                        pill_button_disabled("settings-driver-update-btn", "Update Driver")
                            .debug_selector(|| "settings-driver-update-btn".to_string()),
                    )
                    .child(
                        pill_button_disabled("settings-driver-uninstall-btn", "Uninstall Driver")
                            .debug_selector(|| "settings-driver-uninstall-btn".to_string()),
                    );
            }
            Compatibility::ProtocolMismatch { .. } => {
                let update_btn = if op_in_progress {
                    pill_button_disabled("settings-driver-update-btn", "Update Driver")
                        .debug_selector(|| "settings-driver-update-btn".to_string())
                } else {
                    pill_button("settings-driver-update-btn", "Update Driver", true)
                        .debug_selector(|| "settings-driver-update-btn".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.handle_install_or_update_driver();
                            cx.notify();
                        }))
                };
                let uninstall_btn = if op_in_progress {
                    pill_button_disabled("settings-driver-uninstall-btn", "Uninstall Driver")
                        .debug_selector(|| "settings-driver-uninstall-btn".to_string())
                } else {
                    pill_button_danger("settings-driver-uninstall-btn", "Uninstall Driver")
                        .debug_selector(|| "settings-driver-uninstall-btn".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.request_uninstall_driver_consent();
                            cx.notify();
                        }))
                };
                actions = actions.child(update_btn).child(uninstall_btn);
            }
            Compatibility::Compatible => {
                let update_btn = if op_in_progress {
                    pill_button_disabled("settings-driver-update-btn", "Reinstall / Update Driver")
                        .debug_selector(|| "settings-driver-update-btn".to_string())
                } else {
                    pill_button(
                        "settings-driver-update-btn",
                        "Reinstall / Update Driver",
                        false,
                    )
                    .debug_selector(|| "settings-driver-update-btn".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.handle_install_or_update_driver();
                        cx.notify();
                    }))
                };
                let uninstall_btn = if op_in_progress {
                    pill_button_disabled("settings-driver-uninstall-btn", "Uninstall Driver")
                        .debug_selector(|| "settings-driver-uninstall-btn".to_string())
                } else {
                    pill_button_danger("settings-driver-uninstall-btn", "Uninstall Driver")
                        .debug_selector(|| "settings-driver-uninstall-btn".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.request_uninstall_driver_consent();
                            cx.notify();
                        }))
                };
                actions = actions.child(update_btn).child(uninstall_btn);
            }
            Compatibility::NotApplicable => {
                actions = actions
                    .child(
                        pill_button_disabled("settings-driver-install-btn", "Install Driver")
                            .debug_selector(|| "settings-driver-install-btn".to_string()),
                    )
                    .child(
                        pill_button_disabled("settings-driver-update-btn", "Update Driver")
                            .debug_selector(|| "settings-driver-update-btn".to_string()),
                    )
                    .child(
                        pill_button_disabled("settings-driver-uninstall-btn", "Uninstall Driver")
                            .debug_selector(|| "settings-driver-uninstall-btn".to_string()),
                    );
            }
        }

        let can_add_virtual_pair = !op_in_progress
            && !self.trial_banner.is_native_only_disabled()
            && self.bridge.is_some()
            && (compat == Compatibility::Compatible
                || (compat == Compatibility::NotApplicable
                    && self.driver.platform() == Platform::Linux
                    && matches!(
                        self.driver.status().pipewire,
                        Some(voxid::driver::PipeWireStatus::Connected { .. })
                    )));
        let pair_btn = if can_add_virtual_pair {
            pill_button(
                "settings-driver-add-virtual-pair-btn",
                "Add Virtual I/O Pair",
                false,
            )
            .debug_selector(|| "settings-driver-add-virtual-pair-btn".to_string())
            .on_click(cx.listener(|this, _, _, cx| {
                this.add_virtual_io_pair();
                cx.notify();
            }))
        } else {
            pill_button_disabled(
                "settings-driver-add-virtual-pair-btn",
                "Add Virtual I/O Pair",
            )
            .debug_selector(|| "settings-driver-add-virtual-pair-btn".to_string())
        };
        actions = actions.child(pair_btn);

        let mut body = div()
            .id("settings-pane-driver")
            .debug_selector(|| "settings-pane-driver".to_string())
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Virtual Audio Driver"),
                    )
                    .child(
                        pill_button("settings-driver-refresh-btn", "Refresh", false)
                            .debug_selector(|| "settings-driver-refresh-btn".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_preflight();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .p_3()
                    .rounded_sm()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(status_color))
                            .child(format!("Status: {status_label}")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(status_detail),
                    )
                    .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(format!(
                        "Platform: {} | Engine: {} (protocol {})",
                        self.driver.platform().as_str(),
                        self.driver.status().engine_version,
                        self.driver.status().engine_protocol_version
                    )))
                    .when(self.driver.platform() == Platform::Windows, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Uninstalling the driver here removes only DriverFeature and keeps the application."),
                        )
                    }),
            )
            .child(
                div()
                    .id("settings-driver-direction-guide")
                    .debug_selector(|| "settings-driver-direction-guide".to_string())
                    .w_full()
                    .min_w(px(0.0))
                    .p_3()
                    .rounded_sm()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Virtual Input (OS Output): playback destination for external apps into Voxid."),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Virtual Output (OS Input): microphone source sending mixed audio to OBS or other apps."),
                    ),
            )
            .child(actions);

        if let Some(status) = self.driver.status_message() {
            body = body.child(
                div()
                    .id("settings-driver-status-msg")
                    .w_full()
                    .min_w(px(0.0))
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .debug_selector(|| "settings-driver-status-msg".to_string())
                    .child(status.to_string()),
            );
        }

        body
    }

    pub(in crate::app) fn render_settings_audio_tab(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let current_frames = self.state.audio_status.block_size_frames;
        let current_policy = self
            .bridge
            .as_ref()
            .map_or(self.desired_config.audio.capture_block_policy, |b| {
                b.config().audio.capture_block_policy
            });
        let switching = self.is_buffer_switch_in_progress();
        let is_browser_demo = self.trial_banner.target == RuntimeTarget::BrowserDemo;
        let mut preset_buttons = div().max_w_full().flex().flex_wrap().items_center().gap_1();
        for preset in voxid::config::BUFFER_FRAME_PRESETS {
            let active = current_frames == preset;
            if switching || is_browser_demo {
                preset_buttons = preset_buttons.child(
                    pill_button_disabled(format!("buffer-preset-{preset}"), format!("{preset}"))
                        .px(px(8.0))
                        .flex_shrink_0()
                        .debug_selector(move || format!("buffer-preset-{preset}")),
                );
            } else {
                preset_buttons = preset_buttons.child(
                    pill_button(
                        format!("buffer-preset-{preset}"),
                        format!("{preset}"),
                        active,
                    )
                    .px(px(8.0))
                    .flex_shrink_0()
                    .debug_selector(move || format!("buffer-preset-{preset}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_buffer_frames(preset);
                        cx.notify();
                    })),
                );
            }
        }
        let policy_options = [
            (
                voxid::config::CaptureBlockPolicy::MatchOutput,
                "Match Output (Safe Default)",
                "capture-block-policy-match-output",
            ),
            (
                voxid::config::CaptureBlockPolicy::Decoupled128,
                "Low Latency (128 frames)",
                "capture-block-policy-decoupled-128",
            ),
        ];
        let mut policy_buttons = div().max_w_full().flex().flex_wrap().items_center().gap_1();
        for (policy, label, id) in policy_options {
            let active = current_policy == policy;
            if switching || is_browser_demo {
                policy_buttons = policy_buttons.child(
                    pill_button_disabled(id, label)
                        .px(px(8.0))
                        .flex_shrink_0()
                        .debug_selector(move || id.to_string()),
                );
            } else {
                policy_buttons = policy_buttons.child(
                    pill_button(id, label, active)
                        .px(px(8.0))
                        .flex_shrink_0()
                        .debug_selector(move || id.to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.dispatch_action(StateAction::SetCaptureBlockPolicy { policy }) {
                                let _ = this.dispatch_effect(BridgeEffect::SaveConfigNow);
                            }
                            cx.notify();
                        })),
                );
            }
        }
        div()
            .id("settings-tab-audio")
            .debug_selector(|| "settings-tab-audio".to_string())
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_PRIMARY))
                    .child("Audio"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("Audio buffer size and device performance controls."),
            )
            .when(!is_browser_demo, |col| {
                col.child(
                    toolbar_group("Buffer (frames):", preset_buttons)
                        .id("waveform-buffer-presets")
                        .debug_selector(|| "waveform-buffer-presets".to_string()),
                )
                .child(
                    toolbar_group("Capture Block Policy:", policy_buttons)
                        .id("settings-capture-block-policy")
                        .debug_selector(|| "settings-capture-block-policy".to_string()),
                )
            })
    }

    pub(in crate::app) fn render_settings_appearance_tab(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let scale = crate::ui::normalize_text_scale(self.ui_text_scale);
        let pct_label = format!("{:.0}%", scale * 100.0);
        let presets = [
            (1.0_f32, "100%", "ui-text-scale-100"),
            (1.25, "125%", "ui-text-scale-125"),
            (1.5, "150%", "ui-text-scale-150"),
            (2.0, "200%", "ui-text-scale-200"),
        ];
        let preset_row =
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .children(presets.into_iter().map(|(val, label, id)| {
                    let active = (scale - val).abs() < 0.01;
                    pill_button(id, label, active)
                        .debug_selector(move || id.to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_ui_text_scale(val);
                            cx.notify();
                        }))
                }));

        div()
            .id("settings-tab-appearance")
            .debug_selector(|| "settings-tab-appearance".to_string())
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_PRIMARY))
                    .child("Appearance"),
            )
            .child(
                div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                    "Display preferences and accessibility text scaling (Cmd/Ctrl + +/-/0).",
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Text Scale (100% - 200%)"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(
                                crate::ui::pill_icon_button(
                                    "ui-text-scale-out",
                                    render_svg_icon(
                                        IconKind::ZoomOut,
                                        crate::ui::ICON_SIZE_MD_PX,
                                        TEXT_PRIMARY,
                                    ),
                                    "Decrease Text Scale",
                                    false,
                                )
                                .debug_selector(|| "ui-text-scale-out".to_string())
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.step_ui_text_scale(-1.0);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                div()
                                    .id("ui-text-scale-label")
                                    .debug_selector(|| "ui-text-scale-label".to_string())
                                    .min_w(gpui::rems(crate::ui::ZOOM_LABEL_MIN_W_REM))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_center()
                                    .font_family("Menlo")
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(pct_label),
                            )
                            .child(
                                crate::ui::pill_icon_button(
                                    "ui-text-scale-in",
                                    render_svg_icon(
                                        IconKind::ZoomIn,
                                        crate::ui::ICON_SIZE_MD_PX,
                                        TEXT_PRIMARY,
                                    ),
                                    "Increase Text Scale",
                                    false,
                                )
                                .debug_selector(|| "ui-text-scale-in".to_string())
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.step_ui_text_scale(1.0);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                pill_button("ui-text-scale-reset", "Reset 100%", false)
                                    .debug_selector(|| "ui-text-scale-reset".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_ui_text_scale();
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(preset_row),
            )
            .child(self.render_waveform_refresh_rate_row(cx))
    }

    /// `Waveform refresh rate` row with 30 / 15 / 10 fps choices (root ADR 0222).
    fn render_waveform_refresh_rate_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use voxid::config::WaveformRefreshRate;
        let current = self.waveform_refresh_rate;
        let choices = [
            (
                WaveformRefreshRate::Fps30,
                "30 fps",
                "waveform-refresh-fps30",
            ),
            (
                WaveformRefreshRate::Fps15,
                "15 fps",
                "waveform-refresh-fps15",
            ),
            (
                WaveformRefreshRate::Fps10,
                "10 fps",
                "waveform-refresh-fps10",
            ),
        ];
        div()
            .id("settings-waveform-refresh-rate")
            .debug_selector(|| "settings-waveform-refresh-rate".to_string())
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .child("Waveform refresh rate"),
            )
            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                "Lower the rate to reduce CPU load when running alongside OBS or other capture software. Default: 30 fps.",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(choices.into_iter().map(|(rate, label, id)| {
                        pill_button(id, label, current == rate)
                            .debug_selector(move || id.to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_waveform_refresh_rate(rate);
                                cx.notify();
                            }))
                    })),
            )
    }

    pub(in crate::app) fn render_settings_advanced_tab(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (bridge_enabled, bridge_port, bridge_addr) = self.bridge.as_ref().map_or_else(
            || (false, voxid::config::DEFAULT_LOCAL_BRIDGE_PORT, None),
            |b| {
                let cfg = &b.config().local_bridge;
                // The daemon owns the local bridge; the GUI does not know its bound address.
                (cfg.enabled, cfg.port, None)
            },
        );
        let bridge_pres = stream_deck_bridge_presentation(bridge_enabled, bridge_port, bridge_addr);
        let mut bridge_status = div()
            .id("se-bridge-status")
            .debug_selector(|| "se-bridge-status".to_string())
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_TRACK))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .child("Stream Deck Bridge"),
            );
        if let Some(endpoint) = bridge_pres.endpoint_label {
            bridge_status =
                bridge_status.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(endpoint));
        }
        bridge_status = bridge_status.child(
            div()
                .px(px(6.0))
                .py(px(2.0))
                .rounded_sm()
                .border_1()
                .border_color(rgb(if bridge_pres.is_active {
                    ACCENT_GREEN
                } else {
                    BORDER_SUBTLE
                }))
                .bg(rgb(BG_CARD))
                .text_xs()
                .text_color(rgb(if bridge_pres.is_active {
                    ACCENT_GREEN
                } else {
                    TEXT_MUTED
                }))
                .child(bridge_pres.badge_label),
        );

        div()
            .id("settings-tab-advanced")
            .debug_selector(|| "settings-tab-advanced".to_string())
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_PRIMARY))
                    .child("Advanced"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("Bridge connections, diagnostics, and advanced options."),
            )
            .child(bridge_status)
            .child(
                div()
                    .id("settings-app-uninstall-section")
                    .debug_selector(|| "settings-app-uninstall-section".to_string())
                    .p_3()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .bg(rgb(BG_TRACK))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child("Uninstall Application"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("Remove Voxid, its virtual audio driver, and user-level daemon registration. Your settings and recordings are preserved unless you opt in."),
                            ),
                    )
                    .child(
                        pill_button_danger("settings-app-uninstall-btn", "Uninstall Voxid...")
                            .debug_selector(|| "settings-app-uninstall-btn".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.request_uninstall_application_consent();
                                cx.notify();
                            })),
                    ),
            )
    }

    pub(in crate::app) fn render_settings_panel(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_tab = self.active_settings_tab;
        let (vp_w, vp_h) = self.last_viewport_size.get();
        let narrow = vp_w < crate::ui::tokens::SHELL_NARROW_REFLOW_BREAKPOINT_PX;
        let mut sidebar = div().flex().gap_1();
        if narrow {
            sidebar = sidebar
                .w_full()
                .flex_row()
                .flex_wrap()
                .pb_2()
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE));
        } else {
            sidebar = sidebar
                .w(px(160.0))
                .flex_shrink_0()
                .pr_3()
                .border_r_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex_col();
        }
        let sidebar = sidebar
            .child(
                pill_button(
                    "settings-nav-recording",
                    "Recording",
                    active_tab == SettingsTab::Recording,
                )
                .debug_selector(|| "settings-nav-recording".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_tab(SettingsTab::Recording);
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "settings-nav-audio",
                    "Audio",
                    active_tab == SettingsTab::Audio,
                )
                .debug_selector(|| "settings-nav-audio".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_tab(SettingsTab::Audio);
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "settings-nav-assets",
                    "Assets",
                    active_tab == SettingsTab::Assets,
                )
                .debug_selector(|| "settings-nav-assets".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_tab(SettingsTab::Assets);
                    cx.notify();
                })),
            )
            .child(
                pill_button("settings-nav-obs", "OBS", active_tab == SettingsTab::Obs)
                    .debug_selector(|| "settings-nav-obs".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_settings_tab(SettingsTab::Obs);
                        cx.notify();
                    })),
            )
            .child(
                pill_button(
                    "settings-nav-driver",
                    "Driver",
                    active_tab == SettingsTab::Driver,
                )
                .debug_selector(|| "settings-nav-driver".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_tab(SettingsTab::Driver);
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "settings-nav-appearance",
                    "Appearance",
                    active_tab == SettingsTab::Appearance,
                )
                .debug_selector(|| "settings-nav-appearance".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_tab(SettingsTab::Appearance);
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "settings-nav-advanced",
                    "Advanced",
                    active_tab == SettingsTab::Advanced,
                )
                .debug_selector(|| "settings-nav-advanced".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_tab(SettingsTab::Advanced);
                    cx.notify();
                })),
            );

        let right_pane = match active_tab {
            SettingsTab::Recording => self.render_settings_recording_tab(cx).into_any_element(),
            SettingsTab::Audio => self.render_settings_audio_tab(cx).into_any_element(),
            SettingsTab::Assets => self.render_settings_assets_tab(cx).into_any_element(),
            SettingsTab::Obs => self.render_settings_obs_tab(cx).into_any_element(),
            SettingsTab::Driver => self.render_settings_driver_tab(cx).into_any_element(),
            SettingsTab::Appearance => self.render_settings_appearance_tab(cx).into_any_element(),
            SettingsTab::Advanced => self.render_settings_advanced_tab(cx).into_any_element(),
        };

        ModalFrame::new(ModalFrameSpec {
            backdrop_id: "settings-panel-overlay",
            card_id: "settings-panel-modal",
            width_px: 700.0,
            max_height_px: None,
            border_color: BORDER_SUBTLE,
        })
        .aria_label("Settings")
        .viewport_size(vp_w, vp_h)
        .backdrop_focus(&self.asset_text_focus)
        .card_focus(&self.modal_focus.settings)
        .on_card_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            let card = this.modal_focus.settings.clone();
            let _ = this.handle_modal_card_tab_key(event, &card, window, cx);
        }))
        .on_backdrop_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
            if is_quit_shortcut(&event.keystroke) {
                let outcome = this.request_quit(QuitRequestSource::CmdQ);
                cx.notify();
                cx.stop_propagation();
                let _ = quit_controller::handle_quit_request_outcome(
                    outcome,
                    this.resident.is_tray_active(),
                    cx,
                );
                return;
            }
            if event.keystroke.key.as_str() == "escape" {
                if this.handle_escape_key() != EscapeOutcome::None {
                    cx.notify();
                    cx.stop_propagation();
                }
                return;
            }
            if this.active_asset_text_field.is_some() && !is_settings_shortcut(&event.keystroke) {
                this.handle_asset_text_key_down(event, cx);
                cx.stop_propagation();
                return;
            }
            if this.active_asset_text_field.is_none()
                && let Some(action) = ui_text_scale_shortcut_action(&event.keystroke)
            {
                match action {
                    UiTextScaleShortcut::ZoomIn => this.step_ui_text_scale(1.0),
                    UiTextScaleShortcut::ZoomOut => this.step_ui_text_scale(-1.0),
                    UiTextScaleShortcut::Reset => this.reset_ui_text_scale(),
                }
                cx.notify();
                cx.stop_propagation();
            }
        }))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT_PRIMARY))
                        .child("Settings"),
                )
                .child(
                    small_icon_toggle(
                        "settings-close",
                        render_svg_icon(IconKind::Close, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                        "Close Settings",
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_settings_panel();
                        cx.notify();
                    })),
                ),
        )
        .child(if narrow {
            div()
                .w_full()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap_3()
                .child(sidebar)
                .child(div().w_full().min_w(px(0.0)).child(right_pane))
        } else {
            div()
                .w_full()
                .min_w(px(0.0))
                .flex()
                .items_start()
                .gap_4()
                .child(sidebar)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .child(right_pane),
                )
        })
    }
}
