//! `IpcRequest` dispatch and OBS WebSocket event handling for the headless
//! engine host (docs/adr/0005-audio-engine-runtime-and-control-plane.md).

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::config::{
    ChannelGroup, ConfigProfile, InputDevice, InputSoloMode, MixerSend, MixerSnapshot,
    ObsDisconnectPolicy, OutputDevice, SendTap, VoiceProfileConfig, VoxidConfig,
};
use crate::engine::{
    AudioEngineRuntime, EngineCommand, EngineError, IoState, IpcRequest, IpcResponse,
    ObsInboundEvent,
};
use crate::io::{AudioIoDriver, PlatformAudioIoDriver};

use super::config_watch::{SnapshotStamp, UnsavedEdits};
use super::io_health::{
    build_io_diagnostics_snapshot, drain_io_driver_warnings,
    maybe_clear_recent_io_warnings_after_commit, merge_io_driver_stats,
};
use super::io_supervisor::IoReport;
use super::preview::{PreviewHost, monitor_audible};
use super::stop_items::changed_stops;
use super::waiting::{Host, Waiting};
use super::{DaemonLogger, file_applied, read_merged_file, reload_from_disk};

#[cfg(not(target_arch = "wasm32"))]
pub(super) struct DaemonTelemetryContext<'a> {
    pub(super) shm_name: Option<&'a str>,
    pub(super) stream_shm: Option<(&'a str, u64)>,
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
    edits: &mut UnsavedEdits,
    now: Instant,
    logger: &mut DaemonLogger,
    recent_io_warnings: &mut VecDeque<String>,
    io: IoReport<'_>,
    preview: &mut PreviewHost,
) -> IpcResponse {
    if starts_sound(&req)
        && let Some(refusal) = refuse_without_audio(io.state)
    {
        return refusal;
    }
    if let Some(resp) = runtime.handle_bgm_se_ipc_request(&req) {
        return resp;
    }
    if let Some(refusal) =
        refuse_invalid_value(&req).or_else(|| refuse_unknown_send(&req, runtime.config()))
    {
        return refusal;
    }
    if let Some(value) = requested_value(&req) {
        return apply_requested_value(
            config_path,
            runtime,
            io_driver,
            value,
            edits,
            now,
            logger,
            recent_io_warnings,
        );
    }
    let status = |runtime: &AudioEngineRuntime, io_driver: Option<&PlatformAudioIoDriver>| {
        let driver = io_driver.map(|driver| (driver.stats(), driver.is_running()));
        IpcResponse::Status(merge_io_driver_stats(runtime.status(), driver, io.state))
    };
    match req {
        IpcRequest::Hello { protocol_version } => crate::engine::negotiate_stream_hello_response(
            protocol_version,
            telemetry.shm_name.map(str::to_string),
            runtime.config_revision(),
            telemetry.stream_shm,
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
        IpcRequest::Status => status(runtime, io_driver.as_deref()),
        IpcRequest::DevicesList { .. } => IpcResponse::Config(runtime.config().clone()),
        IpcRequest::SnapshotApply { .. }
        | IpcRequest::ProfileUse { .. }
        | IpcRequest::ReloadConfig => reload_for_client(
            config_path,
            runtime,
            io_driver,
            edits,
            now,
            logger,
            recent_io_warnings,
        ),
        IpcRequest::CommitConfig { config } => {
            match crate::engine::commit_config_on_runtime(
                runtime,
                *config,
                io_driver.as_deref_mut().map(|io| io as _),
            ) {
                Ok(_plan) => {
                    edits.note_client_edit(now);
                    logger.sync_from_config(runtime.config());
                    maybe_clear_recent_io_warnings_after_commit(
                        runtime,
                        io_driver,
                        recent_io_warnings,
                        logger,
                    );
                    IpcResponse::Config(runtime.config().clone())
                }
                Err(err) => refuse_client_edit(err, runtime, edits, now, logger),
            }
        }
        IpcRequest::LiveCommit(payload) => {
            match crate::engine::apply_live_commit_on_runtime(
                runtime,
                &payload,
                io_driver.as_deref_mut().map(|io| io as _),
            ) {
                Ok(Ok(ack)) => {
                    edits.note_client_edit(now);
                    logger.sync_from_config(runtime.config());
                    for warning in runtime.take_backend_warnings() {
                        logger.warn("backend", &warning);
                        crate::diagnostics::push_recent_io_warning(recent_io_warnings, warning);
                    }
                    IpcResponse::Ack(ack)
                }
                Ok(Err(mismatch)) => IpcResponse::RevisionMismatch(mismatch),
                Err(err) => refuse_client_edit(err, runtime, edits, now, logger),
            }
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
        IpcRequest::SendCommand(cmd) => match runtime.send_client_command(cmd) {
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
                Ok(_path) => status(runtime, io_driver.as_deref()),
                Err(err) => engine_err_response(err),
            }
        }
        // The loss of the audio has closed it.
        IpcRequest::StopRecording
            if (runtime.is_recording_closed_by_loss()
                || matches!(io.state, IoState::Rebuilding | IoState::GaveUp))
                && !runtime.has_recording_file()
                && runtime.recording_error().is_none() =>
        {
            status(runtime, io_driver.as_deref())
        }
        IpcRequest::StopRecording => match runtime.stop_recording() {
            Ok(_summary) => status(runtime, io_driver.as_deref()),
            Err(err) => {
                logger.warn("recording", &err.to_string());
                engine_err_response(err)
            }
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
                io,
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
        IpcRequest::Player(_) => error_response(
            "not_the_player",
            "This request is for the player, not for the daemon.".to_string(),
        ),
        IpcRequest::DevicesGain { .. }
        | IpcRequest::DevicesPan { .. }
        | IpcRequest::DevicesMute { .. }
        | IpcRequest::DevicesEnabled { .. }
        | IpcRequest::DevicesSolo { .. }
        | IpcRequest::DevicesPhase { .. }
        | IpcRequest::DevicesDelay { .. }
        | IpcRequest::DevicesBypass { .. }
        | IpcRequest::GroupGain { .. }
        | IpcRequest::GroupEnabled { .. }
        | IpcRequest::GroupSolo { .. }
        | IpcRequest::SendSet { .. }
        | IpcRequest::BusGain { .. }
        | IpcRequest::BusMute { .. }
        | IpcRequest::BusMonitor { .. }
        | IpcRequest::MonitorSet { .. }
        | IpcRequest::BgmPlay { .. }
        | IpcRequest::BgmStop { .. }
        | IpcRequest::BgmSwitch { .. }
        | IpcRequest::BgmSetFade { .. }
        | IpcRequest::FoleyPlay { .. }
        | IpcRequest::SeEnqueue { .. }
        | IpcRequest::SeClearQueue { .. }
        | IpcRequest::SeQueueStatus { .. }
        | IpcRequest::PlaybackStatus => unreachable!("handled above"),
    }
}

/// The one configuration value that a mixer request sets.
#[cfg(not(target_arch = "wasm32"))]
struct RequestedValue<'a> {
    /// Writes the value, or returns `false` when the configuration has no such device.
    set: Box<dyn Fn(&mut VoxidConfig) -> bool + 'a>,
    /// The answer when the device does not exist.
    not_found: IpcResponse,
}

/// Returns the refusal of a value out of range.
#[cfg(not(target_arch = "wasm32"))]
fn refuse_invalid_value(req: &IpcRequest) -> Option<IpcResponse> {
    match req {
        IpcRequest::DevicesGain { db, .. }
        | IpcRequest::GroupGain { db, .. }
        | IpcRequest::BusGain { db, .. }
            if !db.is_finite() =>
        {
            Some(error_response(
                "invalid_gain",
                format!("gain must be finite, got {db}"),
            ))
        }
        IpcRequest::SendSet { level_db, .. } if !level_db.is_finite() => Some(error_response(
            "invalid_gain",
            format!("send level must be finite, got {level_db}"),
        )),
        IpcRequest::DevicesPan { pan, .. } if !(-1.0..=1.0).contains(pan) => Some(error_response(
            "invalid_pan",
            format!("pan must be finite and within -1.0..=1.0, got {pan}"),
        )),
        IpcRequest::DevicesDelay { ms, .. } if !(0.0..=500.0).contains(ms) => Some(error_response(
            "invalid_delay_ms",
            format!("delay_ms must be finite and within 0.0..=500.0, got {ms}"),
        )),
        _ => None,
    }
}

/// Returns the refusal of a send between devices that `config` does not have.
#[cfg(not(target_arch = "wasm32"))]
fn refuse_unknown_send(req: &IpcRequest, config: &VoxidConfig) -> Option<IpcResponse> {
    match req {
        IpcRequest::SendSet {
            input_id,
            output_id,
            ..
        } if !has_send_ends(config, input_id, output_id) => {
            Some(send_target_not_found(input_id, output_id))
        }
        _ => None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn has_send_ends(config: &VoxidConfig, input_id: &str, output_id: &str) -> bool {
    config.inputs.iter().any(|input| input.id == input_id)
        && config.outputs.iter().any(|output| output.id == output_id)
}

#[cfg(not(target_arch = "wasm32"))]
fn send_target_not_found(input_id: &str, output_id: &str) -> IpcResponse {
    error_response(
        "send_target_not_found",
        format!("unknown send endpoint `{input_id}` -> `{output_id}`"),
    )
}

/// Returns the value that `req` sets, or `None` for other requests.
#[cfg(not(target_arch = "wasm32"))]
fn requested_value(req: &IpcRequest) -> Option<RequestedValue<'_>> {
    Some(match req {
        IpcRequest::DevicesGain { id, db } => RequestedValue {
            set: Box::new(move |cfg| {
                set_input(cfg, id, |input| input.gain_db = *db)
                    || set_output(cfg, id, |output| output.gain_db = *db)
            }),
            not_found: IpcResponse::Ok,
        },
        IpcRequest::DevicesPan { id, pan } => input_value(id, |input| input.pan = *pan),
        IpcRequest::DevicesMute { id, kind, muted } => device_value(
            id,
            kind.as_deref(),
            |input| input.mute = *muted,
            |output| output.mute = *muted,
        ),
        IpcRequest::DevicesEnabled { id, kind, enabled } => device_value(
            id,
            kind.as_deref(),
            |input| input.enabled = *enabled,
            |output| output.enabled = *enabled,
        ),
        IpcRequest::DevicesSolo { id, solo } => input_value(id, |input| input.solo = *solo),
        IpcRequest::DevicesPhase { id, phase_invert } => {
            input_value(id, |input| input.phase_invert = *phase_invert)
        }
        IpcRequest::DevicesDelay { id, ms } => input_value(id, |input| input.delay_ms = *ms),
        IpcRequest::DevicesBypass { id, bypass } => input_value(id, |input| input.bypass = *bypass),
        IpcRequest::GroupGain { id, db } => group_value(id, |group| group.gain_db = *db),
        IpcRequest::GroupEnabled { id, enabled } => {
            group_value(id, |group| group.enabled = *enabled)
        }
        IpcRequest::GroupSolo { id, solo } => group_value(id, |group| group.solo = *solo),
        IpcRequest::SendSet {
            input_id,
            output_id,
            level_db,
            tap,
        } => RequestedValue {
            set: Box::new(move |cfg| {
                let has_ends = has_send_ends(cfg, input_id, output_id);
                if has_ends {
                    crate::edit::put_send(cfg, input_id, output_id, *level_db, *tap);
                }
                has_ends
            }),
            not_found: send_target_not_found(input_id, output_id),
        },
        IpcRequest::BusGain { id, db } => output_value(id, |output| output.gain_db = *db),
        IpcRequest::BusMute { id, muted } => output_value(id, |output| output.mute = *muted),
        IpcRequest::BusMonitor { id, enabled } => {
            output_value(id, |output| output.monitor = *enabled)
        }
        IpcRequest::MonitorSet { device } => RequestedValue {
            set: Box::new(|cfg| {
                cfg.monitor_device.clone_from(device);
                true
            }),
            not_found: IpcResponse::Ok,
        },
        _ => return None,
    })
}

/// The value that a mixer request sets, as a change of the configuration.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct RequestedChange {
    /// Has another value there, so that the value counts also when it is the one of before.
    pub(super) before: VoxidConfig,
    pub(super) after: VoxidConfig,
    /// The send that was set. A scene that does not have it gets it as a whole.
    pub(super) send: Option<MixerSend>,
}

#[cfg(not(target_arch = "wasm32"))]
const fn other_number(value: f32) -> f32 {
    if value == 0.0 { 1.0 } else { 0.0 }
}

/// Whether `req` names a single value.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn names_a_value(req: &IpcRequest) -> bool {
    requested_value(req).is_some()
}

/// Returns the change that `req` names, where `running` was the configuration before it and
/// `config` is the one after it, or `None` when it names no single value or `config` has no such
/// device.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn requested_change(
    req: &IpcRequest,
    running: &VoxidConfig,
    config: &VoxidConfig,
) -> Option<RequestedChange> {
    if let IpcRequest::SendSet {
        input_id,
        output_id,
        tap,
        ..
    } = req
    {
        let is_named =
            |send: &MixerSend| send.input_id == *input_id && send.output_id == *output_id;
        let mut after = config.clone();
        if !(requested_value(req)?.set)(&mut after) {
            return None;
        }
        let mut before = after.clone();
        if running.sends.iter().any(is_named) {
            for send in before.sends.iter_mut().filter(|send| is_named(send)) {
                send.level_db = other_number(send.level_db);
                send.enabled = false;
                if tap.is_some() {
                    send.tap = match send.tap {
                        SendTap::PreFader => SendTap::PostFader,
                        SendTap::PostFader => SendTap::PreFader,
                    };
                }
            }
        } else {
            before.sends.retain(|send| !is_named(send));
        }
        let send = after.sends.iter().find(|send| is_named(send)).cloned();
        return Some(RequestedChange {
            before,
            after,
            send,
        });
    }
    let mut other = req.clone();
    match &mut other {
        IpcRequest::DevicesGain { db: value, .. }
        | IpcRequest::GroupGain { db: value, .. }
        | IpcRequest::BusGain { db: value, .. }
        | IpcRequest::DevicesPan { pan: value, .. }
        | IpcRequest::DevicesDelay { ms: value, .. } => *value = other_number(*value),
        IpcRequest::DevicesMute { muted: flag, .. }
        | IpcRequest::DevicesEnabled { enabled: flag, .. }
        | IpcRequest::BusMute { muted: flag, .. }
        | IpcRequest::DevicesPhase {
            phase_invert: flag, ..
        }
        | IpcRequest::DevicesBypass { bypass: flag, .. }
        | IpcRequest::GroupEnabled { enabled: flag, .. }
        | IpcRequest::GroupSolo { solo: flag, .. }
        | IpcRequest::BusMonitor { enabled: flag, .. } => *flag = !*flag,
        IpcRequest::DevicesSolo { solo, .. } => {
            *solo = match solo {
                InputSoloMode::Off => InputSoloMode::Pfl,
                _ => InputSoloMode::Off,
            };
        }
        IpcRequest::MonitorSet { device } => {
            *device = match device {
                Some(_) => None,
                None => Some("other".to_string()),
            };
        }
        _ => return None,
    }
    let with_value = |req| {
        let mut config = config.clone();
        (requested_value(req)?.set)(&mut config).then_some(config)
    };
    Some(RequestedChange {
        before: with_value(&other)?,
        after: with_value(req)?,
        send: None,
    })
}

/// Takes in the file, to which the CLI has usually saved the value before it asks. A value that
/// the file does not have becomes an unsaved edit, so that the configuration and the engine stay
/// on one value (root ADR 0241 section 4).
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
fn apply_requested_value(
    config_path: &Path,
    runtime: &mut AudioEngineRuntime,
    mut io_driver: Option<&mut PlatformAudioIoDriver>,
    value: RequestedValue<'_>,
    edits: &mut UnsavedEdits,
    now: Instant,
    logger: &mut DaemonLogger,
    recent_io_warnings: &mut VecDeque<String>,
) -> IpcResponse {
    let mut requested = runtime.config().clone();
    // The file cannot undo a stop that came while it waited, but this request does (root ADR 0287).
    let undoes_a_stop = (value.set)(&mut requested)
        && edits
            .stopped
            .is_undone_by(&changed_stops(runtime.config(), &requested));
    let file_is_current = reload_from_disk(
        config_path,
        runtime,
        io_driver.as_deref_mut(),
        edits,
        now,
        recent_io_warnings,
        logger,
    )
    .is_ok();
    let mut next = runtime.config().clone();
    if !(value.set)(&mut next) {
        return value.not_found;
    }
    let mut file = edits.file().clone();
    if file_is_current && !undoes_a_stop && (value.set)(&mut file) && file == *edits.file() {
        return IpcResponse::Ok;
    }
    if let Err(err) =
        crate::engine::commit_config_on_runtime(runtime, next, io_driver.map(|io| io as _))
    {
        return engine_err_response(err);
    }
    edits.note_client_edit(now);
    IpcResponse::Ok
}

#[cfg(not(target_arch = "wasm32"))]
fn set_input(cfg: &mut VoxidConfig, id: &str, set: impl Fn(&mut InputDevice)) -> bool {
    let input = cfg.inputs.iter_mut().find(|input| input.id == id);
    input.map(set).is_some()
}

#[cfg(not(target_arch = "wasm32"))]
fn set_output(cfg: &mut VoxidConfig, id: &str, set: impl Fn(&mut OutputDevice)) -> bool {
    let output = cfg.outputs.iter_mut().find(|output| output.id == id);
    output.map(set).is_some()
}

/// A value of the input or the output `id`. Without `kind`, the input comes first.
#[cfg(not(target_arch = "wasm32"))]
fn device_value<'a>(
    id: &'a str,
    kind: Option<&'a str>,
    on_input: impl Fn(&mut InputDevice) + 'a,
    on_output: impl Fn(&mut OutputDevice) + 'a,
) -> RequestedValue<'a> {
    RequestedValue {
        set: Box::new(move |cfg| {
            (kind != Some("output") && set_input(cfg, id, &on_input))
                || (kind != Some("input") && set_output(cfg, id, &on_output))
        }),
        not_found: error_response("device_not_found", format!("no device with id `{id}`")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn input_value<'a>(id: &'a str, set: impl Fn(&mut InputDevice) + 'a) -> RequestedValue<'a> {
    RequestedValue {
        set: Box::new(move |cfg| set_input(cfg, id, &set)),
        not_found: error_response("input_not_found", format!("no input device with id `{id}`")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn output_value<'a>(id: &'a str, set: impl Fn(&mut OutputDevice) + 'a) -> RequestedValue<'a> {
    RequestedValue {
        set: Box::new(move |cfg| set_output(cfg, id, &set)),
        not_found: error_response("bus_not_found", format!("no output bus with id `{id}`")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn group_value<'a>(id: &'a str, set: impl Fn(&mut ChannelGroup) + 'a) -> RequestedValue<'a> {
    RequestedValue {
        set: Box::new(move |cfg| {
            let group = cfg.groups.iter_mut().find(|group| group.id == id);
            group.map(&set).is_some()
        }),
        not_found: error_response("group_not_found", format!("no group with id `{id}`")),
    }
}

/// Whether `req` starts a sound or a recording. Without audio that would do nothing until the audio
/// is back, and then start late (root ADR 0289).
#[cfg(not(target_arch = "wasm32"))]
const fn starts_sound(req: &IpcRequest) -> bool {
    matches!(
        req,
        IpcRequest::BgmPlay { .. }
            | IpcRequest::BgmSwitch { .. }
            | IpcRequest::FoleyPlay { playing: true, .. }
            | IpcRequest::SeEnqueue { .. }
            | IpcRequest::PreviewPlay { .. }
            | IpcRequest::StartRecording { .. }
            | IpcRequest::SendCommand(
                EngineCommand::BgmPlay { .. }
                    | EngineCommand::BgmSwitch { .. }
                    | EngineCommand::FoleyLoopPlay { playing: true, .. }
                    | EngineCommand::SeEnqueue { .. }
                    | EngineCommand::LoadPreviewClip {
                        auto_play: true,
                        ..
                    }
                    | EngineCommand::StartRecording { .. }
            )
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn refuse_without_audio(state: IoState) -> Option<IpcResponse> {
    match state {
        IoState::Running | IoState::Recovering => None,
        IoState::Stalled => Some(engine_err_response(EngineError::IoRecoveryStalled)),
        IoState::Rebuilding | IoState::GaveUp => {
            Some(engine_err_response(EngineError::AudioStopped))
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn error_response(code: &str, message: String) -> IpcResponse {
    IpcResponse::Error {
        code: code.to_string(),
        message,
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn engine_err_response(err: EngineError) -> IpcResponse {
    IpcResponse::Error {
        code: match err {
            EngineError::OnlyStopsApplied(_) => "only_stops_applied",
            EngineError::CommandQueueFull => "command_queue_full",
            EngineError::IoRecovering => "io_recovering",
            EngineError::IoRecoveryStalled => "io_recovery_stalled",
            EngineError::AudioStopped => "audio_stopped",
            _ => "engine_error",
        }
        .to_string(),
        message: err.to_string(),
    }
}

/// Answers a refused edit of a client. The OFF and mutes that were applied all the same are an edit
/// (root ADR 0287).
#[cfg(not(target_arch = "wasm32"))]
fn refuse_client_edit(
    err: EngineError,
    runtime: &AudioEngineRuntime,
    edits: &mut UnsavedEdits,
    now: Instant,
    logger: &mut DaemonLogger,
) -> IpcResponse {
    if matches!(err, EngineError::OnlyStopsApplied(_)) {
        edits.note_client_edit(now);
        logger.sync_from_config(runtime.config());
    }
    engine_err_response(err)
}

/// Takes in `config.toml` for a client that has changed it. When the whole file does not fit, its
/// OFF and mutes are applied all the same (root ADR 0287).
#[cfg(not(target_arch = "wasm32"))]
fn reload_for_client(
    config_path: &Path,
    runtime: &mut AudioEngineRuntime,
    io_driver: Option<&mut PlatformAudioIoDriver>,
    edits: &mut UnsavedEdits,
    now: Instant,
    logger: &mut DaemonLogger,
    recent_io_warnings: &mut VecDeque<String>,
) -> IpcResponse {
    let (file, merged) = match read_merged_file(config_path, runtime.config(), edits, now) {
        Ok(read) => read,
        Err(err) => return error_response("reload_failed", err.to_string()),
    };
    match crate::engine::commit_config_on_runtime(
        runtime,
        merged.config,
        io_driver.map(|io| io as _),
    ) {
        Ok(_) => {
            file_applied(
                file,
                &merged.dropped_keys,
                runtime,
                edits,
                recent_io_warnings,
                logger,
            );
            IpcResponse::Ok
        }
        Err(
            err @ (EngineError::OnlyStopsApplied(_)
            | EngineError::CommandQueueFull
            | EngineError::IoRecoveryStalled
            | EngineError::IoRecovering),
        ) => refuse_client_edit(err, runtime, edits, now, logger),
        Err(err) => error_response("reload_failed", err.to_string()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) struct StampedSnapshot {
    snapshot: MixerSnapshot,
    /// Read before the file.
    stamp: SnapshotStamp,
}

#[cfg(not(target_arch = "wasm32"))]
impl StampedSnapshot {
    fn load(path: &Path, id: &str) -> Result<Box<Self>, crate::fs::FsError> {
        let stamp = SnapshotStamp::read(path, id);
        let snapshot = crate::fs::load_snapshot(path, id)?;
        Ok(Box::new(Self { snapshot, stamp }))
    }
}

/// What an OBS event selects, read from its files.
#[cfg(not(target_arch = "wasm32"))]
pub(super) enum LoadedScene {
    Program {
        scene_name: String,
        config_profile: Option<Box<ConfigProfile>>,
        snapshot: Option<Box<StampedSnapshot>>,
        profile: Option<Box<VoiceProfileConfig>>,
    },
    Fallback {
        reason: String,
        snapshot: Box<StampedSnapshot>,
    },
}

#[cfg(not(target_arch = "wasm32"))]
impl LoadedScene {
    /// Reads what `event` selects. Returns `None` after a warning when it selects nothing that can
    /// be read.
    pub(super) fn load(
        path: &Path,
        config: &VoxidConfig,
        event: &ObsInboundEvent,
        logger: &mut DaemonLogger,
    ) -> Option<Self> {
        let obs = &config.obs_websocket;
        let mut failed = |what: String| logger.warn("obs_ws", &format!("failed to load {what}"));
        match event {
            ObsInboundEvent::StateChanged(_) | ObsInboundEvent::Warning { .. } => None,
            ObsInboundEvent::Disconnected { reason } => {
                if obs.on_disconnect != ObsDisconnectPolicy::FallbackSnapshot {
                    return None;
                }
                StampedSnapshot::load(path, obs.fallback_snapshot.as_ref()?)
                    .map_err(|err| failed(format!("OBS fallback snapshot: {err}")))
                    .ok()
                    .map(|snapshot| Self::Fallback {
                        reason: reason.clone(),
                        snapshot,
                    })
            }
            ObsInboundEvent::ProgramSceneChanged { scene_name } => {
                let Some(binding) = crate::engine::find_obs_scene_binding(obs, scene_name) else {
                    logger.warn(
                        "obs_ws",
                        &format!("unbound OBS scene `{scene_name}`; keeping current preset"),
                    );
                    return None;
                };
                let mut config_profile = None;
                if let Some(id) = &binding.config_profile_id {
                    config_profile = Some(
                        crate::fs::load_config_profile(path, id)
                            .map_err(|err| {
                                failed(format!("OBS bound config profile `{id}`: {err}"));
                            })
                            .ok()?,
                    );
                }
                let mut snapshot = None;
                if let Some(id) = &binding.snapshot_id {
                    snapshot = Some(
                        StampedSnapshot::load(path, id)
                            .map_err(|err| failed(format!("OBS bound snapshot `{id}`: {err}")))
                            .ok()?,
                    );
                }
                let mut profile = None;
                if let Some(id) = &binding.profile_id {
                    profile = Some(
                        crate::fs::load_profile(path, id)
                            .map_err(|err| failed(format!("OBS bound profile `{id}`: {err}")))
                            .ok()?,
                    );
                }
                Some(Self::Program {
                    scene_name: scene_name.clone(),
                    config_profile: config_profile.map(Box::new),
                    snapshot,
                    profile: profile.map(Box::new),
                })
            }
        }
    }

    /// Lays the scene over `config`. `None` when nothing is bound.
    pub(super) fn apply(&self, config: &VoxidConfig) -> Result<Option<VoxidConfig>, EngineError> {
        match self {
            Self::Program {
                scene_name,
                config_profile,
                snapshot,
                profile,
            } => crate::engine::apply_obs_scene_binding_with_config_profile(
                config,
                scene_name,
                config_profile.as_deref(),
                snapshot.as_deref().map(|stamped| &stamped.snapshot),
                profile.as_deref(),
            ),
            Self::Fallback { snapshot, .. } => {
                crate::engine::apply_obs_disconnect_policy(config, Some(&snapshot.snapshot))
            }
        }
    }

    /// The snapshot that was read.
    pub(super) fn snapshot_stamp(&self) -> Option<&SnapshotStamp> {
        match self {
            Self::Program { snapshot, .. } => snapshot.as_ref().map(|stamped| &stamped.stamp),
            Self::Fallback { snapshot, .. } => Some(&snapshot.stamp),
        }
    }

    /// The name for `daemon.log`.
    pub(super) fn name(&self) -> String {
        match self {
            Self::Program { scene_name, .. } => format!("scene `{scene_name}`"),
            Self::Fallback { snapshot, .. } => {
                format!("fallback snapshot `{}`", snapshot.snapshot.id)
            }
        }
    }

    pub(super) fn warn_not_built(&self, err: &EngineError, logger: &mut DaemonLogger) {
        let message = match self {
            Self::Program { scene_name, .. } => {
                format!("failed to build OBS scene `{scene_name}` config: {err}")
            }
            Self::Fallback { reason, .. } => {
                format!("OBS disconnect policy ({reason}) failed: {err}")
            }
        };
        logger.warn("obs_ws", &message);
    }

    pub(super) fn warn_not_applied(&self, err: &EngineError, logger: &mut DaemonLogger) {
        let message = match self {
            Self::Program { scene_name, .. } => {
                format!("failed to apply OBS scene `{scene_name}`: {err}")
            }
            Self::Fallback { reason, .. } => {
                format!("OBS disconnect fallback ({reason}) failed: {err}")
            }
        };
        logger.warn("obs_ws", &message);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn handle_daemon_obs_event(
    host: &mut Host<'_>,
    io_driver: Option<&mut PlatformAudioIoDriver>,
    event: ObsInboundEvent,
    waiting: &mut Waiting,
) {
    match event {
        ObsInboundEvent::StateChanged(st) => {
            host.logger
                .info("obs_ws", &format!("state -> {}", st.label()));
        }
        ObsInboundEvent::Warning { message } => host.logger.warn("obs_ws", &message),
        event => waiting.receive_scene(host, io_driver, event),
    }
}

/// Commits what an OBS event selected. It does not count as an unsaved edit (root ADR 0241).
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn commit_scene(
    runtime: &mut AudioEngineRuntime,
    desired: VoxidConfig,
    io_driver: Option<&mut PlatformAudioIoDriver>,
    crossfade_ms: f32,
    edits: &mut UnsavedEdits,
) -> Result<(), EngineError> {
    let before = runtime.config().clone();
    let committed = crate::engine::commit_config_on_runtime_with_crossfade(
        runtime,
        desired,
        io_driver.map(|io| io as _),
        Some(crossfade_ms),
    );
    // Also when only its OFF and mutes were applied (root ADR 0287).
    edits.exclude_scene_change(&before, runtime.config())?;
    committed.map(|_| ())
}
