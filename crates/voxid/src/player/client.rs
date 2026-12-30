//! How the GUI and the CLI talk to the player: they start it when it is needed, and they send a
//! change again when its answer is lost (root ADR 0262, sections 2 and 6).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::config::{PlayerConfig, load_player_config};
use super::edit::PlayerEdit;
use super::request::{PlayerLink, PlayerRequest, PlayerResponse, PlayerStatus};
use super::service::{build_of, is_running};
use crate::engine::{
    BgmPlaybackPhase, EngineError, IpcEndpoint, IpcRequest, IpcResponse, player_endpoint,
    post_ipc_request,
};

/// Longest wait for a player that has just been started.
const START_WAIT: Duration = Duration::from_secs(10);
/// Longest wait for its connection to the daemon and its files.
const READY_WAIT: Duration = Duration::from_secs(10);
/// Time that a service manager gets to start a player again that has been asked to end.
const COME_BACK_WAIT: Duration = Duration::from_secs(2);
const RETRY_INTERVAL: Duration = Duration::from_millis(50);
/// How often a request goes out when no answer to it arrives.
const ATTEMPTS: u8 = 3;

/// What [`PlayerClient::replace_outdated`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replacement {
    /// The player is of this build, or it cannot be told.
    Current,
    Replaced,
    /// Another build is playing, so it goes on until it is restarted.
    Playing,
}

/// Talks to the player of one runtime directory. Every call waits for its answer.
#[derive(Debug, Clone)]
pub struct PlayerClient {
    config_path: PathBuf,
    endpoint: IpcEndpoint,
    runtime_dir: PathBuf,
    /// The `voxid` program that runs the player.
    program: Option<PathBuf>,
}

impl PlayerClient {
    /// A client that never starts a player.
    #[must_use]
    pub fn new(config_path: &Path, runtime_dir: &Path) -> Self {
        Self {
            config_path: config_path.to_path_buf(),
            endpoint: player_endpoint(runtime_dir),
            runtime_dir: runtime_dir.to_path_buf(),
            program: None,
        }
    }

    /// Starts the player with `program` when it does not run.
    #[must_use]
    pub fn with_program(mut self, program: PathBuf) -> Self {
        self.program = Some(program);
        self
    }

    #[must_use]
    pub const fn can_start(&self) -> bool {
        self.program.is_some()
    }

    /// Whether a player runs, without asking it.
    #[must_use]
    pub fn is_running(&self) -> bool {
        is_running(&self.runtime_dir)
    }

    /// Asks a player that runs already.
    pub fn ask(&self, request: &IpcRequest, wait: Duration) -> Result<IpcResponse, EngineError> {
        post_ipc_request(&self.endpoint, request, wait)
    }

    pub fn status(&self, wait: Duration) -> Result<PlayerStatus, EngineError> {
        match self.ask(&IpcRequest::Player(PlayerRequest::Status), wait)? {
            IpcResponse::Player(PlayerResponse::Status(status)) => Ok(*status),
            other => Err(unexpected(&other)),
        }
    }

    /// What `player.toml` holds, as the player has it unless it runs for another configuration.
    pub fn config(&self, wait: Duration) -> Result<PlayerConfig, EngineError> {
        if matches!(
            self.check_config_path(wait),
            Err(EngineError::InvalidConfig(_))
        ) {
            return load_player_config(&self.config_path)
                .map(Option::unwrap_or_default)
                .map_err(|err| EngineError::Ipc(err.to_string()));
        }
        match self.ask(&IpcRequest::Player(PlayerRequest::GetConfig), wait)? {
            IpcResponse::Player(PlayerResponse::Config(config)) => Ok(*config),
            other => Err(unexpected(&other)),
        }
    }

    /// Has the player change its file, and returns what it has then. A lost answer does no harm.
    pub fn edit(
        &self,
        profile: Option<&str>,
        edit: &PlayerEdit,
        wait: Duration,
    ) -> Result<PlayerConfig, EngineError> {
        let request = IpcRequest::Player(PlayerRequest::Edit {
            profile: profile.map(str::to_string),
            edit: edit.clone(),
        });
        match self.carry_out(&request, wait)? {
            IpcResponse::Player(PlayerResponse::Config(config)) => Ok(*config),
            IpcResponse::Error { message, .. } => Err(EngineError::InvalidConfig(message)),
            other => Err(unexpected(&other)),
        }
    }

    /// Fails when the player that runs has the files of another configuration, which a change must
    /// not reach.
    pub fn check_config_path(&self, wait: Duration) -> Result<(), EngineError> {
        match self.status(wait) {
            Err(EngineError::NotRunning) => Ok(()),
            Err(error) => Err(error),
            Ok(status) => {
                let real = |path: &Path| std::fs::canonicalize(path).ok();
                let (theirs, ours) = (Path::new(&status.config_path), &*self.config_path);
                if theirs == ours || (real(theirs).is_some() && real(theirs) == real(ours)) {
                    Ok(())
                } else {
                    Err(EngineError::InvalidConfig(format!(
                        "the voxid player that is running uses {}; stop it with `voxid player stop`",
                        theirs.display()
                    )))
                }
            }
        }
    }

    /// Has `request` carried out, by a new player if none runs. Nothing is sent twice that would do
    /// something else the second time.
    pub fn carry_out(
        &self,
        request: &IpcRequest,
        wait: Duration,
    ) -> Result<IpcResponse, EngineError> {
        let mut attempt = 1;
        loop {
            let error = match self.ask(request, wait) {
                Ok(answer) => return Ok(answer),
                Err(error) => error,
            };
            // Nobody has got the request, so any may be sent again. A player that runs without
            // taking connections is still starting.
            if matches!(error, EngineError::NotRunning)
                && attempt < ATTEMPTS
                && (self.can_start() || self.is_running())
            {
                self.start()?;
                if request.starts_playback() {
                    self.wait_until_ready();
                }
            } else if attempt >= ATTEMPTS
                || !can_repeat(request)
                || matches!(error, EngineError::NotRunning)
            {
                return Err(error);
            }
            attempt += 1;
        }
    }

    /// Returns when a player answers.
    pub fn start(&self) -> Result<(), EngineError> {
        if !self.is_running() {
            self.spawn()?;
        }
        if self.answers_within(START_WAIT) {
            Ok(())
        } else {
            Err(EngineError::Ipc("the voxid player does not start".into()))
        }
    }

    fn spawn(&self) -> Result<(), EngineError> {
        let Some(program) = &self.program else {
            return Err(EngineError::NotRunning);
        };
        let mut command = Command::new(program);
        command
            .arg("--config")
            .arg(&self.config_path)
            .args(["player", "run"])
            .env("VOXID_RUNTIME_DIR", &self.runtime_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(any(unix, windows))]
        crate::detached::detach(&mut command);
        let started = command.spawn();
        started
            .map(drop)
            .map_err(|err| EngineError::Ipc(format!("could not start the voxid player: {err}")))
    }

    fn answers_within(&self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            if self.status(Duration::from_secs(1)).is_ok() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(RETRY_INTERVAL);
        }
    }

    /// Waits for the daemon and the files, without which the player refuses to play.
    fn wait_until_ready(&self) {
        let deadline = Instant::now() + READY_WAIT;
        while Instant::now() < deadline {
            let is_ready =
                self.status(Duration::from_secs(1))
                    .is_ok_and(|status| match status.link {
                        PlayerLink::Connected => status.loading.is_empty(),
                        PlayerLink::Refused(_) => true,
                        PlayerLink::NotRunning => {
                            !crate::engine::is_runtime_lock_held(&self.runtime_dir)
                        }
                    });
            if is_ready {
                return;
            }
            std::thread::sleep(RETRY_INTERVAL);
        }
    }

    /// Whether `status` is of another build than the one that this client starts.
    #[must_use]
    pub fn is_outdated(&self, status: &PlayerStatus) -> bool {
        let ours = self.program.as_deref().and_then(build_of);
        ours.is_some() && status.build.is_some() && ours != status.build
    }

    /// Puts a player of this build in the place of another one that plays nothing. The service
    /// manager may start the other build again, so the next status tells which one runs.
    pub fn replace_outdated(&self, wait: Duration) -> Result<Replacement, EngineError> {
        if !self.is_outdated(&self.status(wait)?) {
            return Ok(Replacement::Current);
        }
        if self.is_playing(wait)? {
            return Ok(Replacement::Playing);
        }
        // From here on the answer is `Replaced`, so that a player is not ended again and again.
        let _ = self.ask(&IpcRequest::Shutdown, wait);
        let deadline = Instant::now() + START_WAIT;
        while self.is_running() && Instant::now() < deadline {
            std::thread::sleep(RETRY_INTERVAL);
        }
        // The service manager starts its own again.
        let has_service = Instant::now() + COME_BACK_WAIT;
        while !self.is_running() && Instant::now() < has_service {
            std::thread::sleep(RETRY_INTERVAL);
        }
        // The next status shows when this has failed.
        let _ = self.start();
        Ok(Replacement::Replaced)
    }

    fn is_playing(&self, wait: Duration) -> Result<bool, EngineError> {
        let playback = match self.ask(&IpcRequest::PlaybackStatus, wait)? {
            IpcResponse::Playback(playback) => playback,
            other => return Err(unexpected(&other)),
        };
        let queues = match self.ask(&IpcRequest::SeQueueStatus { queue_id: None }, wait)? {
            IpcResponse::SeQueueStatus(queues) => queues,
            other => return Err(unexpected(&other)),
        };
        Ok(playback.bgm_phase != BgmPlaybackPhase::Stopped
            || !playback.foley_playing.is_empty()
            || queues.iter().any(|queue| queue.active + queue.queued > 0))
    }
}

fn unexpected(answer: &IpcResponse) -> EngineError {
    EngineError::Ipc(match answer {
        IpcResponse::Error { message, .. } => message.clone(),
        _ => "unexpected answer of the voxid player".to_string(),
    })
}

/// Whether the second time changes nothing. A pad would sound twice.
const fn can_repeat(request: &IpcRequest) -> bool {
    !matches!(request, IpcRequest::SeEnqueue { .. })
}
