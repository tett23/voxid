//! Changes that wait for the end of an audio recovery or for room in the command queue: the last
//! refused OBS scene and the changed `config.toml` (root ADR 0287).

use std::collections::VecDeque;
use std::path::Path;
use std::time::Instant;

use crate::config::{ObsWebSocketConfig, VoxidConfig};
use crate::config_merge::{ChangedValues, with_profile_of};
use crate::engine::{
    AudioEngineRuntime, CommandRoom, EngineError, IpcRequest, IpcResponse, ObsInboundEvent,
};
use crate::io::PlatformAudioIoDriver;

use super::config_watch::{ConfigWatch, UnsavedEdits};
use super::dispatch::{LoadedScene, commit_scene};
use super::io_resync::{ResyncPart, resync_driver};
use super::stop_items::{StopValues, changed_stops, commanded_stops, stop_values, stops_of_scene};
use super::{DaemonLogger, reload_from_disk};

/// What the daemon loop has at hand to change the configuration.
pub(super) struct Host<'a> {
    pub(super) path: &'a Path,
    pub(super) runtime: &'a mut AudioEngineRuntime,
    pub(super) watch: &'a mut ConfigWatch,
    pub(super) edits: &'a mut UnsavedEdits,
    pub(super) recent_io_warnings: &'a mut VecDeque<String>,
    pub(super) logger: &'a mut DaemonLogger,
}

impl Host<'_> {
    fn file_waits(&self) -> bool {
        self.watch.reload_at().is_some()
    }
}

/// What a request may change, noted before it is handled.
pub(super) struct RequestNote {
    before: VoxidConfig,
    commanded: StopValues,
    is_command: bool,
}

/// The last scene that was refused.
struct WaitingScene {
    event: ObsInboundEvent,
    /// What was changed after the scene, which stays when the scene is applied.
    later: ChangedValues,
    /// The OFF and mutes among that, also those of commands, which change no configuration.
    later_stops: StopValues,
    /// A change of `config.toml` came before the scene and is not taken in yet.
    after_file: bool,
    /// The connection to OBS in the file then. After another one, the client is made anew and gets
    /// the scene again by itself.
    obs: ObsWebSocketConfig,
    refused_at: CommandRoom,
}

impl WaitingScene {
    /// Lays what came after the scene over `scene`, which was built from `running`.
    fn with_later_changes(
        &self,
        running: &VoxidConfig,
        scene: &VoxidConfig,
    ) -> Result<(VoxidConfig, Vec<String>), EngineError> {
        let laid = self
            .later
            .lay_over(scene)
            .map_err(|err| EngineError::InvalidConfig(err.to_string()))?;
        let mut config = laid.config;
        // A switch of the profile replaces everything that a profile holds, but turns nothing on
        // that was stopped after it.
        let profile = if self.later.has_key("active_config_profile") {
            Some(running)
        } else {
            (scene.active_config_profile != running.active_config_profile).then_some(scene)
        };
        if let Some(profile) = profile {
            config = with_profile_of(&config, profile);
        }
        for (item, is_stopped) in &self.later_stops {
            if *is_stopped || profile.is_none() {
                item.set(&mut config, *is_stopped);
            }
        }
        Ok((config.normalized(), laid.dropped_keys))
    }
}

/// Whether a change that was refused with `err` can be applied later as it is.
fn may_fit_later(err: &EngineError) -> bool {
    match err {
        EngineError::CommandQueueFull => true,
        EngineError::OnlyStopsApplied(reason) => may_fit_later(reason),
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct Waiting {
    scene: Option<WaitingScene>,
}

impl Waiting {
    /// Call before `request` is handled, and [`Self::after_request`] with the result after it.
    pub(super) fn before_request(
        &self,
        request: &IpcRequest,
        host: &mut Host<'_>,
    ) -> Option<RequestNote> {
        // Only the files taken in from now on count.
        let _ = host.edits.take_config_after_file();
        if request.is_read_only() || (self.scene.is_none() && !host.file_waits()) {
            return None;
        }
        Some(RequestNote {
            before: host.runtime.config().clone(),
            commanded: commanded_stops(request, host.runtime.config()),
            is_command: matches!(request, IpcRequest::SendCommand(_)),
        })
    }

    pub(super) fn after_request(
        &mut self,
        note: Option<RequestNote>,
        answer: &IpcResponse,
        host: &mut Host<'_>,
    ) {
        let after_file = host.edits.take_config_after_file();
        if after_file.is_some() {
            // The request took in the file that waited.
            host.watch.cancel_reload();
        }
        let Some(note) = note else {
            return;
        };
        let after = host.runtime.config();
        let mut values = match answer {
            IpcResponse::RevisionMismatch(_) => return,
            IpcResponse::Error { code, .. } if code == "only_stops_applied" => note.commanded,
            IpcResponse::Error { .. } => StopValues::new(),
            _ => note.commanded,
        };
        let is_accepted = !matches!(answer, IpcResponse::Error { .. });
        if note.is_command {
            values.retain(|_, is_stopped| *is_stopped || is_accepted);
        } else {
            // An output that is OFF is muted by a command, but not in the configuration.
            let now = stop_values(after);
            values.retain(|item, is_stopped| *is_stopped && now.get(item) == Some(&true));
        }
        let was_after_file = self.scene.as_ref().is_some_and(|scene| scene.after_file);
        // What a file brings that came before the scene is no change after it.
        let before_scene_changes = match &after_file {
            Some(config) if was_after_file => config,
            _ => &note.before,
        };
        if let Some(scene) = &mut self.scene {
            let mut stops = changed_stops(before_scene_changes, after);
            stops.extend(values.clone());
            scene.later_stops.extend(stops);
            if let Err(err) = scene.later.record(before_scene_changes, after) {
                host.logger
                    .warn("obs_ws", &format!("a change is not kept: {err}"));
            }
        }
        values.extend(changed_stops(&note.before, after));
        if host.file_waits() {
            host.edits.stopped.receive(&values, !note.is_command);
        } else {
            host.edits.stopped.receive_undone(&values);
        }
    }

    /// Applies the scene of `event`, or lets it wait. `file_waits` tells that a change of
    /// `config.toml` came before it and is not taken in yet.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn receive_scene(
        &mut self,
        path: &Path,
        runtime: &mut AudioEngineRuntime,
        io_driver: Option<&mut PlatformAudioIoDriver>,
        event: ObsInboundEvent,
        edits: &mut UnsavedEdits,
        file_waits: bool,
        logger: &mut DaemonLogger,
    ) {
        let Some(scene) = LoadedScene::load(path, runtime.config(), &event, logger) else {
            return;
        };
        let desired = match scene.apply(runtime.config()) {
            Ok(Some(desired)) => desired,
            Ok(None) => return,
            Err(err) => {
                scene.warn_not_built(&err, logger);
                return;
            }
        };
        let before = runtime.config().clone();
        let stops = stops_of_scene(&before, |audible| scene.apply(audible));
        let room = runtime.command_room();
        let crossfade_ms = before.obs_websocket.crossfade_ms;
        match commit_scene(runtime, desired, io_driver, crossfade_ms, edits) {
            Ok(()) => {
                self.scene = None;
                edits
                    .stopped
                    .receive_undone(&changed_stops(&before, runtime.config()));
                if file_waits {
                    edits.stopped.receive(&stops, false);
                }
            }
            Err(err) if may_fit_later(&err) && !room.is_whole => {
                let name = scene.name();
                logger.info("obs_ws", &format!("{name} waits for audio recovery"));
                // They are applied already.
                edits.stopped.receive(&stops, false);
                self.scene = Some(WaitingScene {
                    event,
                    later: ChangedValues::default(),
                    later_stops: StopValues::new(),
                    after_file: file_waits,
                    obs: edits.file().obs_websocket.clone(),
                    refused_at: room,
                });
            }
            Err(err) => scene.warn_not_applied(&err, logger),
        }
    }

    /// Whether the scene is the next to be applied, and not `config.toml`.
    fn is_scene_next(&mut self, host: &Host<'_>) -> bool {
        let obs = &host.edits.file().obs_websocket;
        self.scene = self.scene.take().filter(|scene| scene.obs == *obs);
        self.scene.as_mut().is_some_and(|scene| {
            // A file that comes from now on is a later one.
            scene.after_file &= host.file_waits();
            !scene.after_file
        })
    }

    /// Whether `config.toml` may be taken in now, before the scene.
    pub(super) fn lets_file_in(&self, is_recovering: bool) -> bool {
        !is_recovering && self.scene.as_ref().is_none_or(|scene| scene.after_file)
    }

    pub(super) const fn is_any(&self) -> bool {
        self.scene.is_some()
    }

    /// Brings the devices to the changes made while the driver was away or had a lost stream: first
    /// what turns off, then the scene that waits, then the rest. Returns whether it touched a
    /// device.
    pub(super) fn end_recovery(
        &mut self,
        driver: &mut PlatformAudioIoDriver,
        host: &mut Host<'_>,
    ) -> bool {
        let mut has_touched = false;
        if self.is_scene_next(host) {
            has_touched = resync_driver(driver, host.runtime, host.logger, ResyncPart::Off);
            // A stream that was lost meanwhile has to be closed first.
            if !driver.has_lost_stream() {
                self.apply_scene(host, Some(&mut *driver));
            }
        }
        has_touched | resync_driver(driver, host.runtime, host.logger, ResyncPart::All)
    }

    /// Applies what waits, in the order in which it arrived. Returns whether `config.toml` was
    /// taken in.
    pub(super) fn run(
        &mut self,
        host: &mut Host<'_>,
        mut io_driver: Option<&mut PlatformAudioIoDriver>,
        is_recovering: bool,
        now: Instant,
    ) -> bool {
        let mut has_file = false;
        if !is_recovering {
            if self.is_scene_next(host) {
                self.apply_scene(host, io_driver.as_deref_mut());
            }
            if self.lets_file_in(is_recovering) {
                has_file = Self::take_in_file(host, io_driver.as_deref_mut(), now);
                if self.is_scene_next(host) {
                    self.apply_scene(host, io_driver);
                }
            }
        }
        if self.scene.is_none() && !host.file_waits() {
            host.edits.stopped.clear();
        }
        has_file
    }

    fn take_in_file(
        host: &mut Host<'_>,
        io_driver: Option<&mut PlatformAudioIoDriver>,
        now: Instant,
    ) -> bool {
        if !host.file_waits() {
            return false;
        }
        let room = host.runtime.command_room();
        if !host.watch.is_due(now, room) {
            return false;
        }
        let result = reload_from_disk(
            host.path,
            host.runtime,
            io_driver,
            host.edits,
            now,
            host.recent_io_warnings,
            host.logger,
        );
        if let Err(err) = result {
            let reason = err.downcast_ref::<EngineError>();
            if reason.is_some_and(may_fit_later) && !room.is_whole {
                host.watch.wait_for_room(room);
                return false;
            }
            host.logger.warn("hot_reload", &format!("ignored: {err}"));
            host.watch.cancel_reload();
            host.edits.stopped.clear();
            return false;
        }
        host.watch.cancel_reload();
        true
    }

    fn apply_scene(&mut self, host: &mut Host<'_>, io_driver: Option<&mut PlatformAudioIoDriver>) {
        let room = host.runtime.command_room();
        let Some(mut waiting) = self
            .scene
            .take_if(|scene| room.is_worth_a_try_after(Some(scene.refused_at)))
        else {
            return;
        };
        let running = host.runtime.config().clone();
        let Some(scene) = LoadedScene::load(host.path, &running, &waiting.event, host.logger)
        else {
            return;
        };
        let built = scene.apply(&running).and_then(|desired| {
            desired
                .map(|desired| waiting.with_later_changes(&running, &desired))
                .transpose()
        });
        let (desired, dropped_keys) = match built {
            Ok(Some(built)) => built,
            Ok(None) => return,
            Err(err) => {
                scene.warn_not_built(&err, host.logger);
                return;
            }
        };
        let crossfade_ms = running.obs_websocket.crossfade_ms;
        match commit_scene(host.runtime, desired, io_driver, crossfade_ms, host.edits) {
            Ok(()) => {
                let name = scene.name();
                host.logger
                    .info("obs_ws", &format!("applied waiting {name}"));
                if !dropped_keys.is_empty() {
                    host.logger.warn(
                        "obs_ws",
                        &format!(
                            "changes after {name} that do not fit it were dropped: {}",
                            dropped_keys.join(", ")
                        ),
                    );
                }
            }
            Err(err) if may_fit_later(&err) && !room.is_whole => {
                waiting.refused_at = room;
                self.scene = Some(waiting);
            }
            Err(err) => scene.warn_not_applied(&err, host.logger),
        }
    }
}

#[cfg(test)]
mod tests;
