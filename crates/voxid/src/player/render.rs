//! The thread that writes the streams (root ADR 0262). It waits for neither requests nor files.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{JoinHandle, Thread};
use std::time::Duration;

use super::sound::{Sound, SoundOp, SoundStatus};
use super::writer::StreamWriter;
use crate::engine::EngineError;
use crate::rt_workgroup::{RtScheduleConfig, RtScheduleOutcome};
use crate::stream_shm::{MAX_STREAMS, StreamKind, StreamRegion};

/// Pause while an operation waits for the daemon to leave the other face.
const SETTLE_PAUSE: Duration = Duration::from_millis(2);
/// Pause while something plays. Two seconds are written ahead.
const FILL_PAUSE: Duration = Duration::from_millis(20);
/// Pause while nothing plays. A command ends any pause.
const IDLE_PAUSE: Duration = Duration::from_secs(1);

enum Command {
    Connect(Arc<StreamRegion>),
    Disconnect,
    /// Kind of each stream that the daemon lists. The state of a stream that is not listed is
    /// dropped.
    List {
        kinds: [Option<StreamKind>; MAX_STREAMS],
        block_frames: u32,
        sample_rate_hz: u32,
    },
    Op {
        stream: usize,
        op: SoundOp,
    },
    Stop,
}

/// What the thread has done lately.
#[derive(Debug, Clone, Default)]
pub struct RenderStatus {
    /// State of each listed stream, and whether every operation has been written.
    pub streams: [Option<(SoundStatus, bool)>; MAX_STREAMS],
    pub schedule: RtScheduleOutcome,
    pub missed_frames: u64,
    pub clipped_starts: u64,
    pub late_switches: u64,
    pub last_error: Option<String>,
    applied_commands: u64,
}

pub struct Renderer {
    sent_commands: AtomicU64,
    commands: Sender<Command>,
    thread: Thread,
    handle: Option<JoinHandle<()>>,
    status: Arc<Mutex<RenderStatus>>,
}

impl Renderer {
    pub fn spawn() -> Result<Self, EngineError> {
        let (commands, rx) = channel();
        let status = Arc::new(Mutex::new(RenderStatus::default()));
        let shared = Arc::clone(&status);
        let handle = std::thread::Builder::new()
            .name("voxid-player-streams".to_string())
            .spawn(move || run(&rx, &shared))
            .map_err(|err| EngineError::Ipc(format!("start the stream writer: {err}")))?;
        Ok(Self {
            sent_commands: AtomicU64::new(0),
            commands,
            thread: handle.thread().clone(),
            handle: Some(handle),
            status,
        })
    }

    pub fn connect(&self, region: Arc<StreamRegion>) {
        self.send(Command::Connect(region));
    }

    /// Stops everything.
    pub fn disconnect(&self) {
        self.send(Command::Disconnect);
    }

    pub fn list(
        &self,
        kinds: [Option<StreamKind>; MAX_STREAMS],
        block_frames: u32,
        sample_rate_hz: u32,
    ) {
        self.send(Command::List {
            kinds,
            block_frames,
            sample_rate_hz,
        });
    }

    pub fn apply(&self, stream: usize, op: SoundOp) {
        self.send(Command::Op { stream, op });
    }

    #[must_use]
    pub fn status(&self) -> RenderStatus {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether `status` has every operation that was sent before.
    #[must_use]
    pub fn is_settled(&self, status: &RenderStatus) -> bool {
        status.applied_commands == self.sent_commands.load(Ordering::Relaxed)
            && status.streams.iter().flatten().all(|(_, settled)| *settled)
    }

    fn send(&self, command: Command) {
        self.sent_commands.fetch_add(1, Ordering::Relaxed);
        let _ = self.commands.send(command);
        self.thread.unpark();
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.send(Command::Stop);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct Streams {
    region: Option<Arc<StreamRegion>>,
    writers: [Option<(StreamKind, StreamWriter)>; MAX_STREAMS],
    block_frames: u32,
    sample_rate_hz: u32,
    last_error: Option<String>,
}

impl Streams {
    fn new() -> Self {
        Self {
            region: None,
            writers: std::array::from_fn(|_| None),
            block_frames: 0,
            sample_rate_hz: 0,
            last_error: None,
        }
    }

    fn apply(&mut self, command: Command) {
        match command {
            Command::Connect(region) => {
                *self = Self {
                    region: Some(region),
                    ..Self::new()
                }
            }
            Command::Disconnect | Command::Stop => *self = Self::new(),
            Command::List {
                kinds,
                block_frames,
                sample_rate_hz,
            } => {
                let is_new_rate = sample_rate_hz != self.sample_rate_hz;
                self.block_frames = block_frames;
                self.sample_rate_hz = sample_rate_hz;
                let Some(region) = &self.region else {
                    return;
                };
                for (index, (writer, kind)) in self.writers.iter_mut().zip(kinds).enumerate() {
                    let Some(stream) = region.stream(index) else {
                        continue;
                    };
                    match kind {
                        None => {
                            // The daemon gives a stream to another input only when it is idle.
                            stream.mark_idle();
                            *writer = None;
                        }
                        Some(kind) => {
                            let is_known = writer.as_ref().is_some_and(|(known, _)| *known == kind);
                            if !is_known || is_new_rate {
                                let sound = Sound::new(kind, sample_rate_hz);
                                *writer = Some((kind, StreamWriter::new(sound, &stream)));
                            }
                        }
                    }
                }
            }
            Command::Op { stream, op } => {
                if let Some(Some((_, writer))) = self.writers.get_mut(stream) {
                    writer.push(op);
                }
            }
        }
    }

    /// Works a little on every stream. Returns how long there is nothing more to do.
    fn step(&mut self) -> Duration {
        let Some(region) = &self.region else {
            return IDLE_PAUSE;
        };
        let mut pause = IDLE_PAUSE;
        for (index, writer) in self.writers.iter_mut().enumerate() {
            let (Some((_, writer)), Some(stream)) = (writer, region.stream(index)) else {
                continue;
            };
            let wanted = match writer.step(&stream, self.block_frames) {
                Ok(true) => Duration::ZERO,
                Ok(false) if !writer.is_settled() => SETTLE_PAUSE,
                Ok(false) if writer.is_idle() => IDLE_PAUSE,
                Ok(false) => FILL_PAUSE,
                Err(err) => {
                    self.last_error = Some(format!("stream {index}: {err:?}"));
                    FILL_PAUSE
                }
            };
            pause = pause.min(wanted);
        }
        pause
    }

    fn status(&self, schedule: RtScheduleOutcome) -> RenderStatus {
        let mut status = RenderStatus {
            schedule,
            last_error: self.last_error.clone(),
            ..RenderStatus::default()
        };
        for (index, writer) in self.writers.iter().enumerate() {
            let stream = self.region.as_ref().and_then(|region| region.stream(index));
            let (Some((_, writer)), Some(stream)) = (writer, stream) else {
                continue;
            };
            status.streams[index] = Some((writer.status(), writer.is_settled()));
            status.missed_frames += stream.header.underruns.load(Ordering::Relaxed);
            status.clipped_starts += stream.header.clipped_starts.load(Ordering::Relaxed);
            status.late_switches += stream.header.late_switches.load(Ordering::Relaxed);
        }
        status
    }
}

fn run(commands: &Receiver<Command>, shared: &Mutex<RenderStatus>) {
    // The same way as the thread that renders audio without a device.
    let config = RtScheduleConfig {
        block_frames: 960,
        ..RtScheduleConfig::default()
    };
    #[cfg(target_os = "macos")]
    let guard = crate::rt_workgroup::RtWorkgroupGuard::enter(
        crate::rt_workgroup::MacOsAudioWorkgroup::new(None),
        &config,
    );
    #[cfg(target_os = "windows")]
    let guard = crate::rt_workgroup::RtWorkgroupGuard::enter(
        crate::rt_workgroup::WindowsAudioWorkgroup::new(),
        &config,
    );
    #[cfg(target_os = "linux")]
    let guard = crate::rt_workgroup::enter_linux_timer(&config);
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let guard = crate::rt_workgroup::RtWorkgroupGuard::enter(
        crate::rt_workgroup::NoopAudioWorkgroup::new(),
        &config,
    );
    let mut streams = Streams::new();
    let mut applied = 0;
    loop {
        loop {
            match commands.try_recv() {
                Ok(Command::Stop) | Err(TryRecvError::Disconnected) => return,
                Ok(command) => {
                    streams.apply(command);
                    applied += 1;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        let mut pause = streams.step();
        match shared.try_lock() {
            Ok(mut shared) => {
                *shared = streams.status(guard.outcome());
                shared.applied_commands = applied;
            }
            // Someone reads the last state. They get this one soon.
            Err(_) => pause = pause.min(SETTLE_PAUSE),
        }
        if !pause.is_zero() {
            std::thread::park_timeout(pause);
        }
    }
}
