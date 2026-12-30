//! Requests that only the player answers. Playback uses the same requests as the daemon
//! (root ADR 0262).

use serde::{Deserialize, Serialize};

use super::config::PlayerConfig;
use super::edit::PlayerEdit;
use crate::engine::FaultedDeviceEntry;
use crate::rt_workgroup::RtScheduleOutcome;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PlayerRequest {
    /// Answered with [`PlayerResponse::Config`].
    GetConfig,
    /// Changes the items of `profile`, writes the file, and then answers with
    /// [`PlayerResponse::Config`].
    Edit {
        profile: Option<String>,
        edit: PlayerEdit,
    },
    Status,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PlayerResponse {
    Config(Box<PlayerConfig>),
    Status(Box<PlayerStatus>),
}

/// Connection of the player to the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayerLink {
    NotRunning,
    /// The daemon answers but gives no streams, as an older one does.
    Refused(String),
    Connected,
}

/// Port for playback over HTTP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HttpState {
    Off,
    /// Address of the port.
    Listening(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerStatus {
    /// Version of the program that runs the player.
    pub version: String,
    /// Tells builds of the same version apart; see [`super::service::build_of`].
    pub build: Option<String>,
    pub pid: u32,
    /// The `config.toml` that its `player.toml` belongs to.
    pub config_path: String,
    /// Goes up with every change of the items, also by another client.
    pub config_revision: u64,
    pub link: PlayerLink,
    pub http: HttpState,
    /// Token of that port. Only this user can ask for it.
    pub http_token: Option<String>,
    /// Configuration profile in use, as the daemon says.
    pub active_profile: Option<String>,
    /// Paths of the files that are being read.
    pub loading: Vec<String>,
    /// Items whose files cannot be read.
    pub faults: Vec<FaultedDeviceEntry>,
    /// Clips that are not held in physical memory (root ADR 0250).
    pub unlocked_clips: usize,
    /// Priority of the thread that writes the streams.
    pub schedule: RtScheduleOutcome,
    /// Frames that the daemon missed, starts that lost their beginning, and switches that were
    /// late, since the daemon started.
    pub missed_frames: u64,
    pub clipped_starts: u64,
    pub late_switches: u64,
    /// Last failure to write a stream.
    pub last_error: Option<String>,
}
