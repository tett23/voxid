//! Configuration model stored as plain-text TOML.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

pub use crate::config_migration::{
    BGM_DECK_INPUT_ID, BGM_DECK_INPUT_NAME, FOLEY_LOOPS_INPUT_ID, FOLEY_LOOPS_INPUT_NAME,
    MigrationReport, has_file_audio_inputs, migrate_file_audio_inputs,
};
use crate::ui_layout::{CenterPaneMode, SidebarTab, Timebase, WaveformScope};

pub use crate::graph::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    GraphValidationError, NodeGroupConfig, NodeGroupKind, NodePosition, PortDirection,
    classify_node_group, default_group_position,
};

/// The only supported value of `schema_version`.
pub const SCHEMA_VERSION: u32 = 1;

/// Name of the output device last chosen as the monitor, for when it is not connected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorDeviceMemo {
    pub uid: String,
    pub name: String,
}

/// Root of `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoxidConfig {
    pub schema_version: u32,
    pub audio: AudioSettings,
    #[serde(default)]
    pub active_snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_config_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_device: Option<String>,
    /// Read through [`Self::saved_monitor_name`], since other programs change `monitor_device`
    /// alone (root ADR 0254).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_monitor_device: Option<MonitorDeviceMemo>,
    #[serde(default)]
    pub inputs: Vec<InputDevice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_order: Vec<String>,
    #[serde(default)]
    pub outputs: Vec<OutputDevice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_order: Vec<String>,
    #[serde(default)]
    pub groups: Vec<ChannelGroup>,
    #[serde(default)]
    pub sends: Vec<MixerSend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<AudioGraphConfig>,
    #[serde(default)]
    pub assets: AudioAssetLibraryConfig,
    #[serde(default)]
    pub howling_guard: HowlingGuardConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_bounds: Option<WindowBoundsConfig>,
    #[serde(default)]
    pub ui_layout: UiLayoutConfig,
    #[serde(default)]
    pub recording: RecordingConfig,
    #[serde(default)]
    pub ducking: Vec<SidechainDuckingConfig>,
    #[serde(default, skip_serializing_if = "ParametricEqConfig::is_default")]
    pub master_eq: ParametricEqConfig,
    #[serde(default)]
    pub bgm_deck: BgmDeckConfig,
    #[serde(default, skip_serializing_if = "FoleyLoopsConfig::is_empty")]
    pub foley_loops: FoleyLoopsConfig,
    #[serde(default)]
    pub se_queues: Vec<SeQueueConfig>,
    #[serde(default)]
    pub se_buttons: Vec<SeButtonConfig>,
    #[serde(default)]
    pub local_bridge: LocalBridgeConfig,
    #[serde(default)]
    pub obs_websocket: ObsWebSocketConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
}

/// Default maximum diagnostic log file size before rotation (5 MiB, ADR 0182).
pub const DEFAULT_LOG_MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// Minimum allowed `logging.max_file_bytes` (64 KiB, ADR 0182).
pub const MIN_LOG_MAX_FILE_BYTES: u64 = 64 * 1024;
/// Maximum allowed `logging.max_file_bytes` (100 MiB, ADR 0182).
pub const MAX_LOG_MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// Default total number of retained `daemon.log` generations including the active file (ADR 0182).
pub const DEFAULT_LOG_MAX_FILES: usize = 5;
/// Minimum allowed `logging.max_files` (ADR 0182).
pub const MIN_LOG_MAX_FILES: usize = 1;
/// Maximum allowed `logging.max_files` (ADR 0182).
pub const MAX_LOG_MAX_FILES: usize = 20;

/// Default diagnostic metrics polling interval in milliseconds (ADR 0182).
pub const DEFAULT_LOG_METRICS_INTERVAL_MS: u64 = 1000;
/// Minimum allowed `logging.metrics_interval_ms` (ADR 0182).
pub const MIN_LOG_METRICS_INTERVAL_MS: u64 = 100;
/// Maximum allowed `logging.metrics_interval_ms` (ADR 0182).
pub const MAX_LOG_METRICS_INTERVAL_MS: u64 = 60_000;

const fn default_log_max_file_bytes() -> u64 {
    DEFAULT_LOG_MAX_FILE_BYTES
}

const fn default_log_max_files() -> usize {
    DEFAULT_LOG_MAX_FILES
}

const fn default_log_metrics_interval_ms() -> u64 {
    DEFAULT_LOG_METRICS_INTERVAL_MS
}

/// Diagnostic log configuration under `[logging]` in `config.toml` (ADR 0182).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggingConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(default = "default_log_max_file_bytes")]
    pub max_file_bytes: u64,
    #[serde(default = "default_log_max_files")]
    pub max_files: usize,
    #[serde(default = "default_log_metrics_interval_ms")]
    pub metrics_interval_ms: u64,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            dir: None,
            max_file_bytes: DEFAULT_LOG_MAX_FILE_BYTES,
            max_files: DEFAULT_LOG_MAX_FILES,
            metrics_interval_ms: DEFAULT_LOG_METRICS_INTERVAL_MS,
        }
    }
}

/// Validates `[logging]` bounds without clamping (ADR 0182 `I11`).
pub fn validate_logging_config(logging: &LoggingConfig) -> Result<(), ValidationError> {
    if !(MIN_LOG_MAX_FILE_BYTES..=MAX_LOG_MAX_FILE_BYTES).contains(&logging.max_file_bytes) {
        return Err(ValidationError::InvalidLoggingConfig {
            field: "max_file_bytes",
            value: logging.max_file_bytes,
            min: MIN_LOG_MAX_FILE_BYTES,
            max: MAX_LOG_MAX_FILE_BYTES,
        });
    }
    if !(MIN_LOG_MAX_FILES..=MAX_LOG_MAX_FILES).contains(&logging.max_files) {
        return Err(ValidationError::InvalidLoggingConfig {
            field: "max_files",
            value: logging.max_files as u64,
            min: MIN_LOG_MAX_FILES as u64,
            max: MAX_LOG_MAX_FILES as u64,
        });
    }
    if !(MIN_LOG_METRICS_INTERVAL_MS..=MAX_LOG_METRICS_INTERVAL_MS)
        .contains(&logging.metrics_interval_ms)
    {
        return Err(ValidationError::InvalidLoggingConfig {
            field: "metrics_interval_ms",
            value: logging.metrics_interval_ms,
            min: MIN_LOG_METRICS_INTERVAL_MS,
            max: MAX_LOG_METRICS_INTERVAL_MS,
        });
    }
    Ok(())
}

/// Minimum BGM fade duration in seconds (ADR 0041).
pub const BGM_FADE_SECONDS_MIN: f32 = 0.1;
/// Maximum BGM fade duration in seconds (ADR 0041).
pub const BGM_FADE_SECONDS_MAX: f32 = 10.0;
/// Default BGM fade duration in seconds (ADR 0041).
pub const DEFAULT_BGM_FADE_SECONDS: f32 = 2.0;
/// Default maximum queued clips per SE FIFO queue (ADR 0041).
pub const DEFAULT_SE_QUEUE_CAPACITY: usize = 32;
/// Hard upper bound for preallocated SE queue capacity on the audio thread (ADR 0041).
pub const MAX_SE_QUEUE_CAPACITY: usize = 64;
/// Default loopback port for the local HTTP/WebSocket bridge (ADR 0041).
pub const DEFAULT_LOCAL_BRIDGE_PORT: u16 = 19_840;

const fn default_bgm_fade_seconds() -> f32 {
    DEFAULT_BGM_FADE_SECONDS
}

const fn default_se_queue_capacity() -> usize {
    DEFAULT_SE_QUEUE_CAPACITY
}

const fn default_local_bridge_port() -> u16 {
    DEFAULT_LOCAL_BRIDGE_PORT
}

/// Transition behavior when switching or stopping the BGM deck (ADR 0041).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BgmTransitionMode {
    Instant,
    #[default]
    Fade,
}

/// End-of-file behavior of a Foley track (root ADR 0271).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FoleyPlaybackMode {
    #[default]
    Loop,
    OneShot,
}

impl FoleyPlaybackMode {
    fn is_loop(&self) -> bool {
        *self == Self::Loop
    }
}

/// Audio file registered as a BGM deck track or a foley loop (ADR 0223).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrackConfig {
    pub id: String,
    pub name: String,
    pub path: String,
    /// Used by the Foley deck. Omitted for the original loop behavior.
    #[serde(default, skip_serializing_if = "FoleyPlaybackMode::is_loop")]
    pub playback_mode: FoleyPlaybackMode,
}

/// Foley loop tracks played through the `FoleyLoops` input (ADR 0223).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FoleyLoopsConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<AudioTrackConfig>,
}

impl FoleyLoopsConfig {
    /// Returns `true` when no track is registered, used to omit the table from TOML.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }
}

/// Persistent configuration for the bottom BGM deck (ADR 0041, ADR 0223).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BgmDeckConfig {
    /// `id` of the selected entry in `tracks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_track_id: Option<String>,
    #[serde(default)]
    pub transition_mode: BgmTransitionMode,
    #[serde(default = "default_bgm_fade_seconds")]
    pub fade_seconds: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<AudioTrackConfig>,
}

impl Default for BgmDeckConfig {
    fn default() -> Self {
        Self {
            active_track_id: None,
            transition_mode: BgmTransitionMode::Fade,
            fade_seconds: DEFAULT_BGM_FADE_SECONDS,
            tracks: Vec::new(),
        }
    }
}

impl BgmDeckConfig {
    /// Clamps `fade_seconds` into `[BGM_FADE_SECONDS_MIN, BGM_FADE_SECONDS_MAX]`.
    #[must_use]
    pub fn clamp_fade_seconds(seconds: f32) -> f32 {
        if !seconds.is_finite() {
            DEFAULT_BGM_FADE_SECONDS
        } else {
            seconds.clamp(BGM_FADE_SECONDS_MIN, BGM_FADE_SECONDS_MAX)
        }
    }

    /// Returns `true` if `track_id` is a registered track (ADR 0223).
    #[must_use]
    pub fn has_track(&self, track_id: &str) -> bool {
        self.tracks.iter().any(|t| t.id == track_id)
    }

    /// Clears `active_track_id` when it names no track. Files written before ADR 0223 could keep
    /// the id of a removed input, which must not make the whole file unreadable.
    fn clear_dangling_active_track(&mut self) {
        if self
            .active_track_id
            .as_deref()
            .is_some_and(|id| !self.has_track(id))
        {
            self.active_track_id = None;
        }
    }
}

/// Configuration for an independent FIFO sound-effect queue (ADR 0041).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeQueueConfig {
    pub id: String,
    pub name: String,
    #[serde(default = "default_se_queue_capacity")]
    pub max_queue_len: usize,
}

/// Configuration for a triggerable SE pad button and optional shortcut (ADR 0041).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeButtonConfig {
    pub id: String,
    pub label: String,
    pub queue_id: String,
    pub asset_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
}

/// Loopback-only HTTP/WebSocket bridge settings for Stream Deck and local tools (ADR 0041).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalBridgeConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_local_bridge_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
}

impl fmt::Debug for LocalBridgeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalBridgeConfig")
            .field("enabled", &self.enabled)
            .field("port", &self.port)
            .field(
                "auth_token",
                &self.auth_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl Default for LocalBridgeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_LOCAL_BRIDGE_PORT,
            auth_token: None,
        }
    }
}

/// Default OBS WebSocket v5 endpoint on loopback (ADR 0161).
pub const DEFAULT_OBS_WS_URL: &str = "ws://127.0.0.1:4455";
/// Default crossfade ramp duration on scene-triggered preset changes (ADR 0161).
pub const DEFAULT_OBS_CROSSFADE_MS: f32 = 30.0;
/// Maximum allowed crossfade ramp duration in milliseconds (ADR 0161).
pub const OBS_CROSSFADE_MS_MAX: f32 = 500.0;
/// Default initial reconnect delay in milliseconds (ADR 0161).
pub const DEFAULT_OBS_RECONNECT_INITIAL_MS: u64 = 500;
/// Default maximum reconnect backoff delay in milliseconds (ADR 0161).
pub const DEFAULT_OBS_RECONNECT_MAX_MS: u64 = 30_000;
/// Maximum accepted WebSocket frame payload size in bytes (ADR 0161).
pub const MAX_OBS_FRAME_BYTES: usize = 64 * 1024;

fn default_obs_ws_url() -> String {
    DEFAULT_OBS_WS_URL.to_string()
}

const fn default_obs_crossfade_ms() -> f32 {
    DEFAULT_OBS_CROSSFADE_MS
}

const fn default_obs_reconnect_initial_ms() -> u64 {
    DEFAULT_OBS_RECONNECT_INITIAL_MS
}

const fn default_obs_reconnect_max_ms() -> u64 {
    DEFAULT_OBS_RECONNECT_MAX_MS
}

/// Behavior applied when the OBS WebSocket connection is lost (ADR 0161).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObsDisconnectPolicy {
    /// Keep the currently active snapshot and voice profile to avoid exposing raw voice.
    #[default]
    KeepCurrent,
    /// Explicitly opt in to switching to `fallback_snapshot` on disconnect.
    FallbackSnapshot,
}

/// Mapping from an OBS program scene name to a configuration profile, snapshot, and/or voice profile (ADR 0161, ADR 0167).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsSceneBinding {
    pub scene_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
}

/// Configuration for OBS WebSocket v5 scene-triggered preset switching (`[obs_websocket]`).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ObsWebSocketConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_obs_ws_url")]
    pub url: String,
    #[serde(default)]
    pub allow_insecure_remote: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default = "default_obs_crossfade_ms")]
    pub crossfade_ms: f32,
    #[serde(default)]
    pub on_disconnect: ObsDisconnectPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_snapshot: Option<String>,
    #[serde(default = "default_obs_reconnect_initial_ms")]
    pub reconnect_initial_ms: u64,
    #[serde(default = "default_obs_reconnect_max_ms")]
    pub reconnect_max_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scene_bindings: Vec<ObsSceneBinding>,
}

impl Default for ObsWebSocketConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: default_obs_ws_url(),
            allow_insecure_remote: false,
            password_env: None,
            password: None,
            crossfade_ms: DEFAULT_OBS_CROSSFADE_MS,
            on_disconnect: ObsDisconnectPolicy::KeepCurrent,
            fallback_snapshot: None,
            reconnect_initial_ms: DEFAULT_OBS_RECONNECT_INITIAL_MS,
            reconnect_max_ms: DEFAULT_OBS_RECONNECT_MAX_MS,
            scene_bindings: Vec::new(),
        }
    }
}

impl fmt::Debug for ObsWebSocketConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObsWebSocketConfig")
            .field("enabled", &self.enabled)
            .field("url", &self.url)
            .field("allow_insecure_remote", &self.allow_insecure_remote)
            .field("password_env", &self.password_env)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("crossfade_ms", &self.crossfade_ms)
            .field("on_disconnect", &self.on_disconnect)
            .field("fallback_snapshot", &self.fallback_snapshot)
            .field("reconnect_initial_ms", &self.reconnect_initial_ms)
            .field("reconnect_max_ms", &self.reconnect_max_ms)
            .field("scene_bindings", &self.scene_bindings)
            .finish()
    }
}

/// Parsed endpoint details of an OBS WebSocket v5 URL (ADR 0161).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedObsWsUrl {
    pub is_tls: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub is_loopback: bool,
}

/// Parses and validates the syntax of an OBS WebSocket URL (`ws://` or `wss://`).
pub fn parse_obs_ws_url(url: &str) -> Result<ParsedObsWsUrl, String> {
    let trimmed = url.trim();
    let (is_tls, rest) = if let Some(r) = trimmed.strip_prefix("ws://") {
        (false, r)
    } else if let Some(r) = trimmed.strip_prefix("wss://") {
        (true, r)
    } else if trimmed
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("ws://"))
    {
        (false, &trimmed[5..])
    } else if trimmed
        .get(..6)
        .is_some_and(|p| p.eq_ignore_ascii_case("wss://"))
    {
        (true, &trimmed[6..])
    } else {
        return Err("URL must use ws:// or wss:// scheme".to_string());
    };

    if rest.is_empty() || rest.chars().any(char::is_whitespace) {
        return Err("URL host must be non-empty without whitespace".to_string());
    }

    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("URL authority must be a valid host[:port] without userinfo".to_string());
    }

    let default_port = if is_tls { 443 } else { 80 };
    let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some((ipv6_host, tail)) = after_bracket.split_once(']') else {
            return Err("unterminated IPv6 literal in URL".to_string());
        };
        if ipv6_host.is_empty() {
            return Err("empty IPv6 literal in URL".to_string());
        }
        let port = if tail.is_empty() {
            default_port
        } else if let Some(port_str) = tail.strip_prefix(':') {
            port_str
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| format!("invalid port `{port_str}` in URL"))?
        } else {
            return Err("invalid suffix after IPv6 literal in URL".to_string());
        };
        (ipv6_host.to_string(), port)
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        if h.is_empty() {
            return Err("empty host in URL".to_string());
        }
        let port = port_str
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| format!("invalid port `{port_str}` in URL"))?;
        (h.to_string(), port)
    } else {
        (authority.to_string(), default_port)
    };

    let is_loopback =
        host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1";
    Ok(ParsedObsWsUrl {
        is_tls,
        host,
        port,
        path: path.to_string(),
        is_loopback,
    })
}

/// Validates an [`ObsWebSocketConfig`] independently of the rest of `VoxidConfig`.
pub fn validate_obs_websocket_config(obs: &ObsWebSocketConfig) -> Result<(), ValidationError> {
    let parsed = parse_obs_ws_url(&obs.url).map_err(|reason| ValidationError::InvalidObsWsUrl {
        url: obs.url.clone(),
        reason,
    })?;
    if !parsed.is_tls && !parsed.is_loopback && !obs.allow_insecure_remote {
        return Err(ValidationError::InsecureRemoteObsWsUrl {
            url: obs.url.clone(),
        });
    }
    if !obs.crossfade_ms.is_finite() || !(0.0..=OBS_CROSSFADE_MS_MAX).contains(&obs.crossfade_ms) {
        return Err(ValidationError::InvalidObsCrossfadeMs {
            crossfade_ms: obs.crossfade_ms.to_string(),
        });
    }
    if obs.reconnect_initial_ms == 0 || obs.reconnect_max_ms < obs.reconnect_initial_ms {
        return Err(ValidationError::InvalidObsReconnectBackoff {
            initial_ms: obs.reconnect_initial_ms,
            max_ms: obs.reconnect_max_ms,
        });
    }
    if let Some(ref env_name) = obs.password_env
        && env_name.trim().is_empty()
    {
        return Err(ValidationError::InvalidObsPasswordEnv);
    }
    if obs.on_disconnect == ObsDisconnectPolicy::FallbackSnapshot {
        let valid_fb = obs
            .fallback_snapshot
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if !valid_fb {
            return Err(ValidationError::MissingObsFallbackSnapshot);
        }
    }
    let mut seen_scenes = BTreeSet::new();
    for binding in &obs.scene_bindings {
        let scene = binding.scene_name.trim();
        if scene.is_empty() {
            return Err(ValidationError::EmptyObsSceneName);
        }
        if !seen_scenes.insert(scene) {
            return Err(ValidationError::DuplicateObsSceneBinding {
                scene_name: binding.scene_name.clone(),
            });
        }
        let has_config_profile = binding
            .config_profile_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if let Some(ref cp_id) = binding.config_profile_id
            && !cp_id.trim().is_empty()
            && !is_valid_config_profile_id(cp_id)
        {
            return Err(ValidationError::InvalidConfigProfileId { id: cp_id.clone() });
        }
        let has_snapshot = binding
            .snapshot_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_profile = binding
            .profile_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if !has_config_profile && !has_snapshot && !has_profile {
            return Err(ValidationError::EmptyObsSceneBindingTarget {
                scene_name: binding.scene_name.clone(),
            });
        }
    }
    Ok(())
}

/// Minimum and maximum bounds for sidechain ducking parameters.
pub const DUCKING_THRESHOLD_DB_MIN: f32 = -80.0;
pub const DUCKING_THRESHOLD_DB_MAX: f32 = 0.0;
pub const DUCKING_RANGE_DB_MIN: f32 = -60.0;
pub const DUCKING_RANGE_DB_MAX: f32 = 0.0;
pub const DUCKING_RATIO_MIN: f32 = 1.0;
pub const DUCKING_RATIO_MAX: f32 = 20.0;
pub const DUCKING_ATTACK_MS_MIN: f32 = 0.1;
pub const DUCKING_ATTACK_MS_MAX: f32 = 500.0;
pub const DUCKING_HOLD_MS_MIN: f32 = 0.0;
pub const DUCKING_HOLD_MS_MAX: f32 = 5000.0;
pub const DUCKING_RELEASE_MS_MIN: f32 = 5.0;
pub const DUCKING_RELEASE_MS_MAX: f32 = 5000.0;

/// Attenuation target for a sidechain ducking rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum DuckingTarget {
    Input(String),
    OutputBus(String),
}

/// Sidechain ducking rule persisted in `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SidechainDuckingConfig {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub trigger_source_id: String,
    pub target_id: DuckingTarget,
    pub threshold_db: f32,
    pub range_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
}

impl SidechainDuckingConfig {
    /// Creates an enabled sidechain ducking rule with standard defaults.
    pub fn new(
        id: impl Into<String>,
        trigger_source_id: impl Into<String>,
        target_id: DuckingTarget,
    ) -> Self {
        Self {
            id: id.into(),
            enabled: true,
            trigger_source_id: trigger_source_id.into(),
            target_id,
            threshold_db: -30.0,
            range_db: -18.0,
            ratio: 4.0,
            attack_ms: 10.0,
            hold_ms: 150.0,
            release_ms: 300.0,
        }
    }
}

/// Maximum number of parametric EQ bands per device or master stage (ADR 0040).
pub const MAX_EQ_BANDS: usize = 8;
/// Minimum EQ band center/cutoff frequency in Hz (ADR 0040).
pub const EQ_MIN_FREQ_HZ: f32 = 20.0;
/// Maximum EQ band center/cutoff frequency in Hz (ADR 0040).
pub const EQ_MAX_FREQ_HZ: f32 = 20_000.0;
/// Minimum EQ band gain in dB (ADR 0040).
pub const EQ_MIN_GAIN_DB: f32 = -24.0;
/// Maximum EQ band gain in dB (ADR 0040).
pub const EQ_MAX_GAIN_DB: f32 = 24.0;
/// Minimum EQ band Q factor (ADR 0040).
pub const EQ_MIN_Q: f32 = 0.1;
/// Maximum EQ band Q factor (ADR 0040).
pub const EQ_MAX_Q: f32 = 18.0;
/// Default EQ filter slope in dB/octave for HPF/LPF bands (ADR 0057).
pub const EQ_DEFAULT_SLOPE_DB_OCT: u8 = 12;

/// Returns the default EQ slope in dB/octave for serde deserialization (ADR 0057).
#[must_use]
pub const fn default_eq_slope() -> u8 {
    EQ_DEFAULT_SLOPE_DB_OCT
}

/// Normalizes an arbitrary EQ slope value to `{12, 24, 48}` dB/octave (ADR 0057).
#[must_use]
pub const fn normalize_eq_slope(slope: u8) -> u8 {
    match slope {
        12 | 24 | 48 => slope,
        0..=18 => 12,
        19..=36 => 24,
        _ => 48,
    }
}

/// Filter topology for a parametric EQ band (ADR 0040).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EqFilterType {
    LowShelf,
    Peaking,
    HighShelf,
    LowPass,
    HighPass,
}

impl EqFilterType {
    /// Returns a short display label for UI controls.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::LowShelf => "Low Shelf",
            Self::Peaking => "Peaking",
            Self::HighShelf => "High Shelf",
            Self::LowPass => "Low Pass",
            Self::HighPass => "High Pass",
        }
    }

    /// Returns all supported filter types in UI cycle order.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::LowShelf,
            Self::Peaking,
            Self::HighShelf,
            Self::LowPass,
            Self::HighPass,
        ]
    }
}

/// Single band configuration in a parametric EQ (ADR 0040, ADR 0057).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqBandConfig {
    pub enabled: bool,
    pub filter_type: EqFilterType,
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
    #[serde(default = "default_eq_slope")]
    pub slope_db_oct: u8,
}

impl Default for EqBandConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            filter_type: EqFilterType::Peaking,
            freq_hz: 1000.0,
            gain_db: 0.0,
            q: 1.0,
            slope_db_oct: EQ_DEFAULT_SLOPE_DB_OCT,
        }
    }
}

impl EqBandConfig {
    /// Returns a copy with `freq_hz`, `gain_db`, `q`, and `slope_db_oct` sanitized and clamped (ADR 0040, ADR 0057).
    #[must_use]
    pub fn clamped(self) -> Self {
        let freq_hz = if self.freq_hz.is_finite() {
            self.freq_hz.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ)
        } else {
            1000.0
        };
        let gain_db = if self.gain_db.is_finite() {
            self.gain_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB)
        } else {
            0.0
        };
        let q = if self.q.is_finite() {
            self.q.clamp(EQ_MIN_Q, EQ_MAX_Q)
        } else {
            1.0
        };
        Self {
            enabled: self.enabled,
            filter_type: self.filter_type,
            freq_hz,
            gain_db,
            q,
            slope_db_oct: normalize_eq_slope(self.slope_db_oct),
        }
    }
}

/// Parametric EQ configuration for a device or master stage (ADR 0040).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ParametricEqConfig {
    #[serde(default)]
    pub bypass: bool,
    #[serde(default)]
    pub bands: Vec<EqBandConfig>,
}

impl ParametricEqConfig {
    /// Returns `true` when bypass is off and no bands are configured.
    #[must_use]
    pub fn is_default(&self) -> bool {
        !self.bypass && self.bands.is_empty()
    }

    /// Returns a default 4-band neutral EQ preset for interactive GUI editing.
    #[must_use]
    pub fn default_4band() -> Self {
        Self {
            bypass: false,
            bands: vec![
                EqBandConfig {
                    enabled: true,
                    filter_type: EqFilterType::LowShelf,
                    freq_hz: 100.0,
                    gain_db: 0.0,
                    q: 0.707,
                    slope_db_oct: EQ_DEFAULT_SLOPE_DB_OCT,
                },
                EqBandConfig {
                    enabled: true,
                    filter_type: EqFilterType::Peaking,
                    freq_hz: 500.0,
                    gain_db: 0.0,
                    q: 1.0,
                    slope_db_oct: EQ_DEFAULT_SLOPE_DB_OCT,
                },
                EqBandConfig {
                    enabled: true,
                    filter_type: EqFilterType::Peaking,
                    freq_hz: 2500.0,
                    gain_db: 0.0,
                    q: 1.0,
                    slope_db_oct: EQ_DEFAULT_SLOPE_DB_OCT,
                },
                EqBandConfig {
                    enabled: true,
                    filter_type: EqFilterType::HighShelf,
                    freq_hz: 8000.0,
                    gain_db: 0.0,
                    q: 0.707,
                    slope_db_oct: EQ_DEFAULT_SLOPE_DB_OCT,
                },
            ],
        }
    }

    /// Returns a normalized copy truncated to [`MAX_EQ_BANDS`] with clamped parameters.
    #[must_use]
    pub fn normalized(&self) -> Self {
        Self {
            bypass: self.bypass,
            bands: self
                .bands
                .iter()
                .take(MAX_EQ_BANDS)
                .copied()
                .map(EqBandConfig::clamped)
                .collect(),
        }
    }
}

/// Persisted desktop window position and content size in logical pixels (root ADR 0234).
///
/// `x` and `y` are the restorable window position. `width` and `height` are the content size,
/// without the title bar and window borders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowBoundsConfig {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_uuid: Option<String>,
}

impl WindowBoundsConfig {
    /// Returns `true` when the window has a valid minimum size and overlaps at least one
    /// connected display (`(x, y, width, height)`) with its title bar reachable on screen.
    #[must_use]
    pub fn is_visible_within_displays(&self, displays: &[(f32, f32, f32, f32)]) -> bool {
        if !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
            || self.width < 320.0
            || self.height < 240.0
        {
            return false;
        }
        let wx2 = self.x + self.width;
        let wy2 = self.y + self.height;
        displays.iter().any(|&(dx, dy, dw, dh)| {
            if dw <= 0.0 || dh <= 0.0 {
                return false;
            }
            let overlap_w = wx2.min(dx + dw) - self.x.max(dx);
            let overlap_h = wy2.min(dy + dh) - self.y.max(dy);
            overlap_w >= 64.0 && overlap_h >= 48.0 && self.y >= dy && self.y < dy + dh - 32.0
        })
    }
}

/// Minimum split ratio between node editor and waveform view in `Split` mode (ADR 0060).
pub const SPLIT_RATIO_MIN: f32 = 0.2;
/// Maximum split ratio between node editor and waveform view in `Split` mode (ADR 0060).
pub const SPLIT_RATIO_MAX: f32 = 0.8;
/// Default split ratio between node editor and waveform view in `Split` mode (ADR 0060).
pub const SPLIT_RATIO_DEFAULT: f32 = 0.5;

/// Minimum height of the EQ panel in logical pixels (ADR 0060).
pub const EQ_PANEL_HEIGHT_MIN_PX: f32 = 160.0;
/// Maximum height of the EQ panel in logical pixels (ADR 0060).
pub const EQ_PANEL_HEIGHT_MAX_PX: f32 = 420.0;
/// Default height of the EQ panel in logical pixels (ADR 0060).
pub const EQ_PANEL_HEIGHT_DEFAULT_PX: f32 = 220.0;

/// Minimum height of the bottom BGM/SE deck in logical pixels (ADR 0060).
pub const DECK_HEIGHT_MIN_PX: f32 = 96.0;
/// Maximum height of the bottom BGM/SE deck in logical pixels (ADR 0060).
pub const DECK_HEIGHT_MAX_PX: f32 = 320.0;
/// Default height of the bottom BGM/SE deck in logical pixels (ADR 0060).
pub const DECK_HEIGHT_DEFAULT_PX: f32 = 148.0;

/// Minimum height of the left sidebar inspector in logical pixels (ADR 0084).
pub const INSPECTOR_HEIGHT_MIN_PX: f32 = 280.0;
/// Maximum height of the left sidebar inspector in logical pixels (ADR 0084).
pub const INSPECTOR_HEIGHT_MAX_PX: f32 = 720.0;
/// Default height of the left sidebar inspector in logical pixels (ADR 0084).
pub const INSPECTOR_HEIGHT_DEFAULT_PX: f32 = 280.0;

/// Minimum zoom factor for the node editor canvas (ADR 0094).
pub const GRAPH_ZOOM_MIN: f32 = 0.5;
/// Maximum zoom factor for the node editor canvas (ADR 0094).
pub const GRAPH_ZOOM_MAX: f32 = 2.0;
/// Default zoom factor for the node editor canvas (ADR 0094).
pub const GRAPH_ZOOM_DEFAULT: f32 = 1.0;

/// Minimum pan offset for the node editor canvas (ADR 0094).
pub const GRAPH_PAN_MIN: f32 = -100_000.0;
/// Maximum pan offset for the node editor canvas (ADR 0094).
pub const GRAPH_PAN_MAX: f32 = 100_000.0;
/// Default pan offset for the node editor canvas (ADR 0094).
pub const GRAPH_PAN_DEFAULT: f32 = 0.0;

/// Minimum vertical amplitude zoom factor for the waveform pane (ADR 0144, ADR 0153).
pub const WAVEFORM_ZOOM_MIN: f32 = 0.25;
/// Maximum vertical amplitude zoom factor for the waveform pane (ADR 0144, ADR 0153).
pub const WAVEFORM_ZOOM_MAX: f32 = 4.0;
/// Default vertical amplitude zoom factor for the waveform pane (ADR 0144, ADR 0153).
pub const WAVEFORM_ZOOM_DEFAULT: f32 = 1.0;

/// Minimum horizontal time zoom factor for the waveform pane (ADR 0165).
pub const WAVEFORM_TIME_ZOOM_MIN: f32 = 0.25;
/// Maximum horizontal time zoom factor for the waveform pane (ADR 0165).
pub const WAVEFORM_TIME_ZOOM_MAX: f32 = 8.0;
/// Default horizontal time zoom factor for the waveform pane (ADR 0165).
pub const WAVEFORM_TIME_ZOOM_DEFAULT: f32 = 1.0;

/// Minimum UI text scale factor for WCAG 1.4.4 text resizing (root ADR 0199).
pub const UI_TEXT_SCALE_MIN: f32 = 1.0;
/// Maximum UI text scale factor for WCAG 1.4.4 text resizing (root ADR 0199).
pub const UI_TEXT_SCALE_MAX: f32 = 2.0;
/// Default UI text scale factor for WCAG 1.4.4 text resizing (root ADR 0199).
pub const UI_TEXT_SCALE_DEFAULT: f32 = 1.0;
/// Step increment for UI text scale shortcuts and buttons (root ADR 0199).
pub const UI_TEXT_SCALE_STEP: f32 = 0.1;

const fn default_ui_text_scale() -> f32 {
    UI_TEXT_SCALE_DEFAULT
}

const fn default_inspector_height_px() -> f32 {
    INSPECTOR_HEIGHT_DEFAULT_PX
}

fn clamp_finite(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if !value.is_finite() {
        default
    } else {
        value.clamp(min, max)
    }
}

fn deserialize_or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de> + Default,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(T::deserialize(value).unwrap_or_default())
}

fn deserialize_bool_true_on_err<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(bool::deserialize(value).unwrap_or(true))
}

fn deserialize_f32_or_default<'de, D>(deserializer: D, default: f32) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(match value {
        toml::Value::Float(v) => v as f32,
        toml::Value::Integer(v) => v as f32,
        _ => default,
    })
}

fn deserialize_split_ratio_or_default<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_f32_or_default(deserializer, SPLIT_RATIO_DEFAULT)
}

fn deserialize_eq_panel_height_or_default<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_f32_or_default(deserializer, EQ_PANEL_HEIGHT_DEFAULT_PX)
}

fn deserialize_deck_height_or_default<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_f32_or_default(deserializer, DECK_HEIGHT_DEFAULT_PX)
}

fn deserialize_inspector_height_or_default<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_f32_or_default(deserializer, INSPECTOR_HEIGHT_DEFAULT_PX)
}

fn deserialize_graph_zoom_or_default<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_f32_or_default(deserializer, GRAPH_ZOOM_DEFAULT)
}

fn deserialize_graph_pan_or_default<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_f32_or_default(deserializer, GRAPH_PAN_DEFAULT)
}

fn deserialize_waveform_zoom_or_default<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_f32_or_default(deserializer, WAVEFORM_ZOOM_DEFAULT)
}

fn deserialize_waveform_time_zoom_or_default<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_f32_or_default(deserializer, WAVEFORM_TIME_ZOOM_DEFAULT)
}

fn deserialize_ui_text_scale_or_default<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    deserialize_f32_or_default(deserializer, UI_TEXT_SCALE_DEFAULT)
}

fn deserialize_optional_non_empty_string<'de, D>(
    deserializer: D,
) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(match value {
        toml::Value::String(s) if !s.trim().is_empty() => Some(s),
        _ => None,
    })
}

/// Persistent GUI pane split ratios, panel heights, and display state (ADR 0060, ADR 0084, ADR 0094).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiLayoutConfig {
    #[serde(deserialize_with = "deserialize_split_ratio_or_default")]
    pub split_ratio: f32,
    #[serde(deserialize_with = "deserialize_eq_panel_height_or_default")]
    pub eq_panel_height_px: f32,
    #[serde(deserialize_with = "deserialize_deck_height_or_default")]
    pub deck_height_px: f32,
    #[serde(
        default = "default_inspector_height_px",
        deserialize_with = "deserialize_inspector_height_or_default"
    )]
    pub inspector_height_px: f32,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub center_pane_mode: CenterPaneMode,
    #[serde(deserialize_with = "deserialize_bool_true_on_err")]
    pub right_pane_collapsed: bool,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub sidebar_tab: SidebarTab,
    #[serde(deserialize_with = "deserialize_bool_true_on_err")]
    pub show_eq_panel: bool,
    /// Whether the bottom BGM / Foley / SE deck is shown (root ADR 0232).
    #[serde(deserialize_with = "deserialize_bool_true_on_err")]
    pub show_bottom_deck: bool,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub se_panel_collapsed: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_non_empty_string"
    )]
    pub se_selected_queue_id: Option<String>,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub waveform_scope: WaveformScope,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub timebase: Timebase,
    #[serde(deserialize_with = "deserialize_graph_zoom_or_default")]
    pub graph_zoom: f32,
    #[serde(deserialize_with = "deserialize_graph_pan_or_default")]
    pub graph_pan_x: f32,
    #[serde(deserialize_with = "deserialize_graph_pan_or_default")]
    pub graph_pan_y: f32,
    #[serde(deserialize_with = "deserialize_waveform_zoom_or_default")]
    pub waveform_zoom: f32,
    #[serde(deserialize_with = "deserialize_waveform_time_zoom_or_default")]
    pub waveform_time_zoom: f32,
    #[serde(
        default = "default_ui_text_scale",
        deserialize_with = "deserialize_ui_text_scale_or_default"
    )]
    pub ui_text_scale: f32,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub waveform_refresh_rate: WaveformRefreshRate,
}

/// Waveform redraw rate selectable for low-overhead use alongside OBS (root ADR 0222).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveformRefreshRate {
    #[default]
    Fps30,
    Fps15,
    Fps10,
}

impl WaveformRefreshRate {
    /// Number of 33 ms UI ticks between waveform frames: 1, 2, or 3.
    #[must_use]
    pub const fn ticks_per_frame(self) -> u32 {
        match self {
            Self::Fps30 => 1,
            Self::Fps15 => 2,
            Self::Fps10 => 3,
        }
    }

    /// Nominal frames per second shown in Settings: 30, 15, or 10.
    #[must_use]
    pub const fn nominal_fps(self) -> u32 {
        match self {
            Self::Fps30 => 30,
            Self::Fps15 => 15,
            Self::Fps10 => 10,
        }
    }
}

impl Default for UiLayoutConfig {
    fn default() -> Self {
        Self {
            split_ratio: SPLIT_RATIO_DEFAULT,
            eq_panel_height_px: EQ_PANEL_HEIGHT_DEFAULT_PX,
            deck_height_px: DECK_HEIGHT_DEFAULT_PX,
            inspector_height_px: INSPECTOR_HEIGHT_DEFAULT_PX,
            center_pane_mode: CenterPaneMode::default(),
            right_pane_collapsed: true,
            sidebar_tab: SidebarTab::default(),
            show_eq_panel: true,
            show_bottom_deck: true,
            se_panel_collapsed: false,
            se_selected_queue_id: None,
            waveform_scope: WaveformScope::default(),
            timebase: Timebase::default(),
            graph_zoom: GRAPH_ZOOM_DEFAULT,
            graph_pan_x: GRAPH_PAN_DEFAULT,
            graph_pan_y: GRAPH_PAN_DEFAULT,
            waveform_zoom: WAVEFORM_ZOOM_DEFAULT,
            waveform_time_zoom: WAVEFORM_TIME_ZOOM_DEFAULT,
            ui_text_scale: UI_TEXT_SCALE_DEFAULT,
            waveform_refresh_rate: WaveformRefreshRate::default(),
        }
    }
}

impl UiLayoutConfig {
    /// Clamps `split_ratio` into `[SPLIT_RATIO_MIN, SPLIT_RATIO_MAX]`.
    #[must_use]
    pub fn clamp_split_ratio(ratio: f32) -> f32 {
        clamp_finite(ratio, SPLIT_RATIO_MIN, SPLIT_RATIO_MAX, SPLIT_RATIO_DEFAULT)
    }

    /// Clamps `eq_panel_height_px` into `[EQ_PANEL_HEIGHT_MIN_PX, EQ_PANEL_HEIGHT_MAX_PX]`.
    #[must_use]
    pub fn clamp_eq_panel_height_px(height_px: f32) -> f32 {
        clamp_finite(
            height_px,
            EQ_PANEL_HEIGHT_MIN_PX,
            EQ_PANEL_HEIGHT_MAX_PX,
            EQ_PANEL_HEIGHT_DEFAULT_PX,
        )
    }

    /// Clamps `deck_height_px` into `[DECK_HEIGHT_MIN_PX, DECK_HEIGHT_MAX_PX]`.
    #[must_use]
    pub fn clamp_deck_height_px(height_px: f32) -> f32 {
        clamp_finite(
            height_px,
            DECK_HEIGHT_MIN_PX,
            DECK_HEIGHT_MAX_PX,
            DECK_HEIGHT_DEFAULT_PX,
        )
    }

    /// Clamps `inspector_height_px` into `[INSPECTOR_HEIGHT_MIN_PX, INSPECTOR_HEIGHT_MAX_PX]` (ADR 0084).
    #[must_use]
    pub fn clamp_inspector_height_px(height_px: f32) -> f32 {
        clamp_finite(
            height_px,
            INSPECTOR_HEIGHT_MIN_PX,
            INSPECTOR_HEIGHT_MAX_PX,
            INSPECTOR_HEIGHT_DEFAULT_PX,
        )
    }

    /// Clamps `graph_zoom` into `[GRAPH_ZOOM_MIN, GRAPH_ZOOM_MAX]`, falling back to `1.0` on non-finite values (ADR 0094).
    #[must_use]
    pub fn clamp_graph_zoom(zoom: f32) -> f32 {
        clamp_finite(zoom, GRAPH_ZOOM_MIN, GRAPH_ZOOM_MAX, GRAPH_ZOOM_DEFAULT)
    }

    /// Clamps `graph_pan_x` / `graph_pan_y` into `[GRAPH_PAN_MIN, GRAPH_PAN_MAX]`, falling back to `0.0` on non-finite values (ADR 0094).
    #[must_use]
    pub fn clamp_graph_pan(pan: f32) -> f32 {
        clamp_finite(pan, GRAPH_PAN_MIN, GRAPH_PAN_MAX, GRAPH_PAN_DEFAULT)
    }

    /// Clamps `waveform_zoom` into `[WAVEFORM_ZOOM_MIN, WAVEFORM_ZOOM_MAX]`, falling back to `1.0` on non-finite values (ADR 0144, ADR 0153).
    #[must_use]
    pub fn clamp_waveform_zoom(zoom: f32) -> f32 {
        clamp_finite(
            zoom,
            WAVEFORM_ZOOM_MIN,
            WAVEFORM_ZOOM_MAX,
            WAVEFORM_ZOOM_DEFAULT,
        )
    }

    /// Clamps `waveform_time_zoom` into `[WAVEFORM_TIME_ZOOM_MIN, WAVEFORM_TIME_ZOOM_MAX]`, falling back to `1.0` on non-finite values (ADR 0165).
    #[must_use]
    pub fn clamp_waveform_time_zoom(zoom: f32) -> f32 {
        clamp_finite(
            zoom,
            WAVEFORM_TIME_ZOOM_MIN,
            WAVEFORM_TIME_ZOOM_MAX,
            WAVEFORM_TIME_ZOOM_DEFAULT,
        )
    }

    /// Clamps `ui_text_scale` into `[UI_TEXT_SCALE_MIN, UI_TEXT_SCALE_MAX]`, falling back to `1.0` on non-finite values (root ADR 0199).
    #[must_use]
    pub fn clamp_ui_text_scale(scale: f32) -> f32 {
        clamp_finite(
            scale,
            UI_TEXT_SCALE_MIN,
            UI_TEXT_SCALE_MAX,
            UI_TEXT_SCALE_DEFAULT,
        )
    }

    /// Returns a copy with all fields clamped to their valid ranges.
    #[must_use]
    pub fn clamped(&self) -> Self {
        Self {
            split_ratio: Self::clamp_split_ratio(self.split_ratio),
            eq_panel_height_px: Self::clamp_eq_panel_height_px(self.eq_panel_height_px),
            deck_height_px: Self::clamp_deck_height_px(self.deck_height_px),
            inspector_height_px: Self::clamp_inspector_height_px(self.inspector_height_px),
            center_pane_mode: self.center_pane_mode,
            right_pane_collapsed: self.right_pane_collapsed,
            sidebar_tab: self.sidebar_tab,
            show_eq_panel: self.show_eq_panel,
            show_bottom_deck: self.show_bottom_deck,
            se_panel_collapsed: self.se_panel_collapsed,
            se_selected_queue_id: self
                .se_selected_queue_id
                .as_ref()
                .filter(|s| !s.trim().is_empty())
                .cloned(),
            waveform_scope: self.waveform_scope,
            timebase: self.timebase,
            graph_zoom: Self::clamp_graph_zoom(self.graph_zoom),
            graph_pan_x: Self::clamp_graph_pan(self.graph_pan_x),
            graph_pan_y: Self::clamp_graph_pan(self.graph_pan_y),
            waveform_zoom: Self::clamp_waveform_zoom(self.waveform_zoom),
            waveform_time_zoom: Self::clamp_waveform_time_zoom(self.waveform_time_zoom),
            ui_text_scale: Self::clamp_ui_text_scale(self.ui_text_scale),
            waveform_refresh_rate: self.waveform_refresh_rate,
        }
    }
}

/// Recording target source persisted in `config.toml` (ADR 0026).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecordingTarget {
    #[default]
    MonitorOutput,
    Input {
        id: String,
    },
    OutputBus {
        id: String,
    },
}

/// Recording settings persisted in `config.toml` (ADR 0026).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    #[serde(default)]
    pub target: RecordingTarget,
}

/// `Settings - Audio Recording` で提示する選択可能な録音ターゲット候補 (ADR 0074)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingTargetCandidate {
    /// 設定保存および録音開始に用いるターゲット値。
    pub target: RecordingTarget,
    /// GUI ボタンへ表示する利用者向けラベル（例: `"Monitor Output"`, `"Input: Mic 1"`, `"Bus: Main"`）。
    pub label: String,
}

fn is_graph_endpoint_connected(
    graph: &AudioGraphConfig,
    kind: GraphNodeKind,
    device_id: &str,
) -> bool {
    graph.nodes.iter().any(|node| {
        node.kind == kind
            && node.device_id.as_deref() == Some(device_id)
            && graph.edges.iter().any(|edge| {
                edge.enabled
                    && match kind {
                        GraphNodeKind::Input => edge.from.node_id == node.id,
                        GraphNodeKind::Output => edge.to.node_id == node.id,
                        _ => false,
                    }
            })
    })
}

fn is_device_recording_selectable(
    config: &VoxidConfig,
    kind: GraphNodeKind,
    device_id: &str,
) -> bool {
    config
        .graph
        .as_ref()
        .is_none_or(|graph| is_graph_endpoint_connected(graph, kind, device_id))
}

/// 指定された `target` が現在の構成において選択可能（存在し、グラフ接続済み）かを判定する (ADR 0074, ADR 0090)。
/// `OFF`（`enabled == false` および `node.enabled == false`）はミュート扱いであり除外しない。
#[must_use]
pub fn is_recording_target_active(config: &VoxidConfig, target: &RecordingTarget) -> bool {
    match target {
        RecordingTarget::MonitorOutput => true,
        RecordingTarget::Input { id } => config.inputs.iter().any(|d| {
            d.id == *id && is_device_recording_selectable(config, GraphNodeKind::Input, &d.id)
        }),
        RecordingTarget::OutputBus { id } => config.outputs.iter().any(|d| {
            d.id == *id && is_device_recording_selectable(config, GraphNodeKind::Output, &d.id)
        }),
    }
}

/// 非アクティブな `config.recording.target` を `RecordingTarget::MonitorOutput` へフォールバックして返す (ADR 0074)。
/// 返り値の 2 番目の要素はフォールバックが発生したかを示す。
#[must_use]
pub fn resolve_effective_recording_target(config: &VoxidConfig) -> (RecordingTarget, bool) {
    if is_recording_target_active(config, &config.recording.target) {
        (config.recording.target.clone(), false)
    } else {
        (RecordingTarget::MonitorOutput, true)
    }
}

fn display_name<'a>(id: &'a str, name: &'a str) -> &'a str {
    let trimmed = name.trim();
    if trimmed.is_empty() { id } else { trimmed }
}

fn build_device_candidates<F>(
    items: &[(&str, &str)],
    prefix: &str,
    make_target: F,
) -> Vec<RecordingTargetCandidate>
where
    F: Fn(String) -> RecordingTarget,
{
    let mut name_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for &(id, name) in items {
        *name_counts.entry(display_name(id, name)).or_insert(0) += 1;
    }
    items
        .iter()
        .map(|&(id, name)| {
            let disp = display_name(id, name);
            let label = if name_counts.get(disp).copied().unwrap_or(0) > 1 {
                format!("{prefix}: {disp} ({id})")
            } else {
                format!("{prefix}: {disp}")
            };
            RecordingTargetCandidate {
                target: make_target(id.to_string()),
                label,
            }
        })
        .collect()
}

/// 現在の構成で選択可能な録音ターゲット候補一覧を、表示ラベル付きで構築する (ADR 0074, ADR 0090)。
/// `OFF`（`enabled == false` および `node.enabled == false`）はミュート扱いであり候補へ含める。
#[must_use]
pub fn eligible_recording_targets(config: &VoxidConfig) -> Vec<RecordingTargetCandidate> {
    let mut candidates = vec![RecordingTargetCandidate {
        target: RecordingTarget::MonitorOutput,
        label: "Monitor Output".to_string(),
    }];
    let selectable_inputs: Vec<(&str, &str)> = config
        .inputs
        .iter()
        .filter(|d| is_device_recording_selectable(config, GraphNodeKind::Input, &d.id))
        .map(|d| (d.id.as_str(), d.name.as_str()))
        .collect();
    candidates.extend(build_device_candidates(&selectable_inputs, "Input", |id| {
        RecordingTarget::Input { id }
    }));

    let selectable_outputs: Vec<(&str, &str)> = config
        .outputs
        .iter()
        .filter(|d| is_device_recording_selectable(config, GraphNodeKind::Output, &d.id))
        .map(|d| (d.id.as_str(), d.name.as_str()))
        .collect();
    candidates.extend(build_device_candidates(&selectable_outputs, "Bus", |id| {
        RecordingTarget::OutputBus { id }
    }));

    candidates
}

/// Automatic protection mode against howling and sustained overload (ADR 0021).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HowlingProtectionMode {
    #[default]
    AutoAttenuate,
    AutoDisable,
    Off,
}

impl HowlingProtectionMode {
    /// Cycles `AutoAttenuate -> AutoDisable -> Off -> AutoAttenuate`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::AutoAttenuate => Self::AutoDisable,
            Self::AutoDisable => Self::Off,
            Self::Off => Self::AutoAttenuate,
        }
    }

    /// Encodes the mode into a compact `u8` for atomic telemetry.
    #[must_use]
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::AutoAttenuate => 0,
            Self::AutoDisable => 1,
            Self::Off => 2,
        }
    }

    /// Decodes a `u8` value from atomic telemetry into [`HowlingProtectionMode`].
    #[must_use]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::AutoDisable,
            2 => Self::Off,
            _ => Self::AutoAttenuate,
        }
    }
}

/// Howling protection settings persisted in `config.toml` (ADR 0021).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HowlingGuardConfig {
    pub mode: HowlingProtectionMode,
    pub threshold_dbfs: f32,
    pub sustain_ms: u32,
    pub attenuation_db: f32,
    pub safety_ceiling_dbfs: f32,
}

impl Default for HowlingGuardConfig {
    fn default() -> Self {
        Self {
            mode: HowlingProtectionMode::AutoAttenuate,
            threshold_dbfs: -3.0,
            sustain_ms: 80,
            attenuation_db: -18.0,
            safety_ceiling_dbfs: -1.0,
        }
    }
}

/// Audio asset category for the asset browser (ADR 0019).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioAssetCategory {
    Bgm,
    Sfx,
    Recorded,
}

impl AudioAssetCategory {
    /// Human-readable short label for UI badges and filters.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Bgm => "BGM",
            Self::Sfx => "SFX",
            Self::Recorded => "Recorded",
        }
    }
}

fn default_bgm_dirs() -> Vec<String> {
    vec!["assets/bgm".to_string()]
}

fn default_sfx_dirs() -> Vec<String> {
    vec!["assets/sfx".to_string()]
}

fn default_recorded_dirs() -> Vec<String> {
    vec!["recordings".to_string()]
}

/// Per-category directory list scanned for `.wav` audio assets (ADR 0019).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioAssetDirsConfig {
    #[serde(default = "default_bgm_dirs")]
    pub bgm: Vec<String>,
    #[serde(default = "default_sfx_dirs")]
    pub sfx: Vec<String>,
    #[serde(default = "default_recorded_dirs")]
    pub recorded: Vec<String>,
}

impl Default for AudioAssetDirsConfig {
    fn default() -> Self {
        Self {
            bgm: default_bgm_dirs(),
            sfx: default_sfx_dirs(),
            recorded: default_recorded_dirs(),
        }
    }
}

/// Manually registered audio asset entry persisted in `config.toml` (ADR 0019).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualAudioAsset {
    pub name: String,
    pub path: String,
    pub category: AudioAssetCategory,
}

/// Audio asset library configuration persisted in `config.toml` (ADR 0019).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AudioAssetLibraryConfig {
    #[serde(default)]
    pub asset_dirs: AudioAssetDirsConfig,
    #[serde(default)]
    pub manual_assets: Vec<ManualAudioAsset>,
}

/// Minimum supported hardware buffer size in frames (ADR 0023).
pub const MIN_BUFFER_FRAMES: u32 = 64;

/// Maximum supported hardware buffer size in frames (ADR 0023).
pub const MAX_BUFFER_FRAMES: u32 = 4096;

/// Standard buffer size presets exposed in the GUI top bar (ADR 0023).
pub const BUFFER_FRAME_PRESETS: [u32; 4] = [64, 128, 256, 512];

/// Policy for non-direct capture callback block size relative to output `buffer_frames` (ADR 0188, ADR 0203).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureBlockPolicy {
    /// Decouple non-direct capture requests to `<= 128` frames (ADR 0123 I3).
    Decoupled128,
    /// Request the same block size as `AudioSettings::buffer_frames` and scale ASRC target fill.
    #[default]
    MatchOutput,
}

/// Basic audio processing settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioSettings {
    pub sample_rate: u32,
    pub buffer_frames: u32,
    #[serde(default)]
    pub capture_block_policy: CaptureBlockPolicy,
}

impl AudioSettings {
    /// Returns `true` when `buffer_frames` is a power of two within `64..=4096` (ADR 0023).
    #[must_use]
    pub const fn is_valid_buffer_frames(buffer_frames: u32) -> bool {
        buffer_frames >= MIN_BUFFER_FRAMES
            && buffer_frames <= MAX_BUFFER_FRAMES
            && buffer_frames.is_power_of_two()
    }
}

/// Input channel solo monitor mode.
/// Legacy `solo = true` deserializes as `Afl`, and `solo = false` as `Off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSoloMode {
    #[default]
    Off,
    Pfl,
    Afl,
}

fn deserialize_solo_compat<'de, D>(deserializer: D) -> Result<InputSoloMode, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum SoloCompat {
        Bool(bool),
        Mode(InputSoloMode),
    }
    match SoloCompat::deserialize(deserializer)? {
        SoloCompat::Bool(true) => Ok(InputSoloMode::Afl),
        SoloCompat::Bool(false) => Ok(InputSoloMode::Off),
        SoloCompat::Mode(mode) => Ok(mode),
    }
}

fn default_true() -> bool {
    true
}

/// Audio source kind for an input channel (ADR 0013).
/// Defaults to [`InputSourceKind::Virtual`] for backward compatibility with older configs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSourceKind {
    #[default]
    Virtual,
    PhysicalDevice,
    Application,
    SystemAudio,
    /// Legacy; accepted only as migration input (ADR 0223).
    LoopAudio,
    /// Legacy; accepted only as migration input (ADR 0223).
    OneShotAudio,
    SeQueue,
    /// Output of the BGM deck (ADR 0223).
    BgmDeck,
    /// Sum of all playing foley loops (ADR 0223).
    FoleyLoops,
}

impl InputSourceKind {
    /// Returns `true` for inputs fed by an in-app deck or queue instead of a device or app.
    #[must_use]
    pub const fn is_deck(self) -> bool {
        matches!(self, Self::SeQueue | Self::BgmDeck | Self::FoleyLoops)
    }
}

/// Legacy role of a `LoopAudio` input, read only as migration input (ADR 0213, ADR 0223).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopAudioRole {
    #[default]
    Bgm,
    Foley,
}

impl LoopAudioRole {
    /// Returns `true` when this role is the default (`Bgm`), used to omit defaults from TOML.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Bgm)
    }
}

/// Legacy per-input audio file, read only as migration input (ADR 0015, ADR 0213, ADR 0223).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AudioFileSourceConfig {
    pub path: String,
    #[serde(default)]
    pub auto_play: bool,
    #[serde(default, skip_serializing_if = "LoopAudioRole::is_default")]
    pub role: LoopAudioRole,
}

impl AudioFileSourceConfig {
    /// Constructs a file source config with the default [`LoopAudioRole::Bgm`] role.
    #[must_use]
    pub fn new(path: impl Into<String>, auto_play: bool) -> Self {
        Self {
            path: path.into(),
            auto_play,
            role: LoopAudioRole::Bgm,
        }
    }
}

/// Target kind for an output channel (ADR 0013).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputTargetKind {
    #[default]
    Virtual,
    PhysicalDevice,
}

/// Selector identifying an application audio source (ADR 0013).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AppAudioSelector {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

impl AppAudioSelector {
    /// Returns `true` when at least one of `bundle_id` or `process_name` is non-empty.
    #[must_use]
    pub fn has_non_empty_identity(&self) -> bool {
        let has_bundle = self
            .bundle_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_process = self
            .process_name
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        has_bundle || has_process
    }
}

/// Input stereo/mono channel routing applied before panning and metering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputChannelMode {
    /// Keep L and R channels as captured (`[L, R]`).
    #[default]
    Stereo,
    /// Duplicate the left channel to both L and R (`[L, L]`).
    MonoL,
    /// Duplicate the right channel to both L and R (`[R, R]`).
    MonoR,
    /// Sum L and R equally into both L and R (`[0.5 * (L + R), 0.5 * (L + R)]`).
    MonoSum,
}

impl InputChannelMode {
    /// Returns `true` when this mode is the backward-compatible default (`Stereo`).
    #[must_use]
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Stereo)
    }

    /// Routes one stereo frame without heap allocations and clamps non-finite values to `0.0`.
    #[must_use]
    #[inline]
    pub fn route_frame(self, frame: [f32; 2]) -> [f32; 2] {
        let l = if frame[0].is_finite() { frame[0] } else { 0.0 };
        let r = if frame[1].is_finite() { frame[1] } else { 0.0 };
        match self {
            Self::Stereo => [l, r],
            Self::MonoL => [l, l],
            Self::MonoR => [r, r],
            Self::MonoSum => {
                let m = 0.5 * (l + r);
                let safe = if m.is_finite() { m } else { 0.0 };
                [safe, safe]
            }
        }
    }
}

/// An input device with its mixer parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputDevice {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub source_kind: InputSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_selector: Option<AppAudioSelector>,
    #[serde(default)]
    pub driver_device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_file: Option<AudioFileSourceConfig>,
    pub gain_db: f32,
    /// Normalized stereo pan (-1.0 full left, 0.0 center, +1.0 full right).
    pub pan: f32,
    pub mute: bool,
    #[serde(default, deserialize_with = "deserialize_solo_compat")]
    pub solo: InputSoloMode,
    pub phase_invert: bool,
    /// Delay compensation in milliseconds (0.0..=500.0).
    pub delay_ms: f32,
    pub bypass: bool,
    #[serde(default, skip_serializing_if = "InputChannelMode::is_default")]
    pub channel_mode: InputChannelMode,
    #[serde(default, skip_serializing_if = "ParametricEqConfig::is_default")]
    pub eq: ParametricEqConfig,
    /// When `source_kind` is `SystemAudio`, mutes direct OS speaker output in the CoreAudio Process Tap (`CATapMuted`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub mute_system_output: bool,
}

/// An output bus or output device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub target_kind: OutputTargetKind,
    #[serde(default)]
    pub driver_device: Option<String>,
    pub gain_db: f32,
    pub mute: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub monitor: bool,
    #[serde(default, skip_serializing_if = "ParametricEqConfig::is_default")]
    pub eq: ParametricEqConfig,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Kind of a channel group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    Dca,
    Link,
    Output,
}

impl GroupKind {
    #[must_use]
    pub const fn is_output(self) -> bool {
        matches!(self, GroupKind::Output)
    }
}

/// A group that bundles several channels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelGroup {
    pub id: String,
    pub name: String,
    pub kind: GroupKind,
    #[serde(default)]
    pub member_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub gain_db: f32,
    pub mute: bool,
    #[serde(default)]
    pub solo: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub monitor: bool,
    #[serde(
        default,
        skip_serializing_if = "is_false",
        deserialize_with = "deserialize_or_default"
    )]
    pub collapsed: bool,
}

/// Fader position of a send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendTap {
    PreFader,
    PostFader,
}

/// A send from an input to an output bus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerSend {
    pub input_id: String,
    pub output_id: String,
    pub level_db: f32,
    pub tap: SendTap,
    pub enabled: bool,
}

/// A snapshot that switches the mixer state at once (`snapshots/<id>.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerSnapshot {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub inputs: Vec<InputDevice>,
    #[serde(default)]
    pub outputs: Vec<OutputDevice>,
    #[serde(default)]
    pub groups: Vec<ChannelGroup>,
    #[serde(default)]
    pub sends: Vec<MixerSend>,
}

/// A voice conversion profile (`profiles/<id>.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceProfile {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub stages: Vec<PipelineStageConfig>,
}

/// Voice conversion tuning mode (ADR 0038).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceTuningMode {
    #[default]
    Manual,
    Sampled,
    LiveDynamic,
}

impl VoiceTuningMode {
    /// Parses a mode string (`manual`, `sampled`, `live_dynamic`).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "manual" => Some(Self::Manual),
            "sampled" => Some(Self::Sampled),
            "live_dynamic" | "live-dynamic" | "livedynamic" => Some(Self::LiveDynamic),
            _ => None,
        }
    }

    /// Returns the canonical snake_case identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Sampled => "sampled",
            Self::LiveDynamic => "live_dynamic",
        }
    }

    /// Encodes the mode into an `f32` for lock-free `SetGraphNodeParam` updates.
    #[must_use]
    pub const fn to_param_f32(self) -> f32 {
        match self {
            Self::Manual => 0.0,
            Self::Sampled => 1.0,
            Self::LiveDynamic => 2.0,
        }
    }

    /// Decodes a numeric parameter value back into a [`VoiceTuningMode`].
    #[must_use]
    pub fn from_param_f32(value: f32) -> Self {
        if !value.is_finite() {
            return Self::Manual;
        }
        match value.round().clamp(0.0, 2.0) as i32 {
            1 => Self::Sampled,
            2 => Self::LiveDynamic,
            _ => Self::Manual,
        }
    }
}

impl fmt::Display for VoiceTuningMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

pub const BINAURAL_MIN_AZIMUTH_DEG: f32 = -180.0;
pub const BINAURAL_MAX_AZIMUTH_DEG: f32 = 180.0;
pub const BINAURAL_MIN_ELEVATION_DEG: f32 = -90.0;
pub const BINAURAL_MAX_ELEVATION_DEG: f32 = 90.0;
pub const BINAURAL_MIN_DISTANCE_M: f32 = 0.2;
pub const BINAURAL_MAX_DISTANCE_M: f32 = 20.0;
pub const BINAURAL_REF_DISTANCE_M: f32 = 1.0;

/// Spatialization algorithm mode for `BinauralPanner` (ADR 0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinauralMode {
    #[default]
    ItdIld,
    Hrtf,
}

impl BinauralMode {
    /// Parses a mode string (`itd_ild`, `hrtf`).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "itd_ild" => Some(Self::ItdIld),
            "hrtf" => Some(Self::Hrtf),
            _ => None,
        }
    }

    /// Returns the canonical snake_case identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ItdIld => "itd_ild",
            Self::Hrtf => "hrtf",
        }
    }

    /// Encodes the mode into an `f32` for lock-free `SetGraphNodeParam` updates.
    #[must_use]
    pub const fn to_param_f32(self) -> f32 {
        match self {
            Self::ItdIld => 0.0,
            Self::Hrtf => 1.0,
        }
    }

    /// Decodes a numeric parameter value back into a [`BinauralMode`].
    #[must_use]
    pub fn from_param_f32(value: f32) -> Self {
        if !value.is_finite() {
            return Self::ItdIld;
        }
        match value.round().clamp(0.0, 1.0) as i32 {
            1 => Self::Hrtf,
            _ => Self::ItdIld,
        }
    }
}

/// Default parameter bundle for a [`VoiceIsolationPreset`] (ADR 0193).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceIsolationPresetDefaults {
    pub ns_enabled: bool,
    pub ns_strength: f32,
    pub aec_enabled: bool,
    pub aec_strength: f32,
    pub residual_echo_suppression: f32,
    pub voice_gate_threshold_db: f32,
}

/// Preset mode for the integrated neural NS + PB-FDAF AEC node (`VoiceIsolation`, ADR 0193).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceIsolationPreset {
    Off,
    Light,
    #[default]
    Standard,
    Aggressive,
}

impl VoiceIsolationPreset {
    /// All presets in UI display order.
    pub const ALL: [Self; 4] = [Self::Off, Self::Light, Self::Standard, Self::Aggressive];

    /// Parses a preset string (`off`, `light`, `standard`, `aggressive`).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Self::Off),
            "light" => Some(Self::Light),
            "standard" => Some(Self::Standard),
            "aggressive" => Some(Self::Aggressive),
            _ => None,
        }
    }

    /// Returns the canonical snake_case identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Light => "light",
            Self::Standard => "standard",
            Self::Aggressive => "aggressive",
        }
    }

    /// Returns the human-readable UI label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Light => "Light",
            Self::Standard => "Standard",
            Self::Aggressive => "Aggressive",
        }
    }

    /// Returns the short badge label for node cards.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Light => "Light",
            Self::Standard => "Std",
            Self::Aggressive => "Aggr",
        }
    }

    /// Encodes the preset into an `f32` for lock-free `SetGraphNodeParam` updates.
    #[must_use]
    pub const fn to_param_f32(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Light => 1.0,
            Self::Standard => 2.0,
            Self::Aggressive => 3.0,
        }
    }

    /// Decodes a numeric parameter value back into a [`VoiceIsolationPreset`].
    #[must_use]
    pub fn from_param_f32(value: f32) -> Self {
        if !value.is_finite() {
            return Self::Standard;
        }
        match value.round().clamp(0.0, 3.0) as i32 {
            0 => Self::Off,
            1 => Self::Light,
            3 => Self::Aggressive,
            _ => Self::Standard,
        }
    }

    /// Returns the preset parameter table values defined by ADR 0193 §2.
    #[must_use]
    pub const fn defaults(self) -> VoiceIsolationPresetDefaults {
        match self {
            Self::Off => VoiceIsolationPresetDefaults {
                ns_enabled: false,
                ns_strength: 0.0,
                aec_enabled: false,
                aec_strength: 0.0,
                residual_echo_suppression: 0.0,
                voice_gate_threshold_db: -90.0,
            },
            Self::Light => VoiceIsolationPresetDefaults {
                ns_enabled: true,
                ns_strength: 0.55,
                aec_enabled: true,
                aec_strength: 0.55,
                residual_echo_suppression: 0.35,
                voice_gate_threshold_db: -75.0,
            },
            Self::Standard => VoiceIsolationPresetDefaults {
                ns_enabled: true,
                ns_strength: 0.85,
                aec_enabled: true,
                aec_strength: 0.85,
                residual_echo_suppression: 0.70,
                voice_gate_threshold_db: -60.0,
            },
            Self::Aggressive => VoiceIsolationPresetDefaults {
                ns_enabled: true,
                ns_strength: 1.00,
                aec_enabled: true,
                aec_strength: 1.00,
                residual_echo_suppression: 0.95,
                voice_gate_threshold_db: -48.0,
            },
        }
    }

    /// Builds a complete TOML parameter map for this preset (preserving `aec_delay_ms = 0.0`).
    #[must_use]
    pub fn to_params_map(self, aec_delay_ms: f64) -> BTreeMap<String, toml::Value> {
        let round2 = |v: f32| (f64::from(v) * 100.0).round() / 100.0;
        let d = self.defaults();
        let mut params = BTreeMap::new();
        params.insert(
            "preset".to_string(),
            toml::Value::String(self.as_str().to_string()),
        );
        params.insert("ns_enabled".to_string(), toml::Value::Boolean(d.ns_enabled));
        params.insert(
            "ns_strength".to_string(),
            toml::Value::Float(round2(d.ns_strength)),
        );
        params.insert(
            "aec_enabled".to_string(),
            toml::Value::Boolean(d.aec_enabled),
        );
        params.insert(
            "aec_strength".to_string(),
            toml::Value::Float(round2(d.aec_strength)),
        );
        params.insert(
            "aec_delay_ms".to_string(),
            toml::Value::Float(if aec_delay_ms.is_finite() {
                aec_delay_ms.clamp(0.0, 200.0)
            } else {
                0.0
            }),
        );
        params.insert(
            "residual_echo_suppression".to_string(),
            toml::Value::Float(round2(d.residual_echo_suppression)),
        );
        params.insert(
            "voice_gate_threshold_db".to_string(),
            toml::Value::Float(round2(d.voice_gate_threshold_db)),
        );
        params
    }
}

impl fmt::Display for BinauralMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 8-way direction presets relative to the microphone front reference (ADR 0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinauralDirectionPreset {
    Front,
    FrontRight,
    Right,
    BackRight,
    Back,
    BackLeft,
    Left,
    FrontLeft,
}

impl BinauralDirectionPreset {
    /// Azimuth offset in degrees relative to the microphone front.
    #[must_use]
    pub const fn offset_deg(self) -> f32 {
        match self {
            Self::Front => 0.0,
            Self::FrontRight => 45.0,
            Self::Right => 90.0,
            Self::BackRight => 135.0,
            Self::Back => 180.0,
            Self::BackLeft => -135.0,
            Self::Left => -90.0,
            Self::FrontLeft => -45.0,
        }
    }

    /// Full direction label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Front => "Front",
            Self::FrontRight => "Front-Right",
            Self::Right => "Right",
            Self::BackRight => "Back-Right",
            Self::Back => "Back",
            Self::BackLeft => "Back-Left",
            Self::Left => "Left",
            Self::FrontLeft => "Front-Left",
        }
    }

    /// Compact direction label for node cards and preset buttons.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Front => "Front",
            Self::FrontRight => "FR",
            Self::Right => "Right",
            Self::BackRight => "BR",
            Self::Back => "Back",
            Self::BackLeft => "BL",
            Self::Left => "Left",
            Self::FrontLeft => "FL",
        }
    }

    /// Maps an effective azimuth in degrees into one of the 8 direction sectors.
    #[must_use]
    pub fn from_effective_azimuth(effective_azimuth_deg: f32) -> Self {
        let a = wrap_azimuth_deg(effective_azimuth_deg);
        if (-22.5..=22.5).contains(&a) {
            Self::Front
        } else if a > 22.5 && a < 67.5 {
            Self::FrontRight
        } else if (67.5..=112.5).contains(&a) {
            Self::Right
        } else if a > 112.5 && a < 157.5 {
            Self::BackRight
        } else if !(..=-157.5).contains(&a) && a < 157.5 {
            // Remaining negative sectors: (-157.5, -22.5)
            if a > -67.5 {
                Self::FrontLeft
            } else if a >= -112.5 {
                Self::Left
            } else {
                Self::BackLeft
            }
        } else {
            Self::Back
        }
    }
}

/// Wraps any finite azimuth angle into `[-180.0, 180.0]`, normalizing non-finite values to `0.0`.
#[must_use]
pub fn wrap_azimuth_deg(deg: f32) -> f32 {
    if !deg.is_finite() {
        return 0.0;
    }
    if (BINAURAL_MIN_AZIMUTH_DEG..=BINAURAL_MAX_AZIMUTH_DEG).contains(&deg) {
        return if deg == 0.0 { 0.0 } else { deg };
    }
    let wrapped = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if deg > 0.0 && wrapped == -180.0 {
        180.0
    } else if wrapped == 0.0 {
        0.0
    } else {
        wrapped
    }
}

/// Computes the effective azimuth relative to `reference_yaw_deg`.
#[must_use]
pub fn effective_binaural_azimuth_deg(azimuth_deg: f32, reference_yaw_deg: f32) -> f32 {
    let az = wrap_azimuth_deg(azimuth_deg);
    let yaw = wrap_azimuth_deg(reference_yaw_deg);
    wrap_azimuth_deg(az - yaw)
}

/// Computes the absolute `azimuth_deg` for a direction preset relative to `reference_yaw_deg`.
#[must_use]
pub fn binaural_preset_target_azimuth(
    preset: BinauralDirectionPreset,
    reference_yaw_deg: f32,
) -> f32 {
    let yaw = wrap_azimuth_deg(reference_yaw_deg);
    wrap_azimuth_deg(yaw + preset.offset_deg())
}

/// STFT latency mode for voice conversion (ADR 0123).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceConversionLatencyMode {
    #[default]
    Standard,
    LowLatency,
}

impl VoiceConversionLatencyMode {
    /// Parses a latency mode string (`standard`, `low_latency`).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "standard" => Some(Self::Standard),
            "low_latency" | "low-latency" | "lowlatency" => Some(Self::LowLatency),
            _ => None,
        }
    }

    /// Returns the canonical snake_case identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::LowLatency => "low_latency",
        }
    }

    /// Encodes the mode into an `f32` for parameter maps.
    #[must_use]
    pub const fn to_param_f32(self) -> f32 {
        match self {
            Self::Standard => 0.0,
            Self::LowLatency => 1.0,
        }
    }

    /// Decodes a numeric parameter value back into a [`VoiceConversionLatencyMode`].
    #[must_use]
    pub fn from_param_f32(value: f32) -> Self {
        if !value.is_finite() {
            return Self::Standard;
        }
        match value.round().clamp(0.0, 1.0) as i32 {
            1 => Self::LowLatency,
            _ => Self::Standard,
        }
    }
}

impl fmt::Display for VoiceConversionLatencyMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Core DSP parameters for voice conversion (ADR 0038, ADR 0085, ADR 0123).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceConversionParams {
    pub pitch_semitones: f32,
    pub formant_shift_st: f32,
    pub stereo_width_pct: f32,
    pub mix_pct: f32,
    pub breathiness_pct: f32,
    pub spectral_tilt_db: f32,
    #[serde(default)]
    pub latency_mode: VoiceConversionLatencyMode,
}

impl Default for VoiceConversionParams {
    fn default() -> Self {
        Self {
            pitch_semitones: 0.0,
            formant_shift_st: 0.0,
            stereo_width_pct: 100.0,
            mix_pct: 100.0,
            breathiness_pct: 0.0,
            spectral_tilt_db: 0.0,
            latency_mode: VoiceConversionLatencyMode::Standard,
        }
    }
}

impl VoiceConversionParams {
    /// Returns a copy with all parameters sanitized and clamped to ADR 0038 / ADR 0085 ranges.
    #[must_use]
    pub fn clamped(&self) -> Self {
        let finite_or = |v: f32, default: f32| if v.is_finite() { v } else { default };
        Self {
            pitch_semitones: finite_or(self.pitch_semitones, 0.0).clamp(-12.0, 12.0),
            formant_shift_st: finite_or(self.formant_shift_st, 0.0).clamp(-12.0, 12.0),
            stereo_width_pct: finite_or(self.stereo_width_pct, 100.0).clamp(0.0, 200.0),
            mix_pct: finite_or(self.mix_pct, 100.0).clamp(0.0, 100.0),
            breathiness_pct: finite_or(self.breathiness_pct, 0.0).clamp(0.0, 100.0),
            spectral_tilt_db: finite_or(self.spectral_tilt_db, 0.0).clamp(-6.0, 6.0),
            latency_mode: self.latency_mode,
        }
    }

    /// Validates that all parameters are finite and within ADR 0038 / ADR 0085 ranges.
    pub fn validate(&self) -> Result<(), ValidationError> {
        if !self.pitch_semitones.is_finite() || !(-12.0..=12.0).contains(&self.pitch_semitones) {
            return Err(ValidationError::InvalidVoiceConversionParam {
                field: "pitch_semitones",
            });
        }
        if !self.formant_shift_st.is_finite() || !(-12.0..=12.0).contains(&self.formant_shift_st) {
            return Err(ValidationError::InvalidVoiceConversionParam {
                field: "formant_shift_st",
            });
        }
        if !self.stereo_width_pct.is_finite() || !(0.0..=200.0).contains(&self.stereo_width_pct) {
            return Err(ValidationError::InvalidVoiceConversionParam {
                field: "stereo_width_pct",
            });
        }
        if !self.mix_pct.is_finite() || !(0.0..=100.0).contains(&self.mix_pct) {
            return Err(ValidationError::InvalidVoiceConversionParam { field: "mix_pct" });
        }
        if !self.breathiness_pct.is_finite() || !(0.0..=100.0).contains(&self.breathiness_pct) {
            return Err(ValidationError::InvalidVoiceConversionParam {
                field: "breathiness_pct",
            });
        }
        if !self.spectral_tilt_db.is_finite() || !(-6.0..=6.0).contains(&self.spectral_tilt_db) {
            return Err(ValidationError::InvalidVoiceConversionParam {
                field: "spectral_tilt_db",
            });
        }
        Ok(())
    }
}

/// Speaker baseline features extracted during sampled calibration (ADR 0038).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpeakerBaseline {
    pub f0_median_hz: f32,
    pub f0_iqr_hz: f32,
    pub formant_ratios: [f32; 3],
    pub sample_duration_ms: u32,
}

impl SpeakerBaseline {
    /// Validates that all baseline measurements are finite and physically plausible.
    pub fn validate(&self) -> Result<(), ValidationError> {
        if !self.f0_median_hz.is_finite() || self.f0_median_hz <= 0.0 {
            return Err(ValidationError::InvalidSpeakerBaseline {
                field: "f0_median_hz",
            });
        }
        if !self.f0_iqr_hz.is_finite() || self.f0_iqr_hz < 0.0 {
            return Err(ValidationError::InvalidSpeakerBaseline { field: "f0_iqr_hz" });
        }
        if !self
            .formant_ratios
            .iter()
            .all(|r| r.is_finite() && *r > 0.0)
        {
            return Err(ValidationError::InvalidSpeakerBaseline {
                field: "formant_ratios",
            });
        }
        Ok(())
    }
}

/// Plain-text voice profile persisted at `profiles/<id>.toml` (ADR 0038).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceProfileConfig {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub mode: VoiceTuningMode,
    #[serde(default)]
    pub params: VoiceConversionParams,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_f0_hz: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<SpeakerBaseline>,
    #[serde(default)]
    pub stages: Vec<PipelineStageConfig>,
}

/// Returns `true` when `id` is a valid profile identifier (`profiles/<id>.toml`).
#[must_use]
pub fn is_valid_profile_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Reusable audio configuration persisted at `config-profiles/<id>.toml` (ADR 0167).
///
/// Machine-local settings (`window_bounds`, `ui_layout`, `local_bridge`,
/// `obs_websocket`, `recording`, `assets`, `monitor_device`,
/// `last_monitor_device`, and `active_config_profile`) always stay in root `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigProfile {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional audio format override; inherits root `config.toml`'s `audio` when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
    #[serde(default)]
    pub inputs: Vec<InputDevice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_order: Vec<String>,
    #[serde(default)]
    pub outputs: Vec<OutputDevice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_order: Vec<String>,
    #[serde(default)]
    pub groups: Vec<ChannelGroup>,
    #[serde(default)]
    pub sends: Vec<MixerSend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<AudioGraphConfig>,
    #[serde(default)]
    pub howling_guard: HowlingGuardConfig,
    #[serde(default)]
    pub ducking: Vec<SidechainDuckingConfig>,
    #[serde(default, skip_serializing_if = "ParametricEqConfig::is_default")]
    pub master_eq: ParametricEqConfig,
    #[serde(default)]
    pub bgm_deck: BgmDeckConfig,
    #[serde(default, skip_serializing_if = "FoleyLoopsConfig::is_empty")]
    pub foley_loops: FoleyLoopsConfig,
    #[serde(default)]
    pub se_queues: Vec<SeQueueConfig>,
    #[serde(default)]
    pub se_buttons: Vec<SeButtonConfig>,
}

/// Validates a configuration profile ID using the same path-safe rule as `is_valid_profile_id`.
#[must_use]
pub fn is_valid_config_profile_id(id: &str) -> bool {
    is_valid_profile_id(id)
}

/// Merges `profile`'s audio section with `base`'s machine-local section without
/// mutating either input (ADR 0167).
#[must_use]
pub fn merge_config_profile(base: &VoxidConfig, profile: &ConfigProfile) -> VoxidConfig {
    let mut merged = base.clone();
    merged.active_config_profile = Some(profile.id.clone());
    if let Some(ref audio) = profile.audio {
        merged.audio = audio.clone();
    }
    merged.active_snapshot = profile.active_snapshot.clone();
    merged.active_profile = profile.active_profile.clone();
    merged.inputs = profile.inputs.clone();
    merged.input_order = profile.input_order.clone();
    merged.outputs = profile.outputs.clone();
    merged.output_order = profile.output_order.clone();
    merged.groups = profile.groups.clone();
    merged.sends = profile.sends.clone();
    merged.graph = profile.graph.clone();
    merged.howling_guard = profile.howling_guard.clone();
    merged.ducking = profile.ducking.clone();
    merged.master_eq = profile.master_eq.clone();
    merged.bgm_deck = profile.bgm_deck.clone();
    merged.foley_loops = profile.foley_loops.clone();
    merged.se_queues = profile.se_queues.clone();
    merged.se_buttons = profile.se_buttons.clone();
    merged
}

impl ConfigProfile {
    /// Captures the audio configuration section of `config` into a new `ConfigProfile`.
    #[must_use]
    pub fn from_config(
        id: impl Into<String>,
        name: impl Into<String>,
        description: Option<String>,
        include_audio: bool,
        config: &VoxidConfig,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            id: id.into(),
            name: name.into(),
            description,
            audio: include_audio.then(|| config.audio.clone()),
            active_snapshot: config.active_snapshot.clone(),
            active_profile: config.active_profile.clone(),
            inputs: config.inputs.clone(),
            input_order: config.input_order.clone(),
            outputs: config.outputs.clone(),
            output_order: config.output_order.clone(),
            groups: config.groups.clone(),
            sends: config.sends.clone(),
            graph: config.graph.clone(),
            howling_guard: config.howling_guard.clone(),
            ducking: config.ducking.clone(),
            master_eq: config.master_eq.clone(),
            bgm_deck: config.bgm_deck.clone(),
            foley_loops: config.foley_loops.clone(),
            se_queues: config.se_queues.clone(),
            se_buttons: config.se_buttons.clone(),
        }
    }

    /// Parses TOML text without validating it, migrating any legacy node groups in `[graph]`
    /// and any per-asset file inputs (ADR 0223).
    pub fn from_toml_str(text: &str) -> Result<Self, TomlError> {
        let mut profile: Self = parse(text)?;
        if let Some(ref mut graph) = profile.graph {
            graph.migrate_legacy_node_groups();
        }
        let mut profile = crate::config_migration::migrate_config_profile(profile);
        profile.bgm_deck.clear_dangling_active_track();
        Ok(profile)
    }

    /// Serializes to TOML in canonical order.
    pub fn to_toml_string(&self) -> Result<String, TomlError> {
        serialize(&self.normalized())
    }

    /// Returns a copy with every collection sorted by its stable id.
    #[must_use]
    pub fn normalized(&self) -> Self {
        let mut inputs = sorted_by_key(&self.inputs, |d| d.id.clone());
        for d in &mut inputs {
            d.eq = d.eq.normalized();
        }
        let mut outputs = sorted_by_key(&self.outputs, |d| d.id.clone());
        for d in &mut outputs {
            d.eq = d.eq.normalized();
        }
        let input_order = normalize_device_order(&self.input_order, &inputs, |d| d.id.as_str());
        let output_order = normalize_device_order(&self.output_order, &outputs, |d| d.id.as_str());
        Self {
            inputs,
            input_order,
            outputs,
            output_order,
            groups: normalize_groups(&self.groups),
            sends: normalize_sends(&self.sends),
            graph: self.graph.as_ref().map(AudioGraphConfig::normalized),
            ducking: sorted_by_key(&self.ducking, |d| d.id.clone()),
            master_eq: self.master_eq.normalized(),
            se_queues: sorted_by_key(&self.se_queues, |q| q.id.clone()),
            se_buttons: sorted_by_key(&self.se_buttons, |b| b.id.clone()),
            ..self.clone()
        }
    }

    /// Validates schema version, identifiers, audio override, mixer/graph, and DSP invariants.
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_schema_version(self.schema_version)?;
        if self.id.is_empty() {
            return Err(ValidationError::EmptyConfigProfileId);
        }
        if !is_valid_config_profile_id(&self.id) {
            return Err(ValidationError::InvalidConfigProfileId {
                id: self.id.clone(),
            });
        }
        if self.name.trim().is_empty() {
            return Err(ValidationError::EmptyConfigProfileName);
        }
        if let Some(ref audio) = self.audio
            && !AudioSettings::is_valid_buffer_frames(audio.buffer_frames)
        {
            return Err(ValidationError::InvalidBufferFrames {
                buffer_frames: audio.buffer_frames,
            });
        }
        check_mixer_state(&self.inputs, &self.outputs, &self.groups, &self.sends)?;
        if let Some(ref graph) = self.graph {
            graph
                .validate_and_sort(&self.inputs, &self.outputs)
                .map_err(ValidationError::InvalidGraph)?;
        }
        check_howling_guard(&self.howling_guard)?;
        check_ducking_rules(&self.ducking, &self.inputs, &self.outputs)?;
        check_bgm_and_se_config(
            &self.bgm_deck,
            &self.foley_loops,
            &self.se_queues,
            &self.se_buttons,
            &LocalBridgeConfig::default(),
        )?;
        if let Some(ref profile_id) = self.active_profile
            && !is_valid_profile_id(profile_id)
        {
            return Err(ValidationError::InvalidProfileId {
                id: profile_id.clone(),
            });
        }
        Ok(())
    }
}

/// Built-in voice conversion preset catalog (ADR 0069, ADR 0083).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltInVoicePreset {
    /// Bright high-pitch and formant-shifted vocal preset ("萌え声").
    MoeVoice,
    /// Deep low-pitch and formant-shifted vocal preset ("イケボ").
    IkemenVoice,
    /// Target-F0 calibrated male-shift vocal preset ("イケボ (男声化)").
    IkemenSampled,
}

/// All built-in voice conversion presets exposed to GUI and CLI (ADR 0069, ADR 0083).
pub const BUILT_IN_VOICE_PRESETS: &[BuiltInVoicePreset] = &[
    BuiltInVoicePreset::MoeVoice,
    BuiltInVoicePreset::IkemenVoice,
    BuiltInVoicePreset::IkemenSampled,
];

impl BuiltInVoicePreset {
    /// Parses a preset identifier or alias (case-insensitive).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "moe-voice" | "moe_voice" | "moe" => Some(Self::MoeVoice),
            "ikemen-voice" | "ikemen_voice" | "ikemen" => Some(Self::IkemenVoice),
            "ikemen-sampled" | "ikemen_sampled" => Some(Self::IkemenSampled),
            _ => None,
        }
    }

    /// Canonical profile identifier (`profiles/<id>.toml`).
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::MoeVoice => "moe-voice",
            Self::IkemenVoice => "ikemen-voice",
            Self::IkemenSampled => "ikemen-sampled",
        }
    }

    /// Default human-readable display name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::MoeVoice => "萌え声",
            Self::IkemenVoice => "イケボ",
            Self::IkemenSampled => "イケボ (男声化)",
        }
    }

    /// Default optional description stored in TOML.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::MoeVoice => "Moe Voice: bright high-pitch and formant-shifted voice preset",
            Self::IkemenVoice => "Ikemen Voice: deep low-pitch and formant-shifted voice preset",
            Self::IkemenSampled => "Ikemen Sampled: target-F0 calibrated male-shift voice preset",
        }
    }

    /// Default tuning mode for this preset.
    #[must_use]
    pub const fn default_mode(self) -> VoiceTuningMode {
        match self {
            Self::MoeVoice | Self::IkemenVoice => VoiceTuningMode::Manual,
            Self::IkemenSampled => VoiceTuningMode::Sampled,
        }
    }

    /// Default target fundamental frequency in Hz for sampled presets (ADR 0083).
    #[must_use]
    pub const fn default_target_f0_hz(self) -> Option<f32> {
        match self {
            Self::MoeVoice | Self::IkemenVoice => None,
            Self::IkemenSampled => Some(110.0),
        }
    }

    /// Default DSP parameters within ADR 0038 / ADR 0085 bounds.
    #[must_use]
    pub const fn default_params(self) -> VoiceConversionParams {
        match self {
            Self::MoeVoice => VoiceConversionParams {
                pitch_semitones: 8.5,
                formant_shift_st: 5.5,
                stereo_width_pct: 100.0,
                mix_pct: 100.0,
                breathiness_pct: 18.0,
                spectral_tilt_db: 3.0,
                latency_mode: VoiceConversionLatencyMode::Standard,
            },
            Self::IkemenVoice => VoiceConversionParams {
                pitch_semitones: -2.0,
                formant_shift_st: -2.0,
                stereo_width_pct: 100.0,
                mix_pct: 100.0,
                breathiness_pct: 0.0,
                spectral_tilt_db: 0.0,
                latency_mode: VoiceConversionLatencyMode::Standard,
            },
            Self::IkemenSampled => VoiceConversionParams {
                pitch_semitones: 0.0,
                formant_shift_st: -2.5,
                stereo_width_pct: 100.0,
                mix_pct: 100.0,
                breathiness_pct: 0.0,
                spectral_tilt_db: 0.0,
                latency_mode: VoiceConversionLatencyMode::Standard,
            },
        }
    }

    /// Materializes a validated [`VoiceProfileConfig`] with default metadata and parameters.
    #[must_use]
    pub fn to_profile_config(self) -> VoiceProfileConfig {
        VoiceProfileConfig {
            schema_version: SCHEMA_VERSION,
            id: self.id().to_string(),
            name: self.display_name().to_string(),
            description: Some(self.description().to_string()),
            mode: self.default_mode(),
            params: self.default_params(),
            target_f0_hz: self.default_target_f0_hz(),
            baseline: None,
            stages: Vec::new(),
        }
    }
}

/// A processing stage in a pipeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineStageConfig {
    pub id: String,
    pub kind: String,
    pub enabled: bool,
    #[serde(default)]
    pub params: BTreeMap<String, toml::Value>,
}

/// Maximum number of input devices supported by the audio engine and SHM arena ABI.
pub const MAX_MIXER_INPUTS: usize = crate::backend::DEFAULT_MAX_INPUTS;
/// Maximum number of output devices supported by the audio engine and SHM arena ABI.
pub const MAX_MIXER_OUTPUTS: usize = crate::backend::DEFAULT_MAX_OUTPUTS;

/// Which collection an id belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Collection {
    Inputs,
    Outputs,
    Groups,
    Ducking,
    SeQueues,
    SeButtons,
    BgmTracks,
    FoleyTracks,
    /// Profiles of the player (root ADR 0262).
    PlayerProfiles,
}

impl fmt::Display for Collection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Collection::Inputs => "inputs",
            Collection::Outputs => "outputs",
            Collection::Groups => "groups",
            Collection::Ducking => "ducking",
            Collection::SeQueues => "se_queues",
            Collection::SeButtons => "se_buttons",
            Collection::BgmTracks => "bgm_deck.tracks",
            Collection::FoleyTracks => "foley_loops.tracks",
            Collection::PlayerProfiles => "profiles",
        })
    }
}

/// A violation of the configuration invariants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationError {
    UnsupportedSchemaVersion {
        found: u32,
    },
    EmptySnapshotId,
    EmptyId {
        collection: Collection,
    },
    DuplicateId {
        collection: Collection,
        id: String,
    },
    TooManyDevices {
        collection: Collection,
        count: usize,
        max: usize,
    },
    DanglingSendInput {
        input_id: String,
    },
    DanglingSendOutput {
        output_id: String,
    },
    DanglingGroupMember {
        group_id: String,
        member_id: String,
    },
    GroupMemberDirectionMismatch {
        group_id: String,
        member_id: String,
    },
    InvalidPan {
        id: String,
    },
    InvalidDelayMs {
        id: String,
    },
    NonFiniteGain {
        collection: Collection,
        id: String,
    },
    NonFiniteSendLevel {
        input_id: String,
        output_id: String,
    },
    EmptyAppAudioSelector {
        id: String,
    },
    /// A `loop_audio` / `one_shot_audio` input outside of migration (ADR 0223).
    LegacyFileAudioInput {
        id: String,
    },
    /// More than one input for a deck that has exactly one (ADR 0223).
    DuplicateDeckInput {
        source_kind: InputSourceKind,
    },
    EmptyTrackPath {
        collection: Collection,
        id: String,
    },
    DanglingActiveBgmTrack {
        track_id: String,
    },
    InvalidGraph(GraphValidationError),
    InvalidHowlingGuardConfig {
        field: &'static str,
    },
    InvalidBufferFrames {
        buffer_frames: u32,
    },
    InvalidRecordingOutputDir {
        reason: String,
    },
    InvalidAssetDir {
        category: AudioAssetCategory,
        reason: String,
    },
    DanglingRecordingTarget {
        target: String,
    },
    DanglingDuckingTrigger {
        rule_id: String,
        trigger_source_id: String,
    },
    DanglingDuckingTarget {
        rule_id: String,
        target: String,
    },
    SelfReferencingDucking {
        rule_id: String,
        device_id: String,
    },
    InvalidDuckingParam {
        rule_id: String,
        field: &'static str,
    },
    EmptyProfileId,
    InvalidProfileId {
        id: String,
    },
    EmptyProfileName,
    EmptyConfigProfileId,
    InvalidConfigProfileId {
        id: String,
    },
    EmptyConfigProfileName,
    InvalidVoiceConversionParam {
        field: &'static str,
    },
    InvalidSpeakerBaseline {
        field: &'static str,
    },
    InvalidBgmFadeSeconds,
    InvalidSeQueueCapacity {
        id: String,
    },
    DanglingSeButtonQueue {
        button_id: String,
        queue_id: String,
    },
    EmptySeButtonAssetPath {
        id: String,
    },
    InvalidLocalBridgePort {
        port: u16,
    },
    InvalidLoggingConfig {
        field: &'static str,
        value: u64,
        min: u64,
        max: u64,
    },
    InvalidObsWsUrl {
        url: String,
        reason: String,
    },
    InsecureRemoteObsWsUrl {
        url: String,
    },
    InvalidObsCrossfadeMs {
        crossfade_ms: String,
    },
    InvalidObsReconnectBackoff {
        initial_ms: u64,
        max_ms: u64,
    },
    InvalidObsPasswordEnv,
    MissingObsFallbackSnapshot,
    EmptyObsSceneName,
    DuplicateObsSceneBinding {
        scene_name: String,
    },
    EmptyObsSceneBindingTarget {
        scene_name: String,
    },
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValidationError::UnsupportedSchemaVersion { found } => write!(
                f,
                "unsupported schema_version {found} (expected {SCHEMA_VERSION})"
            ),
            ValidationError::EmptySnapshotId => f.write_str("snapshot has an empty id"),
            ValidationError::EmptyId { collection } => {
                write!(f, "an entry in `{collection}` has an empty id")
            }
            ValidationError::DuplicateId { collection, id } => {
                write!(f, "duplicate id `{id}` in `{collection}`")
            }
            ValidationError::TooManyDevices {
                collection,
                count,
                max,
            } => write!(
                f,
                "`{collection}` has {count} entries, exceeding the maximum of {max}"
            ),
            ValidationError::DanglingSendInput { input_id } => {
                write!(f, "send refers to unknown input `{input_id}`")
            }
            ValidationError::DanglingSendOutput { output_id } => {
                write!(f, "send refers to unknown output `{output_id}`")
            }
            ValidationError::DanglingGroupMember {
                group_id,
                member_id,
            } => write!(
                f,
                "group `{group_id}` refers to unknown device `{member_id}`"
            ),
            ValidationError::GroupMemberDirectionMismatch {
                group_id,
                member_id,
            } => write!(
                f,
                "group `{group_id}` cannot contain `{member_id}` due to direction mismatch"
            ),
            ValidationError::InvalidPan { id } => {
                write!(f, "input `{id}` pan must be finite and within -1.0..=1.0")
            }
            ValidationError::InvalidDelayMs { id } => {
                write!(
                    f,
                    "input `{id}` delay_ms must be finite and within 0.0..=500.0"
                )
            }
            ValidationError::NonFiniteGain { collection, id } => {
                write!(f, "{collection} entry `{id}` gain_db must be finite")
            }
            ValidationError::NonFiniteSendLevel {
                input_id,
                output_id,
            } => {
                write!(
                    f,
                    "send `{input_id}` -> `{output_id}` level_db must be finite"
                )
            }
            ValidationError::EmptyAppAudioSelector { id } => {
                write!(
                    f,
                    "application input `{id}` requires a non-empty bundle_id or process_name"
                )
            }
            ValidationError::LegacyFileAudioInput { id } => {
                write!(
                    f,
                    "input `{id}` uses a removed file source kind; register the file as a BGM deck track, foley loop, or SE pad"
                )
            }
            ValidationError::DuplicateDeckInput { source_kind } => {
                let label = match source_kind {
                    InputSourceKind::BgmDeck => "bgm_deck",
                    InputSourceKind::FoleyLoops => "foley_loops",
                    _ => "deck",
                };
                write!(f, "only one `{label}` input is allowed")
            }
            ValidationError::EmptyTrackPath { collection, id } => {
                write!(f, "{collection} entry `{id}` requires a non-empty path")
            }
            ValidationError::DanglingActiveBgmTrack { track_id } => {
                write!(
                    f,
                    "bgm_deck.active_track_id refers to unknown track `{track_id}`"
                )
            }
            ValidationError::InvalidGraph(err) => write!(f, "invalid audio graph: {err}"),
            ValidationError::InvalidHowlingGuardConfig { field } => {
                write!(f, "invalid howling_guard.{field}")
            }
            ValidationError::InvalidBufferFrames { buffer_frames } => {
                write!(
                    f,
                    "invalid audio.buffer_frames {buffer_frames} (expected power of two in {MIN_BUFFER_FRAMES}..={MAX_BUFFER_FRAMES})"
                )
            }
            ValidationError::InvalidRecordingOutputDir { reason } => {
                write!(f, "invalid recording.output_dir: {reason}")
            }
            ValidationError::InvalidAssetDir { category, reason } => {
                let key = match category {
                    AudioAssetCategory::Bgm => "bgm",
                    AudioAssetCategory::Sfx => "sfx",
                    AudioAssetCategory::Recorded => "recorded",
                };
                write!(f, "invalid assets.asset_dirs.{key}: {reason}")
            }
            ValidationError::EmptyProfileId => f.write_str("voice profile has an empty id"),
            ValidationError::InvalidProfileId { id } => write!(
                f,
                "invalid profile id `{id}`: use letters, digits, `-`, `_`, and `.` without a leading `.`"
            ),
            ValidationError::EmptyProfileName => f.write_str("voice profile has an empty name"),
            ValidationError::EmptyConfigProfileId => {
                f.write_str("configuration profile has an empty id")
            }
            ValidationError::InvalidConfigProfileId { id } => write!(
                f,
                "invalid configuration profile id `{id}`: use letters, digits, `-`, `_`, and `.` without a leading `.`"
            ),
            ValidationError::EmptyConfigProfileName => {
                f.write_str("configuration profile has an empty name")
            }
            ValidationError::InvalidVoiceConversionParam { field } => {
                write!(f, "invalid voice conversion parameter `{field}`")
            }
            ValidationError::InvalidSpeakerBaseline { field } => {
                write!(f, "invalid speaker baseline field `{field}`")
            }
            ValidationError::DanglingRecordingTarget { target } => {
                write!(f, "recording.target refers to unknown device `{target}`")
            }
            ValidationError::DanglingDuckingTrigger {
                rule_id,
                trigger_source_id,
            } => {
                write!(
                    f,
                    "ducking rule `{rule_id}` refers to unknown trigger input `{trigger_source_id}`"
                )
            }
            ValidationError::DanglingDuckingTarget { rule_id, target } => {
                write!(
                    f,
                    "ducking rule `{rule_id}` refers to unknown target `{target}`"
                )
            }
            ValidationError::SelfReferencingDucking { rule_id, device_id } => {
                write!(
                    f,
                    "ducking rule `{rule_id}` cannot target its own trigger input `{device_id}`"
                )
            }
            ValidationError::InvalidDuckingParam { rule_id, field } => {
                write!(f, "ducking rule `{rule_id}` has invalid {field}")
            }
            ValidationError::InvalidBgmFadeSeconds => {
                write!(
                    f,
                    "bgm_deck.fade_seconds must be finite and within {BGM_FADE_SECONDS_MIN}..={BGM_FADE_SECONDS_MAX}"
                )
            }
            ValidationError::InvalidSeQueueCapacity { id } => {
                write!(
                    f,
                    "se_queue `{id}` max_queue_len must be within 1..={MAX_SE_QUEUE_CAPACITY}"
                )
            }
            ValidationError::DanglingSeButtonQueue {
                button_id,
                queue_id,
            } => {
                write!(
                    f,
                    "se_button `{button_id}` refers to unknown se_queue `{queue_id}`"
                )
            }
            ValidationError::EmptySeButtonAssetPath { id } => {
                write!(f, "se_button `{id}` requires a non-empty asset_path")
            }
            ValidationError::InvalidLocalBridgePort { port } => {
                write!(f, "local_bridge.port `{port}` must be non-zero")
            }
            ValidationError::InvalidLoggingConfig {
                field,
                value,
                min,
                max,
            } => write!(
                f,
                "invalid logging.{field} `{value}`: must be between {min} and {max}"
            ),
            ValidationError::InvalidObsWsUrl { url, reason } => {
                write!(f, "invalid obs_websocket.url `{url}`: {reason}")
            }
            ValidationError::InsecureRemoteObsWsUrl { url } => {
                write!(
                    f,
                    "obs_websocket.url `{url}` uses insecure ws:// for a non-loopback host; set allow_insecure_remote = true to permit"
                )
            }
            ValidationError::InvalidObsCrossfadeMs { crossfade_ms } => {
                write!(
                    f,
                    "obs_websocket.crossfade_ms `{crossfade_ms}` must be finite and within 0.0..={OBS_CROSSFADE_MS_MAX}"
                )
            }
            ValidationError::InvalidObsReconnectBackoff { initial_ms, max_ms } => {
                write!(
                    f,
                    "obs_websocket reconnect backoff ({initial_ms}..={max_ms} ms) requires initial_ms >= 1 and max_ms >= initial_ms"
                )
            }
            ValidationError::InvalidObsPasswordEnv => {
                f.write_str("obs_websocket.password_env must be a non-empty environment variable name")
            }
            ValidationError::MissingObsFallbackSnapshot => {
                f.write_str(
                    "obs_websocket.fallback_snapshot must be set to a non-empty snapshot id when on_disconnect = \"fallback_snapshot\"",
                )
            }
            ValidationError::EmptyObsSceneName => {
                f.write_str("obs_websocket.scene_bindings entry requires a non-empty scene_name")
            }
            ValidationError::DuplicateObsSceneBinding { scene_name } => {
                write!(
                    f,
                    "duplicate obs_websocket.scene_bindings entry for scene `{scene_name}`"
                )
            }
            ValidationError::EmptyObsSceneBindingTarget { scene_name } => {
                write!(
                    f,
                    "obs_websocket.scene_bindings entry for scene `{scene_name}` must specify config_profile_id, snapshot_id, and/or profile_id"
                )
            }
        }
    }
}

impl std::error::Error for ValidationError {}

/// A TOML parse or serialization failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TomlError(pub String);

impl fmt::Display for TomlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TomlError {}

impl InputDevice {
    /// Creates an enabled input with neutral mixer parameters.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        InputDevice {
            id: id.into(),
            name: name.into(),
            enabled: true,
            source_kind: InputSourceKind::Virtual,
            app_selector: None,
            driver_device: None,
            audio_file: None,
            gain_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: InputSoloMode::Off,
            phase_invert: false,
            delay_ms: 0.0,
            bypass: false,
            channel_mode: InputChannelMode::Stereo,
            eq: ParametricEqConfig::default(),
            mute_system_output: false,
        }
    }
}

impl ChannelGroup {
    /// Creates an enabled channel group with neutral parameters.
    pub fn new(id: impl Into<String>, name: impl Into<String>, kind: GroupKind) -> Self {
        ChannelGroup {
            id: id.into(),
            name: name.into(),
            kind,
            member_ids: Vec::new(),
            enabled: true,
            gain_db: 0.0,
            mute: false,
            solo: false,
            monitor: false,
            collapsed: false,
        }
    }
}

impl OutputDevice {
    /// Creates an enabled output with neutral parameters.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        OutputDevice {
            id: id.into(),
            name: name.into(),
            enabled: true,
            target_kind: OutputTargetKind::Virtual,
            driver_device: None,
            gain_db: 0.0,
            mute: false,
            monitor: false,
            eq: ParametricEqConfig::default(),
        }
    }
}

impl Default for AudioSettings {
    /// 48 kHz stereo with a 256 frame buffer.
    fn default() -> Self {
        AudioSettings {
            sample_rate: 48_000,
            buffer_frames: 256,
            capture_block_policy: CaptureBlockPolicy::default(),
        }
    }
}

impl Default for VoxidConfig {
    /// An empty configuration with `schema_version = 1`.
    fn default() -> Self {
        VoxidConfig {
            schema_version: SCHEMA_VERSION,
            audio: AudioSettings::default(),
            active_snapshot: None,
            active_profile: None,
            active_config_profile: None,
            monitor_device: None,
            last_monitor_device: None,
            inputs: Vec::new(),
            input_order: Vec::new(),
            outputs: Vec::new(),
            output_order: Vec::new(),
            groups: Vec::new(),
            sends: Vec::new(),
            graph: None,
            assets: AudioAssetLibraryConfig::default(),
            howling_guard: HowlingGuardConfig::default(),
            window_bounds: None,
            ui_layout: UiLayoutConfig::default(),
            recording: RecordingConfig::default(),
            ducking: Vec::new(),
            master_eq: ParametricEqConfig::default(),
            bgm_deck: BgmDeckConfig::default(),
            foley_loops: FoleyLoopsConfig::default(),
            se_queues: Vec::new(),
            se_buttons: Vec::new(),
            local_bridge: LocalBridgeConfig::default(),
            obs_websocket: ObsWebSocketConfig::default(),
            logging: LoggingConfig::default(),
        }
    }
}

impl VoxidConfig {
    /// Saved name of the output device `uid`, if it is the one last chosen as the monitor.
    #[must_use]
    pub fn saved_monitor_name(&self, uid: &str) -> Option<&str> {
        self.last_monitor_device
            .as_ref()
            .filter(|memo| memo.uid == uid)
            .map(|memo| memo.name.as_str())
    }

    /// Configuration used while there is no `config.toml`. Only `ui_layout.show_bottom_deck`
    /// differs from `default()`, so that a first run starts with the deck closed (root ADR 0232).
    #[must_use]
    pub fn for_first_run() -> Self {
        let mut config = Self::default();
        config.ui_layout.show_bottom_deck = false;
        config
    }

    /// Without the tracks, queues, pads, and assets, which `player.toml` holds (root ADR 0262). The
    /// inputs of the decks stay.
    #[must_use]
    pub fn without_items(self) -> Self {
        let Self {
            bgm_deck,
            foley_loops,
            se_queues,
            se_buttons,
            assets,
            ..
        } = Self::default();
        Self {
            bgm_deck,
            foley_loops,
            se_queues,
            se_buttons,
            assets,
            ..self
        }
    }

    /// Returns `true` if an enabled `BgmDeck` input is configured (ADR 0058, ADR 0223).
    #[must_use]
    pub fn has_enabled_bgm_deck_input(&self) -> bool {
        self.has_enabled_input_of(InputSourceKind::BgmDeck)
    }

    /// Returns `true` if an enabled `FoleyLoops` input is configured (ADR 0223).
    #[must_use]
    pub fn has_enabled_foley_loops_input(&self) -> bool {
        self.has_enabled_input_of(InputSourceKind::FoleyLoops)
    }

    fn has_enabled_input_of(&self, kind: InputSourceKind) -> bool {
        self.inputs
            .iter()
            .any(|d| d.enabled && d.source_kind == kind)
    }

    /// Returns `true` if at least one enabled `SeQueue` input is configured (ADR 0058).
    #[must_use]
    pub fn has_enabled_se_queue_input(&self) -> bool {
        self.inputs
            .iter()
            .any(|d| d.enabled && d.source_kind == InputSourceKind::SeQueue)
    }

    /// Returns `true` if `queue_id` matches an enabled `SeQueue` input (ADR 0058).
    #[must_use]
    pub fn is_se_queue_input_enabled(&self, queue_id: &str) -> bool {
        self.inputs
            .iter()
            .any(|d| d.id == queue_id && d.enabled && d.source_kind == InputSourceKind::SeQueue)
    }

    /// Parses TOML text without validating it, migrating any legacy ADR 0061
    /// node groups in `[graph]` to ADR 0091 format and any per-asset file inputs
    /// into deck tracks and SE pads (ADR 0223).
    pub fn from_toml_str(text: &str) -> Result<Self, TomlError> {
        Self::from_toml_str_with_report(text).map(|(config, _)| config)
    }

    /// Same as [`Self::from_toml_str`], also returning what the ADR 0223 migration moved.
    /// The report is `None` when `text` had nothing to migrate.
    pub fn from_toml_str_with_report(
        text: &str,
    ) -> Result<(Self, Option<MigrationReport>), TomlError> {
        let mut config: Self = parse(text)?;
        if let Some(ref mut graph) = config.graph {
            graph.migrate_legacy_node_groups();
        }
        let needs_migration = has_file_audio_inputs(&config.inputs);
        let (mut config, report) = migrate_file_audio_inputs(config);
        config.bgm_deck.clear_dangling_active_track();
        Ok((config, needs_migration.then_some(report)))
    }

    /// Returns the effective UI display order of input device IDs: valid entries
    /// from `input_order` first, followed by any remaining `inputs` in their
    /// canonical order (ADR 0078).
    #[must_use]
    pub fn effective_input_order(&self) -> Vec<String> {
        resolve_effective_order(&self.input_order, &self.inputs, |d| d.id.as_str())
    }

    /// Returns the effective UI display order of output device IDs: valid entries
    /// from `output_order` first, followed by any remaining `outputs` in their
    /// canonical order (ADR 0099).
    #[must_use]
    pub fn effective_output_order(&self) -> Vec<String> {
        resolve_effective_order(&self.output_order, &self.outputs, |d| d.id.as_str())
    }

    /// Serializes to TOML in canonical order (see [`VoxidConfig::normalized`]).
    /// The same logical state always yields byte-identical text.
    pub fn to_toml_string(&self) -> Result<String, TomlError> {
        serialize(&self.normalized())
    }

    /// Returns a copy with every collection sorted by its stable id:
    /// devices and groups by `id`, group members by id, and sends by
    /// `(input_id, output_id)`.
    pub fn normalized(&self) -> Self {
        let mut inputs = sorted_by_key(&self.inputs, |d| d.id.clone());
        for d in &mut inputs {
            d.eq = d.eq.normalized();
        }
        let mut outputs = sorted_by_key(&self.outputs, |d| d.id.clone());
        for d in &mut outputs {
            d.eq = d.eq.normalized();
        }
        let input_order = normalize_device_order(&self.input_order, &inputs, |d| d.id.as_str());
        let output_order = normalize_device_order(&self.output_order, &outputs, |d| d.id.as_str());
        VoxidConfig {
            inputs,
            input_order,
            outputs,
            output_order,
            groups: normalize_groups(&self.groups),
            sends: normalize_sends(&self.sends),
            graph: self.graph.as_ref().map(AudioGraphConfig::normalized),
            ducking: sorted_by_key(&self.ducking, |d| d.id.clone()),
            master_eq: self.master_eq.normalized(),
            se_queues: sorted_by_key(&self.se_queues, |q| q.id.clone()),
            se_buttons: sorted_by_key(&self.se_buttons, |b| b.id.clone()),
            ..self.clone()
        }
    }

    /// Checks `schema_version` and the invariants I3, I4, and I5 of ADR 0001.
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_schema_version(self.schema_version)?;
        if !AudioSettings::is_valid_buffer_frames(self.audio.buffer_frames) {
            return Err(ValidationError::InvalidBufferFrames {
                buffer_frames: self.audio.buffer_frames,
            });
        }
        check_mixer_state(&self.inputs, &self.outputs, &self.groups, &self.sends)?;
        if let Some(ref graph) = self.graph {
            graph
                .validate_and_sort(&self.inputs, &self.outputs)
                .map_err(ValidationError::InvalidGraph)?;
        }
        check_howling_guard(&self.howling_guard)?;
        check_recording_config(&self.recording, &self.inputs, &self.outputs)?;
        check_asset_dirs_config(&self.assets.asset_dirs)?;
        check_ducking_rules(&self.ducking, &self.inputs, &self.outputs)?;
        check_bgm_and_se_config(
            &self.bgm_deck,
            &self.foley_loops,
            &self.se_queues,
            &self.se_buttons,
            &self.local_bridge,
        )?;
        validate_obs_websocket_config(&self.obs_websocket)?;
        validate_logging_config(&self.logging)?;
        if let Some(ref profile_id) = self.active_profile
            && !is_valid_profile_id(profile_id)
        {
            return Err(ValidationError::InvalidProfileId {
                id: profile_id.clone(),
            });
        }
        if let Some(ref config_profile_id) = self.active_config_profile
            && !is_valid_config_profile_id(config_profile_id)
        {
            return Err(ValidationError::InvalidConfigProfileId {
                id: config_profile_id.clone(),
            });
        }
        Ok(())
    }
}

impl MixerSnapshot {
    /// Parses TOML text without validating it, re-pointing or removing any per-asset
    /// file inputs (ADR 0223).
    pub fn from_toml_str(text: &str) -> Result<Self, TomlError> {
        parse(text).map(crate::config_migration::migrate_snapshot)
    }

    /// Serializes to TOML in canonical order.
    pub fn to_toml_string(&self) -> Result<String, TomlError> {
        serialize(&self.normalized())
    }

    /// Returns a copy with every collection sorted by its stable id.
    pub fn normalized(&self) -> Self {
        MixerSnapshot {
            inputs: sorted_by_key(&self.inputs, |d| d.id.clone()),
            outputs: sorted_by_key(&self.outputs, |d| d.id.clone()),
            groups: normalize_groups(&self.groups),
            sends: normalize_sends(&self.sends),
            ..self.clone()
        }
    }

    /// Checks `schema_version`, a non-empty `id`, and the same reference
    /// invariants as [`VoxidConfig::validate`].
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_schema_version(self.schema_version)?;
        if self.id.is_empty() {
            return Err(ValidationError::EmptySnapshotId);
        }
        check_mixer_state(&self.inputs, &self.outputs, &self.groups, &self.sends)
    }
}

impl VoiceProfile {
    /// Parses TOML text without validating it.
    pub fn from_toml_str(text: &str) -> Result<Self, TomlError> {
        parse(text)
    }

    /// Serializes to TOML. Stages keep their order because it is the
    /// processing order; `params` are sorted by key.
    pub fn to_toml_string(&self) -> Result<String, TomlError> {
        serialize(self)
    }
}

impl VoiceProfileConfig {
    /// Creates a new profile with default conversion parameters.
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            id: id.into(),
            name: name.into(),
            description: None,
            mode: VoiceTuningMode::Manual,
            params: VoiceConversionParams::default(),
            target_f0_hz: None,
            baseline: None,
            stages: Vec::new(),
        }
    }

    /// Parses TOML text without validating it.
    pub fn from_toml_str(text: &str) -> Result<Self, TomlError> {
        parse(text)
    }

    /// Serializes to TOML.
    pub fn to_toml_string(&self) -> Result<String, TomlError> {
        serialize(self)
    }

    /// Validates schema version, identifiers, parameter bounds, and optional baseline.
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_schema_version(self.schema_version)?;
        if self.id.is_empty() {
            return Err(ValidationError::EmptyProfileId);
        }
        if !is_valid_profile_id(&self.id) {
            return Err(ValidationError::InvalidProfileId {
                id: self.id.clone(),
            });
        }
        if self.name.trim().is_empty() {
            return Err(ValidationError::EmptyProfileName);
        }
        self.params.validate()?;
        if let Some(target_f0) = self.target_f0_hz
            && (!target_f0.is_finite() || !(40.0..=1000.0).contains(&target_f0))
        {
            return Err(ValidationError::InvalidVoiceConversionParam {
                field: "target_f0_hz",
            });
        }
        if let Some(ref baseline) = self.baseline {
            baseline.validate()?;
        }
        Ok(())
    }
}

fn parse<T: for<'de> Deserialize<'de>>(text: &str) -> Result<T, TomlError> {
    toml::from_str(text).map_err(|e| TomlError(e.to_string()))
}

fn serialize<T: Serialize>(value: &T) -> Result<String, TomlError> {
    toml::to_string(value).map_err(|e| TomlError(e.to_string()))
}

fn resolve_effective_order<T>(
    explicit_order: &[String],
    devices: &[T],
    id_of: impl Fn(&T) -> &str,
) -> Vec<String> {
    let mut order = Vec::with_capacity(devices.len());
    let mut seen = std::collections::HashSet::with_capacity(devices.len());
    for id in explicit_order {
        if devices.iter().any(|d| id_of(d) == id) && seen.insert(id.as_str()) {
            order.push(id.clone());
        }
    }
    for device in devices {
        let id = id_of(device);
        if seen.insert(id) {
            order.push(id.to_string());
        }
    }
    order
}

fn normalize_device_order<T>(
    explicit_order: &[String],
    devices: &[T],
    id_of: impl Fn(&T) -> &str,
) -> Vec<String> {
    let mut seen = std::collections::HashSet::with_capacity(explicit_order.len());
    explicit_order
        .iter()
        .filter(|id| devices.iter().any(|d| id_of(d) == **id) && seen.insert((*id).clone()))
        .cloned()
        .collect()
}

fn sorted_by_key<T: Clone, K: Ord>(items: &[T], key: impl Fn(&T) -> K) -> Vec<T> {
    let mut sorted = items.to_vec();
    sorted.sort_by_key(key);
    sorted
}

fn normalize_groups(groups: &[ChannelGroup]) -> Vec<ChannelGroup> {
    let groups: Vec<ChannelGroup> = groups
        .iter()
        .map(|g| ChannelGroup {
            member_ids: sorted_by_key(&g.member_ids, |m| m.clone()),
            ..g.clone()
        })
        .collect();
    sorted_by_key(&groups, |g| g.id.clone())
}

fn normalize_sends(sends: &[MixerSend]) -> Vec<MixerSend> {
    let mut sorted = sends.to_vec();
    sorted.sort_by(|a, b| {
        (&a.input_id, &a.output_id, a.tap as u8, a.enabled)
            .cmp(&(&b.input_id, &b.output_id, b.tap as u8, b.enabled))
            .then(a.level_db.total_cmp(&b.level_db))
    });
    sorted
}

pub(crate) fn check_howling_guard(cfg: &HowlingGuardConfig) -> Result<(), ValidationError> {
    if !cfg.threshold_dbfs.is_finite() || !(-60.0..=0.0).contains(&cfg.threshold_dbfs) {
        return Err(ValidationError::InvalidHowlingGuardConfig {
            field: "threshold_dbfs",
        });
    }
    if !(10..=5000).contains(&cfg.sustain_ms) {
        return Err(ValidationError::InvalidHowlingGuardConfig {
            field: "sustain_ms",
        });
    }
    if !cfg.attenuation_db.is_finite() || !(-60.0..=0.0).contains(&cfg.attenuation_db) {
        return Err(ValidationError::InvalidHowlingGuardConfig {
            field: "attenuation_db",
        });
    }
    if !cfg.safety_ceiling_dbfs.is_finite() || !(-24.0..=0.0).contains(&cfg.safety_ceiling_dbfs) {
        return Err(ValidationError::InvalidHowlingGuardConfig {
            field: "safety_ceiling_dbfs",
        });
    }
    Ok(())
}

/// Normalizes and validates an asset directory entry (ADR 0128).
///
/// Trims surrounding whitespace, replaces `\` with `/`, strips trailing `/`
/// except for root `/`, and rejects empty, NUL-containing, or `..` traversal paths.
pub fn normalize_and_validate_asset_dir(raw_dir: &str) -> Result<String, &'static str> {
    let trimmed = raw_dir.trim();
    if trimmed.is_empty() {
        return Err("asset directory must not be empty or whitespace-only");
    }
    if trimmed.contains('\0') {
        return Err("asset directory must not contain NUL bytes");
    }
    if trimmed.split(['/', '\\']).any(|seg| seg == "..")
        || std::path::Path::new(trimmed)
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("asset directory must not contain `..` path traversal");
    }
    let replaced = trimmed.replace('\\', "/");
    let stripped = replaced.trim_end_matches('/');
    let normalized = if stripped.is_empty() && replaced.starts_with('/') {
        "/".to_string()
    } else {
        stripped.to_string()
    };
    if normalized.is_empty() {
        return Err("asset directory must not be empty or whitespace-only");
    }
    Ok(normalized)
}

pub(crate) fn check_asset_dirs_config(
    asset_dirs: &AudioAssetDirsConfig,
) -> Result<(), ValidationError> {
    for (category, dirs) in [
        (AudioAssetCategory::Bgm, &asset_dirs.bgm),
        (AudioAssetCategory::Sfx, &asset_dirs.sfx),
        (AudioAssetCategory::Recorded, &asset_dirs.recorded),
    ] {
        for dir in dirs {
            if let Err(reason) = normalize_and_validate_asset_dir(dir) {
                return Err(ValidationError::InvalidAssetDir {
                    category,
                    reason: reason.to_string(),
                });
            }
        }
    }
    Ok(())
}

fn check_recording_config(
    cfg: &RecordingConfig,
    inputs: &[InputDevice],
    outputs: &[OutputDevice],
) -> Result<(), ValidationError> {
    if let Some(ref dir) = cfg.output_dir {
        if dir.trim().is_empty() {
            return Err(ValidationError::InvalidRecordingOutputDir {
                reason: "output_dir must not be empty or whitespace-only".to_string(),
            });
        }
        if dir.contains('\0') {
            return Err(ValidationError::InvalidRecordingOutputDir {
                reason: "output_dir must not contain NUL bytes".to_string(),
            });
        }
        if dir.split(['/', '\\']).any(|seg| seg == "..")
            || std::path::Path::new(dir)
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(ValidationError::InvalidRecordingOutputDir {
                reason: "output_dir must not contain `..` path traversal".to_string(),
            });
        }
    }
    match &cfg.target {
        RecordingTarget::MonitorOutput => {}
        RecordingTarget::Input { id } => {
            if id.is_empty() || !inputs.iter().any(|d| d.id == *id) {
                return Err(ValidationError::DanglingRecordingTarget {
                    target: format!("input:{id}"),
                });
            }
        }
        RecordingTarget::OutputBus { id } => {
            if id.is_empty() || !outputs.iter().any(|d| d.id == *id) {
                return Err(ValidationError::DanglingRecordingTarget {
                    target: format!("bus:{id}"),
                });
            }
        }
    }
    Ok(())
}

fn check_ducking_rules(
    rules: &[SidechainDuckingConfig],
    inputs: &[InputDevice],
    outputs: &[OutputDevice],
) -> Result<(), ValidationError> {
    check_ids(Collection::Ducking, rules.iter().map(|r| r.id.as_str()))?;
    for rule in rules {
        if rule.trigger_source_id.is_empty()
            || !inputs.iter().any(|d| d.id == rule.trigger_source_id)
        {
            return Err(ValidationError::DanglingDuckingTrigger {
                rule_id: rule.id.clone(),
                trigger_source_id: rule.trigger_source_id.clone(),
            });
        }
        match &rule.target_id {
            DuckingTarget::Input(id) => {
                if id.is_empty() || !inputs.iter().any(|d| d.id == *id) {
                    return Err(ValidationError::DanglingDuckingTarget {
                        rule_id: rule.id.clone(),
                        target: format!("input:{id}"),
                    });
                }
                if id == &rule.trigger_source_id {
                    return Err(ValidationError::SelfReferencingDucking {
                        rule_id: rule.id.clone(),
                        device_id: id.clone(),
                    });
                }
            }
            DuckingTarget::OutputBus(id) => {
                if id.is_empty() || !outputs.iter().any(|d| d.id == *id) {
                    return Err(ValidationError::DanglingDuckingTarget {
                        rule_id: rule.id.clone(),
                        target: format!("bus:{id}"),
                    });
                }
            }
        }
        if !rule.threshold_db.is_finite()
            || !(DUCKING_THRESHOLD_DB_MIN..=DUCKING_THRESHOLD_DB_MAX).contains(&rule.threshold_db)
        {
            return Err(ValidationError::InvalidDuckingParam {
                rule_id: rule.id.clone(),
                field: "threshold_db",
            });
        }
        if !rule.range_db.is_finite()
            || !(DUCKING_RANGE_DB_MIN..=DUCKING_RANGE_DB_MAX).contains(&rule.range_db)
        {
            return Err(ValidationError::InvalidDuckingParam {
                rule_id: rule.id.clone(),
                field: "range_db",
            });
        }
        if !rule.ratio.is_finite() || !(DUCKING_RATIO_MIN..=DUCKING_RATIO_MAX).contains(&rule.ratio)
        {
            return Err(ValidationError::InvalidDuckingParam {
                rule_id: rule.id.clone(),
                field: "ratio",
            });
        }
        if !rule.attack_ms.is_finite()
            || !(DUCKING_ATTACK_MS_MIN..=DUCKING_ATTACK_MS_MAX).contains(&rule.attack_ms)
        {
            return Err(ValidationError::InvalidDuckingParam {
                rule_id: rule.id.clone(),
                field: "attack_ms",
            });
        }
        if !rule.hold_ms.is_finite()
            || !(DUCKING_HOLD_MS_MIN..=DUCKING_HOLD_MS_MAX).contains(&rule.hold_ms)
        {
            return Err(ValidationError::InvalidDuckingParam {
                rule_id: rule.id.clone(),
                field: "hold_ms",
            });
        }
        if !rule.release_ms.is_finite()
            || !(DUCKING_RELEASE_MS_MIN..=DUCKING_RELEASE_MS_MAX).contains(&rule.release_ms)
        {
            return Err(ValidationError::InvalidDuckingParam {
                rule_id: rule.id.clone(),
                field: "release_ms",
            });
        }
    }
    Ok(())
}

pub(crate) fn check_bgm_and_se_config(
    bgm_deck: &BgmDeckConfig,
    foley_loops: &FoleyLoopsConfig,
    se_queues: &[SeQueueConfig],
    se_buttons: &[SeButtonConfig],
    local_bridge: &LocalBridgeConfig,
) -> Result<(), ValidationError> {
    if !bgm_deck.fade_seconds.is_finite()
        || !(BGM_FADE_SECONDS_MIN..=BGM_FADE_SECONDS_MAX).contains(&bgm_deck.fade_seconds)
    {
        return Err(ValidationError::InvalidBgmFadeSeconds);
    }
    for (collection, tracks) in [
        (Collection::BgmTracks, &bgm_deck.tracks),
        (Collection::FoleyTracks, &foley_loops.tracks),
    ] {
        check_ids(collection, tracks.iter().map(|t| t.id.as_str()))?;
        if let Some(track) = tracks.iter().find(|t| t.path.trim().is_empty()) {
            return Err(ValidationError::EmptyTrackPath {
                collection,
                id: track.id.clone(),
            });
        }
    }
    if let Some(track_id) = &bgm_deck.active_track_id
        && !bgm_deck.has_track(track_id)
    {
        return Err(ValidationError::DanglingActiveBgmTrack {
            track_id: track_id.clone(),
        });
    }
    let queue_ids = check_ids(
        Collection::SeQueues,
        se_queues.iter().map(|q| q.id.as_str()),
    )?;
    for q in se_queues {
        if !(1..=MAX_SE_QUEUE_CAPACITY).contains(&q.max_queue_len) {
            return Err(ValidationError::InvalidSeQueueCapacity { id: q.id.clone() });
        }
    }
    check_ids(
        Collection::SeButtons,
        se_buttons.iter().map(|b| b.id.as_str()),
    )?;
    for b in se_buttons {
        if b.queue_id.is_empty() || !queue_ids.contains(b.queue_id.as_str()) {
            return Err(ValidationError::DanglingSeButtonQueue {
                button_id: b.id.clone(),
                queue_id: b.queue_id.clone(),
            });
        }
        if b.asset_path.trim().is_empty() {
            return Err(ValidationError::EmptySeButtonAssetPath { id: b.id.clone() });
        }
    }
    if local_bridge.enabled && local_bridge.port == 0 {
        return Err(ValidationError::InvalidLocalBridgePort {
            port: local_bridge.port,
        });
    }
    Ok(())
}

pub(crate) fn check_schema_version(found: u32) -> Result<(), ValidationError> {
    if found == SCHEMA_VERSION {
        Ok(())
    } else {
        Err(ValidationError::UnsupportedSchemaVersion { found })
    }
}

pub(crate) fn check_ids<'a>(
    collection: Collection,
    ids: impl Iterator<Item = &'a str>,
) -> Result<BTreeSet<&'a str>, ValidationError> {
    ids.into_iter().try_fold(BTreeSet::new(), |mut seen, id| {
        if id.is_empty() {
            Err(ValidationError::EmptyId { collection })
        } else if !seen.insert(id) {
            Err(ValidationError::DuplicateId {
                collection,
                id: id.to_string(),
            })
        } else {
            Ok(seen)
        }
    })
}

fn check_mixer_state(
    inputs: &[InputDevice],
    outputs: &[OutputDevice],
    groups: &[ChannelGroup],
    sends: &[MixerSend],
) -> Result<(), ValidationError> {
    if inputs.len() > MAX_MIXER_INPUTS {
        return Err(ValidationError::TooManyDevices {
            collection: Collection::Inputs,
            count: inputs.len(),
            max: MAX_MIXER_INPUTS,
        });
    }
    if outputs.len() > MAX_MIXER_OUTPUTS {
        return Err(ValidationError::TooManyDevices {
            collection: Collection::Outputs,
            count: outputs.len(),
            max: MAX_MIXER_OUTPUTS,
        });
    }
    let input_ids = check_ids(Collection::Inputs, inputs.iter().map(|d| d.id.as_str()))?;
    let output_ids = check_ids(Collection::Outputs, outputs.iter().map(|d| d.id.as_str()))?;
    check_ids(Collection::Groups, groups.iter().map(|g| g.id.as_str()))?;

    inputs.iter().try_for_each(|d| {
        if !d.gain_db.is_finite() {
            Err(ValidationError::NonFiniteGain {
                collection: Collection::Inputs,
                id: d.id.clone(),
            })
        } else if !d.pan.is_finite() || !(-1.0..=1.0).contains(&d.pan) {
            Err(ValidationError::InvalidPan { id: d.id.clone() })
        } else if !d.delay_ms.is_finite() || !(0.0..=500.0).contains(&d.delay_ms) {
            Err(ValidationError::InvalidDelayMs { id: d.id.clone() })
        } else if d.source_kind == InputSourceKind::Application
            && !d
                .app_selector
                .as_ref()
                .is_some_and(AppAudioSelector::has_non_empty_identity)
        {
            Err(ValidationError::EmptyAppAudioSelector { id: d.id.clone() })
        } else if matches!(
            d.source_kind,
            InputSourceKind::LoopAudio | InputSourceKind::OneShotAudio
        ) {
            Err(ValidationError::LegacyFileAudioInput { id: d.id.clone() })
        } else {
            Ok(())
        }
    })?;
    for source_kind in [InputSourceKind::BgmDeck, InputSourceKind::FoleyLoops] {
        if inputs
            .iter()
            .filter(|d| d.source_kind == source_kind)
            .count()
            > 1
        {
            return Err(ValidationError::DuplicateDeckInput { source_kind });
        }
    }

    outputs.iter().try_for_each(|o| {
        if !o.gain_db.is_finite() {
            Err(ValidationError::NonFiniteGain {
                collection: Collection::Outputs,
                id: o.id.clone(),
            })
        } else {
            Ok(())
        }
    })?;

    groups.iter().try_for_each(|g| {
        if !g.gain_db.is_finite() {
            Err(ValidationError::NonFiniteGain {
                collection: Collection::Groups,
                id: g.id.clone(),
            })
        } else {
            Ok(())
        }
    })?;

    sends.iter().try_for_each(|send| {
        if !send.level_db.is_finite() {
            Err(ValidationError::NonFiniteSendLevel {
                input_id: send.input_id.clone(),
                output_id: send.output_id.clone(),
            })
        } else if !input_ids.contains(send.input_id.as_str()) {
            Err(ValidationError::DanglingSendInput {
                input_id: send.input_id.clone(),
            })
        } else if !output_ids.contains(send.output_id.as_str()) {
            Err(ValidationError::DanglingSendOutput {
                output_id: send.output_id.clone(),
            })
        } else {
            Ok(())
        }
    })?;

    groups.iter().try_for_each(|group| {
        for member in &group.member_ids {
            let in_inputs = input_ids.contains(member.as_str());
            let in_outputs = output_ids.contains(member.as_str());
            if !in_inputs && !in_outputs {
                return Err(ValidationError::DanglingGroupMember {
                    group_id: group.id.clone(),
                    member_id: member.clone(),
                });
            }
            if (group.kind.is_output() && !in_outputs) || (!group.kind.is_output() && !in_inputs) {
                return Err(ValidationError::GroupMemberDirectionMismatch {
                    group_id: group.id.clone(),
                    member_id: member.clone(),
                });
            }
        }
        Ok(())
    })
}
