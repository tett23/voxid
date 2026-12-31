//! Native PipeWire `ThreadLoop` control driver behind `--features native-pipewire`
//! (docs/adr/0190-linux-pipewire-native-dynamic-virtual-nodes.md).
//!
//! All `!Send` PipeWire objects (`ContextBox`, `CoreBox`, `CoreListener`,
//! `StreamBox`, `StreamListener`) live exclusively inside `voxid-pw-loop`'s
//! `thread_local!` state. The control thread interacts strictly via
//! `pipewire::channel::Sender<PwControlCommand>` and shuts down by dropping all
//! `!Send` objects on `voxid-pw-loop` before calling `ThreadLoop::stop()`
//! without holding the loop lock.

#![cfg(all(target_os = "linux", feature = "native-pipewire"))]

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use pipewire as pw;
use pipewire::spa;
use pipewire::spa::param::ParamType;
use pipewire::spa::param::audio::{AudioFormat as SpaAudioFormat, AudioInfoRaw, MAX_CHANNELS};
use pipewire::spa::pod::Pod;
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::utils::{Direction as SpaDirection, SpaTypes};
use voxid::backend::{
    AudioBackendError, CHANNELS, DeviceDirection, DeviceId, SAMPLE_RATE_HZ, VirtualDeviceSpec,
    VirtualRingArena,
};
use voxid::io::old_sound::VirtualOutputReader;
use voxid::rt_workgroup::RtScheduleConfig;

use crate::linux::{
    NameUpdateOutcome, PipeWireSessionDriver, ensure_pipewire_rt_thread, media_class,
    push_bounded_warning, stable_node_name,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const OP_TIMEOUT: Duration = Duration::from_secs(2);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

/// SPA audio channel position constants (`SPA_AUDIO_CHANNEL_FL = 3`, `FR = 4`).
const SPA_AUDIO_CHANNEL_FL: u32 = 3;
const SPA_AUDIO_CHANNEL_FR: u32 = 4;

/// Fixed frame stride for interleaved stereo `f32` samples (2 channels * 4 bytes).
const STEREO_F32_STRIDE: usize = (CHANNELS as usize) * core::mem::size_of::<f32>();

/// Stack buffer size (in `f32` samples = 256 stereo frames) for RT callback transfers.
const RT_CHUNK_SAMPLES: usize = 512;

/// Non-RT commands sent from [`NativePipeWireDriver`] to `voxid-pw-loop`.
enum PwControlCommand {
    Init {
        raw_loop: usize,
        arena: Arc<VirtualRingArena>,
        warnings: Arc<Mutex<VecDeque<String>>>,
        connected: Arc<AtomicBool>,
        server_version: Arc<Mutex<Option<String>>>,
        ack: mpsc::Sender<Result<Option<String>, String>>,
    },
    CreateNode {
        spec: VirtualDeviceSpec,
        slot_index: usize,
        ack: mpsc::Sender<Result<Option<u32>, String>>,
    },
    UpdateNodeName {
        id: DeviceId,
        new_name: String,
        ack: mpsc::Sender<Result<NameUpdateOutcome, String>>,
    },
    SetNodeEnabled {
        id: DeviceId,
        enabled: bool,
        ack: mpsc::Sender<Result<(), String>>,
    },
    RemoveNode {
        id: DeviceId,
        ack: mpsc::Sender<Result<(), String>>,
    },
    Shutdown {
        ack: mpsc::Sender<()>,
    },
}

struct PwStreamData {
    direction: DeviceDirection,
    slot_index: usize,
    arena: Arc<VirtualRingArena>,
    warnings: Arc<Mutex<VecDeque<String>>>,
    node_name: String,
    rt_config: RtScheduleConfig,
    rt_checked: bool,
    /// Only for a virtual output.
    reader: Option<VirtualOutputReader>,
}

struct PwNodeEntry {
    // Field order matters: listener must drop before stream.
    _listener: pw::stream::StreamListener<PwStreamData>,
    stream: pw::stream::StreamBox<'static>,
    spec: VirtualDeviceSpec,
    slot_index: usize,
}

enum SyncWaiter {
    Init(mpsc::Sender<Result<Option<String>, String>>),
    CreateNode {
        id: DeviceId,
        ack: mpsc::Sender<Result<Option<u32>, String>>,
    },
    RenameNode {
        id: DeviceId,
        ack: mpsc::Sender<Result<NameUpdateOutcome, String>>,
    },
    RemoveNode(mpsc::Sender<Result<(), String>>),
}

struct PwLoopState {
    // Field order matters: nodes -> core_listener -> core -> context.
    nodes: HashMap<DeviceId, PwNodeEntry>,
    core_listener: Option<pw::core::Listener>,
    core: pw::core::CoreBox<'static>,
    _context: pw::context::ContextBox<'static>,
    arena: Arc<VirtualRingArena>,
    warnings: Arc<Mutex<VecDeque<String>>>,
    connected: Arc<AtomicBool>,
    server_version: Arc<Mutex<Option<String>>>,
    pending_syncs: Vec<(pw::spa::utils::result::AsyncSeq, SyncWaiter)>,
}

thread_local! {
    static PW_LOOP_STATE: RefCell<Option<PwLoopState>> = const { RefCell::new(None) };
}

fn build_audio_format_pod() -> Result<Vec<u8>, String> {
    let mut audio_info = AudioInfoRaw::new();
    audio_info.set_format(SpaAudioFormat::F32LE);
    audio_info.set_rate(SAMPLE_RATE_HZ);
    audio_info.set_channels(u32::from(CHANNELS));
    let mut position = [0u32; MAX_CHANNELS];
    position[0] = SPA_AUDIO_CHANNEL_FL;
    position[1] = SPA_AUDIO_CHANNEL_FR;
    audio_info.set_position(position);

    let obj = spa::pod::Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: audio_info.into(),
    };
    let (cursor, _) =
        PodSerializer::serialize(Cursor::new(Vec::new()), &spa::pod::Value::Object(obj))
            .map_err(|err| format!("serialize SPA audio format pod: {err}"))?;
    Ok(cursor.into_inner())
}

fn build_stream_properties(spec: &VirtualDeviceSpec) -> pw::properties::PropertiesBox {
    let node_name = stable_node_name(spec.direction, spec.id);
    let latency = format!("{}/{SAMPLE_RATE_HZ}", spec.format.frames_per_buffer);
    let mut props = pw::properties::PropertiesBox::new();
    props.insert(*pw::keys::NODE_NAME, node_name);
    props.insert(*pw::keys::NODE_DESCRIPTION, spec.name.as_str());
    props.insert(*pw::keys::NODE_NICK, spec.name.as_str());
    props.insert(*pw::keys::NODE_VIRTUAL, "true");
    props.insert(*pw::keys::MEDIA_TYPE, "Audio");
    props.insert(*pw::keys::MEDIA_CLASS, media_class(spec.direction));
    props.insert("audio.rate", SAMPLE_RATE_HZ.to_string());
    props.insert(*pw::keys::AUDIO_CHANNELS, CHANNELS.to_string());
    props.insert("audio.position", "FL,FR");
    props.insert(*pw::keys::NODE_LATENCY, latency);
    props
}

fn process_input_stream(stream: &pw::stream::Stream, data: &mut PwStreamData) {
    let Some(mut buffer) = stream.dequeue_buffer() else {
        return;
    };
    let Some(slot) = data.arena.slot(DeviceDirection::Input, data.slot_index) else {
        return;
    };
    if !slot.is_streaming_ready() {
        return;
    }
    let datas = buffer.datas_mut();
    let Some(pw_data) = datas.first_mut() else {
        return;
    };
    let chunk = pw_data.chunk();
    let offset = chunk.offset() as usize;
    let size = chunk.size() as usize;
    let Some(raw) = pw_data.data() else {
        return;
    };
    let end = offset.saturating_add(size).min(raw.len());
    if end <= offset {
        return;
    }
    let mut frames_left = (end - offset) / STEREO_F32_STRIDE;
    let mut cursor = offset;
    let mut stack = [0.0_f32; RT_CHUNK_SAMPLES];
    let max_chunk_frames = RT_CHUNK_SAMPLES / (CHANNELS as usize);
    let view = slot.ring.as_view();
    while frames_left > 0 {
        let take_frames = frames_left.min(max_chunk_frames);
        let take_samples = take_frames * (CHANNELS as usize);
        for (dst, &bytes) in stack[..take_samples]
            .iter_mut()
            .zip(raw[cursor..].as_chunks::<4>().0)
        {
            *dst = f32::from_le_bytes(bytes);
        }
        let _ = view.write_frames(&stack[..take_samples]);
        cursor += take_frames * STEREO_F32_STRIDE;
        frames_left -= take_frames;
    }
}

fn process_output_stream(stream: &pw::stream::Stream, data: &mut PwStreamData) {
    let Some(mut buffer) = stream.dequeue_buffer() else {
        return;
    };
    if let Some(reader) = &mut data.reader
        && let Some(slot) = data.arena.slot(DeviceDirection::Output, data.slot_index)
    {
        reader.called(slot.ring.as_view().header(), Instant::now());
    }
    let datas = buffer.datas_mut();
    let Some(pw_data) = datas.first_mut() else {
        return;
    };
    let slot_ready = data
        .arena
        .slot(DeviceDirection::Output, data.slot_index)
        .is_some_and(voxid::backend::VirtualRingSlot::is_streaming_ready);

    let frames_written = if let Some(raw) = pw_data.data() {
        let total_frames = raw.len() / STEREO_F32_STRIDE;
        let used_bytes = total_frames * STEREO_F32_STRIDE;
        if !slot_ready {
            // Disabled or Faulted: fill with silence without calling `read_frames`
            // so `xrun_count` is not incremented (ADR 0190 I3).
            raw[..used_bytes].fill(0);
            total_frames
        } else if let Some(slot) = data.arena.slot(DeviceDirection::Output, data.slot_index) {
            let mut frames_left = total_frames;
            let mut cursor = 0usize;
            let mut stack = [0.0_f32; RT_CHUNK_SAMPLES];
            let max_chunk_frames = RT_CHUNK_SAMPLES / (CHANNELS as usize);
            let view = slot.ring.as_view();
            while frames_left > 0 {
                let take_frames = frames_left.min(max_chunk_frames);
                let take_samples = take_frames * (CHANNELS as usize);
                let read_pos = view.header().read_pos.load(Ordering::Relaxed);
                let _ = view.read_frames(&mut stack[..take_samples]);
                if let Some(reader) = &data.reader {
                    reader.mute(read_pos, &mut stack[..take_samples]);
                }
                for (&sample, dst) in stack[..take_samples]
                    .iter()
                    .zip(raw[cursor..].as_chunks_mut::<4>().0)
                {
                    *dst = sample.to_le_bytes();
                }
                cursor += take_frames * STEREO_F32_STRIDE;
                frames_left -= take_frames;
            }
            total_frames
        } else {
            raw[..used_bytes].fill(0);
            total_frames
        }
    } else {
        0
    };

    let chunk = pw_data.chunk_mut();
    *chunk.offset_mut() = 0;
    *chunk.stride_mut() = STEREO_F32_STRIDE as i32;
    *chunk.size_mut() = (frames_written * STEREO_F32_STRIDE) as u32;
}

fn create_stream_entry(
    core: &pw::core::Core,
    spec: &VirtualDeviceSpec,
    slot_index: usize,
    arena: &Arc<VirtualRingArena>,
    warnings: &Arc<Mutex<VecDeque<String>>>,
) -> Result<PwNodeEntry, String> {
    let props = build_stream_properties(spec);
    let node_name = stable_node_name(spec.direction, spec.id);
    // SAFETY: `StreamBox<'static>` is owned exclusively inside `PwLoopState`,
    // which drops all `nodes` strictly before `core` and `_context`.
    let raw_stream = pw::stream::StreamBox::new(core, &node_name, props)
        .map_err(|err| format!("pw_stream create failed for `{node_name}`: {err}"))?;
    let stream: pw::stream::StreamBox<'static> =
        unsafe { pw::stream::StreamBox::from_raw(raw_stream.into_raw()) };

    let rt_config = RtScheduleConfig {
        sample_rate_hz: SAMPLE_RATE_HZ,
        block_frames: spec.format.frames_per_buffer.max(64) as u32,
        rt_priority: 70,
    };
    let reader = match spec.direction {
        DeviceDirection::Input => None,
        DeviceDirection::Output => arena
            .slot(DeviceDirection::Output, slot_index)
            .map(|slot| VirtualOutputReader::new(slot.ring.as_view().header(), Instant::now())),
    };
    let user_data = PwStreamData {
        direction: spec.direction,
        slot_index,
        arena: Arc::clone(arena),
        warnings: Arc::clone(warnings),
        node_name: node_name.clone(),
        rt_config,
        rt_checked: false,
        reader,
    };

    let listener = stream
        .add_local_listener_with_user_data(user_data)
        .state_changed(|_stream, data, _old, new| {
            if let pw::stream::StreamState::Error(msg) = new {
                if let Some(slot) = data.arena.slot(data.direction, data.slot_index) {
                    slot.set_peer_alive(false);
                    slot.set_active(false);
                    slot.store_state(voxid::backend::DeviceLifecycleState::Faulted);
                }
                push_bounded_warning(
                    &data.warnings,
                    format!("PipeWire stream `{}` error: {msg}", data.node_name),
                );
            }
        })
        .process(|stream, data| {
            if !data.rt_checked {
                data.rt_checked = true;
                let _ = ensure_pipewire_rt_thread(&data.rt_config);
            }
            match data.direction {
                DeviceDirection::Input => process_input_stream(stream, data),
                DeviceDirection::Output => process_output_stream(stream, data),
            }
        })
        .register()
        .map_err(|err| format!("pw_stream listener register failed for `{node_name}`: {err}"))?;

    let pod_bytes = build_audio_format_pod()?;
    let pod = Pod::from_bytes(&pod_bytes)
        .ok_or_else(|| "invalid serialized SPA audio format pod".to_string())?;
    let mut params = [pod];
    let spa_dir = match spec.direction {
        DeviceDirection::Input => SpaDirection::Input,
        DeviceDirection::Output => SpaDirection::Output,
    };
    // Do NOT pass `StreamFlags::AUTOCONNECT` so users select nodes explicitly.
    let flags = pw::stream::StreamFlags::MAP_BUFFERS | pw::stream::StreamFlags::RT_PROCESS;
    stream
        .connect(spa_dir, None, flags, &mut params)
        .map_err(|err| format!("pw_stream connect failed for `{node_name}`: {err}"))?;

    Ok(PwNodeEntry {
        _listener: listener,
        stream,
        spec: spec.clone(),
        slot_index,
    })
}

fn handle_command(cmd: PwControlCommand) {
    match cmd {
        PwControlCommand::Init {
            raw_loop,
            arena,
            warnings,
            connected,
            server_version,
            ack,
        } => {
            let loop_ptr = raw_loop as *mut pw::sys::pw_loop;
            let raw_ctx = unsafe { pw::sys::pw_context_new(loop_ptr, std::ptr::null_mut(), 0) };
            let Some(ctx_nn) = NonNull::new(raw_ctx) else {
                let _ = ack.send(Err("pw_context_new returned null".to_string()));
                return;
            };
            // SAFETY: `ctx_nn` is destroyed on `voxid-pw-loop` during `Shutdown`
            // strictly before `ThreadLoop::stop()` joins the thread.
            let context: pw::context::ContextBox<'static> =
                unsafe { pw::context::ContextBox::from_raw(ctx_nn) };

            let raw_core = unsafe {
                pw::sys::pw_context_connect(context.as_raw_ptr(), std::ptr::null_mut(), 0)
            };
            let Some(core_nn) = NonNull::new(raw_core) else {
                let _ = ack.send(Err(
                    "pw_context_connect failed (daemon unreachable)".to_string()
                ));
                return;
            };
            let core: pw::core::CoreBox<'static> = unsafe { pw::core::CoreBox::from_raw(core_nn) };

            let sv_for_info = Arc::clone(&server_version);
            let arena_for_err = Arc::clone(&arena);
            let warnings_for_err = Arc::clone(&warnings);
            let connected_for_err = Arc::clone(&connected);

            let core_listener = core
                .add_listener_local()
                .info(move |info| {
                    if let Ok(mut guard) = sv_for_info.lock() {
                        *guard = Some(info.version().to_string());
                    }
                })
                .done(|id, seq| {
                    if id != pw::core::PW_ID_CORE {
                        return;
                    }
                    PW_LOOP_STATE.with(|cell| {
                        let mut guard = cell.borrow_mut();
                        let Some(state) = guard.as_mut() else {
                            return;
                        };
                        let mut i = 0;
                        while i < state.pending_syncs.len() {
                            if state.pending_syncs[i].0 == seq {
                                let (_, waiter) = state.pending_syncs.remove(i);
                                match waiter {
                                    SyncWaiter::Init(init_ack) => {
                                        let ver = state
                                            .server_version
                                            .lock()
                                            .ok()
                                            .and_then(|g| g.clone());
                                        state.connected.store(true, Ordering::Release);
                                        let _ = init_ack.send(Ok(ver));
                                    }
                                    SyncWaiter::CreateNode { id, ack } => {
                                        let node_id = state.nodes.get(&id).and_then(|entry| {
                                            let nid = entry.stream.node_id();
                                            (nid != pw::constants::ID_ANY).then_some(nid)
                                        });
                                        let _ = ack.send(Ok(node_id));
                                    }
                                    SyncWaiter::RenameNode { id, ack } => {
                                        let node_id = state.nodes.get(&id).and_then(|entry| {
                                            let nid = entry.stream.node_id();
                                            (nid != pw::constants::ID_ANY).then_some(nid)
                                        });
                                        let _ = ack.send(Ok(NameUpdateOutcome::Reregistered {
                                            pipewire_node_id: node_id,
                                        }));
                                    }
                                    SyncWaiter::RemoveNode(ack) => {
                                        let _ = ack.send(Ok(()));
                                    }
                                }
                            } else {
                                i += 1;
                            }
                        }
                    });
                })
                .error(move |id, _seq, res, message| {
                    let is_fatal = id == pw::core::PW_ID_CORE
                        || res == -libc::EPIPE
                        || res == -libc::ECONNRESET
                        || res == -libc::ESHUTDOWN;
                    if is_fatal {
                        connected_for_err.store(false, Ordering::Release);
                        arena_for_err.mark_all_faulted();
                        push_bounded_warning(
                            &warnings_for_err,
                            format!(
                                "PipeWire core error (id={id}, res={res}): {message}; virtual devices muted"
                            ),
                        );
                        PW_LOOP_STATE.with(|cell| {
                            if let Ok(mut guard) = cell.try_borrow_mut()
                                && let Some(state) = guard.as_mut()
                            {
                                for (_, waiter) in state.pending_syncs.drain(..) {
                                    match waiter {
                                        SyncWaiter::Init(tx) => {
                                            let _ = tx.send(Err(message.to_string()));
                                        }
                                        SyncWaiter::CreateNode { ack, .. } => {
                                            let _ = ack.send(Err(message.to_string()));
                                        }
                                        SyncWaiter::RenameNode { ack, .. } => {
                                            let _ = ack.send(Err(message.to_string()));
                                        }
                                        SyncWaiter::RemoveNode(ack) => {
                                            let _ = ack.send(Err(message.to_string()));
                                        }
                                    }
                                }
                            }
                        });
                    } else {
                        push_bounded_warning(
                            &warnings_for_err,
                            format!("PipeWire error (id={id}, res={res}): {message}"),
                        );
                    }
                })
                .register();

            let pending = match core.sync(0) {
                Ok(seq) => seq,
                Err(err) => {
                    let _ = ack.send(Err(format!("pw_core sync failed: {err}")));
                    return;
                }
            };

            PW_LOOP_STATE.with(|cell| {
                *cell.borrow_mut() = Some(PwLoopState {
                    nodes: HashMap::new(),
                    core_listener: Some(core_listener),
                    core,
                    _context: context,
                    arena,
                    warnings,
                    connected,
                    server_version,
                    pending_syncs: vec![(pending, SyncWaiter::Init(ack))],
                });
            });
        }
        PwControlCommand::CreateNode {
            spec,
            slot_index,
            ack,
        } => {
            PW_LOOP_STATE.with(|cell| {
                let mut guard = cell.borrow_mut();
                let Some(state) = guard.as_mut() else {
                    let _ = ack.send(Err("PipeWire loop state not initialized".to_string()));
                    return;
                };
                match create_stream_entry(
                    &state.core,
                    &spec,
                    slot_index,
                    &state.arena,
                    &state.warnings,
                ) {
                    Ok(entry) => {
                        let id = spec.id;
                        state.nodes.insert(id, entry);
                        match state.core.sync(0) {
                            Ok(seq) => {
                                state
                                    .pending_syncs
                                    .push((seq, SyncWaiter::CreateNode { id, ack }));
                            }
                            Err(_) => {
                                let node_id = state.nodes.get(&id).and_then(|e| {
                                    let nid = e.stream.node_id();
                                    (nid != pw::constants::ID_ANY).then_some(nid)
                                });
                                let _ = ack.send(Ok(node_id));
                            }
                        }
                    }
                    Err(err) => {
                        let _ = ack.send(Err(err));
                    }
                }
            });
        }
        PwControlCommand::UpdateNodeName { id, new_name, ack } => {
            // `pipewire 0.9` Stream does not expose dynamic `pw_stream_update_properties`,
            // so recreate the stream on the non-RT loop thread while preserving
            // `stable_node_id` and `slot_index` in `PipeWireBackend`.
            PW_LOOP_STATE.with(|cell| {
                let mut guard = cell.borrow_mut();
                let Some(state) = guard.as_mut() else {
                    let _ = ack.send(Err("PipeWire loop state not initialized".to_string()));
                    return;
                };
                let Some(old_entry) = state.nodes.remove(&id) else {
                    let _ = ack.send(Err(format!("device not found: {}", id.0)));
                    return;
                };
                let _ = old_entry.stream.disconnect();
                let mut next_spec = old_entry.spec.clone();
                next_spec.name = new_name;
                let slot_index = old_entry.slot_index;
                drop(old_entry);

                match create_stream_entry(
                    &state.core,
                    &next_spec,
                    slot_index,
                    &state.arena,
                    &state.warnings,
                ) {
                    Ok(entry) => {
                        state.nodes.insert(id, entry);
                        match state.core.sync(0) {
                            Ok(seq) => {
                                state
                                    .pending_syncs
                                    .push((seq, SyncWaiter::RenameNode { id, ack }));
                            }
                            Err(_) => {
                                let node_id = state.nodes.get(&id).and_then(|e| {
                                    let nid = e.stream.node_id();
                                    (nid != pw::constants::ID_ANY).then_some(nid)
                                });
                                let _ = ack.send(Ok(NameUpdateOutcome::Reregistered {
                                    pipewire_node_id: node_id,
                                }));
                            }
                        }
                    }
                    Err(err) => {
                        let _ = ack.send(Err(err));
                    }
                }
            });
        }
        PwControlCommand::SetNodeEnabled { id, enabled, ack } => {
            PW_LOOP_STATE.with(|cell| {
                let mut guard = cell.borrow_mut();
                let Some(state) = guard.as_mut() else {
                    let _ = ack.send(Err("PipeWire loop state not initialized".to_string()));
                    return;
                };
                if let Some(entry) = state.nodes.get_mut(&id) {
                    entry.spec.enabled = enabled;
                    let _ = ack.send(Ok(()));
                } else {
                    let _ = ack.send(Err(format!("device not found: {}", id.0)));
                }
            });
        }
        PwControlCommand::RemoveNode { id, ack } => {
            PW_LOOP_STATE.with(|cell| {
                let mut guard = cell.borrow_mut();
                let Some(state) = guard.as_mut() else {
                    let _ = ack.send(Ok(()));
                    return;
                };
                if let Some(entry) = state.nodes.remove(&id) {
                    let _ = entry.stream.disconnect();
                    drop(entry);
                    match state.core.sync(0) {
                        Ok(seq) => {
                            state.pending_syncs.push((seq, SyncWaiter::RemoveNode(ack)));
                        }
                        Err(_) => {
                            let _ = ack.send(Ok(()));
                        }
                    }
                } else {
                    let _ = ack.send(Err(format!("device not found: {}", id.0)));
                }
            });
        }
        PwControlCommand::Shutdown { ack } => {
            PW_LOOP_STATE.with(|cell| {
                if let Some(mut state) = cell.borrow_mut().take() {
                    for (_, entry) in state.nodes.drain() {
                        let _ = entry.stream.disconnect();
                        drop(entry);
                    }
                    state.core_listener.take();
                    state.connected.store(false, Ordering::Release);
                    drop(state);
                }
            });
            let _ = ack.send(());
        }
    }
}

/// Owner wrapper for `ThreadLoopBox` and its attached command receiver.
///
/// Drop order invariant:
/// 1. `shutdown()` sends `PwControlCommand::Shutdown` without holding the loop lock.
/// 2. `shutdown()` calls `thread_loop.stop()` without holding the loop lock.
/// 3. `attached` is dropped after the loop thread has exited.
/// 4. `thread_loop` is dropped last.
struct OwnedThreadLoop {
    attached: Option<pw::channel::AttachedReceiver<'static, PwControlCommand>>,
    thread_loop: pw::thread_loop::ThreadLoopBox,
    stopped: bool,
}

// SAFETY: `pw_thread_loop` is explicitly designed to be controlled from an owner
// thread external to `voxid-pw-loop`. All `!Send` PipeWire objects live strictly
// inside `voxid-pw-loop`'s `PW_LOOP_STATE` thread-local storage, and `attached`
// is only dropped after `thread_loop.stop()` joins `voxid-pw-loop`.
unsafe impl Send for OwnedThreadLoop {}

impl OwnedThreadLoop {
    fn stop_and_detach(&mut self) {
        if !self.stopped {
            self.stopped = true;
            // Must be called without holding `ThreadLoop::lock()` (ADR 0190 I4).
            self.thread_loop.stop();
        }
        self.attached.take();
    }
}

impl Drop for OwnedThreadLoop {
    fn drop(&mut self) {
        self.stop_and_detach();
    }
}

/// Native `pipewire` (`0.9`) implementation of [`PipeWireSessionDriver`].
pub struct NativePipeWireDriver {
    sender: pw::channel::Sender<PwControlCommand>,
    loop_owner: OwnedThreadLoop,
    warnings: Arc<Mutex<VecDeque<String>>>,
    connected: Arc<AtomicBool>,
    server_version: Option<String>,
    shut_down: bool,
}

impl NativePipeWireDriver {
    /// Connects to the user PipeWire daemon via `$PIPEWIRE_REMOTE` or
    /// `$XDG_RUNTIME_DIR/pipewire-0` with a bounded startup timeout.
    pub fn connect_default(
        arena: Arc<VirtualRingArena>,
        warnings: Arc<Mutex<VecDeque<String>>>,
    ) -> Result<Self, String> {
        // SAFETY: creating a named PipeWire thread loop with null properties.
        let thread_loop =
            unsafe { pw::thread_loop::ThreadLoopBox::new(Some("voxid-pw-loop"), None) }
                .map_err(|err| format!("pw_thread_loop creation failed: {err}"))?;

        let (sender, receiver) = pw::channel::channel::<PwControlCommand>();
        // SAFETY: `loop_ref` remains valid until `thread_loop` drops, and
        // `attached` is strictly dropped after `thread_loop.stop()` and before
        // `thread_loop` drops inside `OwnedThreadLoop`.
        let raw_loop_ptr = thread_loop.loop_().as_raw_ptr();
        let loop_ref: &'static pw::loop_::Loop =
            unsafe { &*raw_loop_ptr.cast::<pw::loop_::Loop>() };
        let attached = receiver.attach(loop_ref, handle_command);

        thread_loop.start();

        let connected = Arc::new(AtomicBool::new(false));
        let server_version_shared = Arc::new(Mutex::new(None));
        let (ack_tx, ack_rx) = mpsc::channel();

        let mut driver = Self {
            sender,
            loop_owner: OwnedThreadLoop {
                attached: Some(attached),
                thread_loop,
                stopped: false,
            },
            warnings,
            connected: Arc::clone(&connected),
            server_version: None,
            shut_down: false,
        };

        if driver
            .sender
            .send(PwControlCommand::Init {
                raw_loop: raw_loop_ptr as usize,
                arena,
                warnings: Arc::clone(&driver.warnings),
                connected,
                server_version: Arc::clone(&server_version_shared),
                ack: ack_tx,
            })
            .is_err()
        {
            driver.shutdown();
            return Err("failed to send init command to voxid-pw-loop".to_string());
        }

        match ack_rx.recv_timeout(CONNECT_TIMEOUT) {
            Ok(Ok(ver)) => {
                driver.server_version = ver;
                Ok(driver)
            }
            Ok(Err(err)) => {
                driver.shutdown();
                Err(err)
            }
            Err(_) => {
                driver.shutdown();
                Err("PipeWire daemon connection timed out".to_string())
            }
        }
    }
}

impl PipeWireSessionDriver for NativePipeWireDriver {
    fn is_connected(&self) -> bool {
        !self.shut_down && self.connected.load(Ordering::Acquire)
    }

    fn server_version(&self) -> Option<&str> {
        self.server_version.as_deref()
    }

    fn create_node(
        &mut self,
        spec: &VirtualDeviceSpec,
        _stable_node_id: u64,
        slot_index: usize,
        _arena: &Arc<VirtualRingArena>,
    ) -> Result<Option<u32>, AudioBackendError> {
        let (ack_tx, ack_rx) = mpsc::channel();
        self.sender
            .send(PwControlCommand::CreateNode {
                spec: spec.clone(),
                slot_index,
                ack: ack_tx,
            })
            .map_err(|_| {
                AudioBackendError::BackendUnavailable("voxid-pw-loop closed".to_string())
            })?;
        match ack_rx.recv_timeout(OP_TIMEOUT) {
            Ok(Ok(node_id)) => Ok(node_id),
            Ok(Err(err)) => Err(AudioBackendError::IpcError(err)),
            Err(_) => Err(AudioBackendError::IpcError(
                "PipeWire create_node timed out".to_string(),
            )),
        }
    }

    fn update_node_name(
        &mut self,
        id: DeviceId,
        new_name: &str,
    ) -> Result<NameUpdateOutcome, AudioBackendError> {
        let (ack_tx, ack_rx) = mpsc::channel();
        self.sender
            .send(PwControlCommand::UpdateNodeName {
                id,
                new_name: new_name.to_string(),
                ack: ack_tx,
            })
            .map_err(|_| {
                AudioBackendError::BackendUnavailable("voxid-pw-loop closed".to_string())
            })?;
        match ack_rx.recv_timeout(OP_TIMEOUT) {
            Ok(Ok(outcome)) => Ok(outcome),
            Ok(Err(err)) => Err(AudioBackendError::IpcError(err)),
            Err(_) => Err(AudioBackendError::IpcError(
                "PipeWire update_node_name timed out".to_string(),
            )),
        }
    }

    fn set_node_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<(), AudioBackendError> {
        let (ack_tx, ack_rx) = mpsc::channel();
        self.sender
            .send(PwControlCommand::SetNodeEnabled {
                id,
                enabled,
                ack: ack_tx,
            })
            .map_err(|_| {
                AudioBackendError::BackendUnavailable("voxid-pw-loop closed".to_string())
            })?;
        match ack_rx.recv_timeout(OP_TIMEOUT) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(AudioBackendError::IpcError(err)),
            Err(_) => Err(AudioBackendError::IpcError(
                "PipeWire set_node_enabled timed out".to_string(),
            )),
        }
    }

    fn remove_node(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
        let (ack_tx, ack_rx) = mpsc::channel();
        self.sender
            .send(PwControlCommand::RemoveNode { id, ack: ack_tx })
            .map_err(|_| {
                AudioBackendError::BackendUnavailable("voxid-pw-loop closed".to_string())
            })?;
        match ack_rx.recv_timeout(OP_TIMEOUT) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(AudioBackendError::IpcError(err)),
            Err(_) => Err(AudioBackendError::IpcError(
                "PipeWire remove_node timed out".to_string(),
            )),
        }
    }

    fn drain_warnings(&mut self) -> Vec<String> {
        if let Ok(mut guard) = self.warnings.lock() {
            guard.drain(..).collect()
        } else {
            Vec::new()
        }
    }

    fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        let (ack_tx, ack_rx) = mpsc::channel();
        if self
            .sender
            .send(PwControlCommand::Shutdown { ack: ack_tx })
            .is_ok()
        {
            let _ = ack_rx.recv_timeout(SHUTDOWN_TIMEOUT);
        }
        self.connected.store(false, Ordering::Release);
        self.loop_owner.stop_and_detach();
    }
}

impl Drop for NativePipeWireDriver {
    fn drop(&mut self) {
        self.shutdown();
    }
}
