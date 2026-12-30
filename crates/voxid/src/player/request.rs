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

/// A token that does not show in debug output, and so not in a log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HttpToken(String);

impl HttpToken {
    /// The token itself. Show it only to a user who asks for it.
    #[must_use]
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl From<String> for HttpToken {
    fn from(token: String) -> Self {
        Self(token)
    }
}

impl std::fmt::Debug for HttpToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HttpToken(hidden)")
    }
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
    pub http_token: Option<HttpToken>,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_workgroup::RtScheduleMode;

    /// A log or a failed test must not show the token, which still reaches the client.
    #[test]
    fn adr0262_the_token_is_not_in_the_debug_text() {
        let status = PlayerStatus {
            version: String::new(),
            build: None,
            pid: 1,
            config_path: String::new(),
            config_revision: 0,
            link: PlayerLink::Connected,
            http: HttpState::Off,
            http_token: Some("the-secret".to_string().into()),
            active_profile: None,
            loading: Vec::new(),
            faults: Vec::new(),
            unlocked_clips: 0,
            schedule: RtScheduleOutcome {
                mode: RtScheduleMode::Standard,
                fallback_reason: None,
            },
            missed_frames: 0,
            clipped_starts: 0,
            late_switches: 0,
            last_error: None,
        };
        let text = format!("{status:?}");
        assert!(!text.contains("the-secret"), "{text}");
        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains("\"http_token\":\"the-secret\""), "{json}");
        assert_eq!(serde_json::from_str::<PlayerStatus>(&json).unwrap(), status);
    }
}
