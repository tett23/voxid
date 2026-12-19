//! Portable DSP chain TOML export/import UI dialogs, Preview & Slot Mapping,
//! and single-step Undo toast for `VoxidApp` (ADR 0170).

#[cfg(not(target_family = "wasm"))]
use std::path::Path;

use gpui::{
    ClipboardItem, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, rgb, rgba,
};
use voxid::chain::{
    ChainApplyMode, ChainApplyOptions, ChainExportOptions, ChainSlotMapping, ChainSummary,
    EmbeddedProfileConflict, PortableChainPreset, apply_portable_chain, auto_map_slots,
    check_embedded_voice_profile_conflicts, export_portable_chain, parse_portable_chain,
    summarize_preset,
};

use crate::app::{
    ACCENT_BLUE, ACCENT_RED, BG_CARD, BG_PANEL, BORDER_SUBTLE, TEXT_MUTED, TEXT_PRIMARY, VoxidApp,
    pill_button, pill_button_disabled,
};

/// State for the Export Shareable TOML dialog (ADR 0170).
#[derive(Debug, Clone)]
pub struct ChainExportDialogState {
    pub open: bool,
    pub name: String,
    pub author: String,
    pub description: String,
    pub tags: String,
    pub include_howling_guard: bool,
    pub include_voice_profiles: bool,
    pub last_exported_toml: Option<String>,
    pub error: Option<String>,
}

impl Default for ChainExportDialogState {
    fn default() -> Self {
        Self {
            open: false,
            name: "My DSP Chain".to_string(),
            author: String::new(),
            description: String::new(),
            tags: String::new(),
            include_howling_guard: false,
            include_voice_profiles: false,
            last_exported_toml: None,
            error: None,
        }
    }
}

/// Preview & Slot Mapping state after a portable chain TOML passes validation (ADR 0170).
#[derive(Debug, Clone)]
pub struct ChainImportPreviewState {
    pub preset: PortableChainPreset,
    pub summary: ChainSummary,
    pub slot_mapping: ChainSlotMapping,
    pub apply_mode: ChainApplyMode,
    pub save_as_config_profile: bool,
    pub new_profile_id: String,
    pub new_profile_name: String,
    pub profile_conflicts: Vec<EmbeddedProfileConflict>,
    pub apply_error: Option<String>,
}

impl ChainImportPreviewState {
    /// Returns `true` when every input and output slot is mapped to an existing device.
    #[must_use]
    pub fn all_slots_mapped(&self) -> bool {
        self.preset
            .slots
            .inputs
            .iter()
            .all(|s| self.slot_mapping.inputs.contains_key(&s.id))
            && self
                .preset
                .slots
                .outputs
                .iter()
                .all(|s| self.slot_mapping.outputs.contains_key(&s.id))
    }
}

/// State for the Import Shareable TOML dialog and Preview transition (ADR 0170).
#[derive(Debug, Clone, Default)]
pub struct ChainImportDialogState {
    pub open: bool,
    pub raw_input: String,
    pub error: Option<String>,
    pub preview: Option<ChainImportPreviewState>,
}

/// Toast banner displayed after applying or exporting a portable chain (ADR 0170).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainToastState {
    pub message: String,
    pub can_undo: bool,
}

impl VoxidApp {
    pub fn open_chain_export_modal(&mut self) {
        self.config_profile_menu_open = false;
        self.chain_export.open = true;
        self.chain_export.error = None;
    }

    pub fn close_chain_export_modal(&mut self) {
        self.chain_export.open = false;
        self.chain_export.error = None;
    }

    pub fn open_chain_import_modal(&mut self) {
        self.config_profile_menu_open = false;
        self.chain_import.open = true;
        self.chain_import.error = None;
    }

    pub fn close_chain_import_modal(&mut self) {
        self.chain_import.open = false;
        self.chain_import.error = None;
        self.chain_import.preview = None;
    }

    /// Builds and self-validates a shareable [`PortableChainPreset`] from current config.
    pub fn build_portable_chain_export(&mut self) -> Result<(PortableChainPreset, String), String> {
        let tags: Vec<String> = self
            .chain_export
            .tags
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect();
        let available_voice_profiles = if self.chain_export.include_voice_profiles {
            self.bridge
                .as_ref()
                .map(|b| b.profiles().to_vec())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let options = ChainExportOptions {
            name: self.chain_export.name.clone(),
            author: (!self.chain_export.author.trim().is_empty())
                .then(|| self.chain_export.author.trim().to_string()),
            description: (!self.chain_export.description.trim().is_empty())
                .then(|| self.chain_export.description.trim().to_string()),
            tags,
            include_master_eq: None,
            include_howling_guard: self.chain_export.include_howling_guard,
            include_voice_profiles: self.chain_export.include_voice_profiles,
            available_voice_profiles,
        };
        let preset = export_portable_chain(&self.desired_config, &options).map_err(|err| {
            let msg = err.to_string();
            self.chain_export.error = Some(msg.clone());
            msg
        })?;
        let toml_text = preset.to_toml_string().map_err(|err| {
            let msg = err.to_string();
            self.chain_export.error = Some(msg.clone());
            msg
        })?;
        self.chain_export.last_exported_toml = Some(toml_text.clone());
        self.chain_export.error = None;
        Ok((preset, toml_text))
    }

    /// Exports and atomically saves a `*.voxid-chain.toml` file to `path` (ADR 0170).
    #[cfg(not(target_family = "wasm"))]
    pub fn save_portable_chain_to_path(
        &mut self,
        path: &Path,
    ) -> Result<PortableChainPreset, String> {
        let (preset, _toml_text) = self.build_portable_chain_export()?;
        voxid::fs::save_portable_chain(path, &preset).map_err(|err| {
            let msg = err.to_string();
            self.chain_export.error = Some(msg.clone());
            msg
        })?;
        self.chain_toast = Some(ChainToastState {
            message: format!("Exported shareable chain `{}`", preset.metadata.name),
            can_undo: false,
        });
        Ok(preset)
    }

    /// Exports the current DSP chain and writes the sanitized TOML to the clipboard (ADR 0170).
    pub fn copy_portable_chain_to_clipboard(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let (preset, toml_text) = self.build_portable_chain_export()?;
        cx.write_to_clipboard(ClipboardItem::new_string(toml_text.clone()));
        self.chain_toast = Some(ChainToastState {
            message: format!(
                "Copied shareable chain `{}` to clipboard",
                preset.metadata.name
            ),
            can_undo: false,
        });
        Ok(toml_text)
    }

    /// Parses and validates raw TOML text, transitioning into Preview & Slot Mapping on success.
    pub fn stage_portable_chain_import_str(&mut self, raw_toml: &str) -> Result<(), String> {
        self.chain_import.raw_input = raw_toml.to_string();
        let preset = parse_portable_chain(raw_toml).map_err(|err| {
            let msg = err.user_message_en();
            self.chain_import.error = Some(msg.clone());
            self.chain_import.preview = None;
            msg
        })?;
        let summary = summarize_preset(&preset);
        let slot_mapping = auto_map_slots(&self.desired_config, &preset);
        let existing_profiles = self
            .bridge
            .as_ref()
            .map(|b| b.profiles().to_vec())
            .unwrap_or_default();
        let profile_conflicts = check_embedded_voice_profile_conflicts(&preset, &existing_profiles);
        let default_profile_id = sanitize_suggested_profile_id(&preset.metadata.name);

        self.chain_import.error = None;
        self.chain_import.open = false;
        self.chain_import.preview = Some(ChainImportPreviewState {
            new_profile_name: preset.metadata.name.clone(),
            new_profile_id: default_profile_id,
            preset,
            summary,
            slot_mapping,
            apply_mode: ChainApplyMode::InsertIntoCurrent,
            save_as_config_profile: false,
            profile_conflicts,
            apply_error: None,
        });
        Ok(())
    }

    /// Reads a `.voxid-chain.toml` file with the 256 KiB bound and stages it for preview.
    #[cfg(not(target_family = "wasm"))]
    pub fn stage_portable_chain_import_from_path(&mut self, path: &Path) -> Result<(), String> {
        let raw = voxid::fs::load_portable_chain_text(path).map_err(|err| {
            let msg = err.to_string();
            self.chain_import.error = Some(msg.clone());
            self.chain_import.preview = None;
            msg
        })?;
        self.stage_portable_chain_import_str(&raw)
    }

    /// Reads TOML text from the system clipboard and stages it for preview.
    pub fn paste_portable_chain_from_clipboard(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(item) = cx.read_from_clipboard() else {
            let msg = "Clipboard is empty.".to_string();
            self.chain_import.error = Some(msg.clone());
            return Err(msg);
        };
        let Some(text) = item.text() else {
            let msg = "Clipboard does not contain text.".to_string();
            self.chain_import.error = Some(msg.clone());
            return Err(msg);
        };
        self.stage_portable_chain_import_str(&text)
    }

    pub fn set_chain_slot_mapping_input(&mut self, slot_id: &str, device_id: Option<String>) {
        if let Some(preview) = self.chain_import.preview.as_mut() {
            match device_id {
                Some(dev) => {
                    preview.slot_mapping.inputs.insert(slot_id.to_string(), dev);
                }
                None => {
                    preview.slot_mapping.inputs.remove(slot_id);
                }
            }
            preview.apply_error = None;
        }
    }

    pub fn set_chain_slot_mapping_output(&mut self, slot_id: &str, device_id: Option<String>) {
        if let Some(preview) = self.chain_import.preview.as_mut() {
            match device_id {
                Some(dev) => {
                    preview
                        .slot_mapping
                        .outputs
                        .insert(slot_id.to_string(), dev);
                }
                None => {
                    preview.slot_mapping.outputs.remove(slot_id);
                }
            }
            preview.apply_error = None;
        }
    }

    pub fn set_chain_import_apply_mode(
        &mut self,
        mode: ChainApplyMode,
        save_as_config_profile: bool,
    ) {
        if let Some(preview) = self.chain_import.preview.as_mut() {
            preview.apply_mode = mode;
            preview.save_as_config_profile = save_as_config_profile;
            preview.apply_error = None;
        }
    }

    /// Applies the staged portable chain preview either to the active configuration (pushing
    /// a single undo entry onto `self.undo_stack`) or as a new configuration profile (ADR 0167).
    /// Rolls back / leaves all state untouched on any validation or commit error.
    pub fn apply_staged_portable_chain(&mut self) -> Result<(), String> {
        let Some(preview) = self.chain_import.preview.clone() else {
            return Err("No portable chain preset is staged for import.".to_string());
        };
        let prev = self.desired_config.clone();
        let candidate = apply_portable_chain(
            &prev,
            &preview.preset,
            &preview.slot_mapping,
            &ChainApplyOptions {
                mode: preview.apply_mode,
                apply_master_eq: true,
                apply_howling_guard: true,
            },
        )
        .map_err(|err| {
            let msg = err.user_message_en();
            if let Some(p) = self.chain_import.preview.as_mut() {
                p.apply_error = Some(msg.clone());
            }
            msg
        })?;

        if preview.save_as_config_profile {
            let Some(bridge) = &mut self.bridge else {
                let msg = "Engine bridge is unavailable.".to_string();
                if let Some(p) = self.chain_import.preview.as_mut() {
                    p.apply_error = Some(msg.clone());
                }
                return Err(msg);
            };
            let profile_id = preview.new_profile_id.trim();
            if !voxid::config::is_valid_config_profile_id(profile_id) {
                let msg = format!("Invalid configuration profile id `{profile_id}`.");
                if let Some(p) = self.chain_import.preview.as_mut() {
                    p.apply_error = Some(msg.clone());
                }
                return Err(msg);
            }
            if let Err(err) = bridge.save_config_profile_from_config(
                profile_id,
                &preview.new_profile_name,
                preview.preset.metadata.description.clone(),
                &candidate,
                false,
            ) {
                let msg = err.to_string();
                if let Some(p) = self.chain_import.preview.as_mut() {
                    p.apply_error = Some(msg.clone());
                }
                return Err(msg);
            }
            if let Err(err) = bridge.switch_config_profile(profile_id, None) {
                let msg = err.to_string();
                if let Some(p) = self.chain_import.preview.as_mut() {
                    p.apply_error = Some(msg.clone());
                }
                return Err(msg);
            }
            self.save_non_conflicting_embedded_profiles(&preview.preset);
            self.sync_desired_from_bridge();
            self.chain_import.preview = None;
            self.last_error = None;
            self.chain_toast = Some(ChainToastState {
                message: format!(
                    "Saved chain `{}` as configuration profile `{profile_id}`",
                    preview.preset.metadata.name
                ),
                can_undo: false,
            });
            return Ok(());
        }

        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.commit(candidate.clone()) {
                let msg = err.to_string();
                self.desired_config = prev;
                if let Some(p) = self.chain_import.preview.as_mut() {
                    p.apply_error = Some(msg.clone());
                }
                self.last_error = Some(msg.clone());
                return Err(msg);
            }
            self.desired_config = bridge.committed_config().clone();
        } else {
            self.desired_config = candidate;
        }

        self.save_non_conflicting_embedded_profiles(&preview.preset);
        if prev != self.desired_config {
            self.push_config_undo(prev);
        }
        self.project_desired_config_into_state();
        self.drain_bridge_warnings();
        self.chain_import.preview = None;
        self.last_error = None;
        self.chain_toast = Some(ChainToastState {
            message: format!("Imported chain `{}`", preview.preset.metadata.name),
            can_undo: true,
        });
        Ok(())
    }

    fn save_non_conflicting_embedded_profiles(&mut self, preset: &PortableChainPreset) {
        if let Some(bridge) = &mut self.bridge {
            for embedded in &preset.embedded_voice_profiles {
                let _ = bridge.save_embedded_voice_profile_if_missing(embedded);
            }
        }
    }

    /// Reverts the most recent portable chain import in one undo step (ADR 0170 I5).
    pub fn undo_last_chain_import(&mut self) -> bool {
        let undone = self.undo_config();
        if undone {
            self.chain_toast = None;
        }
        undone
    }

    pub(crate) fn render_chain_export_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("chain-export-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x090d16cc))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("chain-export-modal")
                    .debug_selector(|| "chain-export-modal".to_string())
                    .w(px(500.0))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(BG_PANEL))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child("Export Shareable TOML"),
                            )
                            .child(
                                pill_button("chain-export-close", "Close", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.close_chain_export_modal();
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .p_2()
                            .rounded_sm()
                            .bg(rgb(BG_CARD))
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(
                                "Device IDs, local paths, and credentials are removed automatically.",
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(format!("Name: {}", self.chain_export.name))
                            .when(!self.chain_export.author.is_empty(), |d| {
                                d.child(format!("Author: {}", self.chain_export.author))
                            })
                            .when(!self.chain_export.description.is_empty(), |d| {
                                d.child(format!("Description: {}", self.chain_export.description))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                pill_button(
                                    "chain-export-toggle-howling",
                                    if self.chain_export.include_howling_guard {
                                        "Include Howling Guard: ON"
                                    } else {
                                        "Include Howling Guard: OFF"
                                    },
                                    self.chain_export.include_howling_guard,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.chain_export.include_howling_guard =
                                        !this.chain_export.include_howling_guard;
                                    cx.notify();
                                })),
                            )
                            .child(
                                pill_button(
                                    "chain-export-toggle-vp",
                                    if self.chain_export.include_voice_profiles {
                                        "Include Voice Profiles: ON"
                                    } else {
                                        "Include Voice Profiles: OFF"
                                    },
                                    self.chain_export.include_voice_profiles,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.chain_export.include_voice_profiles =
                                        !this.chain_export.include_voice_profiles;
                                    cx.notify();
                                })),
                            ),
                    )
                    .when_some(self.chain_export.error.clone(), |d, err| {
                        d.child(
                            div()
                                .id("chain-export-error")
                                .debug_selector(|| "chain-export-error".to_string())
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
                                pill_button(
                                    "chain-export-copy",
                                    "Copy to Clipboard",
                                    false,
                                )
                                .debug_selector(|| "chain-export-copy".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.copy_portable_chain_to_clipboard(cx);
                                    cx.notify();
                                })),
                            )
                            .child(
                                pill_button(
                                    "chain-export-save",
                                    "Save .voxid-chain.toml",
                                    true,
                                )
                                .debug_selector(|| "chain-export-save".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    #[cfg(not(target_family = "wasm"))]
                                    {
                                        let slug = sanitize_suggested_profile_id(
                                            &this.chain_export.name,
                                        );
                                        let default_name = format!("{slug}.voxid-chain.toml");
                                        let base = this
                                            .bridge
                                            .as_ref()
                                            .and_then(|b| b.config_path().parent())
                                            .map(|p| p.to_path_buf())
                                            .unwrap_or_default();
                                        let target = base.join(default_name);
                                        let _ = this.save_portable_chain_to_path(&target);
                                    }
                                    #[cfg(target_family = "wasm")]
                                    {
                                        let _ = this.copy_portable_chain_to_clipboard(cx);
                                    }
                                    cx.notify();
                                })),
                            ),
                    ),
            )
    }

    pub(crate) fn render_chain_import_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("chain-import-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x090d16cc))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("chain-import-modal")
                    .debug_selector(|| "chain-import-modal".to_string())
                    .w(px(500.0))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(BG_PANEL))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child("Import Shareable TOML"),
                            )
                            .child(pill_button("chain-import-close", "Close", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.close_chain_import_modal();
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                        "Paste a preset from your clipboard or open a .voxid-chain.toml file.",
                    ))
                    .when_some(self.chain_import.error.clone(), |d, err| {
                        d.child(
                            div()
                                .id("chain-import-error")
                                .debug_selector(|| "chain-import-error".to_string())
                                .p_2()
                                .rounded_sm()
                                .bg(rgb(BG_CARD))
                                .border_1()
                                .border_color(rgb(ACCENT_RED))
                                .text_xs()
                                .text_color(rgb(ACCENT_RED))
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                pill_button("chain-import-paste", "Paste from Clipboard", true)
                                    .debug_selector(|| "chain-import-paste".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let _ = this.paste_portable_chain_from_clipboard(cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button(
                                    "chain-import-open-file",
                                    "Open / Drop .toml File",
                                    false,
                                )
                                .debug_selector(|| "chain-import-open-file".to_string())
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        if !this.chain_import.raw_input.trim().is_empty() {
                                            let raw = this.chain_import.raw_input.clone();
                                            let _ = this.stage_portable_chain_import_str(&raw);
                                        }
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            )
    }

    pub(crate) fn render_chain_preview_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = self
            .chain_import
            .preview
            .as_ref()
            .expect("preview checked before render");
        let inputs = self.desired_config.inputs.clone();
        let outputs = self.desired_config.outputs.clone();
        let all_mapped = preview.all_slots_mapped();
        let no_inputs = !preview.preset.slots.inputs.is_empty() && inputs.is_empty();
        let no_outputs = !preview.preset.slots.outputs.is_empty() && outputs.is_empty();
        let can_apply = all_mapped && !no_inputs && !no_outputs;

        let mut slot_rows = div().flex().flex_col().gap_2();
        for slot in &preview.preset.slots.inputs {
            let sid = slot.id.clone();
            let selected = preview.slot_mapping.inputs.get(&sid).cloned();
            let mut row = div()
                .id(SharedString::from(format!("chain-slot-in-{sid}")))
                .debug_selector({
                    let sid_dbg = sid.clone();
                    move || format!("chain-slot-in-{sid_dbg}")
                })
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_sm()
                .bg(rgb(BG_CARD))
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(format!("Input Slot: {} ({})", slot.label, slot.id)),
                );
            if inputs.is_empty() {
                row = row.child(
                    div()
                        .id("chain-no-input-devices-warning")
                        .debug_selector(|| "chain-no-input-devices-warning".to_string())
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child("No input devices found. Add an input device first."),
                );
            } else {
                let mut choices = div().flex().flex_wrap().gap_1();
                for dev in &inputs {
                    let is_sel = selected.as_deref() == Some(dev.id.as_str());
                    let s_click = sid.clone();
                    let d_click = dev.id.clone();
                    choices = choices.child(
                        pill_button(
                            SharedString::from(format!("chain-map-{sid}-{}", dev.id)),
                            dev.name.clone(),
                            is_sel,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_chain_slot_mapping_input(&s_click, Some(d_click.clone()));
                            cx.notify();
                        })),
                    );
                }
                row = row.child(choices);
            }
            slot_rows = slot_rows.child(row);
        }

        for slot in &preview.preset.slots.outputs {
            let sid = slot.id.clone();
            let selected = preview.slot_mapping.outputs.get(&sid).cloned();
            let mut row = div()
                .id(SharedString::from(format!("chain-slot-out-{sid}")))
                .debug_selector({
                    let sid_dbg = sid.clone();
                    move || format!("chain-slot-out-{sid_dbg}")
                })
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_sm()
                .bg(rgb(BG_CARD))
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(format!("Output Slot: {} ({})", slot.label, slot.id)),
                );
            if outputs.is_empty() {
                row = row.child(
                    div()
                        .id("chain-no-output-devices-warning")
                        .debug_selector(|| "chain-no-output-devices-warning".to_string())
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child("No output devices found. Add an output device first."),
                );
            } else {
                let mut choices = div().flex().flex_wrap().gap_1();
                for dev in &outputs {
                    let is_sel = selected.as_deref() == Some(dev.id.as_str());
                    let s_click = sid.clone();
                    let d_click = dev.id.clone();
                    choices = choices.child(
                        pill_button(
                            SharedString::from(format!("chain-map-{sid}-{}", dev.id)),
                            dev.name.clone(),
                            is_sel,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_chain_slot_mapping_output(&s_click, Some(d_click.clone()));
                            cx.notify();
                        })),
                    );
                }
                row = row.child(choices);
            }
            slot_rows = slot_rows.child(row);
        }

        let summary_card = div()
            .id("chain-preview-summary")
            .debug_selector(|| "chain-preview-summary".to_string())
            .p_3()
            .rounded_sm()
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(ACCENT_BLUE))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(preview.summary.name.clone()),
            )
            .when_some(preview.summary.author.clone(), |d, author| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(format!("Author: {author}")),
                )
            })
            .when_some(preview.summary.description.clone(), |d, desc| {
                d.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(desc))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(preview.summary.included_en.clone()),
            )
            .when(preview.summary.has_master_eq, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("Includes recommended Master EQ"),
                )
            })
            .when(preview.summary.has_howling_guard, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("Includes recommended Howling Guard"),
                )
            })
            .when(
                !preview.summary.embedded_voice_profile_ids.is_empty(),
                |d| {
                    d.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(format!(
                        "Includes voice profiles: {}",
                        preview.summary.embedded_voice_profile_ids.join(", ")
                    )))
                },
            );

        div()
            .id("chain-preview-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x090d16cc))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("chain-preview-modal")
                    .debug_selector(|| "chain-preview-modal".to_string())
                    .w(px(580.0))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(BG_PANEL))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child("Preview & Slot Mapping"),
                            )
                            .child(
                                pill_button("chain-preview-cancel", "Cancel", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.chain_import.preview = None;
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .child(summary_card)
                    .when(!preview.profile_conflicts.is_empty(), |d| {
                        d.child(
                            div()
                                .id("chain-vp-conflict-warning")
                                .debug_selector(|| "chain-vp-conflict-warning".to_string())
                                .text_xs()
                                .text_color(rgb(ACCENT_RED))
                                .child(
                                    "One or more embedded voice profiles already exist locally and will be kept unchanged.",
                                ),
                        )
                    })
                    .child(slot_rows)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                pill_button(
                                    "chain-mode-insert",
                                    "Insert into current config",
                                    !preview.save_as_config_profile
                                        && preview.apply_mode == ChainApplyMode::InsertIntoCurrent,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_chain_import_apply_mode(
                                        ChainApplyMode::InsertIntoCurrent,
                                        false,
                                    );
                                    cx.notify();
                                })),
                            )
                            .child(
                                pill_button(
                                    "chain-mode-new-profile",
                                    "Save as new Configuration Profile",
                                    preview.save_as_config_profile,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_chain_import_apply_mode(
                                        ChainApplyMode::ReplaceGraph,
                                        true,
                                    );
                                    cx.notify();
                                })),
                            ),
                    )
                    .when_some(preview.apply_error.clone(), |d, err| {
                        d.child(
                            div()
                                .id("chain-preview-error")
                                .debug_selector(|| "chain-preview-error".to_string())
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
                            .child(if can_apply {
                                pill_button("chain-preview-apply", "Apply Chain", true)
                                    .debug_selector(|| "chain-preview-apply".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let _ = this.apply_staged_portable_chain();
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            } else {
                                pill_button_disabled("chain-preview-apply", "Apply Chain")
                                    .debug_selector(|| "chain-preview-apply".to_string())
                                    .into_any_element()
                            }),
                    ),
            )
    }

    pub(crate) fn render_chain_toast(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let toast = self.chain_toast.as_ref()?;
        Some(
            div()
                .id("chain-toast")
                .debug_selector(|| "chain-toast".to_string())
                .absolute()
                .bottom(px(56.0))
                .right(px(20.0))
                .p_3()
                .rounded_md()
                .bg(rgb(BG_PANEL))
                .border_1()
                .border_color(rgb(ACCENT_BLUE))
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(toast.message.clone()),
                )
                .when(toast.can_undo, |d| {
                    d.child(
                        pill_button("chain-toast-undo", "Undo", true)
                            .debug_selector(|| "chain-toast-undo".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.undo_last_chain_import();
                                cx.notify();
                            })),
                    )
                })
                .child(
                    pill_button("chain-toast-dismiss", "Dismiss", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.chain_toast = None;
                            cx.notify();
                        },
                    )),
                ),
        )
    }
}

fn sanitize_suggested_profile_id(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "imported-chain".to_string()
    } else {
        trimmed.to_string()
    }
}
