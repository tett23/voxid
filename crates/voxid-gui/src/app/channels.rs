//! `channels` submodule of `VoxidApp` (root ADR 0178).

use super::*;

impl VoxidApp {
    pub(super) fn add_picked_output(
        &mut self,
        name: &str,
        target_kind: OutputTargetKind,
        driver_device: Option<String>,
    ) {
        if let Some(replace_cid) = self.active_picker_replace_channel
            && let Some(out_idx) = replace_cid
                .0
                .checked_sub(crate::bridge::OUTPUT_CHANNEL_ID_OFFSET)
            && let Some(bus_id) = self
                .desired_config
                .outputs
                .get(out_idx as usize)
                .map(|d| d.id.clone())
        {
            if self.dispatch_action(StateAction::SetBusDriverDevice {
                id: bus_id,
                name: Some(name.to_string()),
                driver_device,
            }) {
                let _ = self.dispatch_effect(BridgeEffect::SaveConfigNow);
                self.state.selected_target = Some(SelectionTarget::Channel(replace_cid));
            }
            self.close_picker();
            return;
        }
        if let Some(bridge) = &mut self.bridge {
            let (str_id, _) = bridge.next_unique_output_id();
            if let Err(err) =
                bridge.add_output_from_target(&str_id, name, target_kind, driver_device)
            {
                self.last_error = Some(err.to_string());
                return;
            }
            self.sync_desired_from_bridge();
            if let Some(cid) = self
                .desired_config
                .outputs
                .len()
                .checked_sub(1)
                .map(|idx| ChannelId(crate::bridge::OUTPUT_CHANNEL_ID_OFFSET + idx as u32))
            {
                self.state.selected_target = Some(SelectionTarget::Channel(cid));
            }
            self.last_error = None;
            self.close_picker();
            return;
        }
        self.add_new_channel(IoDirection::Output);
        self.close_picker();
    }

    pub(super) fn select_monitor_device(&mut self, _label: String, device: Option<String>) {
        let now_ms = self.now_ms();
        let mut switch_started = false;
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.set_monitor_device(device) {
                self.last_error = Some(err.to_string());
                return;
            }
            switch_started = bridge.is_monitor_device_switch_in_progress();
        } else {
            self.desired_config.monitor_device = device;
        }
        if switch_started && self.monitor_device_switch_op_id.is_none() {
            let op_id = self
                .state
                .loading_tracker
                .start("Switching monitor device", now_ms, false);
            self.monitor_device_switch_op_id = Some(op_id);
        }
        self.sync_desired_from_bridge();
        self.last_error = None;
        self.close_picker();
    }

    pub(crate) fn drain_bridge_warnings(&mut self) -> bool {
        let Some(bridge) = &mut self.bridge else {
            return false;
        };
        let warnings = bridge.take_warnings();
        if warnings.is_empty() {
            return false;
        }
        self.last_error = Some(warnings.join(" | "));
        true
    }

    pub(super) fn poll_monitor_device_switch(&mut self) -> bool {
        let dirty = {
            let Some(bridge) = &mut self.bridge else {
                return false;
            };
            let completed = bridge.poll_monitor_device_switch();
            let still_running = bridge.is_monitor_device_switch_in_progress();
            let mut finished_op = false;
            if (completed || !still_running)
                && let Some(op_id) = self.monitor_device_switch_op_id.take()
            {
                self.state.loading_tracker.finish(op_id);
                finished_op = true;
            }
            (completed, completed || finished_op)
        };
        let (completed, mut dirty) = dirty;
        if completed {
            self.sync_desired_from_bridge();
        }
        dirty |= self.drain_bridge_warnings();
        if (completed || dirty)
            && self.degraded_diagnosis_modal.active_action == Some(DegradedAction::RetryAudioIo)
        {
            let still_running = self
                .bridge
                .as_ref()
                .is_some_and(GuiEngineBridge::is_monitor_device_switch_in_progress);
            if !still_running {
                self.finalize_degraded_recovery_action(
                    "Audio I/O restart completed.",
                    "Audio I/O restart did not fully recover",
                );
                dirty = true;
            }
        }
        dirty
    }

    pub(super) fn add_new_channel(&mut self, direction: IoDirection) {
        if let Some(bridge) = &mut self.bridge {
            let (str_id, label) = match direction {
                IoDirection::Input => bridge.next_unique_input_id(),
                IoDirection::Output => bridge.next_unique_output_id(),
            };
            let res = match direction {
                IoDirection::Input => bridge.add_input_device(&str_id, &label),
                IoDirection::Output => bridge.add_output_device(&str_id, &label),
            };
            if let Err(err) = res {
                self.last_error = Some(err.to_string());
                return;
            }
            self.sync_desired_from_bridge();
            let new_cid = match direction {
                IoDirection::Input => self
                    .desired_config
                    .inputs
                    .len()
                    .checked_sub(1)
                    .map(|idx| ChannelId(idx as u32)),
                IoDirection::Output => self
                    .desired_config
                    .outputs
                    .len()
                    .checked_sub(1)
                    .map(|idx| ChannelId(crate::bridge::OUTPUT_CHANNEL_ID_OFFSET + idx as u32)),
            };
            if let Some(cid) = new_cid {
                self.state.selected_target = Some(SelectionTarget::Channel(cid));
            }
            self.last_error = None;
            return;
        }

        let id = ChannelId(self.next_channel_id);
        self.next_channel_id += 1;
        let label = match direction {
            IoDirection::Input => format!("Input {:02}", id.0),
            IoDirection::Output => format!("Virtual Out {:02}", id.0),
        };
        if direction == IoDirection::Output {
            self.output_monitor_enabled.insert(id, false);
        }
        self.state.add_channel(ChannelMixerState {
            id,
            name: label,
            direction,
            group_id: None,
            enabled: true,
            has_graph_node: true,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            delay_ms: 0.0,
            phase_inverted: false,
            conversion_bypass: false,
            channel_mode: InputChannelMode::Stereo,
            bus_sends: Vec::new(),
        });
        self.state.selected_target = Some(SelectionTarget::Channel(id));
    }

    pub(super) fn request_delete_channel_consent(&mut self, cid: ChannelId) {
        if !self.can_open_non_confirmation_overlay() {
            return;
        }
        if let Some(ch) = self.state.channel(cid) {
            let name = ch.name.clone();
            self.clear_other_overlays_for(OverlayKind::Consent);
            self.state.request_delete_channel_consent(cid, name);
            if let Some(prompt) = self.state.consent_prompt.clone() {
                self.ui.open_overlay(OverlayState::Consent(prompt));
            }
        }
    }

    pub(super) fn request_delete_group_consent(&mut self, gid: GroupId) {
        if !self.can_open_non_confirmation_overlay() {
            return;
        }
        if let Some(grp) = self.state.group(gid) {
            let name = grp.name.clone();
            self.clear_other_overlays_for(OverlayKind::Consent);
            self.state.request_delete_group_consent(gid, name);
            if let Some(prompt) = self.state.consent_prompt.clone() {
                self.ui.open_overlay(OverlayState::Consent(prompt));
            }
        }
    }

    pub(super) fn is_settings_backed_consent(action: &ConsentAction) -> bool {
        matches!(
            action,
            ConsentAction::UninstallDriver | ConsentAction::UninstallApplication { .. }
        )
    }

    pub fn toggle_uninstall_remove_user_data(&mut self) {
        if let Some(prompt) = &mut self.state.consent_prompt
            && let ConsentAction::UninstallApplication { remove_user_data } = &mut prompt.action
        {
            *remove_user_data = !*remove_user_data;
            let updated = prompt.clone();
            if matches!(self.ui.overlay, OverlayState::Consent(_)) {
                self.ui.overlay = OverlayState::Consent(updated);
            }
        }
    }

    pub(super) fn confirm_consent_prompt(&mut self) {
        let Some(action) = self.state.confirm_consent() else {
            return;
        };
        if matches!(self.ui.overlay, OverlayState::Consent(_)) {
            if self.show_settings_panel && Self::is_settings_backed_consent(&action) {
                self.ui.open_overlay(OverlayState::Settings {
                    tab: self.active_settings_tab,
                });
            } else {
                self.ui.close_overlay();
            }
        }
        match action {
            ConsentAction::DeleteChannel { channel_id, .. } => self.remove_channel(channel_id),
            ConsentAction::DeleteGroup { group_id, .. } => self.remove_group(group_id),
            ConsentAction::UninstallDriver => self.handle_uninstall_driver(),
            ConsentAction::UninstallApplication { remove_user_data } => {
                self.handle_uninstall_application(remove_user_data);
            }
            ConsentAction::OverwritePreset { .. }
            | ConsentAction::PrivilegedDriverInstall
            | ConsentAction::RequestPermission { .. } => {}
        }
    }

    pub(super) fn cancel_consent_prompt(&mut self) {
        let was_settings_backed = self
            .state
            .consent_prompt
            .as_ref()
            .is_some_and(|p| Self::is_settings_backed_consent(&p.action));
        self.state.cancel_consent();
        if matches!(self.ui.overlay, OverlayState::Consent(_)) {
            if self.show_settings_panel && was_settings_backed {
                self.ui.open_overlay(OverlayState::Settings {
                    tab: self.active_settings_tab,
                });
            } else {
                self.ui.close_overlay();
            }
        }
    }

    pub(super) fn remove_channel(&mut self, cid: ChannelId) {
        if let Some(bridge) = &mut self.bridge {
            let Some(str_id) = bridge.channel_config_id(cid) else {
                return;
            };
            let prev_inputs_len = self.desired_config.inputs.len();
            if let Err(err) = bridge.remove_device(&str_id) {
                self.last_error = Some(err.to_string());
                return;
            }
            self.sync_desired_from_bridge();
            if self.desired_config.inputs.len() != prev_inputs_len {
                self.bgm_playing = false;
            }
            self.last_error = None;
            return;
        }
        self.state.channels.retain(|c| c.id != cid);
        self.output_monitor_enabled.remove(&cid);
        self.state.selected_target = self
            .state
            .channels
            .first()
            .map(|c| SelectionTarget::Channel(c.id));
    }

    pub(super) fn add_new_group(&mut self) {
        if self.bridge.is_some() {
            let kind = voxid::config::GroupKind::Dca;
            let str_id = voxid::group_sync::next_unique_group_id(
                &self.desired_config,
                voxid::group_sync::group_id_prefix_for_kind(kind),
            );
            let name = voxid::group_sync::next_unique_group_name(
                &self.desired_config,
                voxid::group_sync::group_name_prefix_for_kind(kind),
            );
            if !self.dispatch_with_undo(crate::state_actions::StateAction::CreateChannelGroup {
                id: str_id.clone(),
                name,
                kind,
                member_ids: Vec::new(),
            }) {
                return;
            }
            if let Some(idx) = self
                .desired_config
                .groups
                .iter()
                .position(|g| g.id == str_id)
            {
                self.state.selected_target = Some(SelectionTarget::Group(GroupId(idx as u32)));
            }
            return;
        }

        let gid = GroupId(self.next_group_id);
        self.next_group_id += 1;
        let name = format!("Group {}", gid.0);
        self.state.add_group(IoGroup {
            id: gid,
            name,
            direction: IoDirection::Input,
            collapsed: false,
            enabled: true,
            mute: false,
            solo: false,
            monitor: false,
            gain_db: 0.0,
            member_ids: Vec::new(),
        });
        self.state.selected_target = Some(SelectionTarget::Group(gid));
    }

    pub fn add_new_output_group(&mut self) {
        if self.bridge.is_some() {
            let kind = voxid::config::GroupKind::Output;
            let str_id = voxid::group_sync::next_unique_group_id(
                &self.desired_config,
                voxid::group_sync::group_id_prefix_for_kind(kind),
            );
            let name = voxid::group_sync::next_unique_group_name(
                &self.desired_config,
                voxid::group_sync::group_name_prefix_for_kind(kind),
            );
            if !self.dispatch_with_undo(crate::state_actions::StateAction::CreateChannelGroup {
                id: str_id.clone(),
                name,
                kind,
                member_ids: Vec::new(),
            }) {
                return;
            }
            if let Some(idx) = self
                .desired_config
                .groups
                .iter()
                .position(|g| g.id == str_id)
            {
                self.state.selected_target = Some(SelectionTarget::Group(GroupId(idx as u32)));
            }
            return;
        }

        let gid = GroupId(self.next_group_id);
        self.next_group_id += 1;
        let name = format!("Out Group {}", gid.0);
        self.state.add_group(IoGroup {
            id: gid,
            name,
            direction: IoDirection::Output,
            collapsed: false,
            enabled: true,
            mute: false,
            solo: false,
            monitor: false,
            gain_db: 0.0,
            member_ids: Vec::new(),
        });
        self.state.selected_target = Some(SelectionTarget::Group(gid));
    }

    pub(super) fn remove_group(&mut self, gid: GroupId) {
        if self.bridge.is_some() {
            let Some(str_id) = self.group_id_for_ui(gid) else {
                return;
            };
            let _ =
                self.dispatch_with_undo(crate::state_actions::StateAction::DeleteChannelGroup {
                    id: str_id,
                });
            return;
        }
        self.state.groups.retain(|g| g.id != gid);
        for ch in &mut self.state.channels {
            if ch.group_id == Some(gid) {
                ch.group_id = None;
            }
        }
        self.state.selected_target = self
            .state
            .channels
            .first()
            .map(|c| SelectionTarget::Channel(c.id));
    }

    pub fn select_target(&mut self, target: SelectionTarget) {
        if self
            .inline_rename
            .as_ref()
            .is_some_and(|rename| rename.target != target)
        {
            self.inline_rename = None;
        }
        self.state.selected_target = Some(target);
    }

    pub fn open_channel_context_menu(&mut self, cid: ChannelId, x: f32, y: f32) {
        if !self.open_context_menu(ContextMenuState::Channel { id: cid, x, y }) {
            return;
        }
        self.select_target(SelectionTarget::Channel(cid));
    }

    pub fn close_channel_context_menu(&mut self) {
        self.channel_context_menu = None;
        if matches!(self.ui.context_menu, Some(ContextMenuState::Channel { .. })) {
            self.ui.close_context_menu();
        }
    }

    pub fn assign_channel_group(&mut self, cid: ChannelId, gid: Option<GroupId>) {
        if let Some(bridge) = &self.bridge {
            let Some(device_id) = bridge.channel_config_id(cid) else {
                self.last_error = Some(format!("unknown channel `{}`", cid.0));
                return;
            };
            let group_id = match gid {
                Some(g) => match bridge.group_config_id(g) {
                    Some(id) => Some(id),
                    None => {
                        self.last_error = Some(format!("unknown group `{}`", g.0));
                        return;
                    }
                },
                None => None,
            };
            let _ =
                self.dispatch_with_undo(crate::state_actions::StateAction::AssignDeviceToGroup {
                    device_id,
                    group_id,
                });
            return;
        }
        if self.state.assign_channel_group(cid, gid) {
            self.last_error = None;
        } else {
            self.last_error = Some("channel direction does not match target group".to_string());
        }
    }

    pub fn reorder_channel(
        &mut self,
        cid: ChannelId,
        placement: ReorderPlacement,
        target_group: Option<Option<GroupId>>,
    ) {
        let Some(src_dir) = self.state.channel(cid).map(|c| c.direction) else {
            return;
        };
        if let Some(Some(gid)) = target_group
            && self.state.group(gid).is_none_or(|g| g.direction != src_dir)
        {
            self.last_error = Some("channel direction does not match target group".to_string());
            return;
        }
        if let ReorderPlacement::Before(anchor) | ReorderPlacement::After(anchor) = placement
            && self
                .state
                .channel(anchor)
                .is_none_or(|c| c.direction != src_dir)
        {
            self.last_error = Some("cannot reorder channel across opposite directions".to_string());
            return;
        }
        if let Some(bridge) = &self.bridge {
            let direction = match src_dir {
                IoDirection::Input => voxid::edit::DeviceKind::Input,
                IoDirection::Output => voxid::edit::DeviceKind::Output,
            };
            let Some(source_id) = bridge.channel_config_id(cid) else {
                self.last_error = Some(format!("unknown channel `{}`", cid.0));
                return;
            };
            let target = match placement {
                ReorderPlacement::Top => voxid::edit::ChannelReorderTarget::Top,
                ReorderPlacement::Bottom => voxid::edit::ChannelReorderTarget::Bottom,
                ReorderPlacement::Before(anchor_cid) => {
                    let Some(anchor_id) = bridge.channel_config_id(anchor_cid) else {
                        self.last_error = Some(format!("unknown channel `{}`", anchor_cid.0));
                        return;
                    };
                    voxid::edit::ChannelReorderTarget::Before(anchor_id)
                }
                ReorderPlacement::After(anchor_cid) => {
                    let Some(anchor_id) = bridge.channel_config_id(anchor_cid) else {
                        self.last_error = Some(format!("unknown channel `{}`", anchor_cid.0));
                        return;
                    };
                    voxid::edit::ChannelReorderTarget::After(anchor_id)
                }
            };
            let target_group_id = match target_group {
                None => None,
                Some(None) => Some(None),
                Some(Some(gid)) => match bridge.group_config_id(gid) {
                    Some(id) => Some(Some(id)),
                    None => {
                        self.last_error = Some(format!("unknown group `{}`", gid.0));
                        return;
                    }
                },
            };
            let action = crate::state_actions::StateAction::ReorderChannel {
                direction,
                source_id,
                target,
                target_group_id: target_group_id.clone(),
            };
            if target_group_id.is_some() {
                let _ = self.dispatch_with_undo(action);
            } else {
                let _ = self.dispatch_action(action);
            }
            return;
        }
        self.state.reorder_channel(cid, placement, target_group);
        self.last_error = None;
    }

    pub fn reorder_input_channel(
        &mut self,
        cid: ChannelId,
        placement: ShellInputPlacement,
        target_group: Option<Option<GroupId>>,
    ) {
        if self
            .state
            .channel(cid)
            .is_none_or(|c| c.direction != IoDirection::Input)
        {
            return;
        }
        self.reorder_channel(cid, placement, target_group);
    }

    /// Moves `cid` one slot up (`delta < 0`) or down (`delta > 0`) among siblings of the same
    /// direction and group via [`Self::reorder_channel`] (root ADR 0200, SC 2.5.7).
    pub fn move_channel_step(&mut self, cid: ChannelId, delta: isize) {
        let Some(ch) = self.state.channel(cid) else {
            return;
        };
        let dir = ch.direction;
        let group_id = ch.group_id;
        let siblings: Vec<ChannelId> = self
            .state
            .channels
            .iter()
            .filter(|c| c.direction == dir && c.group_id == group_id)
            .map(|c| c.id)
            .collect();
        if siblings.len() <= 1 {
            return;
        }
        let Some(pos) = siblings.iter().position(|&id| id == cid) else {
            return;
        };
        if delta < 0 {
            if pos == 0 {
                return;
            }
            self.reorder_channel(cid, ReorderPlacement::Before(siblings[pos - 1]), None);
        } else if delta > 0 {
            if pos + 1 >= siblings.len() {
                return;
            }
            self.reorder_channel(cid, ReorderPlacement::After(siblings[pos + 1]), None);
        }
    }

    pub fn begin_inline_rename(
        &mut self,
        target: SelectionTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current_name = match target {
            SelectionTarget::Channel(cid) => self.state.channel(cid).map(|c| c.name.clone()),
            SelectionTarget::Group(gid) => self.state.group(gid).map(|g| g.name.clone()),
        };
        let Some(name) = current_name else {
            return;
        };
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        self.inline_rename = Some(InlineRenameState {
            target,
            buffer: name,
            focus_handle,
        });
    }

    pub fn commit_inline_rename(&mut self) {
        let Some(rename) = self.inline_rename.as_ref() else {
            return;
        };
        let target = rename.target;
        let Some(trimmed) = rename.trimmed_name().map(str::to_string) else {
            self.last_error = Some("Name must not be empty.".to_string());
            return;
        };

        if self.bridge.is_some() {
            match target {
                SelectionTarget::Channel(cid) => {
                    if let Some(bridge) = &mut self.bridge {
                        if let Err(err) = bridge.rename_device(cid, &trimmed) {
                            self.last_error = Some(err.to_string());
                            return;
                        }
                        self.sync_desired_from_bridge();
                    }
                }
                SelectionTarget::Group(gid) => {
                    let Some(id) = self.group_id_for_ui(gid) else {
                        return;
                    };
                    if !self.dispatch_with_undo(
                        crate::state_actions::StateAction::RenameChannelGroup {
                            id,
                            new_name: trimmed,
                        },
                    ) {
                        return;
                    }
                }
            }
        } else {
            match target {
                SelectionTarget::Channel(cid) => {
                    if let Some(ch) = self.state.channel_mut(cid) {
                        ch.name = trimmed;
                    }
                }
                SelectionTarget::Group(gid) => {
                    if let Some(grp) = self.state.group_mut(gid) {
                        grp.name = trimmed;
                    }
                }
            }
        }
        self.inline_rename = None;
        self.last_error = None;
    }

    pub fn cancel_inline_rename(&mut self) {
        self.inline_rename = None;
    }

    pub fn begin_group_rename(
        &mut self,
        group_id: &str,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current_name) = self
            .current_graph_snapshot()
            .and_then(|g| g.node_groups.into_iter().find(|grp| grp.id == group_id))
            .map(|grp| grp.name)
        else {
            return;
        };
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        self.group_rename_input = Some((group_id.to_string(), current_name, focus_handle));
    }

    pub fn commit_group_rename(&mut self) {
        let Some((gid, buf, _)) = self.group_rename_input.as_ref() else {
            return;
        };
        let gid = gid.clone();
        let trimmed = buf.trim().to_string();
        if trimmed.is_empty() {
            self.last_error = Some("Group name must not be empty.".to_string());
            return;
        }
        let current_name = self
            .current_graph_snapshot()
            .and_then(|g| g.node_groups.into_iter().find(|grp| grp.id == gid))
            .map(|grp| grp.name);
        if current_name.as_deref() == Some(trimmed.as_str()) {
            self.group_rename_input = None;
            self.last_error = None;
            return;
        }
        if self.rename_node_group_with_undo(&gid, &trimmed) {
            self.group_rename_input = None;
            self.last_error = None;
            let _ = self.dispatch_effect(BridgeEffect::SaveConfigNow);
        }
    }

    pub fn cancel_group_rename(&mut self) {
        self.group_rename_input = None;
    }

    pub(crate) fn handle_group_rename_key_down(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some((_, ref mut buf, _)) = self.group_rename_input else {
            return;
        };
        match event.keystroke.key.as_str() {
            "enter" => {
                self.commit_group_rename();
                cx.stop_propagation();
                cx.notify();
            }
            "escape" => {
                self.cancel_group_rename();
                cx.stop_propagation();
                cx.notify();
            }
            "backspace" => {
                buf.pop();
                cx.stop_propagation();
                cx.notify();
            }
            "space" => {
                buf.push(' ');
                cx.stop_propagation();
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.chars().any(char::is_control)
                {
                    buf.push_str(ch);
                    cx.stop_propagation();
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn handle_inline_rename_key_down(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(rename) = self.inline_rename.as_mut() else {
            return;
        };
        let key = event.keystroke.key.as_str();
        match key {
            "enter" => {
                self.commit_inline_rename();
                cx.notify();
            }
            "escape" => {
                self.cancel_inline_rename();
                cx.notify();
            }
            "backspace" => {
                rename.pop_char();
                cx.notify();
            }
            "space" => {
                rename.push_str(" ");
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.chars().any(char::is_control)
                {
                    rename.push_str(ch);
                    cx.notify();
                }
            }
        }
    }

    pub fn eq_curve_norm_from_pos(
        bounds: Bounds<Pixels>,
        pos: gpui::Point<Pixels>,
    ) -> Option<(f32, f32)> {
        let w: f32 = bounds.size.width.into();
        let h: f32 = bounds.size.height.into();
        if w <= 2.0 || h <= 2.0 {
            return None;
        }
        let x0: f32 = bounds.origin.x.into();
        let y0: f32 = bounds.origin.y.into();
        let mx: f32 = pos.x.into();
        let my: f32 = pos.y.into();
        let tx = ((mx - x0) / w).clamp(0.0, 1.0);
        let ty = ((my - y0) / h).clamp(0.0, 1.0);
        Some((tx, ty))
    }

    pub fn set_active_eq_band_type(&mut self, band_idx: usize, filter_type: EqFilterType) {
        self.update_active_eq_band(band_idx, |b| {
            b.filter_type = filter_type;
        });
    }

    pub fn set_active_eq_band_slope(&mut self, band_idx: usize, slope_db_oct: u8) {
        let normalized = normalize_eq_slope(slope_db_oct);
        self.update_active_eq_band(band_idx, |b| {
            b.slope_db_oct = normalized;
        });
    }

    pub fn set_active_eq_band_freq(&mut self, band_idx: usize, freq_hz: f32) {
        let clamped = if freq_hz.is_finite() {
            freq_hz.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ)
        } else {
            1000.0
        };
        self.update_active_eq_band(band_idx, |b| {
            b.freq_hz = clamped;
        });
    }

    pub fn begin_eq_freq_input(
        &mut self,
        band_idx: usize,
        current_freq_hz: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.eq_freq_input = Some((band_idx, format!("{:.0}", current_freq_hz), focus));
    }

    pub fn commit_eq_freq_input(&mut self) {
        if let Some((band_idx, buf, _)) = self.eq_freq_input.take()
            && let Some(freq) = parse_eq_freq_input(&buf)
        {
            self.set_active_eq_band_freq(band_idx, freq);
        }
    }

    pub fn cancel_eq_freq_input(&mut self) {
        self.eq_freq_input = None;
    }

    pub(super) fn handle_eq_freq_input_key_down(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some((_, buf, _)) = self.eq_freq_input.as_mut() else {
            return;
        };
        match event.keystroke.key.as_str() {
            "enter" => {
                self.commit_eq_freq_input();
                cx.notify();
            }
            "escape" => {
                self.cancel_eq_freq_input();
                cx.notify();
            }
            "backspace" => {
                buf.pop();
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && ch.chars().all(|c| c.is_ascii_digit() || c == '.')
                {
                    buf.push_str(ch);
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn create_next_voice_profile(&mut self) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let existing: std::collections::HashSet<String> =
            bridge.profiles().iter().map(|p| p.id.clone()).collect();
        let mut idx = 1usize;
        let id = loop {
            let cand = format!("profile-{idx}");
            if !existing.contains(&cand) {
                break cand;
            }
            idx += 1;
        };
        let name = format!("Profile {idx}");
        if let Err(err) =
            bridge.create_profile(&id, Some(&name), voxid::config::VoiceTuningMode::Manual)
        {
            self.last_error = Some(err.to_string());
            return;
        }
        match bridge.switch_profile(&id) {
            Ok(_) => {
                self.last_error = None;
                self.sync_desired_from_bridge();
                self.refresh_group_sync_conflicts_on_load();
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    pub fn begin_profile_rename(
        &mut self,
        id: String,
        current_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        self.profile_rename = Some((id, current_name, focus_handle));
    }

    pub fn commit_profile_rename(&mut self) {
        let Some((id, buf, _)) = self.profile_rename.take() else {
            return;
        };
        let trimmed = buf.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        if let Some(bridge) = &mut self.bridge {
            match bridge.rename_profile(&id, &trimmed) {
                Ok(_) => {
                    self.last_error = None;
                    self.sync_desired_from_bridge();
                }
                Err(err) => {
                    self.last_error = Some(err.to_string());
                }
            }
        }
    }

    pub(super) fn handle_profile_rename_key_down(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some((_, ref mut buf, _)) = self.profile_rename else {
            return;
        };
        match event.keystroke.key.as_str() {
            "enter" => {
                self.commit_profile_rename();
                cx.notify();
            }
            "escape" => {
                self.profile_rename = None;
                cx.notify();
            }
            "backspace" => {
                buf.pop();
                cx.notify();
            }
            "space" => {
                buf.push(' ');
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.chars().any(char::is_control)
                {
                    buf.push_str(ch);
                    cx.notify();
                }
            }
        }
    }

    /// Projects `self.desired_config.monitor_device` into `self.selected_monitor_device_idx`.
    pub(crate) fn project_selected_monitor_device_idx(&mut self) {
        let target_label = match self.desired_config.monitor_device.as_deref() {
            None => "None",
            Some(dev) => dev,
        };
        if let Some(idx) = self.monitor_devices.iter().position(|d| d == target_label) {
            self.selected_monitor_device_idx = idx;
        } else {
            self.monitor_devices.push(target_label.to_string());
            self.selected_monitor_device_idx = self.monitor_devices.len() - 1;
        }
    }

    /// Projects `self.desired_config` into `self.state` and UI selection fields (ADR 0158).
    pub(crate) fn project_desired_config_into_state(&mut self) {
        crate::bridge::sync_config_into_shell_state(
            &self.desired_config,
            &mut self.state,
            &mut self.output_monitor_enabled,
        );
        self.state.master_bypass = self.session_audio.master_bypass;
        if let Some(bridge) = &self.bridge {
            self.state.audio_status = bridge.status();
        }
        self.project_selected_monitor_device_idx();
        let had_invalid_selection = self
            .bgm_selected_track_id
            .as_deref()
            .is_some_and(|selected| !self.desired_config.is_loop_audio_input_enabled(selected));
        if self
            .bgm_selected_track_id
            .as_deref()
            .is_none_or(|selected| !self.desired_config.is_loop_audio_input_enabled(selected))
        {
            self.bgm_selected_track_id = self
                .desired_config
                .bgm_deck
                .active_track_id
                .as_deref()
                .filter(|id| self.desired_config.is_loop_audio_input_enabled(id))
                .map(str::to_string)
                .or_else(|| {
                    self.desired_config
                        .inputs
                        .iter()
                        .find(|d| d.enabled && d.is_bgm_loop_audio())
                        .map(|d| d.id.clone())
                });
        }
        if had_invalid_selection || !self.is_bgm_deck_enabled() {
            self.bgm_playing = false;
        }
        self.file_loop_playing
            .retain(|id, _| self.desired_config.inputs.iter().any(|d| d.id == *id));
    }

    /// Increments the cached node graph revision so [`GraphRenderCache`] invalidates on the next render (ADR 0181).
    pub(crate) fn bump_graph_revision(&mut self) {
        self.graph_revision = self.graph_revision.wrapping_add(1);
    }

    /// Returns a shared [`GraphRenderCache`] for `(graph_revision, zoom, pan)`, rebuilding only on key change (ADR 0181).
    pub(crate) fn get_or_build_graph_render_cache(
        &self,
        graph: &AudioGraphConfig,
        pan: (f32, f32),
        zoom: f32,
    ) -> Rc<crate::node_editor::GraphRenderCache> {
        let key = crate::node_editor::NodeGraphCacheKey::new(self.graph_revision, zoom, pan);
        let mut slot = self.graph_render_cache.borrow_mut();
        if let Some((cached_key, cached)) = slot.as_ref()
            && *cached_key == key
        {
            return Rc::clone(cached);
        }
        let built = Rc::new(crate::node_editor::GraphRenderCache::build(
            graph, pan, zoom,
        ));
        *slot = Some((key, Rc::clone(&built)));
        #[cfg(test)]
        self.graph_cache_rebuild_count_for_test.set(
            self.graph_cache_rebuild_count_for_test
                .get()
                .saturating_add(1),
        );
        built
    }

    pub(crate) fn push_config_undo(&mut self, prev: VoxidConfig) {
        self.redo_stack.clear();
        while self.undo_stack.len() >= GRAPH_UNDO_LIMIT {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(prev);
    }

    /// Finalizes an active config drag (fader or DSP param), pushing one undo entry if changed (ADR 0158).
    pub fn finish_config_drag(&mut self) -> bool {
        let Some(prev) = self.drag_start_config_snapshot.take() else {
            return false;
        };
        if prev != self.desired_config {
            self.push_config_undo(prev);
        }
        true
    }

    pub(crate) fn input_id_for_channel(&self, cid: ChannelId) -> Option<String> {
        self.desired_config
            .inputs
            .get(cid.0 as usize)
            .map(|d| d.id.clone())
    }

    pub(crate) fn output_id_for_channel(&self, cid: ChannelId) -> Option<String> {
        let bus_idx = cid.0.checked_sub(crate::bridge::OUTPUT_CHANNEL_ID_OFFSET)?;
        self.desired_config
            .outputs
            .get(bus_idx as usize)
            .map(|d| d.id.clone())
    }

    pub(crate) fn group_id_for_ui(&self, gid: GroupId) -> Option<String> {
        self.desired_config
            .groups
            .get(gid.0 as usize)
            .map(|g| g.id.clone())
    }

    pub fn current_graph_snapshot(&self) -> Option<AudioGraphConfig> {
        self.bridge.as_ref().map_or_else(
            || self.desired_config.graph.clone(),
            |b| b.config().graph.clone(),
        )
    }

    pub fn set_graph_node_enabled_with_undo(&mut self, node_id: &str, enabled: bool) -> bool {
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraphNodeEnabled {
            node_id: node_id.to_string(),
            enabled,
        })
    }

    pub fn set_graph_node_bypass_with_undo(&mut self, node_id: &str, bypass: bool) -> bool {
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraphNodeBypass {
            node_id: node_id.to_string(),
            bypass,
        })
    }

    /// Updates a graph node parameter on the live bridge without pushing an Undo entry (ADR 0066).
    pub fn set_graph_node_param_live(
        &mut self,
        node_id: &str,
        key: &str,
        value: toml::Value,
    ) -> bool {
        self.commit_config_live(crate::state_actions::StateAction::SetGraphNodeParam {
            node_id: node_id.to_string(),
            key: key.to_string(),
            value,
        })
    }

    /// Finalizes an active DSP parameter slider drag, pushing a single Undo entry if changed (ADR 0066).
    pub fn finish_dsp_param_drag(&mut self) -> bool {
        let Some(_drag) = self.dragging_dsp_param.take() else {
            return false;
        };
        let _ = self.finish_config_drag();
        true
    }

    pub fn set_graph_node_param_with_undo(
        &mut self,
        node_id: &str,
        key: &str,
        value: toml::Value,
    ) -> bool {
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraphNodeParam {
            node_id: node_id.to_string(),
            key: key.to_string(),
            value,
        })
    }

    /// Applies `profile` to a `VoiceProfile` node via live `SetGraphNodeParam`
    /// updates and records a single Undo step (ADR 0122).
    pub fn set_voice_profile_node_with_undo(
        &mut self,
        node_id: &str,
        profile: &voxid::config::VoiceProfileConfig,
    ) -> bool {
        if self.bridge.is_none() {
            return false;
        }
        let next = match voxid::edit::apply_voice_profile_to_node(
            &self.desired_config,
            node_id,
            profile,
        ) {
            Ok(cfg) => cfg,
            Err(err) => {
                self.last_error = Some(err.to_string());
                return false;
            }
        };
        let Some(graph) = next.graph else {
            return false;
        };
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph { graph })
    }

    pub fn auto_align_graph(&mut self) -> bool {
        if self.bridge.is_none() {
            return false;
        }
        let Some(prev) = self.current_graph_snapshot() else {
            return false;
        };
        let mut next = prev.clone();
        if !crate::node_editor::apply_auto_align_layout(&mut next) {
            return false;
        }
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph { graph: next })
    }

    pub fn begin_stage_rename(
        &mut self,
        node_id: String,
        current_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        self.stage_rename = Some(StageRenameState {
            node_id,
            buffer: current_name,
            focus_handle,
        });
    }

    pub fn commit_stage_rename(&mut self) {
        let Some(rename) = self.stage_rename.take() else {
            return;
        };
        let trimmed = rename.buffer.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let node_id = rename.node_id;
        let _ = self.apply_graph_mutation_with_undo(move |graph| {
            let Some(node) = graph.nodes.iter_mut().find(|n| n.id == node_id) else {
                return Err(format!("graph node `{node_id}` not found"));
            };
            node.label = Some(trimmed);
            Ok(())
        });
    }

    pub fn cancel_stage_rename(&mut self) {
        self.stage_rename = None;
    }

    pub(super) fn apply_howling_protection_mode(&mut self) {
        let next = self.desired_config.howling_guard.mode.next();
        self.commit_config_live(
            crate::state_actions::StateAction::SetHowlingProtectionMode { mode: next },
        );
    }

    pub(super) fn apply_reset_howling_guard(&mut self) {
        let _ = self.dispatch_effect(BridgeEffect::ResetHowlingGuard);
    }

    pub fn apply_channel_enabled(&mut self, cid: ChannelId, enabled: bool) {
        if cid.0 >= crate::bridge::OUTPUT_CHANNEL_ID_OFFSET {
            if let Some(id) = self.output_id_for_channel(cid) {
                self.commit_config_live(crate::state_actions::StateAction::SetBusEnabled {
                    id,
                    enabled,
                });
            }
        } else if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputEnabled {
                id,
                enabled,
            });
        }
    }

    pub(super) fn apply_channel_solo(&mut self, cid: ChannelId, solo: bool) {
        if let Some(id) = self.input_id_for_channel(cid) {
            let solo_mode = if solo {
                voxid::config::InputSoloMode::Afl
            } else {
                voxid::config::InputSoloMode::Off
            };
            self.commit_config_live(crate::state_actions::StateAction::SetInputSolo {
                id,
                solo: solo_mode,
            });
        }
    }

    pub fn apply_channel_gain_db(&mut self, cid: ChannelId, gain_db: f32) {
        self.apply_channel_gain_db_internal(cid, gain_db, false);
    }

    pub fn apply_channel_gain_db_with_undo(&mut self, cid: ChannelId, gain_db: f32) {
        self.apply_channel_gain_db_internal(cid, gain_db, true);
    }

    pub(super) fn apply_channel_gain_db_internal(
        &mut self,
        cid: ChannelId,
        gain_db: f32,
        record_undo: bool,
    ) {
        if cid.0 >= crate::bridge::OUTPUT_CHANNEL_ID_OFFSET {
            if let Some(id) = self.output_id_for_channel(cid) {
                self.commit_config_with_action(
                    crate::state_actions::StateAction::SetBusGainDb { id, gain_db },
                    record_undo,
                );
            }
        } else if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_with_action(
                crate::state_actions::StateAction::SetInputGainDb { id, gain_db },
                record_undo,
            );
        }
    }

    pub(super) fn apply_channel_pan(&mut self, cid: ChannelId, pan: f32) {
        if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputPan { id, pan });
        }
    }

    pub(super) fn apply_channel_delay_ms(&mut self, cid: ChannelId, delay_ms: f32) {
        if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputDelayMs {
                id,
                delay_ms,
            });
        }
    }

    pub(super) fn apply_channel_phase_inverted(&mut self, cid: ChannelId, phase_inverted: bool) {
        if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputPhaseInvert {
                id,
                phase_invert: phase_inverted,
            });
        }
    }

    pub(super) fn apply_channel_conversion_bypass(&mut self, cid: ChannelId, bypass: bool) {
        if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputBypass {
                id,
                bypass,
            });
        }
    }

    pub(crate) fn apply_channel_mode(&mut self, cid: ChannelId, mode: InputChannelMode) {
        if let Some(id) = self.input_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetInputChannelMode {
                id,
                channel_mode: mode,
            });
        }
    }

    pub(super) fn apply_output_monitor(&mut self, cid: ChannelId, monitor: bool) {
        if let Some(id) = self.output_id_for_channel(cid) {
            self.commit_config_live(crate::state_actions::StateAction::SetBusMonitor {
                id,
                monitor,
            });
        }
    }

    pub fn channel_ducking_rules(&self, cid: ChannelId) -> Vec<SidechainDuckingConfig> {
        self.bridge
            .as_ref()
            .map_or_else(Vec::new, |b| b.ducking_rules_for_channel(cid))
    }

    pub fn add_ducking_rule_for_channel(&mut self, cid: ChannelId) {
        let res = {
            let Some(bridge) = &mut self.bridge else {
                return;
            };
            let Some(target_id) = bridge.channel_ducking_target(cid) else {
                return;
            };
            let triggers = bridge.eligible_ducking_triggers(cid);
            let Some((trigger_id, _)) = triggers.first() else {
                return;
            };
            let rule_id = bridge.next_unique_ducking_id("duck");
            let rule = SidechainDuckingConfig::new(rule_id, trigger_id.clone(), target_id);
            bridge.add_ducking_rule(rule)
        };
        match res {
            Ok(()) => {
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub fn toggle_ducking_rule_enabled(&mut self, rule_id: &str, enabled: bool) {
        let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.set_ducking_rule_enabled(rule_id, enabled))
        else {
            return;
        };
        match res {
            Ok(()) => {
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub fn cycle_ducking_trigger(&mut self, cid: ChannelId, rule_id: &str) {
        let res = {
            let Some(bridge) = &mut self.bridge else {
                return;
            };
            let triggers = bridge.eligible_ducking_triggers(cid);
            if triggers.is_empty() {
                return;
            }
            let current = bridge
                .ducking_rules()
                .iter()
                .find(|r| r.id == rule_id)
                .map(|r| r.trigger_source_id.as_str());
            let next_idx = current
                .and_then(|cur| triggers.iter().position(|(id, _)| id == cur))
                .map_or(0, |i| (i + 1) % triggers.len());
            let next_trigger = triggers[next_idx].0.clone();
            bridge.update_ducking_rule(
                rule_id,
                DuckingRuleUpdate {
                    trigger_source_id: Some(next_trigger),
                    ..Default::default()
                },
            )
        };
        match res {
            Ok(()) => {
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub fn update_ducking_rule_param(&mut self, rule_id: &str, update: DuckingRuleUpdate) {
        let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.update_ducking_rule(rule_id, update))
        else {
            return;
        };
        match res {
            Ok(()) => {
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub fn remove_ducking_rule(&mut self, rule_id: &str) {
        let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.remove_ducking_rule(rule_id))
        else {
            return;
        };
        match res {
            Ok(()) => {
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub fn toggle_channel_ducking_strip(&mut self, cid: ChannelId) {
        let rules = self.channel_ducking_rules(cid);
        if rules.is_empty() {
            self.add_ducking_rule_for_channel(cid);
        } else {
            let any_enabled = rules.iter().any(|r| r.enabled);
            for rule in rules {
                self.toggle_ducking_rule_enabled(&rule.id, !any_enabled);
            }
        }
    }

    pub fn apply_group_enabled(&mut self, gid: GroupId, enabled: bool) {
        if let Some(id) = self.group_id_for_ui(gid) {
            self.commit_config_live(crate::state_actions::StateAction::SetGroupEnabled {
                id,
                enabled,
            });
        }
    }

    pub fn apply_group_solo(&mut self, gid: GroupId, solo: bool) {
        if let Some(id) = self.group_id_for_ui(gid) {
            self.commit_config_live(crate::state_actions::StateAction::SetGroupSolo { id, solo });
        }
    }

    pub fn apply_group_monitor(&mut self, gid: GroupId, monitor: bool) {
        if let Some(id) = self.group_id_for_ui(gid) {
            self.commit_config_live(crate::state_actions::StateAction::SetGroupMonitor {
                id,
                monitor,
            });
        }
    }

    pub fn apply_group_gain_db(&mut self, gid: GroupId, gain_db: f32) {
        if let Some(id) = self.group_id_for_ui(gid) {
            self.commit_config_live(crate::state_actions::StateAction::SetGroupGainDb {
                id,
                gain_db,
            });
        }
    }

    /// Returns `true` when an asynchronous buffer size switch is in progress (ADR 0087).
    #[must_use]
    pub fn is_buffer_switch_in_progress(&self) -> bool {
        self.buffer_switch_op_id.is_some()
            || self
                .bridge
                .as_ref()
                .is_some_and(GuiEngineBridge::has_pending_buffer_switch)
    }

    /// Returns the buffer frame count that should appear active in `waveform_toolbar` (ADR 0119).
    pub(crate) fn active_buffer_preset_frames(&self) -> u32 {
        self.buffer_switch_target_frames
            .or_else(|| self.bridge.as_ref().map(|b| b.config().audio.buffer_frames))
            .unwrap_or(self.state.audio_status.block_size_frames)
    }

    /// Switches `audio.buffer_frames` asynchronously via [`GuiEngineBridge::begin_buffer_frames_switch`]
    /// (or synchronously when `sync_buffer_switch` is enabled) (ADR 0087).
    pub fn apply_buffer_frames(&mut self, buffer_frames: u32) {
        if self.is_buffer_switch_in_progress() || self.bridge.is_none() {
            return;
        }
        if !voxid::config::AudioSettings::is_valid_buffer_frames(buffer_frames) {
            self.last_error = Some(format!(
                "invalid audio.buffer_frames {buffer_frames} (expected power of two in {}..={})",
                voxid::config::MIN_BUFFER_FRAMES,
                voxid::config::MAX_BUFFER_FRAMES
            ));
            return;
        }
        if let Some(bridge) = self.bridge.as_ref() {
            let mut candidate = bridge.config().clone();
            candidate.audio.buffer_frames = buffer_frames;
            if let Err(err) = candidate.validate() {
                self.last_error = Some(err.to_string());
                return;
            }
            if bridge.config().audio.buffer_frames == buffer_frames
                && self.state.audio_status.block_size_frames == buffer_frames
            {
                return;
            }
        }

        if self.sync_buffer_switch {
            if let Some(res) = self
                .bridge
                .as_mut()
                .map(|bridge| bridge.set_buffer_frames(buffer_frames))
            {
                match res {
                    Ok(status) => {
                        self.state.audio_status = status;
                        self.sync_desired_from_bridge();
                        self.last_error = None;
                    }
                    Err(err) => {
                        self.sync_desired_from_bridge();
                        self.last_error = Some(err.to_string());
                    }
                }
            }
            return;
        }

        let now_ms = self.now_ms();
        let begin_res = self
            .bridge
            .as_mut()
            .expect("bridge checked above")
            .begin_buffer_frames_switch(buffer_frames);
        match begin_res {
            Ok(true) => {
                let op_id = self.state.loading_tracker.start(
                    format!("Switching buffer to {buffer_frames}"),
                    now_ms,
                    false,
                );
                self.buffer_switch_op_id = Some(op_id);
                self.buffer_switch_target_frames = Some(buffer_frames);
            }
            Ok(false) => {
                if let Some(bridge) = &self.bridge {
                    self.state.audio_status = bridge.status();
                }
                self.sync_desired_from_bridge();
                self.last_error = None;
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    /// Polls an in-flight asynchronous buffer size switch and applies its outcome (ADR 0087).
    pub(crate) fn poll_buffer_switch(&mut self) -> bool {
        let Some(bridge) = &mut self.bridge else {
            if let Some(op_id) = self.buffer_switch_op_id.take() {
                self.state.loading_tracker.finish(op_id);
                self.buffer_switch_target_frames = None;
                return true;
            }
            return false;
        };

        match bridge.poll_buffer_frames_switch() {
            None => {
                if let Some(op_id) = self.buffer_switch_op_id.take() {
                    self.state.loading_tracker.finish(op_id);
                    self.buffer_switch_target_frames = None;
                    if matches!(
                        self.degraded_diagnosis_modal.active_action,
                        Some(DegradedAction::SwitchToSafeBuffer { .. })
                    ) {
                        self.degraded_diagnosis_modal.active_action = None;
                    }
                    return true;
                }
                false
            }
            Some(crate::bridge::BufferSwitchPoll::Pending) => false,
            Some(crate::bridge::BufferSwitchPoll::Completed(status)) => {
                if let Some(op_id) = self.buffer_switch_op_id.take() {
                    self.state.loading_tracker.finish(op_id);
                }
                self.buffer_switch_target_frames = None;
                self.state.audio_status = status;
                self.sync_desired_from_bridge();
                self.last_error = None;
                self.drain_bridge_warnings();
                if matches!(
                    self.degraded_diagnosis_modal.active_action,
                    Some(DegradedAction::SwitchToSafeBuffer { .. })
                ) {
                    self.finalize_degraded_recovery_action(
                        "Switched buffer size to 512 frames.",
                        "Switched buffer size, but audio status is still degraded",
                    );
                }
                true
            }
            Some(crate::bridge::BufferSwitchPoll::FailedRecovered { status, error }) => {
                if let Some(op_id) = self.buffer_switch_op_id.take() {
                    self.state.loading_tracker.finish(op_id);
                }
                self.buffer_switch_target_frames = None;
                self.state.audio_status = status;
                self.sync_desired_from_bridge();
                self.last_error = Some(error.clone());
                if matches!(
                    self.degraded_diagnosis_modal.active_action,
                    Some(DegradedAction::SwitchToSafeBuffer { .. })
                ) {
                    self.degraded_diagnosis_modal.active_action = None;
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed { message: error });
                }
                true
            }
            Some(crate::bridge::BufferSwitchPoll::Disconnected(error)) => {
                if let Some(op_id) = self.buffer_switch_op_id.take() {
                    self.state.loading_tracker.finish(op_id);
                }
                self.buffer_switch_target_frames = None;
                self.state.audio_status = bridge.status();
                self.last_error = Some(error.clone());
                if matches!(
                    self.degraded_diagnosis_modal.active_action,
                    Some(DegradedAction::SwitchToSafeBuffer { .. })
                ) {
                    self.degraded_diagnosis_modal.active_action = None;
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed { message: error });
                }
                true
            }
        }
    }

    /// Enables or disables synchronous buffer switch fallback for tests (ADR 0087).
    pub fn set_sync_buffer_switch_for_test(&mut self, enabled: bool) {
        self.sync_buffer_switch = enabled;
    }

    /// Injects a test receiver for an in-flight asynchronous buffer size switch (ADR 0087).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn inject_buffer_switch_rx_for_test(
        &mut self,
        target_frames: u32,
        rx: std::sync::mpsc::Receiver<crate::bridge::BufferSwitchOutcome>,
    ) {
        let now_ms = self.now_ms();
        if let Some(op_id) = self.buffer_switch_op_id.take() {
            self.state.loading_tracker.finish(op_id);
        }
        let op_id = self.state.loading_tracker.start(
            format!("Switching buffer to {target_frames}"),
            now_ms,
            false,
        );
        self.buffer_switch_op_id = Some(op_id);
        self.buffer_switch_target_frames = Some(target_frames);
        #[cfg(unix)]
        if let Some(bridge) = &mut self.bridge {
            bridge.inject_buffer_switch_rx_for_test(target_frames, rx);
        }
        #[cfg(not(unix))]
        let _ = rx;
    }

    #[must_use]
    pub fn format_recording_elapsed(elapsed_ms: u64) -> String {
        let total_secs = elapsed_ms / 1000;
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{mins:02}:{secs:02}")
    }

    pub(super) fn push_pending_recorded_path(&mut self, path: PathBuf) {
        if self.pending_recorded_paths.iter().any(|p| p == &path) {
            return;
        }
        if self.pending_recorded_paths.len() >= PENDING_RECORDED_PATHS_LIMIT {
            self.pending_recorded_paths.remove(0);
        }
        self.pending_recorded_paths.push(path);
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn apply_pending_recorded_paths(
        pending: &[PathBuf],
        catalog: &mut AudioAssetCatalog,
    ) {
        for path in pending {
            let _ = catalog.upsert_recorded_path(path);
        }
    }

    #[doc(hidden)]
    pub fn handle_recording_stopped_for_test(&mut self, status: AudioEngineStatus) {
        self.handle_recording_stopped(status);
    }

    pub(super) fn handle_recording_stopped(&mut self, status: AudioEngineStatus) {
        let prev_output_path = self.state.audio_status.recording_output_path.clone();
        self.state.audio_status = status;
        self.recording_status_notice = None;
        if let Some(path_str) = self.state.audio_status.recording_output_path.as_deref() {
            let path = PathBuf::from(path_str);
            #[cfg(not(target_family = "wasm"))]
            let is_zero_frame = voxid::file_source::is_zero_frame_wav_file(&path);
            #[cfg(target_family = "wasm")]
            let is_zero_frame = false;
            if is_zero_frame {
                self.state.audio_status.recording_output_path =
                    prev_output_path.filter(|prev| prev != path_str);
            } else if self.asset_catalog.upsert_recorded_path(&path).is_some() {
                self.push_pending_recorded_path(path);
            }
        }
        self.asset_scan_generation = self.asset_scan_generation.wrapping_add(1);
        #[cfg(not(target_family = "wasm"))]
        {
            self.asset_scan_rx = None;
        }
        if let Some(prev_op) = self.asset_scan_op_id.take() {
            self.state.loading_tracker.finish(prev_op);
        }
        self.start_asset_scan();
        self.sidebar_tab = SidebarTab::Assets;
        self.asset_filter.category = Some(AudioAssetCategory::Recorded);
        self.asset_filter.query.clear();
        self.persist_ui_layout();
    }

    pub fn toggle_recording(&mut self) {
        if cfg!(target_family = "wasm") || self.trial_banner.target == RuntimeTarget::BrowserDemo {
            self.recording_status_notice =
                Some("ローカル WAV 録音はブラウザ試用モードでは利用できません".to_string());
            return;
        }
        let Some(bridge) = &mut self.bridge else {
            self.recording_status_notice = Some("audio bridge is unavailable".to_string());
            return;
        };
        if self.state.audio_status.recording_active {
            match bridge.stop_recording() {
                Ok(status) => {
                    self.handle_recording_stopped(status);
                }
                Err(err) => {
                    self.recording_status_notice = Some(err.to_string());
                }
            }
        } else {
            match bridge.start_recording() {
                Ok(status) => {
                    self.state.audio_status = status;
                    self.recording_status_notice = None;
                }
                Err(err) => {
                    self.recording_status_notice = Some(err.to_string());
                }
            }
        }
    }
}
