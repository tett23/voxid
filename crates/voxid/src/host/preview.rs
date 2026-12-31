//! Preview playback owned by the daemon: decodes one file at a time on its own
//! thread and plays it through the non-persistent preview slot of the audio
//! graph (docs/adr/0230-daemon-asset-preview-over-ipc.md).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::backend::SAMPLE_RATE_HZ;
use crate::engine::{
    AudioEngineRuntime, EngineCommand, IpcResponse, PreviewPhase, PreviewSnapshot,
};
use crate::file_source::{
    AudioFileDecoder, DecodedAudioClip, SUPPORTED_AUDIO_EXTENSIONS, SymphoniaAudioDecoder,
    is_supported_audio_path,
};
use crate::io::{AudioIoDriver, PlatformAudioIoDriver};
use crate::telemetry::IoClockMode;

/// A preview stops when no `PreviewPlay` or `PreviewStatus` for it arrives for this long.
pub(super) const PREVIEW_LEASE: Duration = Duration::from_secs(5);

type DecodeResult = Result<DecodedAudioClip, String>;
type DecodeFn = Arc<dyn Fn(&Path) -> DecodeResult + Send + Sync>;

/// The latest accepted preview. It stays after its end so a client that asks late still
/// learns the outcome.
struct Session {
    id: u64,
    phase: PreviewPhase,
    renewed_at: Instant,
    total_frames: u64,
    /// Decoded clip that the command queue has not accepted yet.
    ready: Option<DecodedAudioClip>,
    error: Option<String>,
}

impl Session {
    fn is_live(&self) -> bool {
        matches!(self.phase, PreviewPhase::Loading | PreviewPhase::Playing)
    }
}

/// The single preview of the daemon.
pub(super) struct PreviewHost {
    decode: DecodeFn,
    next_id: u64,
    session: Option<Session>,
    /// Latest request waiting for the running decode to finish.
    queued: Option<(u64, PathBuf)>,
    decoding: Option<(u64, Receiver<DecodeResult>)>,
    /// The preview slot still holds a clip that must be replaced with an empty one.
    release_pending: bool,
    /// `LoadPreviewClip` commands sent so far. Nothing else in the daemon sends them, so the
    /// audio thread has taken the latest one when `preview_load_seq` reaches this count.
    sent_loads: u64,
}

impl PreviewHost {
    /// Ids start at the current Unix time in milliseconds, so an id issued before a daemon
    /// restart never names a preview of the new daemon.
    pub(super) fn new() -> Self {
        let first_id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
            .unwrap_or(1);
        Self::with_decoder(first_id, Arc::new(decode_regular_file))
    }

    fn with_decoder(first_id: u64, decode: DecodeFn) -> Self {
        Self {
            decode,
            next_id: first_id,
            session: None,
            queued: None,
            decoding: None,
            release_pending: false,
            sent_loads: 0,
        }
    }

    /// Accepts a new preview without touching the file system.
    pub(super) fn play(&mut self, path: &str, audible: bool, now: Instant) -> IpcResponse {
        let path = Path::new(path);
        if !path.is_absolute() {
            return IpcResponse::Error {
                code: "preview_invalid_path".to_string(),
                message: format!("preview path must be absolute: `{}`", path.display()),
            };
        }
        if !is_supported_audio_path(path) {
            return IpcResponse::Error {
                code: "preview_unsupported_format".to_string(),
                message: format!(
                    "unsupported preview format `{}`; expected one of: {}",
                    path.display(),
                    SUPPORTED_AUDIO_EXTENSIONS.join(", ")
                ),
            };
        }
        self.finish(PreviewPhase::Stopped, None);
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.session = Some(Session {
            id,
            phase: PreviewPhase::Loading,
            renewed_at: now,
            total_frames: 0,
            ready: None,
            error: None,
        });
        self.queued = Some((id, path.to_path_buf()));
        self.start_queued_decode();
        self.snapshot(id, 0, audible)
    }

    pub(super) fn stop(&mut self, id: u64, audible: bool) -> IpcResponse {
        if self.session.as_ref().is_some_and(|s| s.id == id) {
            self.finish(PreviewPhase::Stopped, None);
        }
        self.snapshot(id, 0, audible)
    }

    pub(super) fn status(
        &mut self,
        id: u64,
        runtime: &AudioEngineRuntime,
        audible: bool,
        now: Instant,
    ) -> IpcResponse {
        self.observe_end(runtime);
        if let Some(session) = self.session.as_mut().filter(|s| s.id == id && s.is_live()) {
            session.renewed_at = now;
        }
        let cursor = if self.audio_thread_caught_up(runtime) {
            runtime.preview_cursor_frames()
        } else {
            0
        };
        self.snapshot(id, cursor, audible)
    }

    /// Advances the preview by one main-loop turn.
    pub(super) fn tick(&mut self, runtime: &mut AudioEngineRuntime, now: Instant) {
        let _ = runtime.drain_returned_clips();
        self.observe_end(runtime);
        self.collect_decode();
        if self.session.as_ref().is_some_and(|s| {
            s.is_live() && now.saturating_duration_since(s.renewed_at) > PREVIEW_LEASE
        }) {
            self.finish(PreviewPhase::Stopped, None);
        }
        self.start_queued_decode();
        self.send_clip(runtime);
    }

    /// Ends the current preview; does nothing when it has already ended.
    fn finish(&mut self, phase: PreviewPhase, error: Option<String>) {
        let Some(session) = self.session.as_mut().filter(|s| s.is_live()) else {
            return;
        };
        self.release_pending |= session.phase == PreviewPhase::Playing;
        session.phase = phase;
        session.error = error;
        session.ready = None;
        self.queued = None;
    }

    /// The audio graph is gone, and the next one has no clip and has counted no load
    /// (root ADR 0289).
    pub(super) fn audio_lost(&mut self) {
        self.finish(PreviewPhase::Stopped, None);
        self.release_pending = false;
        self.sent_loads = 0;
    }

    fn audio_thread_caught_up(&self, runtime: &AudioEngineRuntime) -> bool {
        runtime.preview_load_seq() >= self.sent_loads
    }

    /// `preview_playing` is also `false` before the audio thread takes the clip, so the end
    /// counts only after the load counter has caught up. The counter must be read first.
    fn observe_end(&mut self, runtime: &AudioEngineRuntime) {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.phase == PreviewPhase::Playing)
            && self.audio_thread_caught_up(runtime)
            && !runtime.is_preview_playing()
        {
            self.finish(PreviewPhase::Ended, None);
        }
    }

    fn start_queued_decode(&mut self) {
        if self.decoding.is_some() {
            return;
        }
        let Some((id, path)) = self.queued.take() else {
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let decode = Arc::clone(&self.decode);
        let spawned = std::thread::Builder::new()
            .name("voxid-preview-decode".to_string())
            .spawn(move || {
                let _ = tx.send(decode(&path));
            });
        match spawned {
            Ok(_) => self.decoding = Some((id, rx)),
            Err(err) => self.finish(
                PreviewPhase::Failed,
                Some(format!("failed to start the preview decoder: {err}")),
            ),
        }
    }

    /// Takes a finished decode and drops it when its preview is no longer the current one.
    fn collect_decode(&mut self) {
        let Some((id, rx)) = self.decoding.as_ref() else {
            return;
        };
        let id = *id;
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err("the preview decoder stopped unexpectedly".to_string())
            }
        };
        self.decoding = None;
        let Some(session) = self.session.as_mut().filter(|s| s.id == id && s.is_live()) else {
            return;
        };
        match result {
            Ok(clip) if clip.frames.is_empty() => self.finish(
                PreviewPhase::Failed,
                Some("audio file contains 0 frames of audio data".to_string()),
            ),
            Ok(clip) => {
                session.total_frames = clip.frames.len() as u64;
                session.ready = Some(clip);
            }
            Err(message) => self.finish(PreviewPhase::Failed, Some(message)),
        }
    }

    /// Sends the decoded clip, or an empty one that releases the finished clip. A full command
    /// queue leaves the state unchanged, so the next tick tries again.
    fn send_clip(&mut self, runtime: &mut AudioEngineRuntime) {
        let ready = self.session.as_ref().and_then(|s| s.ready.clone());
        let auto_play = ready.is_some();
        let clip = match ready {
            Some(clip) => clip,
            None if self.release_pending => DecodedAudioClip {
                sample_rate_hz: SAMPLE_RATE_HZ,
                frames: Arc::from(Vec::new()),
            },
            None => return,
        };
        if runtime
            .send_command(EngineCommand::LoadPreviewClip { clip, auto_play })
            .is_err()
        {
            return;
        }
        self.sent_loads += 1;
        self.release_pending = false;
        if auto_play && let Some(session) = self.session.as_mut() {
            session.ready = None;
            session.phase = PreviewPhase::Playing;
        }
    }

    fn snapshot(&self, id: u64, cursor_frames: u64, audible: bool) -> IpcResponse {
        let session = self.session.as_ref().filter(|s| s.id == id);
        let phase = session.map_or(PreviewPhase::Stopped, |s| s.phase);
        IpcResponse::Preview(PreviewSnapshot {
            preview_id: id,
            phase,
            cursor_frames: if phase == PreviewPhase::Playing {
                cursor_frames
            } else {
                0
            },
            total_frames: session.map_or(0, |s| s.total_frames),
            monitor_audible: audible,
            error: session.and_then(|s| s.error.clone()),
        })
    }
}

/// Decodes `path` after checking that it is a regular file: opening a pipe or a device could
/// block the decode thread forever.
fn decode_regular_file(path: &Path) -> DecodeResult {
    let meta = std::fs::metadata(path)
        .map_err(|err| format!("failed to read audio file `{}`: {err}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("`{}` is not a regular file", path.display()));
    }
    SymphoniaAudioDecoder
        .decode_stereo_48khz(path)
        .map_err(|err| err.to_string())
}

/// Whether the monitor bus, the only destination of a preview, reaches a device.
pub(super) fn monitor_audible(
    runtime: &AudioEngineRuntime,
    io_driver: Option<&PlatformAudioIoDriver>,
) -> bool {
    io_driver.is_some_and(|driver| {
        driver.is_running() && driver.stats().clock_mode != IoClockMode::TimerFallback
    }) && runtime
        .config()
        .monitor_device
        .as_deref()
        .is_some_and(|device| !device.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{OutputDevice, VoxidConfig};
    use crate::engine::RuntimeMode;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::mpsc::{Sender, channel};

    const BLOCK: usize = 64;

    fn runtime() -> AudioEngineRuntime {
        let mut cfg = VoxidConfig::default();
        cfg.outputs.push(OutputDevice::new("out", "Out"));
        AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap()
    }

    /// Runs one audio block and returns the monitor samples.
    fn block(runtime: &mut AudioEngineRuntime) -> Vec<[f32; 2]> {
        let mut out = vec![[0.0_f32; 2]; BLOCK];
        let mut monitor = vec![[0.0_f32; 2]; BLOCK];
        runtime.process_block(&[], &mut [out.as_mut_slice()], &mut monitor, BLOCK);
        monitor
    }

    fn clip(value: f32, frames: usize) -> DecodedAudioClip {
        DecodedAudioClip {
            sample_rate_hz: SAMPLE_RATE_HZ,
            frames: Arc::from(vec![[value, value]; frames]),
        }
    }

    /// Decoder whose calls block until the test answers them, one gate per file name.
    #[derive(Default)]
    struct GatedDecoder {
        gates: Mutex<HashMap<String, Receiver<DecodeResult>>>,
        calls: Mutex<Vec<String>>,
    }

    impl GatedDecoder {
        fn gate(&self, name: &str) -> Sender<DecodeResult> {
            let (tx, rx) = channel();
            self.gates.lock().unwrap().insert(name.to_string(), rx);
            tx
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn decode(&self, path: &Path) -> DecodeResult {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            self.calls.lock().unwrap().push(name.clone());
            let gate = self.gates.lock().unwrap().remove(&name).expect("gate");
            gate.recv().expect("the test answers every decode")
        }
    }

    fn gated_host() -> (PreviewHost, Arc<GatedDecoder>) {
        let decoder = Arc::new(GatedDecoder::default());
        let shared = Arc::clone(&decoder);
        let host = PreviewHost::with_decoder(100, Arc::new(move |path| shared.decode(path)));
        (host, decoder)
    }

    fn abs(name: &str) -> String {
        std::env::temp_dir().join(name).display().to_string()
    }

    fn snap(resp: IpcResponse) -> PreviewSnapshot {
        match resp {
            IpcResponse::Preview(snapshot) => snapshot,
            other => panic!("expected Preview, got {other:?}"),
        }
    }

    fn error_code(resp: IpcResponse) -> String {
        match resp {
            IpcResponse::Error { code, .. } => code,
            other => panic!("expected Error, got {other:?}"),
        }
    }

    /// Ticks until `done`; only the hand-over from the decode thread needs real time.
    fn tick_until(
        host: &mut PreviewHost,
        runtime: &mut AudioEngineRuntime,
        now: Instant,
        done: impl Fn(&PreviewHost) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            host.tick(runtime, now);
            if done(host) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn phase(host: &PreviewHost) -> PreviewPhase {
        host.session.as_ref().unwrap().phase
    }

    #[test]
    fn adr0230_i3_latest_play_wins_over_slow_decode() {
        let (mut host, decoder) = gated_host();
        let mut rt = runtime();
        let now = Instant::now();
        let (gate_a, _gate_b, gate_c) = (
            decoder.gate("a.wav"),
            decoder.gate("b.wav"),
            decoder.gate("c.wav"),
        );

        let a = snap(host.play(&abs("a.wav"), true, now)).preview_id;
        let b = snap(host.play(&abs("b.wav"), true, now)).preview_id;
        let c = snap(host.play(&abs("c.wav"), true, now)).preview_id;
        assert_eq!((b, c), (a + 1, a + 2));

        // A finishes late: its clip is dropped, and only then does C start decoding.
        gate_a.send(Ok(clip(0.1, 256))).unwrap();
        tick_until(&mut host, &mut rt, now, |h| {
            h.decoding.as_ref().is_some_and(|(id, _)| *id == c)
        });
        assert_eq!(phase(&host), PreviewPhase::Loading);
        assert!(block(&mut rt).iter().all(|f| f[0] == 0.0));

        gate_c.send(Ok(clip(0.3, 256))).unwrap();
        tick_until(&mut host, &mut rt, now, |h| {
            phase(h) == PreviewPhase::Playing
        });
        assert!(block(&mut rt).iter().all(|f| (f[0] - 0.3).abs() < 1e-6));
        assert_eq!(decoder.calls(), ["a.wav", "c.wav"], "B is never decoded");
        for old in [a, b] {
            let s = snap(host.status(old, &rt, true, now));
            assert_eq!(s.phase, PreviewPhase::Stopped);
        }
    }

    #[test]
    fn adr0230_i4_stale_id_does_not_touch_current_preview() {
        let (mut host, decoder) = gated_host();
        let mut rt = runtime();
        let t0 = Instant::now();
        decoder.gate("a.wav").send(Ok(clip(0.1, 256))).unwrap();
        decoder.gate("b.wav").send(Ok(clip(0.2, 4096))).unwrap();
        let a = snap(host.play(&abs("a.wav"), true, t0)).preview_id;
        tick_until(&mut host, &mut rt, t0, |h| {
            phase(h) == PreviewPhase::Playing
        });
        let b = snap(host.play(&abs("b.wav"), true, t0)).preview_id;
        tick_until(&mut host, &mut rt, t0, |h| {
            phase(h) == PreviewPhase::Playing
        });
        block(&mut rt);

        let later = t0 + PREVIEW_LEASE;
        for id in [a, 0, u64::MAX] {
            assert_eq!(snap(host.stop(id, true)).phase, PreviewPhase::Stopped);
            let s = snap(host.status(id, &rt, true, later));
            assert_eq!((s.phase, s.preview_id), (PreviewPhase::Stopped, id));
        }
        host.tick(&mut rt, later);
        assert_eq!(phase(&host), PreviewPhase::Playing);
        assert!(block(&mut rt).iter().all(|f| (f[0] - 0.2).abs() < 1e-6));

        // The stale status did not renew B's lease.
        host.tick(&mut rt, later + Duration::from_millis(1));
        assert_eq!(phase(&host), PreviewPhase::Stopped);
        // The last preview keeps reporting its own outcome.
        assert_eq!(
            snap(host.status(b, &rt, true, later)).phase,
            PreviewPhase::Stopped
        );
    }

    #[test]
    fn adr0230_i5_lease_expiry_stops_preview() {
        let (mut host, decoder) = gated_host();
        let mut rt = runtime();
        let t0 = Instant::now();
        let ms = Duration::from_millis(1);
        decoder.gate("a.wav").send(Ok(clip(0.1, 4096))).unwrap();
        let a = snap(host.play(&abs("a.wav"), true, t0)).preview_id;
        tick_until(&mut host, &mut rt, t0, |h| {
            phase(h) == PreviewPhase::Playing
        });
        block(&mut rt);

        host.tick(&mut rt, t0 + PREVIEW_LEASE);
        assert_eq!(phase(&host), PreviewPhase::Playing);

        // The loop paused past the lease, but the waiting status is handled before the tick.
        let t1 = t0 + PREVIEW_LEASE * 2;
        assert_eq!(
            snap(host.status(a, &rt, true, t1)).phase,
            PreviewPhase::Playing
        );
        host.tick(&mut rt, t1);
        assert_eq!(phase(&host), PreviewPhase::Playing);
        assert!(block(&mut rt)[0][0] != 0.0);

        host.tick(&mut rt, t1 + PREVIEW_LEASE + ms);
        assert_eq!(phase(&host), PreviewPhase::Stopped);
        assert!(block(&mut rt).iter().all(|f| f[0] == 0.0));

        // The lease also covers `Loading`.
        let gate_b = decoder.gate("b.wav");
        let _ = host.play(&abs("b.wav"), true, t1);
        host.tick(&mut rt, t1 + PREVIEW_LEASE + ms);
        assert_eq!(phase(&host), PreviewPhase::Stopped);
        gate_b.send(Ok(clip(0.2, 256))).unwrap();
        tick_until(&mut host, &mut rt, t1, |h| h.decoding.is_none());
        assert!(block(&mut rt).iter().all(|f| f[0] == 0.0));
    }

    #[test]
    fn adr0230_i6_play_returns_before_decode() {
        let (mut host, decoder) = gated_host();
        let mut rt = runtime();
        let now = Instant::now();
        // The gate is never answered before `play` and `tick` return.
        let gate = decoder.gate("missing.wav");
        let s = snap(host.play(&abs("missing.wav"), false, now));
        assert_eq!(s.phase, PreviewPhase::Loading);
        assert_eq!((s.cursor_frames, s.total_frames), (0, 0));
        assert!(!s.monitor_audible);
        host.tick(&mut rt, now);
        assert_eq!(
            snap(host.status(s.preview_id, &rt, true, now)).phase,
            PreviewPhase::Loading
        );
        gate.send(Err("no such file".to_string())).unwrap();
        tick_until(&mut host, &mut rt, now, |h| {
            phase(h) == PreviewPhase::Failed
        });
        let s = snap(host.status(s.preview_id, &rt, true, now));
        assert_eq!(s.error.as_deref(), Some("no such file"));
    }

    #[test]
    fn adr0230_i6_unreadable_files_fail_without_blocking() {
        let dir = std::env::temp_dir().join(format!("vx230-unreadable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("directory.wav")).unwrap();
        let mut wav =
            crate::engine::audio_edit::encode_wav_f32_stereo(&[[0.0, 0.0]], SAMPLE_RATE_HZ)
                .unwrap();
        // Cut the only frame and patch both RIFF sizes: a valid WAV with 0 frames.
        wav.truncate(wav.len() - 8);
        let data_at = wav.len() - 4;
        wav[data_at..].copy_from_slice(&0_u32.to_le_bytes());
        let riff = (wav.len() - 8) as u32;
        wav[4..8].copy_from_slice(&riff.to_le_bytes());
        std::fs::write(dir.join("empty.wav"), &wav).unwrap();
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut names = vec!["empty.wav", "missing.wav", "directory.wav"];
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let fifo = std::ffi::CString::new(dir.join("pipe.wav").as_os_str().as_bytes()).unwrap();
            // SAFETY: `fifo` is a valid NUL-terminated path.
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
            names.push("pipe.wav");
        }

        let mut host = PreviewHost::new();
        let mut rt = runtime();
        for name in names {
            let now = Instant::now();
            let path = dir.join(name).display().to_string();
            let id = snap(host.play(&path, true, now)).preview_id;
            tick_until(&mut host, &mut rt, now, |h| {
                phase(h) != PreviewPhase::Loading
            });
            let s = snap(host.status(id, &rt, true, now));
            assert_eq!(s.phase, PreviewPhase::Failed, "{name}");
            assert!(s.error.is_some_and(|e| !e.is_empty()), "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0230_i7_ended_only_after_audio_thread_consumed_clip() {
        for (frames, blocks) in [(1, 1), (BLOCK, 1), (BLOCK + 1, 2)] {
            let (mut host, decoder) = gated_host();
            let mut rt = runtime();
            let now = Instant::now();
            decoder.gate("a.wav").send(Ok(clip(0.1, frames))).unwrap();
            let id = snap(host.play(&abs("a.wav"), true, now)).preview_id;
            tick_until(&mut host, &mut rt, now, |h| {
                phase(h) == PreviewPhase::Playing
            });
            // Sent, but the audio thread has not run yet.
            for _ in 0..3 {
                host.tick(&mut rt, now);
                let s = snap(host.status(id, &rt, true, now));
                assert_eq!(s.phase, PreviewPhase::Playing);
                assert_eq!((s.cursor_frames, s.total_frames), (0, frames as u64));
            }
            for n in 1..=blocks {
                assert_eq!(phase(&host), PreviewPhase::Playing);
                block(&mut rt);
                let s = snap(host.status(id, &rt, true, now));
                if n < blocks {
                    assert_eq!(s.phase, PreviewPhase::Playing);
                    assert_eq!(s.cursor_frames, (n * BLOCK) as u64);
                }
            }
            host.tick(&mut rt, now);
            assert_eq!(phase(&host), PreviewPhase::Ended, "{frames} frames");
        }
    }

    #[test]
    fn adr0230_i8_clip_released_after_end_and_stop() {
        for stop in [false, true] {
            let (mut host, decoder) = gated_host();
            let mut rt = runtime();
            let now = Instant::now();
            let held = clip(0.1, BLOCK * 2);
            decoder.gate("a.wav").send(Ok(held.clone())).unwrap();
            let id = snap(host.play(&abs("a.wav"), true, now)).preview_id;
            tick_until(&mut host, &mut rt, now, |h| {
                phase(h) == PreviewPhase::Playing
            });
            block(&mut rt);
            assert_eq!(Arc::strong_count(&held.frames), 2);
            if stop {
                let _ = host.stop(id, true);
            } else {
                block(&mut rt);
            }
            host.tick(&mut rt, now);
            block(&mut rt);
            host.tick(&mut rt, now);
            assert_eq!(Arc::strong_count(&held.frames), 1, "stop={stop}");
        }
    }

    #[test]
    fn adr0230_i8_full_command_queue_is_retried() {
        let (mut host, decoder) = gated_host();
        let mut rt = runtime();
        let now = Instant::now();
        while rt
            .send_command(EngineCommand::SetMasterBypass(false))
            .is_ok()
        {}
        decoder.gate("a.wav").send(Ok(clip(0.1, BLOCK))).unwrap();
        let id = snap(host.play(&abs("a.wav"), true, now)).preview_id;
        tick_until(&mut host, &mut rt, now, |h| h.decoding.is_none());
        assert_eq!(phase(&host), PreviewPhase::Loading);
        block(&mut rt);
        host.tick(&mut rt, now);
        assert_eq!(phase(&host), PreviewPhase::Playing);
        assert!(block(&mut rt)[0][0] != 0.0);
        assert_eq!(
            snap(host.status(id, &rt, true, now)).phase,
            PreviewPhase::Ended
        );
    }

    #[test]
    fn adr0230_i9_rejects_relative_and_unsupported_paths() {
        let (mut host, decoder) = gated_host();
        let mut rt = runtime();
        let now = Instant::now();
        decoder.gate("a.wav").send(Ok(clip(0.1, 4096))).unwrap();
        let id = snap(host.play(&abs("a.wav"), true, now)).preview_id;
        tick_until(&mut host, &mut rt, now, |h| {
            phase(h) == PreviewPhase::Playing
        });
        block(&mut rt);
        for (path, code) in [
            (String::new(), "preview_invalid_path"),
            ("a.wav".to_string(), "preview_invalid_path"),
            ("../a.wav".to_string(), "preview_invalid_path"),
            (abs("noext"), "preview_unsupported_format"),
            (abs("notes.txt"), "preview_unsupported_format"),
        ] {
            assert_eq!(error_code(host.play(&path, true, now)), code, "{path}");
        }
        host.tick(&mut rt, now);
        assert_eq!(
            snap(host.status(id, &rt, true, now)).phase,
            PreviewPhase::Playing
        );
        assert!(block(&mut rt)[0][0] != 0.0);
        assert_eq!(decoder.calls(), ["a.wav"]);
    }
}
