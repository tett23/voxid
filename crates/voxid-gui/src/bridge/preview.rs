//! Preview playback of the `Assets` tab and the foley waveform editor
//! (docs/adr/0230-daemon-asset-preview-over-ipc.md).
//!
//! The daemon plays files by path. An unsaved foley edit is written to a
//! temporary WAV on its own thread first, and `poll_ipc` sends the path once the
//! file is complete. On `wasm32` the in-process runtime plays the clip instead.

#[cfg(not(target_family = "wasm"))]
use super::daemon_poll::PollKind;
use super::*;

#[cfg(not(target_family = "wasm"))]
use std::io::Write as _;
#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(not(target_family = "wasm"))]
use std::sync::mpsc::{Receiver, TryRecvError};
#[cfg(not(target_family = "wasm"))]
use std::time::SystemTime;

use voxid::engine::{PreviewPhase, PreviewSnapshot};

#[cfg(not(target_family = "wasm"))]
const OLD_DAEMON_MESSAGE: &str =
    "デーモンが古いため試聴できません。トレイの Restart Daemon でデーモンを再起動してください";
#[cfg(not(target_family = "wasm"))]
const MONITOR_UNAVAILABLE_MESSAGE: &str =
    "モニターの出力先が使えないため、試聴の音は聞こえません。モニターのデバイスを確かめてください";
/// Age at which a temporary file left by a crashed GUI is removed.
#[cfg(not(target_family = "wasm"))]
const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);
#[cfg(not(target_family = "wasm"))]
const WRITE_CHUNK_BYTES: usize = 1 << 20;

/// Changes of the preview since the last [`GuiEngineBridge::take_preview_events`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewEvents {
    /// The preview is over without a stop from this GUI.
    pub ended: bool,
    /// Text for `last_error`: a failure, or the notice that the monitor reaches no device.
    pub message: Option<String>,
}

/// Playhead of a preview: the last reported cursor advanced by the time since the report,
/// never past the end (root ADR 0230 `I12`).
#[must_use]
pub fn preview_playhead_frames(
    snapshot: &PreviewSnapshot,
    since_report: std::time::Duration,
    sample_rate_hz: u32,
) -> u64 {
    if snapshot.phase != PreviewPhase::Playing {
        return 0;
    }
    let advanced = since_report.as_micros() * u128::from(sample_rate_hz) / 1_000_000;
    u64::try_from(advanced)
        .unwrap_or(u64::MAX)
        .saturating_add(snapshot.cursor_frames)
        .min(snapshot.total_frames)
}

#[cfg(not(target_family = "wasm"))]
#[derive(Default)]
pub(super) struct PreviewClient {
    active: Option<ActivePreview>,
    events: PreviewEvents,
}

#[cfg(not(target_family = "wasm"))]
struct ActivePreview {
    stage: Stage,
    temp: Option<TempFile>,
    monitor_notice_shown: bool,
}

#[cfg(not(target_family = "wasm"))]
enum Stage {
    Writing(Receiver<Result<(), String>>),
    InDaemon {
        snapshot: PreviewSnapshot,
        received_at: Instant,
        polled_at: Instant,
    },
}

/// Temporary WAV of a foley preview. Dropping it cancels the writer and removes the file.
#[cfg(not(target_family = "wasm"))]
struct TempFile {
    path: PathBuf,
    cancelled: Arc<AtomicBool>,
    writer: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(target_family = "wasm"))]
impl TempFile {
    /// Starts writing `clip` under `dir`; the receiver gets the result when the file is complete.
    fn write(
        dir: PathBuf,
        clip: DecodedAudioClip,
    ) -> Result<(Self, Receiver<Result<(), String>>), String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // A crashed GUI with the same process id may have left files; skip their names.
        let path = loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let candidate = dir.join(format!("{}-{n}.wav", std::process::id()));
            if !candidate.exists() {
                break candidate;
            }
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let writer = std::thread::Builder::new()
            .name("voxid-preview-write".to_string())
            .spawn({
                let path = path.clone();
                let cancelled = Arc::clone(&cancelled);
                move || {
                    let result = write_temp_wav(&dir, &path, &clip, &cancelled)
                        .map_err(|err| format!("試聴用の一時ファイルを書き込めません: {err}"));
                    // `TempFile::drop` sets the flag before it removes the file, so whichever
                    // side comes last removes it.
                    if result.is_err() || cancelled.load(Ordering::SeqCst) {
                        let _ = std::fs::remove_file(&path);
                    }
                    let _ = tx.send(result);
                }
            })
            .map_err(|err| format!("試聴用の一時ファイルを書き込めません: {err}"))?;
        let temp = Self {
            path,
            cancelled,
            writer: Some(writer),
        };
        Ok((temp, rx))
    }

    /// Removes the file even if its writer is still running, for use before the process exits.
    fn remove_blocking(mut self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

#[cfg(not(target_family = "wasm"))]
impl Drop for TempFile {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(not(target_family = "wasm"))]
fn write_temp_wav(
    dir: &Path,
    path: &Path,
    clip: &DecodedAudioClip,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    voxid::engine::ensure_private_dir(dir).map_err(|err| err.to_string())?;
    vfs::remove_stale_wav_files(dir, STALE_TEMP_AGE, SystemTime::now());
    if cancelled.load(Ordering::SeqCst) {
        return Ok(());
    }
    let bytes = voxid::engine::audio_edit::encode_wav_f32_stereo(&clip.frames, clip.sample_rate_hz)
        .map_err(|err| err.to_string())?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|err| err.to_string())?;
    for chunk in bytes.chunks(WRITE_CHUNK_BYTES) {
        if cancelled.load(Ordering::SeqCst) {
            return Ok(());
        }
        file.write_all(chunk).map_err(|err| err.to_string())?;
    }
    Ok(())
}

impl GuiEngineBridge {
    /// Previews the audio file at `path`, replacing any current preview.
    pub fn start_asset_preview(&mut self, path: &Path) -> Result<(), String> {
        let _ = self.stop_foley_preview();
        if self.runtime.is_some() {
            let clip = self
                .decode_audio_file_for_editor(path)
                .map_err(|err| err.to_string())?;
            return self.load_preview_in_process(clip);
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let path = std::path::absolute(path).map_err(|err| err.to_string())?;
            self.send_preview_play(&path, None)
        }
        #[cfg(target_family = "wasm")]
        Ok(())
    }

    /// Previews an unsaved foley edit, replacing any current preview (ADR 0063, root ADR 0230).
    ///
    /// Returns before the temporary file is written; `poll_ipc` asks the daemon to play it.
    pub fn load_foley_preview_clip(&mut self, clip: DecodedAudioClip) -> Result<(), String> {
        let _ = self.stop_foley_preview();
        if self.runtime.is_some() {
            return self.load_preview_in_process(clip);
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let dir = std::path::absolute(self.runtime_dir.join("preview"))
                .map_err(|err| err.to_string())?;
            let (temp, written) = TempFile::write(dir, clip)?;
            self.preview.active = Some(ActivePreview {
                stage: Stage::Writing(written),
                temp: Some(temp),
                monitor_notice_shown: false,
            });
        }
        Ok(())
    }

    fn load_preview_in_process(&mut self, clip: DecodedAudioClip) -> Result<(), String> {
        self.runtime.as_mut().map_or(Ok(()), |rt| {
            rt.send_command(EngineCommand::LoadPreviewClip {
                clip,
                auto_play: true,
            })
            .map_err(|err| err.to_string())
        })
    }

    /// Stops the preview of this GUI; sends nothing when there is none in the daemon.
    pub fn stop_foley_preview(&mut self) -> Result<(), String> {
        if let Some(rt) = &mut self.runtime {
            return rt
                .send_command(EngineCommand::StopPreview)
                .map_err(|err| err.to_string());
        }
        #[cfg(not(target_family = "wasm"))]
        {
            self.preview.events = PreviewEvents::default();
            if let Some(active) = self.preview.active.take()
                && let Stage::InDaemon { snapshot, .. } = &active.stage
            {
                let preview_id = snapshot.preview_id;
                let stop = IpcRequest::PreviewStop { preview_id };
                self.request_preview(&stop)?;
            }
        }
        Ok(())
    }

    /// Same as [`Self::stop_foley_preview`] for a daemon that does not answer: a thread sends the
    /// request. The daemon ignores it when another preview has begun.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn stop_foley_preview_without_waiting(&mut self) {
        self.preview.events = PreviewEvents::default();
        self.poll.forget(PollKind::Preview);
        if let Some(active) = self.preview.active.take()
            && let Stage::InDaemon { snapshot, .. } = &active.stage
        {
            let stop = IpcRequest::PreviewStop {
                preview_id: snapshot.preview_id,
            };
            let endpoint = self.endpoint.clone();
            // Without a thread the daemon plays the preview to its end.
            let _ = std::thread::Builder::new()
                .name("voxid-preview-stop".to_string())
                .spawn(move || voxid::engine::send_ipc_request(&endpoint, &stop));
        }
    }

    /// Returns the preview playhead in frames.
    #[must_use]
    pub fn foley_preview_cursor_frames(&self) -> u64 {
        if let Some(rt) = &self.runtime {
            return rt.preview_cursor_frames();
        }
        #[cfg(not(target_family = "wasm"))]
        if let Some(ActivePreview {
            stage:
                Stage::InDaemon {
                    snapshot,
                    received_at,
                    ..
                },
            ..
        }) = &self.preview.active
        {
            return preview_playhead_frames(
                snapshot,
                received_at.elapsed(),
                self.config.audio.sample_rate,
            );
        }
        0
    }

    /// Returns `true` from the start of a preview, including writing and decoding, to its end.
    #[must_use]
    pub fn is_foley_preview_playing(&self) -> bool {
        if let Some(rt) = &self.runtime {
            return rt.is_preview_playing();
        }
        #[cfg(not(target_family = "wasm"))]
        {
            self.preview.active.is_some()
        }
        #[cfg(target_family = "wasm")]
        false
    }

    /// Takes the preview changes that `poll_ipc` and the start of a preview recorded.
    pub fn take_preview_events(&mut self) -> PreviewEvents {
        #[cfg(not(target_family = "wasm"))]
        {
            std::mem::take(&mut self.preview.events)
        }
        #[cfg(target_family = "wasm")]
        PreviewEvents::default()
    }
}

#[cfg(not(target_family = "wasm"))]
impl GuiEngineBridge {
    /// Sends the finished temporary file, or asks for the state every
    /// [`PREVIEW_POLL_INTERVAL`]; the question also keeps the daemon's lease alive.
    pub(super) fn poll_preview(&mut self, now: Instant) {
        let Some(active) = &mut self.preview.active else {
            return;
        };
        match &mut active.stage {
            Stage::Writing(written) => {
                let result = match written.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => {
                        Err("試聴用の一時ファイルを書き込めません".to_string())
                    }
                };
                let temp = active.temp.take();
                self.preview.active = None;
                let sent = result.and_then(|()| {
                    let path = temp.as_ref().map(|t| t.path.clone()).unwrap_or_default();
                    self.send_preview_play(&path, temp)
                });
                if let Err(message) = sent {
                    self.fail_preview(message);
                }
            }
            Stage::InDaemon {
                snapshot,
                polled_at,
                ..
            } => {
                let due = now.saturating_duration_since(*polled_at) >= PREVIEW_POLL_INTERVAL;
                if due {
                    *polled_at = now;
                }
                let preview_id = snapshot.preview_id;
                let answer = self.exchange(PollKind::Preview, due, || IpcRequest::PreviewStatus {
                    preview_id,
                });
                match answer.map(preview_snapshot) {
                    Some(Ok(snapshot)) => self.apply_preview_snapshot(snapshot),
                    Some(Err(message)) => self.fail_preview(message),
                    None => {}
                }
            }
        }
    }

    /// Stops the preview and removes its temporary file before the GUI exits.
    pub(super) fn shutdown_preview(&mut self) {
        let temp = self
            .preview
            .active
            .as_mut()
            .and_then(|active| active.temp.take());
        if self.preview.active.is_some() {
            let _ = self.stop_foley_preview();
        }
        if let Some(temp) = temp {
            temp.remove_blocking();
        }
    }

    /// Asks the daemon to play `path`. On failure `temp` is dropped, which removes the file.
    fn send_preview_play(&mut self, path: &Path, temp: Option<TempFile>) -> Result<(), String> {
        let path = path
            .to_str()
            .ok_or_else(|| format!("試聴できないパスです: {}", path.display()))?
            .to_string();
        let play = IpcRequest::PreviewPlay { path };
        let snapshot = self.request_preview(&play)?;
        let now = Instant::now();
        self.preview.active = Some(ActivePreview {
            stage: Stage::InDaemon {
                snapshot: snapshot.clone(),
                received_at: now,
                polled_at: now,
            },
            temp,
            monitor_notice_shown: false,
        });
        self.apply_preview_snapshot(snapshot);
        Ok(())
    }

    fn apply_preview_snapshot(&mut self, new: PreviewSnapshot) {
        let Some(active) = &mut self.preview.active else {
            return;
        };
        if !new.monitor_audible && !active.monitor_notice_shown {
            active.monitor_notice_shown = true;
            self.preview.events.message = Some(MONITOR_UNAVAILABLE_MESSAGE.to_string());
        }
        // After `Loading` the daemon holds the samples in memory.
        if new.phase != PreviewPhase::Loading {
            active.temp = None;
        }
        match new.phase {
            PreviewPhase::Loading | PreviewPhase::Playing => {
                if let Stage::InDaemon {
                    snapshot,
                    received_at,
                    ..
                } = &mut active.stage
                {
                    *snapshot = new;
                    *received_at = Instant::now();
                }
            }
            PreviewPhase::Ended | PreviewPhase::Stopped => {
                self.preview.active = None;
                self.preview.events.ended = true;
            }
            PreviewPhase::Failed => {
                let message = new
                    .error
                    .unwrap_or_else(|| "ファイルを再生できません".to_string());
                self.fail_preview(message);
            }
        }
    }

    fn fail_preview(&mut self, message: String) {
        self.preview.active = None;
        self.preview.events = PreviewEvents {
            ended: true,
            message: Some(message),
        };
    }

    fn request_preview(&mut self, req: &IpcRequest) -> Result<PreviewSnapshot, String> {
        // The answer to an earlier question is about the preview that `req` replaces or stops.
        self.poll.forget(PollKind::Preview);
        let answer = self.send_attached_request(req);
        if let Err(err) = &answer {
            self.observe_ipc_error(err);
        }
        preview_snapshot(answer)
    }
}

#[cfg(not(target_family = "wasm"))]
fn preview_snapshot(answer: Result<IpcResponse, EngineError>) -> Result<PreviewSnapshot, String> {
    match answer {
        Ok(IpcResponse::Preview(snapshot)) => Ok(snapshot),
        Ok(IpcResponse::Error { code, .. }) if code == "invalid_request" => {
            Err(OLD_DAEMON_MESSAGE.to_string())
        }
        Ok(IpcResponse::Error { message, .. }) => Err(message),
        Ok(_) => Err("unexpected IPC response to a preview request".to_string()),
        Err(err) => Err(err.to_string()),
    }
}
