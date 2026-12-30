//! Answers requests, and tells the other threads what to do (root ADR 0262).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::config::{DeckSet, PlayerConfig, load_player_config, save_player_config};
use super::edit::PlayerEdit;
use super::library::{FileState, Library};
use super::link::{Link, LinkEvent};
use super::migrate::migrate_files;
use super::render::{RenderStatus, Renderer};
use super::request::{
    HttpState, HttpToken, PlayerLink, PlayerRequest, PlayerResponse, PlayerStatus,
};
use super::sound::{ItemKey, SoundOp, SoundStatus, TrackItem};
use crate::clip_lock::{ClipLockCandidate, ClipLocks};
use crate::config::{AudioTrackConfig, BgmDeckConfig, BgmTransitionMode};
use crate::engine::{
    BgmPlaybackPhase, EngineError, FaultedDeviceEntry, FaultedSourceKind, IpcRequest, IpcResponse,
    IpcServer, LocalBridgeServer, PlaybackSnapshot, RuntimeLock, SeQueueStatusEntry,
    classify_fault_reason, negotiate_hello_response, player_endpoint,
};
use crate::file_source::AudioFileDecoder;
use crate::fs::{CONFIG_LOCK_WAIT, ConfigLock};
use crate::stream_shm::{DeckTable, StreamKind, StreamRegion};

/// How often the table of the daemon is read while connected.
const TABLE_INTERVAL: Duration = Duration::from_millis(20);
/// How often the other threads are looked at while not connected.
const IDLE_INTERVAL: Duration = Duration::from_millis(100);

pub struct PlayerOptions {
    pub config_path: PathBuf,
    /// Where the daemon and the player have their locks and sockets.
    pub runtime_dir: PathBuf,
    /// Waits while another player runs, as a service does (root ADR 0242).
    pub wait_for_lock: bool,
    pub decoder: Arc<dyn AudioFileDecoder>,
    /// Holds clips in physical memory, where the system allows it (root ADR 0250).
    pub clip_locks: Option<ClipLocks>,
}

/// Runs the player until `stop` is set or a client asks it to end.
pub fn run(options: PlayerOptions, stop: &AtomicBool) -> Result<(), EngineError> {
    let PlayerOptions {
        config_path,
        runtime_dir,
        wait_for_lock,
        decoder,
        clip_locks,
    } = options;
    let _lock = if wait_for_lock {
        let notify = || eprintln!("voxid: another player is running; waiting for it to exit");
        match RuntimeLock::acquire_player_or_wait(&runtime_dir, stop, notify)? {
            Some(lock) => lock,
            None => return Ok(()),
        }
    } else {
        RuntimeLock::acquire_player(&runtime_dir).map_err(|err| match err {
            EngineError::AlreadyRunning => {
                EngineError::Ipc("another player is already running".to_string())
            }
            err => err,
        })?
    };
    let moved = migrate_files(&config_path, CONFIG_LOCK_WAIT)
        .map_err(|err| EngineError::InvalidConfig(err.to_string()))?;
    for notice in moved.notices() {
        eprintln!("voxid: {notice}");
    }
    let config = moved.player;
    let server = IpcServer::bind(player_endpoint(&runtime_dir))?;
    let mut service = Service {
        config_path,
        config,
        config_revision: 0,
        table: None,
        bgm: None,
        library: Library::spawn(decoder, clip_locks)?,
        renderer: Renderer::spawn()?,
        region: None,
        link: PlayerLink::NotRunning,
        is_stopping: false,
        http: HttpState::Off,
        http_token: None,
        build: running_build(),
    };
    // Playback through the other ways goes on when the port is taken.
    let http = service.start_http();
    let link = Link::spawn(&runtime_dir)?;
    service.want_files();
    while !stop.load(Ordering::SeqCst) && !service.is_stopping {
        for event in link.events.try_iter() {
            service.follow_link(event);
        }
        service.follow_table();
        if service.library.poll() {
            service.send_lists();
            service.lock_clips();
        }
        if let Some(http) = &http {
            http.poll(|request| service.answer_http(&request));
        }
        let interval = if service.region.is_some() || http.is_some() {
            TABLE_INTERVAL
        } else {
            IDLE_INTERVAL
        };
        let ready = server.wait_for_readiness(interval, None).map(|_| ());
        let polled = server.poll(|request| service.answer(&request)).map(|_| ());
        if let Err(err) = ready.and(polled) {
            eprintln!("voxid: player: {err}");
            std::thread::sleep(interval);
        }
    }
    Ok(())
}

/// Defaults of the BGM deck. A request may change them until the player ends or its profile
/// changes, as in the daemon.
#[derive(Debug, Clone)]
struct BgmDefaults {
    active_track_id: Option<String>,
    mode: BgmTransitionMode,
    fade_seconds: f32,
}

impl BgmDefaults {
    fn of(deck: &BgmDeckConfig) -> Self {
        Self {
            active_track_id: deck.active_track_id.clone(),
            mode: deck.transition_mode,
            fade_seconds: deck.fade_seconds,
        }
    }
}

struct Service {
    config_path: PathBuf,
    config: PlayerConfig,
    config_revision: u64,
    /// What the daemon said last, with the generation of the table.
    table: Option<(u64, DeckTable)>,
    bgm: Option<BgmDefaults>,
    library: Library,
    renderer: Renderer,
    region: Option<Arc<StreamRegion>>,
    link: PlayerLink,
    is_stopping: bool,
    http: HttpState,
    http_token: Option<HttpToken>,
    build: Option<String>,
}

type Answer<T> = Result<T, String>;

impl Service {
    fn active_profile(&self) -> Option<&str> {
        let (_, table) = self.table.as_ref()?;
        table.active_profile.as_deref()
    }

    /// Items of the profile in use. `None` when the player does not know the profile yet.
    fn decks(&self) -> Option<&DeckSet> {
        self.config.decks_of(self.active_profile())
    }

    fn bgm(&self) -> BgmDefaults {
        self.bgm.clone().unwrap_or_else(|| {
            let deck = self.decks().map(|decks| decks.bgm_deck.clone());
            BgmDefaults::of(&deck.unwrap_or_default())
        })
    }

    fn follow_link(&mut self, event: LinkEvent) {
        // Everything stops, and nothing starts by itself when the daemon is back.
        self.renderer.disconnect();
        self.table = None;
        match event {
            LinkEvent::Connected(region) => {
                self.renderer.connect(Arc::clone(&region));
                self.region = Some(region);
                self.link = PlayerLink::Connected;
            }
            LinkEvent::Lost(link) => {
                self.region = None;
                self.link = link;
            }
        }
    }

    fn follow_table(&mut self) {
        let Some(region) = &self.region else {
            return;
        };
        let known = self.table.as_ref().map(|(generation, _)| *generation);
        if known == Some(region.table_generation()) {
            return;
        }
        let Some((generation, table)) = region.table() else {
            return;
        };
        let old = self.active_profile().map(str::to_string);
        self.renderer.list(
            table
                .streams
                .each_ref()
                .map(|owner| owner.as_ref().map(|(_, kind)| *kind)),
            table.block_frames,
            table.sample_rate_hz,
        );
        self.table = Some((generation, table));
        if self.decks().is_none() {
            self.reload();
        }
        if known.is_none() || self.active_profile() != old.as_deref() {
            self.bgm = None;
            self.want_files();
            self.lock_clips();
        }
        self.send_lists();
    }

    fn streams(&self) -> impl Iterator<Item = (usize, &str, StreamKind)> {
        let table = self.table.iter().flat_map(|(_, table)| &table.streams);
        table
            .enumerate()
            .filter_map(|(index, owner)| owner.as_ref().map(|(id, kind)| (index, &**id, *kind)))
    }

    /// Has the files of the profile in use read, the short ones first.
    fn want_files(&mut self) {
        let Some(decks) = self.config.decks_of(
            self.table
                .as_ref()
                .and_then(|(_, table)| table.active_profile.as_deref()),
        ) else {
            return;
        };
        let pads = decks.se_buttons.iter().map(|pad| pad.asset_path.as_str());
        let tracks = decks.foley_loops.tracks.iter();
        let tracks = tracks.chain(&decks.bgm_deck.tracks);
        let paths = pads.chain(tracks.map(|track| track.path.as_str()));
        self.library.want(paths);
    }

    fn send_lists(&self) {
        let Some(decks) = self.decks() else {
            // The profile is new. Its items come with an edit; the old ones must not go on.
            for (index, _, _) in self.streams() {
                self.renderer.apply(index, SoundOp::SetTracks(Vec::new()));
                self.renderer
                    .apply(index, set_pads(&DeckSet::default(), ""));
            }
            return;
        };
        for (index, id, kind) in self.streams() {
            let op = match kind {
                StreamKind::BgmDeck => SoundOp::SetTracks(self.tracks(&decks.bgm_deck.tracks)),
                StreamKind::FoleyLoops => {
                    SoundOp::SetTracks(self.tracks(&decks.foley_loops.tracks))
                }
                StreamKind::SeQueue => set_pads(decks, id),
            };
            self.renderer.apply(index, op);
        }
    }

    fn tracks(&self, tracks: &[AudioTrackConfig]) -> Vec<TrackItem> {
        let items = tracks.iter().map(|track| TrackItem {
            key: key(&track.id, &track.path),
            playback_mode: track.playback_mode,
            clip: match self.library.state(&track.path) {
                FileState::Ready(clip) => Some(clip),
                FileState::Loading | FileState::Failed(_) => None,
            },
        });
        items.collect()
    }

    /// Items with their files, in the order in which they are held in physical memory.
    fn items(&self) -> Vec<(FaultedSourceKind, &str, &str, &str)> {
        let Some(decks) = self.decks() else {
            return Vec::new();
        };
        let pads = decks.se_buttons.iter().map(|pad| {
            let (id, name, path) = (&*pad.id, &*pad.label, &*pad.asset_path);
            (FaultedSourceKind::SeButton, id, name, path)
        });
        let foley = decks.foley_loops.tracks.iter();
        let foley = foley.map(|track| (FaultedSourceKind::FoleyTrack, track));
        let bgm = decks.bgm_deck.tracks.iter();
        let bgm = bgm.map(|track| (FaultedSourceKind::BgmTrack, track));
        let tracks = foley
            .chain(bgm)
            .map(|(kind, track)| (kind, &*track.id, &*track.name, &*track.path));
        pads.chain(tracks).collect()
    }

    fn lock_clips(&self) {
        let candidates = self.items().into_iter().filter_map(|(kind, id, _, path)| {
            match self.library.state(path) {
                FileState::Ready(clip) => Some(ClipLockCandidate {
                    kind,
                    id: id.to_string(),
                    frames: clip.frames,
                }),
                FileState::Loading | FileState::Failed(_) => None,
            }
        });
        self.library.lock(candidates.collect());
    }

    /// Opens the port for playback, with the checks and limits of the port of the daemon.
    fn start_http(&mut self) -> Option<LocalBridgeServer> {
        let config = &self.config.http;
        if !config.enabled {
            return None;
        }
        match LocalBridgeServer::start_with_token(config.port, config.auth_token.as_deref()) {
            Ok(server) => {
                self.http = HttpState::Listening(server.local_addr().to_string());
                self.http_token = Some(server.auth_token().to_string().into());
                Some(server)
            }
            Err(err) => {
                eprintln!("voxid: player: {err}");
                self.http = HttpState::Failed(err.to_string());
                None
            }
        }
    }

    /// Answers playback only. Changes of the files and the end of the player need the socket, which
    /// only this user can open.
    fn answer_http(&mut self, request: &IpcRequest) -> IpcResponse {
        match request {
            IpcRequest::Status => self.answer(&IpcRequest::PlaybackStatus),
            _ if request.is_playback() => self.answer(request),
            _ => IpcResponse::Error {
                code: "not_playback".to_string(),
                message: "this port answers playback requests only".to_string(),
            },
        }
    }

    fn answer(&mut self, request: &IpcRequest) -> IpcResponse {
        let done = |result: Answer<()>| match result {
            Ok(()) => IpcResponse::Ok,
            Err(message) => IpcResponse::Error {
                code: "player_error".to_string(),
                message,
            },
        };
        match request {
            IpcRequest::Hello { protocol_version } => {
                negotiate_hello_response(*protocol_version, None, 0)
            }
            IpcRequest::Shutdown => {
                self.is_stopping = true;
                IpcResponse::Ok
            }
            IpcRequest::BgmPlay {
                track_id,
                mode,
                fade_seconds,
            } => done(self.bgm_play(track_id.as_deref(), *mode, *fade_seconds)),
            IpcRequest::BgmSwitch {
                track_id,
                mode,
                fade_seconds,
            } => done(self.bgm_play(Some(track_id), *mode, *fade_seconds)),
            IpcRequest::BgmStop { mode, fade_seconds } => done(self.bgm_stop(*mode, *fade_seconds)),
            IpcRequest::BgmSetFade { fade_seconds } => done(self.bgm_set_fade(*fade_seconds)),
            IpcRequest::FoleyPlay { track_id, playing } => {
                done(self.foley_play(track_id, *playing))
            }
            IpcRequest::SeEnqueue {
                queue_id,
                button_or_asset_id,
            } => done(self.se_enqueue(queue_id, button_or_asset_id)),
            IpcRequest::SeClearQueue { queue_id } => done(
                self.queue_stream(queue_id)
                    .map(|stream| self.renderer.apply(stream, SoundOp::SeClear)),
            ),
            IpcRequest::SeQueueStatus { queue_id } => match self.queues(queue_id.as_deref()) {
                Ok(queues) => IpcResponse::SeQueueStatus(queues),
                Err(message) => done(Err(message)),
            },
            IpcRequest::PlaybackStatus => IpcResponse::Playback(self.playback()),
            IpcRequest::Player(PlayerRequest::GetConfig) => {
                self.reload();
                self.config_answer()
            }
            IpcRequest::Player(PlayerRequest::Status) => {
                IpcResponse::Player(PlayerResponse::Status(Box::new(self.status())))
            }
            IpcRequest::Player(PlayerRequest::Edit { profile, edit }) => {
                match self.edit(profile.as_deref(), edit) {
                    Ok(()) => self.config_answer(),
                    Err(message) => done(Err(message)),
                }
            }
            _ => done(Err("the player does not answer this request".to_string())),
        }
    }

    fn config_answer(&self) -> IpcResponse {
        IpcResponse::Player(PlayerResponse::Config(Box::new(self.config.clone())))
    }

    /// Changes the file first, starting from what is in it now, because it may have been edited by
    /// hand.
    fn edit(&mut self, profile: Option<&str>, edit: &PlayerEdit) -> Answer<()> {
        let text = |err: crate::fs::FsError| err.to_string();
        let lock = ConfigLock::acquire(&self.config_path, CONFIG_LOCK_WAIT).map_err(text)?;
        let on_disk = load_player_config(&self.config_path).map_err(text)?;
        let current = on_disk.unwrap_or_else(|| self.config.clone());
        let next = edit
            .apply(&current, profile)
            .map_err(|err| err.to_string())?;
        save_player_config(&self.config_path, &next).map_err(text)?;
        drop(lock);
        self.take(next);
        Ok(())
    }

    /// Takes in what the migration of a front end or an editor has written. A file that cannot be
    /// read leaves everything as it is.
    fn reload(&mut self) {
        if let Ok(Some(config)) = load_player_config(&self.config_path)
            && config != self.config
        {
            self.take(config);
        }
    }

    fn take(&mut self, next: PlayerConfig) {
        let old_deck = self.decks().map(|decks| decks.bgm_deck.clone());
        self.config = next;
        self.config_revision += 1;
        let deck = self.decks().map(|decks| &decks.bgm_deck);
        let is_same = deck.zip(old_deck.as_ref()).is_some_and(|(new, old)| {
            new.active_track_id == old.active_track_id
                && new.transition_mode == old.transition_mode
                && new.fade_seconds == old.fade_seconds
        });
        if !is_same {
            self.bgm = None;
        }
        self.want_files();
        self.send_lists();
        self.lock_clips();
    }

    /// Stream of a deck, or the reason why it cannot play.
    fn stream(&self, matches: impl Fn(&str, StreamKind) -> bool, missing: &str) -> Answer<usize> {
        match &self.link {
            PlayerLink::Connected => {}
            PlayerLink::NotRunning => return Err("the voxid daemon is not running".to_string()),
            PlayerLink::Refused(reason) => {
                return Err(format!(
                    "the voxid daemon gives no audio streams ({reason}); restart it to update it"
                ));
            }
        }
        let found = self.streams().find(|(_, id, kind)| matches(id, *kind));
        found
            .map(|(index, _, _)| index)
            .ok_or_else(|| missing.to_string())
    }

    fn bgm_stream(&self) -> Answer<usize> {
        self.stream(
            |_, kind| kind == StreamKind::BgmDeck,
            "no enabled BGM Deck input configured",
        )
    }

    fn queue_stream(&self, queue_id: &str) -> Answer<usize> {
        let stream = self.stream(
            |id, kind| kind == StreamKind::SeQueue && id == queue_id,
            &format!("no enabled SeQueue input configured for queue `{queue_id}`"),
        )?;
        let decks = self.decks();
        if decks.is_some_and(|decks| decks.se_queues.iter().any(|queue| queue.id == queue_id)) {
            Ok(stream)
        } else {
            Err(format!("unknown SE queue `{queue_id}`"))
        }
    }

    fn check_file(&self, id: &str, path: &str) -> Answer<crate::file_source::DecodedAudioClip> {
        match self.library.state(path) {
            FileState::Ready(clip) => Ok(clip),
            FileState::Loading => Err(format!("`{id}` is still being read; try again soon")),
            FileState::Failed(error) => Err(format!("could not start `{id}`: {error}")),
        }
    }

    fn bgm_play(
        &mut self,
        track_id: Option<&str>,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    ) -> Answer<()> {
        let stream = self.bgm_stream()?;
        let mut bgm = self.bgm();
        if let Some(id) = track_id {
            bgm.active_track_id = Some(id.to_string());
        }
        let track = self.decks().zip(bgm.active_track_id.as_ref());
        let track = track.and_then(|(decks, id)| {
            let mut tracks = decks.bgm_deck.tracks.iter();
            tracks.find(|track| track.id == *id)
        });
        match (track, track_id) {
            (Some(track), _) => {
                self.check_file(&track.id, &track.path)?;
            }
            (None, Some(id)) => return Err(format!("unknown BGM track `{id}`")),
            (None, None) => {}
        }
        let track_id = track.map(|track| track.id.clone());
        bgm.mode = mode.unwrap_or(bgm.mode);
        bgm.fade_seconds =
            BgmDeckConfig::clamp_fade_seconds(fade_seconds.unwrap_or(bgm.fade_seconds));
        self.renderer.apply(
            stream,
            SoundOp::BgmPlay {
                track_id,
                mode: bgm.mode,
                fade_seconds: bgm.fade_seconds,
            },
        );
        self.bgm = Some(bgm);
        Ok(())
    }

    fn bgm_stop(&self, mode: Option<BgmTransitionMode>, fade_seconds: Option<f32>) -> Answer<()> {
        let stream = self.bgm_stream()?;
        let bgm = self.bgm();
        let fade = fade_seconds.unwrap_or(bgm.fade_seconds);
        self.renderer.apply(
            stream,
            SoundOp::BgmStop {
                mode: mode.unwrap_or(bgm.mode),
                fade_seconds: BgmDeckConfig::clamp_fade_seconds(fade),
            },
        );
        Ok(())
    }

    fn bgm_set_fade(&mut self, fade_seconds: f32) -> Answer<()> {
        self.bgm_stream()?;
        if !fade_seconds.is_finite() {
            return Err(format!("fade_seconds must be finite, got {fade_seconds}"));
        }
        self.bgm = Some(BgmDefaults {
            fade_seconds: BgmDeckConfig::clamp_fade_seconds(fade_seconds),
            ..self.bgm()
        });
        Ok(())
    }

    fn foley_play(&self, track_id: &str, playing: bool) -> Answer<()> {
        let stream = self.stream(
            |_, kind| kind == StreamKind::FoleyLoops,
            "no enabled Foley Loops input configured",
        )?;
        let mut tracks = self
            .decks()
            .into_iter()
            .flat_map(|decks| &decks.foley_loops.tracks);
        let track = tracks
            .find(|track| track.id == track_id)
            .ok_or_else(|| format!("unknown foley loop `{track_id}`"))?;
        if playing {
            self.check_file(&track.id, &track.path)?;
        }
        let track_id = track_id.to_string();
        self.renderer
            .apply(stream, SoundOp::FoleyPlay { track_id, playing });
        Ok(())
    }

    fn se_enqueue(&self, queue_id: &str, button_or_asset_id: &str) -> Answer<()> {
        let stream = self.queue_stream(queue_id)?;
        let pads = self.decks().map_or(&[][..], |decks| &decks.se_buttons);
        let pad = pads.iter().find(|pad| pad.id == button_or_asset_id);
        let pad = pad
            .or_else(|| pads.iter().find(|pad| pad.asset_path == button_or_asset_id))
            .ok_or_else(|| format!("unknown SE button or asset `{button_or_asset_id}`"))?;
        let clip = self.check_file(&pad.id, &pad.asset_path)?;
        let key = key(&pad.id, &pad.asset_path);
        self.renderer
            .apply(stream, SoundOp::SeEnqueue { key, clip });
        Ok(())
    }

    fn queues(&self, queue_id: Option<&str>) -> Answer<Vec<SeQueueStatusEntry>> {
        let rendered = self.renderer.status();
        let queues = self.decks().map_or(&[][..], |decks| &decks.se_queues);
        let mut entries = Vec::new();
        for queue in queues {
            if queue_id.is_some_and(|id| id != queue.id) {
                continue;
            }
            let stream = self.streams().find(|(_, id, _)| *id == queue.id);
            let status = stream.and_then(|(index, _, _)| rendered.streams[index].as_ref());
            let (active, queued, rejected) = match status {
                Some((
                    SoundStatus::Se {
                        active,
                        queued,
                        rejected,
                    },
                    _,
                )) => (*active, *queued, *rejected),
                _ => (0, 0, 0),
            };
            entries.push(SeQueueStatusEntry {
                queue_id: queue.id.clone(),
                name: queue.name.clone(),
                active,
                queued,
                capacity: queue.max_queue_len,
                rejected,
            });
        }
        match queue_id {
            Some(id) if entries.is_empty() => Err(format!("unknown SE queue `{id}`")),
            _ => Ok(entries),
        }
    }

    fn playback(&self) -> PlaybackSnapshot {
        let rendered: RenderStatus = self.renderer.status();
        let mut snapshot = PlaybackSnapshot {
            settled: self.renderer.is_settled(&rendered),
            bgm_phase: BgmPlaybackPhase::Stopped,
            bgm_track_id: None,
            foley_playing: Vec::new(),
        };
        for (status, _) in rendered.streams.into_iter().flatten() {
            match status {
                SoundStatus::Bgm { phase, track_id } => {
                    snapshot.bgm_phase = phase;
                    snapshot.bgm_track_id = track_id;
                }
                SoundStatus::Foley { playing } => snapshot.foley_playing = playing,
                SoundStatus::Se { .. } => {}
            }
        }
        snapshot
    }

    fn status(&self) -> PlayerStatus {
        let rendered = self.renderer.status();
        let mut loading = Vec::new();
        let mut faults = Vec::new();
        for (kind, id, name, path) in self.items() {
            match self.library.state(path) {
                FileState::Ready(_) => {}
                FileState::Loading => loading.push(path.to_string()),
                FileState::Failed(error) => faults.push(FaultedDeviceEntry {
                    device_id: id.to_string(),
                    display_name: name.to_string(),
                    source_kind: kind,
                    direction: None,
                    driver_device: None,
                    reason_kind: classify_fault_reason(&error, true),
                    raw_error: error,
                }),
            }
        }
        loading.sort();
        loading.dedup();
        PlayerStatus {
            version: crate::VERSION.to_string(),
            build: self.build.clone(),
            http_token: self.http_token.clone(),
            pid: std::process::id(),
            config_path: self.config_path.display().to_string(),
            config_revision: self.config_revision,
            link: self.link.clone(),
            http: self.http.clone(),
            active_profile: self.active_profile().map(str::to_string),
            loading,
            faults,
            unlocked_clips: self.library.lock_report().unlocked.len(),
            schedule: rendered.schedule,
            missed_frames: rendered.missed_frames,
            clipped_starts: rendered.clipped_starts,
            late_switches: rendered.late_switches,
            last_error: rendered.last_error,
        }
    }
}

fn key(id: &str, path: &str) -> ItemKey {
    ItemKey {
        id: id.to_string(),
        path: path.to_string(),
    }
}

fn set_pads(decks: &DeckSet, queue_id: &str) -> SoundOp {
    let pads = decks.se_buttons.iter();
    let queue = decks.se_queues.iter().find(|queue| queue.id == queue_id);
    SoundOp::SetPads {
        // Any pad may be sent to any queue.
        pads: pads.map(|pad| key(&pad.id, &pad.asset_path)).collect(),
        capacity: queue.map_or(1, |queue| queue.max_queue_len),
    }
}

/// Whether a player runs, without asking it.
#[must_use]
pub fn is_running(runtime_dir: &Path) -> bool {
    crate::engine::is_lock_file_held(&crate::engine::player_lock_file_path(runtime_dir))
}

/// Identifies the program at `path`, or returns `None` when it cannot be looked at.
#[must_use]
pub fn build_of(path: &Path) -> Option<String> {
    let path = std::fs::canonicalize(path).ok()?;
    let file = std::fs::metadata(path).ok()?;
    let since = std::time::UNIX_EPOCH;
    let changed = file.modified().ok()?.duration_since(since).ok()?;
    Some(format!(
        "{}-{}-{}",
        crate::VERSION,
        file.len(),
        changed.as_nanos()
    ))
}

fn running_build() -> Option<String> {
    build_of(&std::env::current_exe().ok()?)
}

/// Asks a running player to end, and returns whether none runs any more within `wait`.
pub fn end_running(runtime_dir: &Path, wait: Duration) -> bool {
    if !is_running(runtime_dir) {
        return true;
    }
    let _ = crate::engine::send_ipc_request(player_endpoint(runtime_dir), &IpcRequest::Shutdown);
    let deadline = Instant::now() + wait;
    while is_running(runtime_dir) {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}
