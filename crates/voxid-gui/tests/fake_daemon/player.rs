//! A player whose answers the test holds, refuses, or loses. It plays nothing.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use voxid::config::VoxidConfig;
use voxid::engine::{
    BgmPlaybackPhase, FaultReasonKind, FaultedDeviceEntry, IpcRequest, IpcResponse, IpcServer,
    PlaybackSnapshot, RuntimeLock, negotiate_hello_response, player_endpoint,
};
use voxid::player::config::{DeckSet, PlayerConfig};
use voxid::player::diff::with_items;
use voxid::player::edit::{EditDeck, ItemOp, PlayerEdit};
use voxid::player::request::{HttpState, PlayerLink, PlayerRequest, PlayerResponse, PlayerStatus};
use voxid::rt_workgroup::{RtScheduleMode, RtScheduleOutcome};

use super::{BGM, Commit, FOLEY, PATIENCE, SE, Shared, items};

/// The items of `config` as the player has them.
pub fn player_config(config: &VoxidConfig) -> PlayerConfig {
    PlayerConfig {
        decks: DeckSet::from_config(config),
        assets: config.assets.clone(),
        ..PlayerConfig::default()
    }
    .normalized()
}

#[derive(Default)]
pub struct PlayerShared {
    pub stop: AtomicBool,
    /// Changes get no answer until this is reset, and nothing else does either.
    pub holding: AtomicBool,
    /// No request gets an answer.
    pub silent: AtomicBool,
    pub is_held: AtomicBool,
    /// The daemon gives the player no streams.
    pub is_refused: AtomicBool,
    /// Missing are the files that do not exist.
    pub checks_files: AtomicBool,
    /// Applies the next change, but answers after this time.
    pub answer_after: Mutex<Option<Duration>>,
    /// Other than to apply and answer, in the order of the changes.
    pub changes: Mutex<VecDeque<Commit>>,
    pub config: Mutex<PlayerConfig>,
    pub config_path: Mutex<String>,
    pub revision: AtomicU64,
    /// Paths that are being read.
    pub loading: Mutex<Vec<String>>,
    /// Answer to the next playback requests, when they fail.
    pub playback_error: Mutex<Option<String>>,
    /// What came in and changes something, in order.
    pub received: Mutex<Vec<String>>,
    /// Answer to `PlaybackStatus`, which the player does not know when there is none.
    pub playing: Mutex<Option<PlaybackSnapshot>>,
    /// Questions about the playback and the queues.
    pub playback_questions: AtomicUsize,
    pub queue_questions: AtomicUsize,
}

impl PlayerShared {
    pub fn config(&self) -> PlayerConfig {
        self.config.lock().unwrap().clone()
    }

    pub fn received(&self) -> Vec<String> {
        self.received.lock().unwrap().clone()
    }

    pub fn change_by_another_client(&self, change: impl FnOnce(&mut PlayerConfig)) {
        change(&mut self.config.lock().unwrap());
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    fn wait_while(&self, flag: &AtomicBool) {
        while flag.load(Ordering::Relaxed) && !self.stop.load(Ordering::Relaxed) {
            sleep(Duration::from_millis(1));
        }
    }

    fn status(&self) -> PlayerStatus {
        PlayerStatus {
            version: voxid::VERSION.to_string(),
            build: None,
            pid: std::process::id(),
            config_path: self.config_path.lock().unwrap().clone(),
            config_revision: self.revision.load(Ordering::Relaxed),
            link: if self.is_refused.load(Ordering::Relaxed) {
                PlayerLink::Refused("version 2".to_string())
            } else {
                PlayerLink::Connected
            },
            http: HttpState::Off,
            http_token: None,
            active_profile: None,
            loading: self.loading.lock().unwrap().clone(),
            faults: self.faults(),
            unlocked_clips: 0,
            schedule: RtScheduleOutcome {
                mode: RtScheduleMode::Standard,
                fallback_reason: None,
            },
            missed_frames: 0,
            clipped_starts: 0,
            late_switches: 0,
            last_error: None,
        }
    }

    /// Every file under `/bad` and `/old` is missing, or those that do not exist.
    fn faults(&self) -> Vec<FaultedDeviceEntry> {
        let config = with_items(&VoxidConfig::default(), &self.config());
        [BGM, FOLEY, SE]
            .into_iter()
            .flat_map(|kind| {
                items(&config, kind)
                    .into_iter()
                    .map(move |item| (kind, item))
            })
            .filter(|(_, (_, path))| {
                if self.checks_files.load(Ordering::Relaxed) {
                    !Path::new(path).exists()
                } else {
                    path.starts_with("/old") || path.starts_with("/bad")
                }
            })
            .map(|(source_kind, (id, path))| FaultedDeviceEntry {
                device_id: id.clone(),
                display_name: id,
                source_kind,
                direction: None,
                driver_device: Some(path.clone()),
                reason_kind: FaultReasonKind::FileMissing,
                raw_error: format!("{path}: no such file"),
            })
            .collect()
    }

    fn change(&self, profile: Option<&str>, edit: &PlayerEdit) -> IpcResponse {
        self.received.lock().unwrap().push(name_of(edit));
        let plan = self.changes.lock().unwrap().pop_front();
        self.is_held
            .store(self.holding.load(Ordering::Relaxed), Ordering::Relaxed);
        self.wait_while(&self.holding);
        self.is_held.store(false, Ordering::Relaxed);
        let refusal = |message: String| IpcResponse::Error {
            code: "player_error".to_string(),
            message,
        };
        match plan {
            Some(Commit::CutWithoutApply) => Shared::cut(),
            Some(Commit::Refuse) => return refusal("refused by the test".to_string()),
            _ => {}
        }
        let next = match edit.apply(&self.config(), profile) {
            Ok(next) => next,
            Err(error) => return refusal(error.to_string()),
        };
        *self.config.lock().unwrap() = next.clone();
        self.revision.fetch_add(1, Ordering::Relaxed);
        if plan == Some(Commit::ApplyThenCut) {
            Shared::cut();
        }
        let delay = self.answer_after.lock().unwrap().take();
        sleep(delay.unwrap_or_default());
        IpcResponse::Player(PlayerResponse::Config(Box::new(next)))
    }

    fn playback(&self, request: String) -> IpcResponse {
        self.received.lock().unwrap().push(request);
        match self.playback_error.lock().unwrap().clone() {
            Some(message) => IpcResponse::Error {
                code: "player_error".to_string(),
                message,
            },
            None => IpcResponse::Ok,
        }
    }

    fn answer(&self, request: &IpcRequest) -> IpcResponse {
        self.wait_while(&self.silent);
        match request {
            IpcRequest::Hello { protocol_version } => {
                negotiate_hello_response(*protocol_version, None, 0)
            }
            IpcRequest::Player(PlayerRequest::Status) => {
                IpcResponse::Player(PlayerResponse::Status(Box::new(self.status())))
            }
            IpcRequest::Player(PlayerRequest::GetConfig) => {
                IpcResponse::Player(PlayerResponse::Config(Box::new(self.config())))
            }
            IpcRequest::Player(PlayerRequest::Edit { profile, edit }) => {
                self.change(profile.as_deref(), edit)
            }
            IpcRequest::PlaybackStatus => {
                self.playback_questions.fetch_add(1, Ordering::Relaxed);
                let playing = self.playing.lock().unwrap().clone();
                playing.map_or_else(
                    || IpcResponse::Error {
                        code: "invalid_request".to_string(),
                        message: "unknown variant `PlaybackStatus`".to_string(),
                    },
                    IpcResponse::Playback,
                )
            }
            IpcRequest::SeQueueStatus { .. } => {
                self.queue_questions.fetch_add(1, Ordering::Relaxed);
                IpcResponse::SeQueueStatus(Vec::new())
            }
            IpcRequest::BgmPlay { .. } => self.playback("play bgm".to_string()),
            IpcRequest::BgmSwitch { track_id, .. } => {
                self.playback(format!("switch bgm {track_id}"))
            }
            IpcRequest::BgmStop { .. } => self.playback("stop bgm".to_string()),
            IpcRequest::FoleyPlay { track_id, playing } => {
                self.playback(format!("foley {track_id} {playing}"))
            }
            IpcRequest::SeEnqueue {
                button_or_asset_id, ..
            } => self.playback(format!("pad {button_or_asset_id}")),
            IpcRequest::SeClearQueue { queue_id } => self.playback(format!("clear {queue_id}")),
            other => panic!("the player gets {other:?}"),
        }
    }
}

fn name_of(edit: &PlayerEdit) -> String {
    fn op<T>(op: &ItemOp<T>) -> &'static str {
        match op {
            ItemOp::Add(_) => "add",
            ItemOp::Update(_) => "update",
            ItemOp::MoveTo(_) => "move",
            ItemOp::Remove => "remove",
        }
    }
    match edit {
        PlayerEdit::Track {
            deck: EditDeck::Bgm,
            id,
            op: change,
        } => format!("{} bgm {id}", op(change)),
        PlayerEdit::Track { id, op: change, .. } => format!("{} foley {id}", op(change)),
        PlayerEdit::SeButton { id, op: change } => format!("{} pad {id}", op(change)),
        PlayerEdit::SeQueue { id, op: change } => format!("{} queue {id}", op(change)),
        PlayerEdit::BgmDeck { .. } => "set bgm deck".to_string(),
        PlayerEdit::Assets(_) => "assets".to_string(),
        PlayerEdit::Profile { id, .. } => format!("profile {id}"),
    }
}

pub struct FakePlayer {
    pub shared: Arc<PlayerShared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakePlayer {
    pub fn start(dir: &Path, config: PlayerConfig) -> Self {
        let shared = Arc::new(PlayerShared::default());
        *shared.config.lock().unwrap() = config;
        *shared.playing.lock().unwrap() = Some(PlaybackSnapshot {
            settled: true,
            bgm_phase: BgmPlaybackPhase::Playing,
            bgm_track_id: Some("1".to_string()),
            foley_playing: vec!["1".to_string()],
        });
        *shared.config_path.lock().unwrap() = dir.join("config.toml").display().to_string();
        let lock = RuntimeLock::acquire_player(dir).unwrap();
        let endpoint = player_endpoint(dir);
        let mut server = Some(IpcServer::bind(endpoint.clone()).unwrap());
        let thread = std::thread::spawn({
            let shared = Arc::clone(&shared);
            move || {
                let _lock = lock;
                while !shared.stop.load(Ordering::Relaxed) {
                    let current = server
                        .take()
                        .unwrap_or_else(|| IpcServer::bind(endpoint.clone()).unwrap());
                    // After a cut, the server is gone with its connections.
                    server = catch_unwind(AssertUnwindSafe(|| {
                        let _ = current.poll(|request| shared.answer(&request));
                        current
                    }))
                    .ok();
                    sleep(Duration::from_millis(1));
                }
            }
        });
        Self {
            shared,
            thread: Some(thread),
        }
    }

    pub fn answer_after(&self, delay: Duration) {
        *self.shared.answer_after.lock().unwrap() = Some(delay);
    }

    /// Has the player say that it plays this BGM track and nothing else.
    pub fn set_playing(&self, track: Option<&str>) {
        *self.shared.playing.lock().unwrap() = Some(PlaybackSnapshot {
            settled: true,
            bgm_phase: match track {
                Some(_) => BgmPlaybackPhase::Playing,
                None => BgmPlaybackPhase::Stopped,
            },
            bgm_track_id: track.map(str::to_string),
            foley_playing: Vec::new(),
        });
    }

    pub fn hold(&self) {
        self.shared.holding.store(true, Ordering::Relaxed);
    }

    pub fn release(&self) {
        self.shared.holding.store(false, Ordering::Relaxed);
    }

    pub fn plan(&self, changes: impl IntoIterator<Item = Commit>) {
        self.shared.changes.lock().unwrap().extend(changes);
    }

    pub fn is_holding_change(&self) -> bool {
        self.shared.is_held.load(Ordering::Relaxed)
    }

    pub fn wait_for(&self, request: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.shared.received().iter().any(|name| name == request) {
            assert!(
                Instant::now() < deadline,
                "{request} never arrives; {:?}",
                self.shared.received()
            );
            sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for FakePlayer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if self.thread.take().unwrap().join().is_err() && !std::thread::panicking() {
            panic!("the fake player failed");
        }
    }
}
