//! `IpcRequest` dispatch and OBS WebSocket event handling for the headless
//! engine host (docs/adr/0005-audio-engine-runtime-and-control-plane.md).

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::config::InputSoloMode;
use crate::engine::{AudioEngineRuntime, EngineCommand, EngineError, IpcRequest, IpcResponse};
use crate::io::{AudioIoDriver, PlatformAudioIoDriver};
use crate::mixer::SoloMode;

use super::io_health::{
    build_io_diagnostics_snapshot, drain_io_driver_warnings,
    maybe_clear_recent_io_warnings_after_commit, merge_io_driver_stats,
};
use super::preview::{PreviewHost, monitor_audible};
use super::{DaemonLogger, reload_from_disk};

#[cfg(not(target_arch = "wasm32"))]
pub(super) struct DaemonTelemetryContext<'a> {
    pub(super) shm_name: Option<&'a str>,
    pub(super) history: &'a crate::engine::TelemetryHistoryBuffer,
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_ipc_request(
    config_path: &Path,
    runtime: &mut AudioEngineRuntime,
    mut io_driver: Option<&mut PlatformAudioIoDriver>,
    req: IpcRequest,
    stop_flag: &AtomicBool,
    telemetry: &DaemonTelemetryContext<'_>,
    logger: &mut DaemonLogger,
    recent_io_warnings: &mut VecDeque<String>,
    preview: &mut PreviewHost,
) -> IpcResponse {
    if let Some(resp) = runtime.handle_bgm_se_ipc_request(&req) {
        return resp;
    }
    match req {
        IpcRequest::Hello { protocol_version } => crate::engine::negotiate_hello_response(
            protocol_version,
            telemetry.shm_name.map(str::to_string),
            runtime.config_revision(),
        ),
        IpcRequest::PollTelemetry {
            epoch,
            since_seq,
            max_buckets,
        } => {
            let (cur_epoch, latest_seq, buckets) =
                telemetry.history.poll(epoch, since_seq, max_buckets);
            IpcResponse::TelemetryBatch {
                epoch: cur_epoch,
                latest_seq,
                buckets,
            }
        }
        IpcRequest::Status => IpcResponse::Status(merge_io_driver_stats(
            runtime.status(),
            io_driver.as_ref().map(|d| (d.stats(), d.is_running())),
        )),
        IpcRequest::DevicesList { .. } => IpcResponse::Config(runtime.config().clone()),
        IpcRequest::DevicesGain { id, db } => {
            if !db.is_finite() {
                return IpcResponse::Error {
                    code: "invalid_gain".to_string(),
                    message: format!("gain must be finite, got {db}"),
                };
            }
            if let Some(input_id) = runtime.input_id(&id) {
                if let Err(err) = runtime.send_command(EngineCommand::SetInputGainDb {
                    id: input_id,
                    gain_db: db,
                }) {
                    return engine_err_response(err);
                }
            } else if let Some(bus_id) = runtime.bus_id(&id)
                && let Err(err) = runtime.send_command(EngineCommand::SetBusGainDb {
                    id: bus_id,
                    gain_db: db,
                })
            {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesPan { id, pan } => {
            if !pan.is_finite() || !(-1.0..=1.0).contains(&pan) {
                return IpcResponse::Error {
                    code: "invalid_pan".to_string(),
                    message: format!("pan must be finite and within -1.0..=1.0, got {pan}"),
                };
            }
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "input_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetInputPan {
                id: input_id,
                pan: pan * 100.0,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesMute { id, kind, muted } => {
            let cmd = match kind.as_deref() {
                Some("input") => {
                    runtime
                        .input_id(&id)
                        .map(|input_id| EngineCommand::SetInputMute {
                            id: input_id,
                            muted,
                        })
                }
                Some("output") => runtime
                    .bus_id(&id)
                    .map(|bus_id| EngineCommand::SetBusMute { id: bus_id, muted }),
                _ => runtime
                    .input_id(&id)
                    .map(|input_id| EngineCommand::SetInputMute {
                        id: input_id,
                        muted,
                    })
                    .or_else(|| {
                        runtime
                            .bus_id(&id)
                            .map(|bus_id| EngineCommand::SetBusMute { id: bus_id, muted })
                    }),
            };
            let Some(cmd) = cmd else {
                return IpcResponse::Error {
                    code: "device_not_found".to_string(),
                    message: format!("no device with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(cmd) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesSolo { id, solo } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "input_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            let mode = match solo {
                InputSoloMode::Off => SoloMode::Off,
                InputSoloMode::Pfl => SoloMode::Pfl,
                InputSoloMode::Afl => SoloMode::Afl,
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetInputSolo {
                id: input_id,
                solo: mode,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesPhase { id, phase_invert } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "input_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetInputPhaseInvert {
                id: input_id,
                phase_invert,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesDelay { id, ms } => {
            if !ms.is_finite() || !(0.0..=500.0).contains(&ms) {
                return IpcResponse::Error {
                    code: "invalid_delay_ms".to_string(),
                    message: format!("delay_ms must be finite and within 0.0..=500.0, got {ms}"),
                };
            }
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "input_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetInputDelayMs {
                id: input_id,
                delay_ms: ms,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesBypass { id, bypass } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "input_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetInputBypass {
                id: input_id,
                bypass,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::GroupGain { id, db } => {
            if !db.is_finite() {
                return IpcResponse::Error {
                    code: "invalid_gain".to_string(),
                    message: format!("gain must be finite, got {db}"),
                };
            }
            let Some(group_id) = runtime.group_id(&id) else {
                return IpcResponse::Error {
                    code: "group_not_found".to_string(),
                    message: format!("no group with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetGroupGainDb {
                id: group_id,
                gain_db: db,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::GroupEnabled { id, enabled } => {
            let Some(group_id) = runtime.group_id(&id) else {
                return IpcResponse::Error {
                    code: "group_not_found".to_string(),
                    message: format!("no group with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetGroupEnabled {
                id: group_id,
                enabled,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::GroupSolo { id, solo } => {
            let Some(group_id) = runtime.group_id(&id) else {
                return IpcResponse::Error {
                    code: "group_not_found".to_string(),
                    message: format!("no group with id `{id}`"),
                };
            };
            if let Err(err) =
                runtime.send_command(EngineCommand::SetGroupSolo { id: group_id, solo })
            {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::SendSet {
            input_id,
            output_id,
            level_db,
            ..
        } => {
            if !level_db.is_finite() {
                return IpcResponse::Error {
                    code: "invalid_gain".to_string(),
                    message: format!("send level must be finite, got {level_db}"),
                };
            }
            if runtime.input_id(&input_id).is_none() || runtime.bus_id(&output_id).is_none() {
                return IpcResponse::Error {
                    code: "send_target_not_found".to_string(),
                    message: format!("unknown send endpoint `{input_id}` -> `{output_id}`"),
                };
            }
            match reload_from_disk(
                config_path,
                runtime,
                io_driver.as_deref_mut(),
                recent_io_warnings,
                logger,
            ) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => IpcResponse::Error {
                    code: "reload_failed".to_string(),
                    message: err.to_string(),
                },
            }
        }
        IpcRequest::BusGain { id, db } => {
            if !db.is_finite() {
                return IpcResponse::Error {
                    code: "invalid_gain".to_string(),
                    message: format!("gain must be finite, got {db}"),
                };
            }
            let Some(bus_id) = runtime.bus_id(&id) else {
                return IpcResponse::Error {
                    code: "bus_not_found".to_string(),
                    message: format!("no output bus with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetBusGainDb {
                id: bus_id,
                gain_db: db,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::BusMute { id, muted } => {
            let Some(bus_id) = runtime.bus_id(&id) else {
                return IpcResponse::Error {
                    code: "bus_not_found".to_string(),
                    message: format!("no output bus with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetBusMute { id: bus_id, muted })
            {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::SnapshotApply { .. }
        | IpcRequest::ProfileUse { .. }
        | IpcRequest::ReloadConfig => {
            match reload_from_disk(
                config_path,
                runtime,
                io_driver.as_deref_mut(),
                recent_io_warnings,
                logger,
            ) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => IpcResponse::Error {
                    code: "reload_failed".to_string(),
                    message: err.to_string(),
                },
            }
        }
        IpcRequest::CommitConfig { config } => {
            match crate::engine::commit_config_on_runtime(
                runtime,
                *config,
                io_driver.as_deref_mut(),
            ) {
                Ok(_plan) => {
                    logger.sync_from_config(runtime.config());
                    maybe_clear_recent_io_warnings_after_commit(
                        runtime,
                        io_driver,
                        recent_io_warnings,
                        logger,
                    );
                    IpcResponse::Config(runtime.config().clone())
                }
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::LiveCommit(payload) => {
            match crate::engine::apply_live_commit_on_runtime(
                runtime,
                &payload,
                io_driver.as_deref_mut(),
            ) {
                Ok(Ok(ack)) => {
                    logger.sync_from_config(runtime.config());
                    for warning in runtime.take_backend_warnings() {
                        logger.warn("backend", &warning);
                        crate::diagnostics::push_recent_io_warning(recent_io_warnings, warning);
                    }
                    IpcResponse::Ack(ack)
                }
                Ok(Err(mismatch)) => IpcResponse::RevisionMismatch(mismatch),
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::MonitorSet { device } => {
            if let Err(err) = runtime.send_command(EngineCommand::SetMonitorDevice(device)) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::BusMonitor { id, enabled } => {
            let Some(bus_id) = runtime.bus_id(&id) else {
                return IpcResponse::Error {
                    code: "bus_not_found".to_string(),
                    message: format!("no output bus with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetBusMonitor {
                id: bus_id,
                monitor: enabled,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, recent_io_warnings, logger);
            IpcResponse::Ok
        }
        IpcRequest::Shutdown => {
            stop_flag.store(true, Ordering::SeqCst);
            IpcResponse::Ok
        }
        IpcRequest::GetConfig => IpcResponse::Config(runtime.config().clone()),
        IpcRequest::CatalogList => {
            let mut cat = crate::catalog::NativeAudioSourceCatalog::new();
            match crate::catalog::AudioSourceCatalog::snapshot(&mut cat) {
                Ok(snap) => IpcResponse::Catalog(snap),
                Err(err) => IpcResponse::Error {
                    code: "catalog_error".to_string(),
                    message: err.to_string(),
                },
            }
        }
        IpcRequest::InputTrigger { id } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "device_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            match runtime.send_command(EngineCommand::TriggerOneShot { id: input_id }) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::InputStop { id } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "device_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            match runtime.send_command(EngineCommand::StopFileSource { id: input_id }) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::InputLoopPlay { id, playing } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "device_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            match runtime.send_command(EngineCommand::SetLoopPlaying {
                id: input_id,
                playing,
            }) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::SendCommand(cmd) => match runtime.send_command(cmd) {
            Ok(()) => IpcResponse::Ok,
            Err(err) => engine_err_response(err),
        },
        IpcRequest::ProfilerStatus => IpcResponse::ProfilerReport(runtime.profiler_report(15)),
        IpcRequest::ProfilerControl { enabled, reset } => {
            runtime.set_profiler_enabled(enabled);
            if reset {
                runtime.reset_profiler();
            }
            IpcResponse::Ok
        }
        IpcRequest::ProfilerReport { top_n } => {
            IpcResponse::ProfilerReport(runtime.profiler_report(top_n))
        }
        IpcRequest::ProfilerTrace => IpcResponse::ProfilerTraceJson(runtime.profiler_trace_json()),
        IpcRequest::SetHowlingProtectionMode { mode } => {
            match runtime.send_command(EngineCommand::SetHowlingProtectionMode(mode)) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::ResetHowlingGuard => {
            match runtime.send_command(EngineCommand::ResetHowlingGuard) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::StartRecording { target } => {
            match runtime.start_recording(config_path, target) {
                Ok(_path) => IpcResponse::Status(runtime.status()),
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::StopRecording => match runtime.stop_recording() {
            Ok(_summary) => IpcResponse::Status(runtime.status()),
            Err(err) => engine_err_response(err),
        },
        IpcRequest::SetRecordingOutputDir { output_dir } => {
            match runtime.set_recording_output_dir(output_dir) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::IoDiagnostics => {
            drain_io_driver_warnings(io_driver.as_deref_mut(), recent_io_warnings, logger);
            IpcResponse::IoDiagnostics(build_io_diagnostics_snapshot(
                runtime,
                io_driver.as_deref(),
                recent_io_warnings,
            ))
        }
        IpcRequest::PreviewPlay { path } => preview.play(
            &path,
            monitor_audible(runtime, io_driver.as_deref()),
            Instant::now(),
        ),
        IpcRequest::PreviewStop { preview_id } => {
            preview.stop(preview_id, monitor_audible(runtime, io_driver.as_deref()))
        }
        IpcRequest::PreviewStatus { preview_id } => preview.status(
            preview_id,
            runtime,
            monitor_audible(runtime, io_driver.as_deref()),
            Instant::now(),
        ),
        IpcRequest::BgmPlay { .. }
        | IpcRequest::BgmStop { .. }
        | IpcRequest::BgmSwitch { .. }
        | IpcRequest::BgmSetFade { .. }
        | IpcRequest::SeEnqueue { .. }
        | IpcRequest::SeClearQueue { .. }
        | IpcRequest::SeQueueStatus { .. } => unreachable!("handled above"),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn engine_err_response(err: EngineError) -> IpcResponse {
    IpcResponse::Error {
        code: "engine_error".to_string(),
        message: err.to_string(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn handle_daemon_obs_event(
    path: &Path,
    runtime: &mut AudioEngineRuntime,
    io_driver: Option<&mut PlatformAudioIoDriver>,
    event: crate::engine::ObsInboundEvent,
    logger: &mut DaemonLogger,
) {
    match event {
        crate::engine::ObsInboundEvent::StateChanged(st) => {
            logger.info("obs_ws", &format!("state -> {}", st.label()));
        }
        crate::engine::ObsInboundEvent::Warning { message } => {
            logger.warn("obs_ws", &message);
        }
        crate::engine::ObsInboundEvent::Disconnected { reason } => {
            if runtime.config().obs_websocket.on_disconnect
                == crate::config::ObsDisconnectPolicy::FallbackSnapshot
                && let Some(ref fb_id) = runtime.config().obs_websocket.fallback_snapshot
            {
                let fb_snap = match crate::fs::load_snapshot(path, fb_id) {
                    Ok(s) => s,
                    Err(err) => {
                        logger.warn(
                            "obs_ws",
                            &format!("failed to load OBS fallback snapshot: {err}"),
                        );
                        return;
                    }
                };
                match crate::engine::apply_obs_disconnect_policy(runtime.config(), Some(&fb_snap)) {
                    Ok(Some(desired)) => {
                        let crossfade_ms = runtime.config().obs_websocket.crossfade_ms;
                        if let Err(err) = crate::engine::commit_config_on_runtime_with_crossfade(
                            runtime,
                            desired,
                            io_driver,
                            Some(crossfade_ms),
                        ) {
                            logger.warn(
                                "obs_ws",
                                &format!("OBS disconnect fallback ({reason}) failed: {err}"),
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        logger.warn(
                            "obs_ws",
                            &format!("OBS disconnect policy ({reason}) failed: {err}"),
                        );
                    }
                }
            }
        }
        crate::engine::ObsInboundEvent::ProgramSceneChanged { scene_name } => {
            let Some(binding) =
                crate::engine::find_obs_scene_binding(&runtime.config().obs_websocket, &scene_name)
                    .cloned()
            else {
                logger.warn(
                    "obs_ws",
                    &format!("unbound OBS scene `{scene_name}`; keeping current preset"),
                );
                return;
            };
            let config_profile = match binding.config_profile_id {
                Some(ref cp_id) => match crate::fs::load_config_profile(path, cp_id) {
                    Ok(cp) => Some(cp),
                    Err(err) => {
                        logger.warn(
                            "obs_ws",
                            &format!("failed to load OBS bound config profile `{cp_id}`: {err}"),
                        );
                        return;
                    }
                },
                None => None,
            };
            let snapshot = match binding.snapshot_id {
                Some(ref snap_id) => match crate::fs::load_snapshot(path, snap_id) {
                    Ok(s) => Some(s),
                    Err(err) => {
                        logger.warn(
                            "obs_ws",
                            &format!("failed to load OBS bound snapshot `{snap_id}`: {err}"),
                        );
                        return;
                    }
                },
                None => None,
            };
            let profile = match binding.profile_id {
                Some(ref prof_id) => match crate::fs::load_profile(path, prof_id) {
                    Ok(p) => Some(p),
                    Err(err) => {
                        logger.warn(
                            "obs_ws",
                            &format!("failed to load OBS bound profile `{prof_id}`: {err}"),
                        );
                        return;
                    }
                },
                None => None,
            };
            match crate::engine::apply_obs_scene_binding_with_config_profile(
                runtime.config(),
                &scene_name,
                config_profile.as_ref(),
                snapshot.as_ref(),
                profile.as_ref(),
            ) {
                Ok(Some(desired)) => {
                    let crossfade_ms = runtime.config().obs_websocket.crossfade_ms;
                    if let Err(err) = crate::engine::commit_config_on_runtime_with_crossfade(
                        runtime,
                        desired,
                        io_driver,
                        Some(crossfade_ms),
                    ) {
                        logger.warn(
                            "obs_ws",
                            &format!("failed to apply OBS scene `{scene_name}`: {err}"),
                        );
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    logger.warn(
                        "obs_ws",
                        &format!("failed to build OBS scene `{scene_name}` config: {err}"),
                    );
                }
            }
        }
    }
}
