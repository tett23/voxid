//! Changes that wait for the end of an audio recovery or for room in the command queue: the last
//! refused OBS scene and the changed `config.toml` (root ADR 0287).

use std::collections::VecDeque;
use std::path::Path;
use std::time::Instant;

use crate::engine::{AudioEngineRuntime, IpcRequest, IpcResponse, ObsInboundEvent};
use crate::io::PlatformAudioIoDriver;

use super::config_watch::{ConfigWatch, UnsavedEdits};
use super::dispatch::{LoadedScene, commit_scene};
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

/// What a request may change, noted before it is handled.
pub(super) struct RequestNote;

#[derive(Default)]
pub(super) struct Waiting;

impl Waiting {
    /// Call before `request` is handled, and [`Self::after_request`] with the result after it.
    #[allow(clippy::unused_self)]
    pub(super) fn before_request(
        &self,
        _request: &IpcRequest,
        _host: &mut Host<'_>,
    ) -> Option<RequestNote> {
        None
    }

    #[allow(clippy::unused_self)]
    pub(super) fn after_request(
        &mut self,
        _note: Option<RequestNote>,
        _answer: &IpcResponse,
        _host: &mut Host<'_>,
    ) {
    }

    #[allow(clippy::too_many_arguments, clippy::unused_self)]
    pub(super) fn receive_scene(
        &mut self,
        path: &Path,
        runtime: &mut AudioEngineRuntime,
        io_driver: Option<&mut PlatformAudioIoDriver>,
        event: ObsInboundEvent,
        edits: &mut UnsavedEdits,
        _file_waits: bool,
        logger: &mut DaemonLogger,
    ) {
        let Some(scene) = LoadedScene::load(path, runtime.config(), &event, logger) else {
            return;
        };
        match scene.apply(runtime.config()) {
            Ok(Some(desired)) => {
                let crossfade_ms = runtime.config().obs_websocket.crossfade_ms;
                if let Err(err) = commit_scene(runtime, desired, io_driver, crossfade_ms, edits) {
                    scene.warn_not_applied(&err, logger);
                }
            }
            Ok(None) => {}
            Err(err) => scene.warn_not_built(&err, logger),
        }
    }

    /// Applies what waits, in the order in which it arrived. Returns whether `config.toml` was
    /// taken in.
    #[allow(clippy::unused_self)]
    pub(super) fn run(
        &mut self,
        host: &mut Host<'_>,
        io_driver: Option<&mut PlatformAudioIoDriver>,
        _is_recovering: bool,
        now: Instant,
    ) -> bool {
        if !host.watch.take_due(now) {
            return false;
        }
        match reload_from_disk(
            host.path,
            host.runtime,
            io_driver,
            host.edits,
            now,
            host.recent_io_warnings,
            host.logger,
        ) {
            Ok(()) => true,
            Err(err) => {
                host.logger.warn("hot_reload", &format!("ignored: {err}"));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests;
