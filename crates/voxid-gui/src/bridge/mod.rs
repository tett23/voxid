//! Integration bridge between `VoxidShellState`, `AudioEngineRuntime` / IPC,
//! and atomic `config.toml` persistence (docs/adr/0009-gui-engine-and-metering-integration.md).

pub mod platform;
pub use self::platform::{BridgeCore, BridgePlatformAdapter};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[cfg(not(target_family = "wasm"))]
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::time::{Duration, Instant};

#[cfg(not(target_family = "wasm"))]
use notify::Watcher as _;

use voxid::asset_catalog::{
    AssetScanOptions, AudioAssetCatalog, AudioAssetEntry, normalize_asset_path,
};
use voxid::catalog::{
    AudioSourceCatalog, CatalogSnapshot, NativeAudioSourceCatalog, add_input_from_catalog,
    add_output_from_catalog,
};
use voxid::config::{
    AppAudioSelector, AudioAssetCategory, AudioAssetDirsConfig, AudioAssetLibraryConfig,
    AudioGraphConfig, BgmDeckConfig, BgmTransitionMode, BinauralMode, BuiltInVoicePreset,
    ConfigProfile, DEFAULT_SE_QUEUE_CAPACITY, DuckingTarget, GraphEdgeConfig, GraphNodeConfig,
    GraphNodeKind, GraphPortRef, GroupKind, HowlingProtectionMode, InputChannelMode, InputSoloMode,
    InputSourceKind, MixerSend, NodePosition, OutputTargetKind, RecordingTarget, SeButtonConfig,
    SeQueueConfig, SendTap as ConfigSendTap, SidechainDuckingConfig, SpeakerBaseline,
    UiLayoutConfig, VoiceProfileConfig, VoiceTuningMode, VoxidConfig,
};
#[cfg(not(target_family = "wasm"))]
use voxid::driver::WindowsDriverProbe;
#[cfg(not(target_family = "wasm"))]
use voxid::driver::inspect::collect_status_with_windows_bridge;
#[cfg(target_family = "wasm")]
use voxid::driver::{Compatibility, DriverInstallState, SHM_PROTOCOL_VERSION};
use voxid::driver::{
    DriverStatus, GuiDriverInstallOutcome, GuiDriverInstaller, GuiDriverUninstallOutcome,
    HAL_PLUGIN_DIR, MicrophonePermission, MicrophonePermissionProvider, Platform, PreflightReport,
    SystemAudioPermission, SystemAudioPermissionProvider, SystemSettingsOpener, SystemSettingsPane,
    evaluate_preflight,
};
use voxid::edit::{self, ChannelReorderTarget, DeviceKind, DuckingRuleUpdate, TrackDeck};
use voxid::engine::audio_edit::AudioExportFormat;
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, EngineError, IpcResponse, MAX_DUCKING_RULES, RuntimeMode,
    SeQueueStatusEntry, commit_config_on_runtime_with_crossfade, compile_ducking_rules,
};
#[cfg(not(target_family = "wasm"))]
use voxid::engine::{
    HelloFailure, IpcEndpoint, IpcRequest, ObsConnectionState, ObsInboundEvent, ObsWebSocketClient,
    PersistentIpcClient, apply_obs_disconnect_policy, apply_obs_scene_binding_with_config_profile,
    engine_endpoint, find_obs_scene_binding, send_ipc_request,
};
#[cfg(not(target_family = "wasm"))]
use voxid::file_source::AudioFileDecoder;
use voxid::file_source::{AudioFormat, DecodedAudioClip, SymphoniaAudioDecoder};
#[cfg(not(target_family = "wasm"))]
use voxid::fs as vfs;
use voxid::mixer::{BusId as EngineBusId, GroupId as EngineGroupId, InputId, SendTap, SoloMode};
use voxid::ui_state::{
    AudioEngineStatus, BusId, BusSend, ChannelId, ChannelMixerState, GroupId, IoDirection, IoGroup,
    PrePostMode, ReorderPlacement, ShellInputPlacement, SnapshotId, VoxidShellState,
    WaveformBucket, clamp_delay_ms, clamp_gain_db, clamp_pan,
};
#[cfg(not(target_family = "wasm"))]
use voxid::ui_state::{WaveformConsumer, WaveformProducer, WaveformRing};

mod assets;
mod audio_io;
#[cfg(not(target_family = "wasm"))]
mod commit_steps;
mod config_store;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod daemon_poll;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod deck_commit;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod player_desk;
#[cfg(not(target_family = "wasm"))]
mod player_link;
mod shown_config;
use shown_config::BridgeConfig;
mod graph;
mod ipc;
mod mixer;
mod obs;
mod preview;
mod profiles;
#[cfg(not(target_family = "wasm"))]
mod service_stop;
mod startup;
#[cfg(all(test, not(target_family = "wasm")))]
mod tests;

#[cfg(not(target_family = "wasm"))]
pub use self::assets::PREVIEW_POLL_INTERVAL;
pub use self::assets::{
    IpcRecordingUpdate, ensure_virtual_io_pair_graph_nodes, resolve_external_drop_category,
};
pub use self::audio_io::BufferSwitchPoll;
#[cfg(not(target_family = "wasm"))]
pub(in crate::bridge) use self::audio_io::MonitorSwitchOutcome;
#[cfg(not(target_family = "wasm"))]
pub(in crate::bridge) use self::audio_io::start_driver_with_fallback;
#[cfg(not(target_family = "wasm"))]
pub use self::audio_io::{BufferSwitchOutcome, PendingBufferSwitch};
#[cfg(not(target_family = "wasm"))]
pub use self::config_store::SAVE_DEBOUNCE;
pub use self::config_store::{
    CONFIG_WATCH_DEBOUNCE, ConfigReloadOutcome, ConfigWatchEvent, resolve_config_path,
};
#[cfg(not(target_family = "wasm"))]
pub(in crate::bridge) use self::config_store::{
    SAVE_LOCK_WAIT, SHUTDOWN_LOCK_WAIT, plan_save, save_plan_and_record_parts,
    start_config_watcher, write_save_plan,
};
#[cfg(not(target_family = "wasm"))]
pub use self::ipc::CliDaemonRestartController;
pub use self::ipc::{
    DaemonReconnectInfo, DaemonRestartController, DaemonRestartError, DaemonRestartOutcome,
};
#[cfg(not(target_family = "wasm"))]
pub(in crate::bridge) use self::ipc::{
    DaemonRestartCompletion, read_daemon_lock_pid, voxid_cli_candidates,
};
#[cfg(not(target_family = "wasm"))]
pub(crate) use self::ipc::{find_daemon, run_restart_controller};
pub use self::mixer::{
    config_pan_to_ui_pan, next_unique_input_id_in, next_unique_output_id_in,
    next_unique_virtual_io_pair_names_in, ui_pan_to_config_pan,
};
pub use self::preview::{PreviewEvents, preview_playhead_frames};
pub(in crate::bridge) use self::profiles::toml_f32;
#[cfg(not(target_family = "wasm"))]
pub use self::service_stop::{CliServiceStopper, SERVICE_STOP_TIMEOUT, ServiceStopper};
#[cfg(not(target_family = "wasm"))]
pub(crate) use self::startup::PreparedBridgeReinit;
#[cfg(not(target_family = "wasm"))]
pub use self::startup::{DAEMON_AUTOSTART_TIMEOUT, DaemonSpawnerFn, daemon_autostart_args};
#[cfg(not(target_family = "wasm"))]
pub use self::startup::{TestDaemon, TestPlayer};

/// Outcome of [`GuiEngineBridge::reorder_channel`] (ADR 0078, ADR 0099).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReorderChannelOutcome {
    pub changed: bool,
    pub group_changed: bool,
}

/// Backward-compatible alias for [`ReorderChannelOutcome`] (ADR 0078, ADR 0099).
pub type ReorderInputOutcome = ReorderChannelOutcome;

/// Offset added to output bus indices to form distinct [`ChannelId`]s matching `AudioGraph`.
pub const OUTPUT_CHANNEL_ID_OFFSET: u32 = 10_000;

pub struct GuiEngineBridge {
    mode: RuntimeMode,
    daemon_lifecycle_state: crate::tray::DaemonLifecycleState,
    #[cfg(not(target_family = "wasm"))]
    daemon_restart_rx: Option<std::sync::mpsc::Receiver<DaemonRestartCompletion>>,
    #[cfg(not(target_family = "wasm"))]
    daemon_restart_controller: Arc<std::sync::Mutex<dyn DaemonRestartController>>,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    config_path: PathBuf,
    /// What the daemon runs, and the items of the player on top of it.
    config: BridgeConfig,
    /// `None` in the browser, and while [`Self::poll_player`] works with it.
    #[cfg(not(target_family = "wasm"))]
    player: Option<player_desk::PlayerDesk>,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    pending_save: bool,
    #[cfg(not(target_family = "wasm"))]
    last_dirty_at: Option<Instant>,
    config_save_count: u64,
    #[cfg(test)]
    structural_rebuilds: u64,
    #[cfg(test)]
    attached_request_count: std::sync::atomic::AtomicUsize,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    last_written_toml: Option<String>,
    /// Configuration that a debounced save has sent to the daemon, kept until the save gets the
    /// lock so that its next tries do not send it again (root ADR 0247).
    #[cfg(not(target_family = "wasm"))]
    sent_before_busy: Option<VoxidConfig>,
    #[cfg(not(target_family = "wasm"))]
    config_watcher: Option<notify::RecommendedWatcher>,
    #[cfg(not(target_family = "wasm"))]
    config_watch_rx: Option<std::sync::mpsc::Receiver<ConfigWatchEvent>>,
    #[cfg(not(target_family = "wasm"))]
    pending_config_reload_at: Option<std::time::Instant>,
    shut_down: bool,
    #[cfg(not(target_family = "wasm"))]
    endpoint: IpcEndpoint,
    #[cfg(not(target_family = "wasm"))]
    runtime_dir: PathBuf,
    #[cfg(not(target_family = "wasm"))]
    attached_ipc_client: Option<std::sync::Mutex<PersistentIpcClient>>,
    #[cfg(not(target_family = "wasm"))]
    poll: daemon_poll::DaemonPoll,
    /// Set while `config` is ahead of the daemon (root ADR 0263).
    #[cfg(not(target_family = "wasm"))]
    background_commit: Option<deck_commit::BackgroundCommit>,
    /// `background_commit` and `loading_over` during a restart of the daemon, until it succeeds.
    #[cfg(not(target_family = "wasm"))]
    set_aside: Option<(deck_commit::BackgroundCommit, VoxidConfig)>,
    /// Configuration before the changes that the daemon carries out in the background, until it has
    /// reported on them.
    #[cfg(not(target_family = "wasm"))]
    loading_over: Option<VoxidConfig>,
    /// What those changes are about.
    #[cfg(not(target_family = "wasm"))]
    background_reasons: deck_commit::BackgroundReasons,
    /// Configuration of the daemon while it has not taken every mute and every device that was
    /// turned off, although no commit is pending (root ADR 0278).
    #[cfg(not(target_family = "wasm"))]
    unsettled: Option<VoxidConfig>,
    #[cfg(not(target_family = "wasm"))]
    stops_ended: Vec<deck_commit::StopOutcome>,
    #[cfg(not(target_family = "wasm"))]
    obs_ws_client: Option<ObsWebSocketClient>,
    #[cfg(not(target_family = "wasm"))]
    obs_connection_state: ObsConnectionState,
    obs_warnings: Vec<String>,
    runtime: Option<AudioEngineRuntime>,
    #[cfg(not(target_family = "wasm"))]
    io_driver: Option<voxid::io::PlatformAudioIoDriver>,
    #[cfg(not(target_family = "wasm"))]
    monitor_switch_rx: Option<std::sync::mpsc::Receiver<MonitorSwitchOutcome>>,
    #[cfg(not(target_family = "wasm"))]
    monitor_switch_pending_restart: bool,
    #[cfg(not(target_family = "wasm"))]
    io_stall_monitor: voxid::io::IoStallMonitor,
    #[cfg(not(target_family = "wasm"))]
    pending_buffer_switch: Option<PendingBufferSwitch>,
    #[cfg(not(target_family = "wasm"))]
    attached_wf_tx: Option<WaveformProducer>,
    #[cfg(not(target_family = "wasm"))]
    attached_wf_rx: Option<WaveformConsumer>,
    #[cfg(not(target_family = "wasm"))]
    telemetry_reader: Option<voxid::engine::TelemetryShmReader>,
    #[cfg(not(target_family = "wasm"))]
    attached_telemetry_epoch: u64,
    #[cfg(not(target_family = "wasm"))]
    attached_telemetry_seq: u64,
    #[cfg(not(target_family = "wasm"))]
    attached_telemetry_poll_enabled: bool,
    #[cfg(not(target_family = "wasm"))]
    last_telemetry_poll_at: Option<Instant>,
    config_revision: u64,
    catalog: Box<dyn AudioSourceCatalog>,
    last_catalog: Option<CatalogSnapshot>,
    /// `true` after [`GuiEngineBridge::set_catalog`]; the injected catalog then wins over the
    /// attached daemon's `CatalogList` (root ADR 0226).
    catalog_overridden: bool,
    platform: Platform,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    hal_dir: PathBuf,
    mic_provider: Box<dyn MicrophonePermissionProvider>,
    sys_audio_provider: Box<dyn SystemAudioPermissionProvider>,
    driver_installer: Box<dyn GuiDriverInstaller>,
    settings_opener: Box<dyn SystemSettingsOpener>,
    log_opener: Box<dyn DaemonLogOpener>,
    #[cfg(not(target_family = "wasm"))]
    windows_probe: Option<Box<dyn WindowsDriverProbe>>,
    profiles: Vec<VoiceProfileConfig>,
    config_profiles: Vec<ConfigProfile>,
    backend_warnings: Vec<String>,
    /// Messages for the user that do not indicate degraded audio.
    notices: Vec<String>,
    recent_io_warnings: std::collections::VecDeque<String>,
    #[cfg(not(target_family = "wasm"))]
    last_attached_status: std::sync::Mutex<Option<AudioEngineStatus>>,
    #[cfg(not(target_family = "wasm"))]
    last_attached_io_diagnostics: Option<voxid::engine::IoDiagnosticsSnapshot>,
    #[cfg(not(target_family = "wasm"))]
    io_diagnostics_unavailable_over_ipc: bool,
    /// Daemon warnings already returned by `take_warnings` (root ADR 0226).
    #[cfg(not(target_family = "wasm"))]
    seen_daemon_warnings: Vec<String>,
    /// Recording state (`recording_active`, `recording_output_path`) last seen from the
    /// attached daemon; a change made by another IPC client is reported once (ADR 0070).
    #[cfg(not(target_family = "wasm"))]
    observed_recording: Option<(bool, Option<String>)>,
    #[cfg(not(target_family = "wasm"))]
    last_recording_poll: Option<Instant>,
    structural_graph_swap_count: u64,
    /// Preview this GUI asked the daemon for (root ADR 0230).
    #[cfg(not(target_family = "wasm"))]
    preview: preview::PreviewClient,
    /// In-process daemon of [`GuiEngineBridge::startup_for_test`]; stopped on shutdown.
    #[cfg(not(target_family = "wasm"))]
    test_daemon: Option<TestDaemon>,
}

/// Populates `VoxidShellState` from a [`VoxidConfig`] snapshot (ADR 0158).
pub fn sync_config_into_shell_state(
    config: &VoxidConfig,
    state: &mut VoxidShellState,
    output_monitor_enabled: &mut HashMap<ChannelId, bool>,
) {
    let prev_selected = state.selected_target;
    state.channels.clear();
    state.groups.clear();
    output_monitor_enabled.clear();

    let group_id_map: HashMap<&str, GroupId> = config
        .groups
        .iter()
        .enumerate()
        .map(|(idx, g)| (g.id.as_str(), GroupId(idx as u32)))
        .collect();

    for (idx, g) in config.groups.iter().enumerate() {
        state.add_group(IoGroup {
            id: GroupId(idx as u32),
            name: g.name.clone(),
            direction: if g.kind.is_output() {
                IoDirection::Output
            } else {
                IoDirection::Input
            },
            collapsed: g.collapsed,
            enabled: g.enabled,
            mute: g.mute,
            solo: g.solo,
            monitor: g.monitor,
            gain_db: g.gain_db,
            member_ids: Vec::new(),
        });
    }

    let bus_id_map: HashMap<&str, BusId> = config
        .outputs
        .iter()
        .enumerate()
        .map(|(idx, o)| (o.id.as_str(), BusId(idx as u32)))
        .collect();

    let input_by_id: HashMap<&str, (usize, &voxid::config::InputDevice)> = config
        .inputs
        .iter()
        .enumerate()
        .map(|(idx, inp)| (inp.id.as_str(), (idx, inp)))
        .collect();

    for id in config.effective_input_order() {
        let Some(&(idx, inp)) = input_by_id.get(id.as_str()) else {
            continue;
        };
        let cid = ChannelId(idx as u32);
        let gid = config
            .groups
            .iter()
            .find(|g| g.kind != GroupKind::Output && g.member_ids.contains(&inp.id))
            .and_then(|g| group_id_map.get(g.id.as_str()).copied());
        let bus_sends = config
            .sends
            .iter()
            .filter(|s| s.input_id == inp.id)
            .filter_map(|s| {
                bus_id_map.get(s.output_id.as_str()).map(|&bus_id| BusSend {
                    bus_id,
                    level_db: s.level_db,
                    mode: match s.tap {
                        ConfigSendTap::PreFader => PrePostMode::PreFader,
                        ConfigSendTap::PostFader => PrePostMode::PostFader,
                    },
                    enabled: s.enabled,
                })
            })
            .collect();

        let has_graph_node = config.graph.as_ref().is_none_or(|graph| {
            graph.nodes.iter().any(|n| {
                n.kind == GraphNodeKind::Input && n.device_id.as_deref() == Some(inp.id.as_str())
            })
        });

        state.add_channel(ChannelMixerState {
            id: cid,
            name: inp.name.clone(),
            direction: IoDirection::Input,
            group_id: gid,
            enabled: inp.enabled,
            has_graph_node,
            solo: inp.solo != InputSoloMode::Off,
            gain_db: inp.gain_db,
            pan: if inp.pan.is_finite() {
                clamp_pan(inp.pan)
            } else {
                0.0
            },
            delay_ms: inp.delay_ms,
            phase_inverted: inp.phase_invert,
            conversion_bypass: inp.bypass,
            channel_mode: inp.channel_mode,
            bus_sends,
        });
    }

    let output_by_id: HashMap<&str, (usize, &voxid::config::OutputDevice)> = config
        .outputs
        .iter()
        .enumerate()
        .map(|(idx, out)| (out.id.as_str(), (idx, out)))
        .collect();

    for id in config.effective_output_order() {
        let Some(&(idx, out)) = output_by_id.get(id.as_str()) else {
            continue;
        };
        let cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32);
        output_monitor_enabled.insert(cid, out.monitor);
        let gid = config
            .groups
            .iter()
            .find(|g| g.kind == GroupKind::Output && g.member_ids.contains(&out.id))
            .and_then(|g| group_id_map.get(g.id.as_str()).copied());
        let has_graph_node = config.graph.as_ref().is_none_or(|graph| {
            graph.nodes.iter().any(|n| {
                n.kind == GraphNodeKind::Output && n.device_id.as_deref() == Some(out.id.as_str())
            })
        });

        state.add_channel(ChannelMixerState {
            id: cid,
            name: out.name.clone(),
            direction: IoDirection::Output,
            group_id: gid,
            enabled: out.enabled,
            has_graph_node,
            solo: false,
            gain_db: out.gain_db,
            pan: 0.0,
            delay_ms: 0.0,
            phase_inverted: false,
            conversion_bypass: false,
            channel_mode: InputChannelMode::Stereo,
            bus_sends: Vec::new(),
        });
    }

    // The recording row has no channel, so a reload must keep its history (root ADR 0237).
    state.histories.retain(|cid, _| {
        *cid == voxid::telemetry::RECORDING_CHANNEL_ID
            || state.channels.iter().any(|ch| ch.id == *cid)
    });

    state.selected_target = match prev_selected {
        Some(voxid::ui_state::SelectionTarget::Channel(cid)) if state.channel(cid).is_some() => {
            Some(voxid::ui_state::SelectionTarget::Channel(cid))
        }
        Some(voxid::ui_state::SelectionTarget::Group(gid)) if state.group(gid).is_some() => {
            Some(voxid::ui_state::SelectionTarget::Group(gid))
        }
        _ => state
            .channels
            .first()
            .map(|first| voxid::ui_state::SelectionTarget::Channel(first.id)),
    };
    if let Some(active) = &config.active_snapshot {
        state.active_snapshot = SnapshotId(active.clone());
    }
    state.audio_status.howling_mode = config.howling_guard.mode;
    if config.howling_guard.mode == HowlingProtectionMode::Off {
        state.audio_status.howling_tripped = false;
        state.audio_status.current_attenuation_db = 0.0;
    }
}

impl Drop for GuiEngineBridge {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// Abstracts opening daemon diagnostic logs (production OS opener vs. mock / wasm noop, ADR 0182).
pub trait DaemonLogOpener {
    fn open_logs(&mut self, paths: &voxid::diagnostics::DaemonLogPaths) -> Result<(), String>;
}

/// Production OS opener delegating to `voxid::diagnostics::open_daemon_logs_with_os` (ADR 0182).
pub struct OsDaemonLogOpener;

impl DaemonLogOpener for OsDaemonLogOpener {
    fn open_logs(&mut self, paths: &voxid::diagnostics::DaemonLogPaths) -> Result<(), String> {
        #[cfg(not(target_family = "wasm"))]
        {
            voxid::diagnostics::open_daemon_logs_with_os(paths)
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = paths;
            Err("unsupported in browser trial".to_string())
        }
    }
}

impl GuiEngineBridge {
    /// Replaces the daemon log opener used by `TrayAction::OpenLogs` in tests (ADR 0182).
    pub fn set_daemon_log_opener_for_test(&mut self, opener: Box<dyn DaemonLogOpener>) {
        self.log_opener = opener;
    }

    #[must_use]
    pub const fn mode(&self) -> RuntimeMode {
        self.mode
    }

    /// Returns whether the bridge is still connected / has not been shut down (ADR 0164, ADR 0174).
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        !self.shut_down && self.daemon_lifecycle_state.is_connected()
    }

    /// Returns the resident daemon lifecycle state tracked independently of engine status (ADR 0174).
    #[must_use]
    pub const fn daemon_lifecycle_state(&self) -> &crate::tray::DaemonLifecycleState {
        &self.daemon_lifecycle_state
    }

    /// Overrides the [`DaemonRestartController`] used by [`Self::begin_daemon_restart`] (ADR 0174).
    #[cfg(not(target_family = "wasm"))]
    pub fn set_daemon_restart_controller_for_test(
        &mut self,
        controller: impl DaemonRestartController,
    ) {
        self.daemon_restart_controller = Arc::new(std::sync::Mutex::new(controller));
    }

    /// Overrides the tracked daemon lifecycle state for deterministic tests (ADR 0174).
    pub fn set_daemon_lifecycle_state_for_test(
        &mut self,
        state: crate::tray::DaemonLifecycleState,
    ) {
        self.daemon_lifecycle_state = state;
    }

    #[must_use]
    pub fn config(&self) -> &VoxidConfig {
        self.config.shown()
    }

    /// Returns the in-process runtime's current config snapshot, if running in-process.
    #[must_use]
    pub fn runtime_config(&self) -> Option<&VoxidConfig> {
        self.runtime.as_ref().map(AudioEngineRuntime::config)
    }

    /// State of the engine. That of an attached daemon is the last one that arrived, because the UI
    /// thread must not wait for an answer (root ADR 0243). Without a daemon it is stopped.
    #[must_use]
    pub fn status(&self) -> AudioEngineStatus {
        if let Some(rt) = &self.runtime {
            #[cfg_attr(target_family = "wasm", allow(unused_mut))]
            let mut status = rt.status();
            #[cfg(not(target_family = "wasm"))]
            if let Some(driver) = &self.io_driver {
                use voxid::io::AudioIoDriver;
                let stats = driver.stats();
                status.clock_mode = stats.clock_mode;
                if !driver.is_running() {
                    status.running = false;
                }
                if stats.latency_metrics.actual_buffer_frames > 0 {
                    status.latency_metrics = stats.latency_metrics;
                    status.block_size_frames = stats.latency_metrics.actual_buffer_frames;
                    status.estimated_latency_ms = stats
                        .latency_metrics
                        .total_latency_ms(status.sample_rate_hz);
                }
            } else if self.monitor_switch_rx.is_none() && self.pending_buffer_switch.is_none() {
                status.running = false;
            }
            return status;
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient
            && self.daemon_lifecycle_state.is_connected()
            && let Some(status) = self.last_attached_status()
        {
            return AudioEngineStatus {
                howling_mode: self.config.howling_guard.mode,
                ..status
            };
        }
        self.stopped_status()
    }

    /// State shown for an engine that does not report its own.
    fn stopped_status(&self) -> AudioEngineStatus {
        let sr = self.config.audio.sample_rate.max(1);
        let frames = self.config.audio.buffer_frames;
        #[cfg(not(target_family = "wasm"))]
        let (clock_mode, latency_metrics) = self.io_driver.as_ref().map_or_else(
            || {
                (
                    voxid::ui_state::IoClockMode::default(),
                    voxid::ui_state::DeviceLatencyMetrics {
                        actual_buffer_frames: frames,
                        ..Default::default()
                    },
                )
            },
            |d| {
                use voxid::io::AudioIoDriver;
                let stats = d.stats();
                let metrics = if stats.latency_metrics.actual_buffer_frames > 0 {
                    stats.latency_metrics
                } else {
                    voxid::ui_state::DeviceLatencyMetrics {
                        actual_buffer_frames: frames,
                        ..Default::default()
                    }
                };
                (stats.clock_mode, metrics)
            },
        );
        #[cfg(target_family = "wasm")]
        let (clock_mode, latency_metrics) = (
            voxid::ui_state::IoClockMode::default(),
            voxid::ui_state::DeviceLatencyMetrics {
                actual_buffer_frames: frames,
                ..Default::default()
            },
        );
        AudioEngineStatus {
            running: false,
            sample_rate_hz: sr,
            block_size_frames: latency_metrics.actual_buffer_frames.max(1),
            estimated_latency_ms: latency_metrics.total_latency_ms(sr),
            latency_metrics,
            clock_mode,
            howling_mode: self.config.howling_guard.mode,
            howling_tripped: false,
            current_attenuation_db: 0.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            recording_start_path: None,
            recording_error: None,
            config_revision: self.config_revision,
        }
    }

    /// Returns the engine's current [`VoxidConfig`] for integration tests (ADR 0158): the
    /// in-process runtime's on `wasm32`, or the attached daemon's via `GetConfig` (root ADR 0226).
    #[must_use]
    pub fn runtime_config_for_test(&self) -> Option<VoxidConfig> {
        if let Some(rt) = &self.runtime {
            return Some(rt.config().clone());
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient
            && let Ok(IpcResponse::Config(cfg)) = self.send_attached_request(&IpcRequest::GetConfig)
        {
            return Some(cfg.normalized());
        }
        None
    }

    fn take_core(&mut self) -> BridgeCore {
        BridgeCore {
            mode: self.mode,
            daemon_lifecycle_state: std::mem::replace(
                &mut self.daemon_lifecycle_state,
                crate::tray::DaemonLifecycleState::Stopped,
            ),
            config_path: std::mem::take(&mut self.config_path),
            config: self.config.take(),
            pending_save: self.pending_save,
            config_save_count: self.config_save_count,
            last_written_toml: self.last_written_toml.take(),
            shut_down: self.shut_down,
            obs_warnings: std::mem::take(&mut self.obs_warnings),
            runtime: self.runtime.take(),
        }
    }

    fn restore_core(&mut self, core: BridgeCore) {
        let BridgeCore {
            mode,
            daemon_lifecycle_state,
            config_path,
            config,
            pending_save,
            config_save_count,
            last_written_toml,
            shut_down,
            obs_warnings,
            runtime,
        } = core;
        self.mode = mode;
        self.daemon_lifecycle_state = daemon_lifecycle_state;
        self.config_path = config_path;
        self.config.set(config);
        self.pending_save = pending_save;
        self.config_save_count = config_save_count;
        self.last_written_toml = last_written_toml;
        self.shut_down = shut_down;
        self.obs_warnings = obs_warnings;
        self.runtime = runtime;
    }

    /// Explicitly stops the resident daemon via `IpcRequest::Shutdown` and then
    /// shuts down the local bridge (used only by explicit "Stop Engine & Quit" actions).
    pub fn stop_engine_and_shutdown(&mut self) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        self.shutdown_preview();
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            // The daemon stops with the deck contents that it has. The file gets the others.
            self.drop_background_commit();
            let _ = self.send_attached_request(&IpcRequest::Shutdown);
            self.finish_player_changes();
            voxid::player::service::end_running(&self.runtime_dir, Duration::ZERO);
            // The final save must not wait for an answer of the stopping daemon.
            self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Stopped;
        }
        self.shutdown()
    }

    /// Gracefully shuts down the bridge.
    ///
    /// In `AttachedClient`, leaves the background daemon running and flushes any
    /// pending `config.toml` save atomically before closing local state. The
    /// in-process daemon of [`Self::startup_for_test`] stops afterwards.
    pub fn shutdown(&mut self) -> Result<(), EngineError> {
        if self.shut_down {
            return Ok(());
        }
        #[cfg(not(target_family = "wasm"))]
        {
            self.shutdown_preview();
            self.finish_player_changes();
            self.poll.stop();
            self.config_watcher.take();
            self.config_watch_rx.take();
            self.pending_config_reload_at = None;
            // The daemon cannot answer while it decodes audio files. It reads the file afterwards.
            // It has everything but the silences that it refused.
            let is_daemon_busy = self.is_background_commit_pending() || self.unsettled.is_some();
            self.drop_background_commit();
            if self.pending_save && !is_daemon_busy {
                let cfg = self.config.clone();
                let _ = self.send_unsent_edits_of_save(&cfg);
            }
        }
        let mut core = self.take_core();
        #[cfg(not(target_family = "wasm"))]
        let mut config_profiles = std::mem::take(&mut self.config_profiles);
        #[cfg(not(target_family = "wasm"))]
        let mut last_dirty_at = self.last_dirty_at.take();

        #[cfg(not(target_family = "wasm"))]
        let result = {
            let mut telemetry_reader = self.telemetry_reader.take();
            let mut adapter = platform::NativeBridgePlatformAdapter::default()
                .with_detach_hook(|_core| {
                    telemetry_reader.take();
                })
                .with_flush_hook(|core| {
                    if core.pending_save {
                        let lock = vfs::ConfigLock::acquire_or_unlocked(
                            &core.config_path,
                            SHUTDOWN_LOCK_WAIT,
                        )
                        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
                        let plan = plan_save(
                            &core.config_path,
                            &core.config,
                            core.last_written_toml.as_deref(),
                        )?;
                        save_plan_and_record_parts(
                            &lock,
                            plan,
                            &mut config_profiles,
                            &mut core.last_written_toml,
                            &mut core.config_save_count,
                        )?;
                        core.pending_save = false;
                        last_dirty_at = None;
                    }
                    Ok(())
                });
            let res = core.shutdown_with(&mut adapter);
            drop(adapter);
            self.telemetry_reader = telemetry_reader;
            res
        };

        #[cfg(target_family = "wasm")]
        let result = {
            let mut adapter = platform::wasm::WasmBridgePlatformAdapter;
            core.shutdown_with(&mut adapter)
        };

        self.restore_core(core);
        #[cfg(not(target_family = "wasm"))]
        {
            self.config_profiles = config_profiles;
            self.last_dirty_at = last_dirty_at;
            self.test_daemon.take();
        }
        result
    }

    /// Populates `VoxidShellState` from the current `VoxidConfig`.
    pub fn sync_into_shell_state(
        &self,
        state: &mut VoxidShellState,
        output_monitor_enabled: &mut HashMap<ChannelId, bool>,
    ) {
        sync_config_into_shell_state(&self.config, state, output_monitor_enabled);
        state.audio_status = self.status();
    }

    /// Returns the configuration currently committed to the audio engine (ADR 0158), with the items
    /// of the decks (root ADR 0262).
    #[must_use]
    pub fn committed_config(&self) -> &VoxidConfig {
        self.config.shown()
    }

    /// Commits `desired`, which was made from [`Self::committed_config`]. The player gets the
    /// changes of the items (root ADR 0262).
    pub fn commit(&mut self, desired: VoxidConfig) -> Result<(), EngineError> {
        self.split_change(desired, Self::commit_daemon)
    }

    /// Reconciles `desired` against `self.config` using
    /// [`voxid::engine::EngineReconciler::diff`] and applies the minimal plan to
    /// either the in-process runtime or the attached IPC daemon (ADR 0158).
    ///
    /// A change of the deck contents or the devices of an attached daemon returns before the
    /// daemon has it (root ADRs 0263, 0278).
    fn commit_daemon(&mut self, desired: VoxidConfig) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        if let Some(reasons) = self.background_reasons_of(&desired, false)? {
            self.count_reconciliation(&desired)?;
            return self.commit_in_background(&desired, reasons);
        }
        self.commit_now(desired)
    }

    /// Checks `desired` and counts the rebuilds that it needs.
    fn count_reconciliation(
        &mut self,
        desired: &VoxidConfig,
    ) -> Result<voxid::engine::ReconcilePlan, EngineError> {
        let plan = voxid::engine::EngineReconciler::diff(&self.config, desired)?;
        if let voxid::engine::ReconcilePlan::Structural {
            requires_stream_rebuild,
            ..
        } = &plan
        {
            self.structural_graph_swap_count = self.structural_graph_swap_count.wrapping_add(1);
            #[cfg(test)]
            {
                self.structural_rebuilds = self
                    .structural_rebuilds
                    .saturating_add(u64::from(*requires_stream_rebuild));
            }
            #[cfg(not(test))]
            let _ = requires_stream_rebuild;
        }
        Ok(plan)
    }

    /// Same as [`Self::commit`], but waits for the daemon.
    fn commit_now(&mut self, desired: VoxidConfig) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        return self.over_unknown_daemon_config(desired, Self::commit_over_known);
        #[cfg(target_family = "wasm")]
        self.commit_over_known(desired)
    }

    fn commit_over_known(&mut self, desired: VoxidConfig) -> Result<(), EngineError> {
        let plan = self.count_reconciliation(&desired)?;
        let norm = desired.normalized();
        if matches!(plan, voxid::engine::ReconcilePlan::NoOp) {
            if *self.config != norm {
                self.config.set(norm);
                self.sync_runtime_config();
                self.mark_dirty();
            }
            return Ok(());
        }

        #[cfg(not(target_family = "wasm"))]
        let requires_stream_rebuild = matches!(
            plan,
            voxid::engine::ReconcilePlan::Structural {
                requires_stream_rebuild: true,
                ..
            }
        );
        #[cfg(not(target_family = "wasm"))]
        if requires_stream_rebuild && self.runtime.is_some() {
            self.wait_for_monitor_device_switch();
        }

        if let Some(rt) = &mut self.runtime {
            #[cfg(not(target_family = "wasm"))]
            voxid::engine::commit_config_on_runtime(rt, norm.clone(), self.io_driver.as_mut())?;
            #[cfg(target_family = "wasm")]
            voxid::engine::commit_config_on_runtime(rt, norm.clone())?;
            self.backend_warnings.extend(rt.take_backend_warnings());
            self.config.set(rt.config().clone());
            self.mark_dirty();
            return Ok(());
        }

        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            let live_payload = match &plan {
                voxid::engine::ReconcilePlan::LiveCommands {
                    commands,
                    output_driver_toggles,
                    input_driver_toggles,
                } => Self::build_live_commit_payload(
                    &self.config,
                    &norm,
                    self.config_revision,
                    commands,
                    input_driver_toggles,
                    output_driver_toggles,
                ),
                _ => None,
            };

            if let Some(payload) = live_payload {
                // Driver toggles open or close devices in the daemon (ADR 0111, root ADR 0226).
                let toggles_drivers = !payload.input_driver_toggles.is_empty()
                    || !payload.output_driver_toggles.is_empty();
                match self.send_attached_request(&IpcRequest::LiveCommit(payload))? {
                    IpcResponse::Ack(ack) => {
                        self.config.set(norm);
                        self.config_revision = ack.config_revision;
                        self.mark_dirty();
                        if toggles_drivers {
                            let _ = self.refresh_io_diagnostics();
                        }
                        return Ok(());
                    }
                    IpcResponse::RevisionMismatch(_mm) => {
                        return self.resync_and_retry_commit(norm);
                    }
                    IpcResponse::Ok => {
                        self.config.set(norm);
                        self.mark_dirty();
                        return Ok(());
                    }
                    IpcResponse::Error { message, .. } => {
                        return Err(EngineError::Ipc(message));
                    }
                    _ => {
                        return Err(EngineError::Ipc(
                            "unexpected IPC response to LiveCommit".to_string(),
                        ));
                    }
                }
            }

            return self.send_full_config_commit(norm);
        }

        self.config.set(norm);
        self.mark_dirty();
        Ok(())
    }

    fn apply_structural_config(&mut self, next: VoxidConfig) -> Result<(), EngineError> {
        self.apply_structural_config_impl(next, true)
    }

    fn apply_structural_config_impl(
        &mut self,
        next: VoxidConfig,
        _persist_to_disk: bool,
    ) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        if let Some(reasons) = self.background_reasons_of(&next, !_persist_to_disk)? {
            return self.commit_in_background(&next, reasons);
        }
        // The file is written before the request is sent.
        #[cfg(not(target_family = "wasm"))]
        {
            self.ensure_daemon_responds()?;
            self.over_unknown_daemon_config(next, |bridge, next| {
                bridge.apply_structural_over_known(next, _persist_to_disk)
            })
        }
        #[cfg(target_family = "wasm")]
        self.apply_structural_over_known(next, _persist_to_disk)
    }

    fn apply_structural_over_known(
        &mut self,
        next: VoxidConfig,
        _persist_to_disk: bool,
    ) -> Result<(), EngineError> {
        let plan = voxid::engine::EngineReconciler::diff(&self.config, &next)?;
        let norm = next.normalized();
        let stream_preserving_swap = !matches!(
            plan,
            voxid::engine::ReconcilePlan::Structural {
                requires_stream_rebuild: true,
                ..
            }
        );
        #[cfg(test)]
        if !stream_preserving_swap {
            self.structural_rebuilds = self.structural_rebuilds.saturating_add(1);
        }

        #[cfg(not(target_family = "wasm"))]
        let in_file = if _persist_to_disk {
            self.save_config_and_record(&norm)?
        } else {
            norm.clone()
        };

        if stream_preserving_swap {
            if let Some(rt) = &mut self.runtime {
                rt.reload_config(norm.clone())?;
                self.backend_warnings.extend(rt.take_backend_warnings());
                #[cfg(not(target_family = "wasm"))]
                for (id, err) in rt.load_file_sources(&SymphoniaAudioDecoder) {
                    let msg = format!("failed to load audio file for `{id}`: {err}");
                    crate::degraded::push_recent_io_warning(&mut self.recent_io_warnings, msg);
                }
            } else {
                #[cfg(not(target_family = "wasm"))]
                if self.mode == RuntimeMode::AttachedClient {
                    self.commit_saved_config(in_file)?;
                }
            }
            self.config.set(norm);
            self.pending_save = false;
            return Ok(());
        }

        #[cfg(not(target_family = "wasm"))]
        self.wait_for_monitor_device_switch();

        if let Some(rt) = &mut self.runtime {
            #[cfg(not(target_family = "wasm"))]
            if let Some(driver) = &mut self.io_driver
                && let Ok(Some(graph)) = voxid::io::AudioIoDriver::stop(driver)
            {
                rt.restore_graph(graph);
            }
            rt.reload_config(norm.clone())?;
            self.backend_warnings.extend(rt.take_backend_warnings());
            #[cfg(not(target_family = "wasm"))]
            {
                for (id, err) in rt.load_file_sources(&SymphoniaAudioDecoder) {
                    let msg = format!("failed to load audio file for `{id}`: {err}");
                    crate::degraded::push_recent_io_warning(&mut self.recent_io_warnings, msg);
                }
                if let Some(driver) = &mut self.io_driver
                    && let Some(graph) = rt.take_graph()
                {
                    #[cfg(target_os = "linux")]
                    driver.set_virtual_device_ids(rt.virtual_backend_device_ids().clone());
                    if let Some(unrecovered) = start_driver_with_fallback(
                        driver,
                        graph,
                        &norm,
                        "audio driver config reload",
                        &mut self.backend_warnings,
                    ) {
                        rt.restore_graph(unrecovered);
                    }
                }
            }
        } else {
            #[cfg(not(target_family = "wasm"))]
            if self.mode == RuntimeMode::AttachedClient {
                self.commit_saved_config(in_file)?;
            }
        }

        self.config.set(norm);
        self.sync_runtime_config();
        self.pending_save = false;
        #[cfg(not(target_family = "wasm"))]
        {
            self.last_dirty_at = None;
        }
        Ok(())
    }

    fn dispatch_command(&mut self, cmd: EngineCommand) -> Result<(), EngineError> {
        if let Some(rt) = &mut self.runtime {
            return rt.send_command(cmd);
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            let is_setting = !matches!(
                cmd,
                EngineCommand::SetMasterBypass(_) | EngineCommand::ResetHowlingGuard
            );
            // The caller has already changed `config`, which is sent as a whole later.
            if is_setting && self.is_background_commit_pending() {
                return self.ensure_daemon_responds();
            }
            match self.send_attached_request(&IpcRequest::SendCommand(cmd))? {
                IpcResponse::Ok => return Ok(()),
                IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                _ => return Ok(()),
            }
        }
        Ok(())
    }

    fn sync_runtime_config(&mut self) {
        if let Some(rt) = &mut self.runtime {
            rt.sync_config(self.config.clone());
        }
    }
}

/// The browser has no daemon to wait for, and no player.
#[cfg(target_family = "wasm")]
impl GuiEngineBridge {
    fn split_change(
        &mut self,
        next: VoxidConfig,
        change: impl FnOnce(&mut Self, VoxidConfig) -> Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        change(self, next)
    }

    #[must_use]
    pub const fn is_background_commit_pending(&self) -> bool {
        false
    }

    pub(crate) const fn is_recording_stop_held(&self) -> bool {
        false
    }
}
