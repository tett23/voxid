//! Changes that wait for the end of an audio recovery or for room in the command queue: the last
//! refused OBS scene and the changed `config.toml` (root ADR 0287).

use std::collections::{BTreeSet, VecDeque};
use std::path::Path;
use std::time::Instant;

use crate::config::{ObsWebSocketConfig, VoxidConfig};
use crate::config_merge::{ChangedValues, with_profile_of};
use crate::engine::{
    AudioEngineRuntime, CommandRoom, EngineError, IpcRequest, IpcResponse, ObsInboundEvent,
    with_stops_of,
};
use crate::io::{AudioIoDriver, IoStallMonitor, PlatformAudioIoDriver};

use super::config_watch::{ConfigWatch, UnsavedEdits};
use super::dispatch::{LoadedScene, commit_scene, has_send_ends, names_a_value, requested_change};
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

    /// Call after `scene` was applied.
    fn note_snapshot_of(&mut self, scene: &LoadedScene) {
        if let Some(stamp) = scene.snapshot_stamp() {
            self.watch
                .snapshot_selected(self.path, self.runtime.config(), stamp);
        }
    }
}

/// What a request may change, noted before it is handled.
pub(super) struct RequestNote {
    before: VoxidConfig,
    commanded: StopValues,
    is_command: bool,
    /// The request, if it names a value. That may come in with the file, whose values do not count
    /// as changes after the scene.
    requested: Option<IpcRequest>,
}

/// The last scene that was refused.
struct WaitingScene {
    event: ObsInboundEvent,
    /// What was changed after the scene, which stays when the scene is applied.
    later: ChangedValues,
    /// The input and the output of the sends that were set after the scene, which may not have
    /// them (root ADR 0301).
    later_sends: BTreeSet<(String, String)>,
    /// The OFF and mutes among that, also those of commands, which change no configuration.
    later_stops: StopValues,
    /// A change of `config.toml` came before the scene and is not taken in yet.
    after_file: bool,
    /// The connection to OBS in the file then. After another one, the client is made anew and gets
    /// the scene again by itself.
    obs: ObsWebSocketConfig,
    /// `None` before the first try.
    refused_at: Option<CommandRoom>,
}

impl WaitingScene {
    /// Lays what came after the scene over `scene`, which was built from `running`.
    fn with_later_changes(
        &self,
        running: &VoxidConfig,
        scene: &VoxidConfig,
    ) -> Result<(VoxidConfig, Vec<String>), EngineError> {
        let mut with_sends = scene.clone();
        for (input_id, output_id) in &self.later_sends {
            let send_in = |cfg: &VoxidConfig| {
                let mut sends = cfg.sends.iter();
                sends
                    .find(|send| send.input_id == *input_id && send.output_id == *output_id)
                    .cloned()
            };
            if has_send_ends(scene, input_id, output_id) && send_in(scene).is_none() {
                with_sends.sends.extend(send_in(running));
            }
        }
        let laid = self
            .later
            .lay_over(&with_sends)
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
        EngineError::CommandQueueFull
        | EngineError::IoRecovering
        | EngineError::IoRecoveryStalled => true,
        EngineError::OnlyStopsApplied(reason) => may_fit_later(reason),
        _ => false,
    }
}

/// Whether a change that was refused with `err` fits in once the recovery ends, whatever room the
/// queue has now.
fn waits_for_recovery(err: &EngineError) -> bool {
    match err {
        EngineError::IoRecovering | EngineError::IoRecoveryStalled => true,
        EngineError::OnlyStopsApplied(reason) => waits_for_recovery(reason),
        _ => false,
    }
}

/// The callbacks of `driver` paused while its devices were opened or closed. A restart of coreaudiod
/// meanwhile still counts.
fn excuse_pause(monitor: &mut IoStallMonitor, driver: &PlatformAudioIoDriver) {
    let callbacks = driver.stats().callbacks_processed;
    monitor.reset(monitor.last_generation, callbacks, Instant::now());
}

#[derive(Default)]
pub(super) struct Waiting {
    scene: Option<WaitingScene>,
}

impl Waiting {
    /// Call before `request` is handled, and [`Self::after_request`] with the result after it.
    pub(super) fn before_request(
        &mut self,
        request: &IpcRequest,
        host: &mut Host<'_>,
    ) -> Option<RequestNote> {
        // Only the files taken in from now on count.
        let _ = host.edits.take_config_after_file();
        self.note_file_taken_in(host);
        if request.is_read_only() || (self.scene.is_none() && !host.file_waits()) {
            return None;
        }
        Some(RequestNote {
            before: host.runtime.config().clone(),
            commanded: commanded_stops(request, host.runtime.config()),
            is_command: matches!(request, IpcRequest::SendCommand(_)),
            requested: names_a_value(request).then(|| request.clone()),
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
        let was_after_file = self.scene.as_ref().is_some_and(|scene| scene.after_file);
        self.note_file_taken_in(host);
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
        let requested = note
            .requested
            .filter(|_| is_accepted)
            .and_then(|request| Some((requested_change(&request, after)?, request)));
        if let Some((change, _)) = &requested {
            values.extend(changed_stops(&change.before, &change.after));
        }
        // What a file brings that came before the scene is no change after it.
        let before_scene_changes = match &after_file {
            Some(config) if was_after_file => config,
            _ => &note.before,
        };
        if let Some(scene) = &mut self.scene {
            let mut stops = changed_stops(before_scene_changes, after);
            stops.extend(values.clone());
            scene.later_stops.extend(stops);
            if let Some((
                _,
                IpcRequest::SendSet {
                    input_id,
                    output_id,
                    ..
                },
            )) = &requested
            {
                let ends = (input_id.clone(), output_id.clone());
                scene.later_sends.insert(ends);
            }
            let recorded = scene
                .later
                .record(before_scene_changes, after)
                .and_then(|()| {
                    requested.map_or(Ok(()), |(change, _)| {
                        scene.later.record(&change.before, &change.after)
                    })
                });
            if let Err(err) = recorded {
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

    /// Applies the scene of `event`, or lets it wait. While a changed `config.toml` waits, which
    /// came first, only the OFF and mutes of the scene are applied.
    pub(super) fn receive_scene(
        &mut self,
        host: &mut Host<'_>,
        io_driver: Option<&mut PlatformAudioIoDriver>,
        event: ObsInboundEvent,
    ) {
        let before = host.runtime.config().clone();
        let Some(scene) = LoadedScene::load(host.path, &before, &event, host.logger) else {
            return;
        };
        let after_file = host.file_waits();
        let built = scene.apply(&before).and_then(|desired| {
            desired
                .map(|desired| {
                    if after_file {
                        with_stops_of(&before, &desired)
                    } else {
                        Ok(desired)
                    }
                })
                .transpose()
        });
        let desired = match built {
            Ok(Some(desired)) => desired,
            Ok(None) => return,
            Err(err) => {
                scene.warn_not_built(&err, host.logger);
                return;
            }
        };
        let stops = stops_of_scene(&before, |audible| scene.apply(audible));
        let room = host.runtime.command_room();
        let crossfade_ms = before.obs_websocket.crossfade_ms;
        let committed = commit_scene(host.runtime, desired, io_driver, crossfade_ms, host.edits);
        // The end of a stalled recovery is worth a try, whatever room there was before it.
        let is_stalled = host.runtime.is_io_stalled();
        let refused_at = match committed {
            Ok(()) if after_file => None,
            Ok(()) => {
                self.scene = None;
                let undone = changed_stops(&before, host.runtime.config());
                host.edits.stopped.receive_undone(&undone);
                host.note_snapshot_of(&scene);
                return;
            }
            Err(err) if waits_for_recovery(&err) || (may_fit_later(&err) && is_stalled) => None,
            Err(err) if may_fit_later(&err) && (after_file || !room.is_whole) => Some(room),
            Err(err) => {
                scene.warn_not_applied(&err, host.logger);
                return;
            }
        };
        let reason = if after_file {
            "config.toml"
        } else {
            "audio recovery"
        };
        let line = format!("{} waits for {reason}", scene.name());
        host.logger.info("obs_ws", &line);
        // They are applied already.
        host.edits.stopped.receive(&stops, false);
        self.scene = Some(WaitingScene {
            event,
            later: ChangedValues::default(),
            later_sends: BTreeSet::new(),
            later_stops: StopValues::new(),
            after_file,
            obs: host.edits.file().obs_websocket.clone(),
            refused_at,
        });
    }

    /// Notes when the file that came before the scene does not wait any more. A file that comes from
    /// now on is a later one.
    fn note_file_taken_in(&mut self, host: &Host<'_>) {
        if let Some(scene) = &mut self.scene {
            scene.after_file &= host.file_waits();
        }
    }

    /// Whether the scene is the next to be applied, and not `config.toml`.
    fn is_scene_next(&mut self, host: &Host<'_>) -> bool {
        let obs = &host.edits.file().obs_websocket;
        self.scene = self.scene.take().filter(|scene| scene.obs == *obs);
        self.note_file_taken_in(host);
        self.scene.as_ref().is_some_and(|scene| !scene.after_file)
    }

    /// When the loop has to run for a changed `config.toml`. One that has to wait does not wake it.
    pub(super) fn file_wakes_at(
        &self,
        watch: &ConfigWatch,
        is_recovering: bool,
    ) -> Option<Instant> {
        watch
            .wakes_at()
            .filter(|_| self.lets_file_in(is_recovering))
    }

    /// Whether `config.toml` may be taken in now, before the scene.
    pub(super) fn lets_file_in(&self, is_recovering: bool) -> bool {
        !is_recovering && self.scene.as_ref().is_none_or(|scene| scene.after_file)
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

    /// Same as [`Self::end_recovery`], in a turn in which `monitor` has looked at `driver`.
    pub(super) fn end_closing(
        &mut self,
        driver: &mut PlatformAudioIoDriver,
        host: &mut Host<'_>,
        monitor: &mut IoStallMonitor,
    ) {
        if self.end_recovery(driver, host) {
            excuse_pause(monitor, driver);
        }
    }

    /// Runs what waits before the requests of a turn, and brings the devices to it. Returns whether
    /// `config.toml` was taken in.
    pub(super) fn run_before_requests(
        &mut self,
        host: &mut Host<'_>,
        mut io_driver: Option<&mut PlatformAudioIoDriver>,
        is_recovering: bool,
        monitor: &mut IoStallMonitor,
        now: Instant,
    ) -> bool {
        if self.scene.is_none() && !host.file_waits() {
            return false;
        }
        let revision = host.runtime.config_revision();
        let has_file = self.run(host, io_driver.as_deref_mut(), is_recovering, now);
        // What did not switch at the end of the recovery may do so after another change.
        if host.runtime.config_revision() != revision
            && let Some(driver) = io_driver
            && resync_driver(driver, host.runtime, host.logger, ResyncPart::All)
        {
            excuse_pause(monitor, driver);
        }
        has_file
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
        self.note_file_taken_in(host);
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
            if reason.is_some_and(waits_for_recovery) {
                // A stream was lost just now. The end of the recovery brings the next try.
                return false;
            }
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
            .take_if(|scene| room.is_worth_a_try_after(scene.refused_at))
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
                host.note_snapshot_of(&scene);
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
            Err(err) if waits_for_recovery(&err) => {
                waiting.refused_at = None;
                self.scene = Some(waiting);
            }
            Err(err) if may_fit_later(&err) && !room.is_whole => {
                waiting.refused_at = Some(room);
                self.scene = Some(waiting);
            }
            Err(err) => scene.warn_not_applied(&err, host.logger),
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
