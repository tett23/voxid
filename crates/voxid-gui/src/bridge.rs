//! Integration bridge between `VoxidShellState`, `AudioEngineRuntime` / IPC,
//! and atomic `config.toml` persistence (docs/adr/0009-gui-engine-and-metering-integration.md).

pub mod platform;
pub use self::platform::{BridgeCore, BridgePlatformAdapter};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[cfg(any(all(unix, not(target_family = "wasm")), target_os = "windows"))]
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::time::{Duration, Instant};

#[cfg(not(target_family = "wasm"))]
use notify::Watcher as _;

use voxid::asset_catalog::{
    AssetScanOptions, AudioAssetCatalog, AudioAssetEntry, normalize_asset_path,
    resolve_drop_source_kind,
};
use voxid::catalog::{
    AudioSourceCatalog, CatalogSnapshot, NativeAudioSourceCatalog, add_input_from_catalog,
    add_output_from_catalog,
};
use voxid::config::{
    AppAudioSelector, AudioAssetCategory, AudioAssetDirsConfig, AudioAssetLibraryConfig,
    AudioGraphConfig, BgmDeckConfig, BgmTransitionMode, BinauralMode, BuiltInVoicePreset,
    ConfigProfile, DEFAULT_SE_QUEUE_CAPACITY, DuckingTarget, GraphEdgeConfig, GraphNodeConfig,
    GraphNodeKind, GraphPortRef, GroupKind, HowlingProtectionMode, InputChannelMode, InputDevice,
    InputSoloMode, InputSourceKind, MixerSend, NodePosition, OutputDevice, OutputTargetKind,
    RecordingTarget, SeButtonConfig, SeQueueConfig, SendTap as ConfigSendTap,
    SidechainDuckingConfig, SpeakerBaseline, UiLayoutConfig, VoiceProfileConfig, VoiceTuningMode,
    VoxidConfig,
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
use voxid::edit::{self, ChannelReorderTarget, DeviceKind, DuckingRuleUpdate};
use voxid::engine::audio_edit::AudioExportFormat;
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, EngineError, MAX_DUCKING_RULES, RuntimeMode,
    SeQueueStatusEntry, commit_config_on_runtime_with_crossfade, compile_ducking_rules,
};
#[cfg(all(unix, not(target_family = "wasm")))]
use voxid::engine::{
    IpcRequest, IpcResponse, IpcServer, LocalBridgeServer, ObsConnectionState, ObsInboundEvent,
    ObsWebSocketClient, PersistentIpcClient, RuntimeLock, apply_obs_disconnect_policy,
    apply_obs_scene_binding_with_config_profile, find_obs_scene_binding, send_ipc_request,
    socket_file_path,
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
#[cfg(all(unix, not(target_family = "wasm")))]
use voxid::ui_state::{WaveformConsumer, WaveformProducer, WaveformRing};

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

/// Debounce interval before flushing single-parameter edits to `config.toml` (ADR 0072).
#[cfg(not(target_family = "wasm"))]
pub const SAVE_DEBOUNCE: Duration = Duration::from_secs(5);

/// Resolves the target category for an external file drop from UI state (ADR 0020).
#[must_use]
pub const fn resolve_external_drop_category(
    explicit_category: Option<AudioAssetCategory>,
    active_filter: Option<AudioAssetCategory>,
) -> AudioAssetCategory {
    if let Some(cat) = explicit_category {
        return cat;
    }
    match active_filter {
        Some(cat) => cat,
        None => AudioAssetCategory::Sfx,
    }
}

/// Converts UI `ChannelMixerState::pan` (`[-1.0, 1.0]`) to config/mixer pan (`[-100.0, 100.0]`).
#[must_use]
pub fn ui_pan_to_config_pan(ui_pan: f32) -> f32 {
    if !ui_pan.is_finite() {
        return 0.0;
    }
    (clamp_pan(ui_pan) * 100.0).clamp(-100.0, 100.0)
}

/// Converts config/mixer pan (`[-100.0, 100.0]`) to UI `ChannelMixerState::pan` (`[-1.0, 1.0]`).
#[must_use]
pub fn config_pan_to_ui_pan(config_pan: f32) -> f32 {
    if !config_pan.is_finite() {
        return 0.0;
    }
    clamp_pan(config_pan / 100.0)
}

/// Resolves the `config.toml` path in order: CLI `--config`, `VOXID_CONFIG`, `./config.toml`.
#[must_use]
pub fn resolve_config_path(cli_arg: Option<&Path>, env_val: Option<&str>) -> PathBuf {
    if let Some(p) = cli_arg {
        return p.to_path_buf();
    }
    if let Some(s) = env_val
        && !s.is_empty()
    {
        return PathBuf::from(s);
    }
    PathBuf::from("config.toml")
}

/// Unified control, persistence, and metering bridge for `voxid-gui`.
/// Outcome of an asynchronous hardware buffer size switch on a background worker thread (ADR 0087).
#[cfg(all(unix, not(target_family = "wasm")))]
pub enum BufferSwitchOutcome {
    /// Restarting with the requested `buffer_frames` succeeded.
    Switched {
        buffer_frames: u32,
        driver: voxid::io::PlatformAudioIoDriver,
    },
    /// Starting with the new `buffer_frames` failed; rolled back to `restored_frames` or `TimerFallback`.
    RolledBack {
        restored_frames: u32,
        driver: Option<voxid::io::PlatformAudioIoDriver>,
        error: String,
    },
}

/// Handle for collecting an in-flight asynchronous buffer size switch (ADR 0087).
#[cfg(all(unix, not(target_family = "wasm")))]
pub struct PendingBufferSwitch {
    pub target_frames: u32,
    pub rx: std::sync::mpsc::Receiver<BufferSwitchOutcome>,
    pub join_handle: Option<std::thread::JoinHandle<()>>,
}

/// Non-blocking poll result from [`GuiEngineBridge::poll_buffer_frames_switch`] (ADR 0087).
pub enum BufferSwitchPoll {
    /// Background worker is still running.
    Pending,
    /// Switch succeeded and `config.toml` was immediately saved.
    Completed(AudioEngineStatus),
    /// Switch failed and driver was recovered to previous config or `TimerFallback`.
    FailedRecovered {
        status: AudioEngineStatus,
        error: String,
    },
    /// Worker thread disconnected without sending an outcome.
    Disconnected(String),
}

/// 外部ファイル変更検知後のデバウンス時間（エディタの原子的保存や連続書き込みの安定待ち）。
pub const CONFIG_WATCH_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(150);

/// OS ネイティブウォッチャ（notify::RecommendedWatcher）からメインスレッドへ送るイベント。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigWatchEvent {
    /// `config_path` に関わる作成、変更、またはリネームを検知した。
    PathModified,
}

/// 外部設定反映の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigReloadOutcome {
    /// 自己書き出しまたは論理差分なしのため無視した。
    Ignored,
    /// 有効な変更を反映した。
    Applied { ui_layout_changed: bool },
    /// パースまたは検証に失敗したため既存状態を維持した。
    Rejected(String),
}

#[cfg(not(target_family = "wasm"))]
fn start_config_watcher(
    config_path: &Path,
) -> (
    Option<notify::RecommendedWatcher>,
    Option<std::sync::mpsc::Receiver<ConfigWatchEvent>>,
) {
    let watch_dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let Some(target_file_name) = config_path.file_name().map(|n| n.to_os_string()) else {
        return (None, None);
    };
    let (tx, rx) = std::sync::mpsc::channel::<ConfigWatchEvent>();
    let Ok(mut watcher) = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else {
            return;
        };
        let is_relevant_kind = matches!(
            event.kind,
            notify::EventKind::Create(_) | notify::EventKind::Modify(_) | notify::EventKind::Any
        );
        if is_relevant_kind
            && event
                .paths
                .iter()
                .any(|p| p.file_name().map(|f| f.to_os_string()) == Some(target_file_name.clone()))
        {
            let _ = tx.send(ConfigWatchEvent::PathModified);
        }
    }) else {
        return (None, None);
    };
    if watcher
        .watch(watch_dir, notify::RecursiveMode::NonRecursive)
        .is_err()
    {
        return (None, None);
    }
    (Some(watcher), Some(rx))
}

fn config_requires_audio_reload(current: &VoxidConfig, next: &VoxidConfig) -> bool {
    let mut current_audio = current.clone();
    current_audio.ui_layout = next.ui_layout.clone();
    current_audio.window_bounds = next.window_bounds.clone();
    current_audio.recording = next.recording.clone();
    current_audio.assets = next.assets.clone();
    current_audio.input_order = next.input_order.clone();
    current_audio.output_order = next.output_order.clone();
    current_audio != *next
}

#[cfg(target_os = "macos")]
fn current_coreaudio_restart_generation() -> u64 {
    voxid::io_macos::coreaudio_service_restart_generation()
}

#[cfg(all(unix, not(target_family = "wasm"), not(target_os = "macos")))]
fn current_coreaudio_restart_generation() -> u64 {
    0
}

#[cfg(all(unix, not(target_family = "wasm")))]
struct MonitorSwitchOutcome {
    driver: voxid::io::PlatformAudioIoDriver,
    restored_graph: Option<voxid::engine::AudioGraph>,
    warnings: Vec<String>,
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
enum ShmOpenTarget {
    Default,
    IsolatedFile(PathBuf),
}

#[cfg(target_os = "macos")]
fn resolve_shm_open_target(
    runtime_dir: &Path,
    is_test_build: bool,
    explicit_isolated_shm: bool,
    env_shm_file: Option<&std::ffi::OsStr>,
) -> ShmOpenTarget {
    if let Some(raw) = env_shm_file
        && !raw.is_empty()
    {
        let as_str = raw.to_string_lossy();
        let trimmed = as_str.trim();
        if !trimmed.is_empty() {
            if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") {
                return ShmOpenTarget::IsolatedFile(runtime_dir.join("voxid-shm-v1"));
            }
            return ShmOpenTarget::IsolatedFile(PathBuf::from(raw));
        }
    }
    if is_test_build || explicit_isolated_shm {
        return ShmOpenTarget::IsolatedFile(runtime_dir.join("voxid-shm-v1"));
    }
    ShmOpenTarget::Default
}

#[cfg(any(all(unix, not(target_family = "wasm")), target_os = "windows"))]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn new_io_driver_with_shared_shm(
    buffer_frames: usize,
    virtual_shm_arena: Option<&voxid::backend::SharedShmArena>,
) -> voxid::io::PlatformAudioIoDriver {
    let mut driver = voxid::io::PlatformAudioIoDriver::new(buffer_frames);
    if let Some(arena) = virtual_shm_arena {
        driver.set_shared_shm_arena(arena.clone());
    }
    driver
}

#[cfg(all(unix, not(target_family = "wasm")))]
fn new_io_driver_with_shm(
    buffer_frames: usize,
    virtual_shm_arena: Option<&Arc<voxid::backend::ShmArena>>,
    #[cfg(target_os = "linux")] virtual_ring_arena: Option<&Arc<voxid::backend::VirtualRingArena>>,
    #[cfg(target_os = "linux")] virtual_device_ids: &std::collections::BTreeMap<
        (voxid::backend::DeviceDirection, String),
        voxid::backend::DeviceId,
    >,
) -> voxid::io::PlatformAudioIoDriver {
    let mut driver = voxid::io::PlatformAudioIoDriver::new(buffer_frames);
    if let Some(arena) = virtual_shm_arena {
        driver.set_virtual_shm_arena(Arc::clone(arena));
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(arena) = virtual_ring_arena {
            driver.set_virtual_ring_arena(Arc::clone(arena));
        }
        driver.set_virtual_device_ids(virtual_device_ids.clone());
    }
    driver
}

#[cfg(any(all(unix, not(target_family = "wasm")), target_os = "windows"))]
fn start_driver_with_fallback(
    driver: &mut voxid::io::PlatformAudioIoDriver,
    graph: voxid::engine::AudioGraph,
    config: &VoxidConfig,
    context_label: &str,
    warnings: &mut Vec<String>,
) -> Option<voxid::engine::AudioGraph> {
    let outcome = driver.start_with_config_and_fallback(graph, config, context_label);
    warnings.extend(outcome.warnings);
    outcome.unrecovered_graph
}

/// Ensures Windows child processes never spawn a console window (`CREATE_NO_WINDOW`).
#[cfg(all(unix, not(target_family = "wasm")))]
#[allow(dead_code)]
fn apply_windows_no_window(cmd: &mut std::process::Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd;
    }
}

/// Metadata collected from a freshly restarted resident daemon's `Hello` handshake (ADR 0174).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonReconnectInfo {
    pub pid: Option<u32>,
    pub telemetry_shm_name: Option<String>,
    pub config_revision: u64,
}

/// Terminal outcome of a non-blocking daemon restart attempt (ADR 0174).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonRestartOutcome {
    Restarted(DaemonReconnectInfo),
    ProtocolMismatch {
        expected: u32,
        actual: u32,
        message: String,
    },
    Failed {
        message: String,
    },
}

/// Abstract daemon restart runner so non-blocking lifecycle transitions can be
/// tested deterministically without invoking real OS service managers (ADR 0174).
pub trait DaemonRestartController: Send + 'static {
    fn restart_and_wait(&self, config_path: &Path, runtime_dir: &Path) -> Result<(), String>;
}

/// Default [`DaemonRestartController`] that invokes `voxid --config <path> daemon restart` (ADR 0174).
#[cfg(all(unix, not(target_family = "wasm")))]
#[derive(Debug, Default)]
pub struct CliDaemonRestartController;

#[cfg(all(unix, not(target_family = "wasm")))]
fn voxid_cli_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let resolved = std::fs::canonicalize(&exe).unwrap_or(exe);
        if let Some(dir) = resolved.parent() {
            candidates.push(dir.join("voxid"));
        }
    }
    candidates.push(PathBuf::from("voxid"));
    candidates
}

#[cfg(all(unix, not(target_family = "wasm")))]
impl DaemonRestartController for CliDaemonRestartController {
    fn restart_and_wait(&self, config_path: &Path, runtime_dir: &Path) -> Result<(), String> {
        let candidates = voxid_cli_candidates();
        let mut last_err = String::from("voxid binary not found");
        for bin in candidates {
            let mut cmd = std::process::Command::new(&bin);
            apply_windows_no_window(&mut cmd);
            let output = cmd
                .env("VOXID_RUNTIME_DIR", runtime_dir)
                .arg("--config")
                .arg(config_path)
                .args(["daemon", "restart"])
                .output();
            match output {
                Ok(out) if out.status.success() => return Ok(()),
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    let detail = if stderr.is_empty() {
                        format!("exit status {}", out.status)
                    } else {
                        stderr
                    };
                    return Err(detail);
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    last_err = format!("{}: {err}", bin.display());
                }
                Err(err) => {
                    return Err(format!("failed to execute {}: {err}", bin.display()));
                }
            }
        }
        Err(last_err)
    }
}

#[cfg(all(unix, not(target_family = "wasm")))]
struct DaemonRestartCompletion {
    outcome: DaemonRestartOutcome,
    client: Option<PersistentIpcClient>,
    config: Option<VoxidConfig>,
    status: Option<AudioEngineStatus>,
}

#[cfg(all(unix, not(target_family = "wasm")))]
fn read_daemon_lock_pid(runtime_dir: &Path) -> Option<u32> {
    std::fs::read_to_string(voxid::engine::lock_file_path(runtime_dir))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
}

#[cfg(all(unix, not(target_family = "wasm")))]
fn run_daemon_restart_worker(
    controller: &std::sync::Mutex<dyn DaemonRestartController>,
    config_path: &Path,
    runtime_dir: &Path,
    socket_path: &Path,
) -> DaemonRestartCompletion {
    let restart_res = match controller.lock() {
        Ok(guard) => guard.restart_and_wait(config_path, runtime_dir),
        Err(_) => Err("daemon restart controller lock poisoned".to_string()),
    };
    if let Err(message) = restart_res {
        return DaemonRestartCompletion {
            outcome: DaemonRestartOutcome::Failed { message },
            client: None,
            config: None,
            status: None,
        };
    }

    let mut client = PersistentIpcClient::new(socket_path.to_path_buf());
    let (telemetry_shm_name, hello_revision) = match client.connect_and_hello() {
        Ok(IpcResponse::Hello {
            protocol_version,
            telemetry_shm_name,
            config_revision,
            ..
        }) => {
            if protocol_version != voxid::engine::IPC_PROTOCOL_VERSION {
                return DaemonRestartCompletion {
                    outcome: DaemonRestartOutcome::ProtocolMismatch {
                        expected: voxid::engine::IPC_PROTOCOL_VERSION,
                        actual: protocol_version,
                        message: format!(
                            "IPC protocol mismatch: client={}, daemon={protocol_version}",
                            voxid::engine::IPC_PROTOCOL_VERSION
                        ),
                    },
                    client: None,
                    config: None,
                    status: None,
                };
            }
            (telemetry_shm_name, config_revision)
        }
        Err(EngineError::ProtocolMismatch {
            expected,
            actual,
            message,
        }) => {
            return DaemonRestartCompletion {
                outcome: DaemonRestartOutcome::ProtocolMismatch {
                    expected,
                    actual,
                    message,
                },
                client: None,
                config: None,
                status: None,
            };
        }
        Err(err) => {
            return DaemonRestartCompletion {
                outcome: DaemonRestartOutcome::Failed {
                    message: err.to_string(),
                },
                client: None,
                config: None,
                status: None,
            };
        }
        Ok(_) => {
            return DaemonRestartCompletion {
                outcome: DaemonRestartOutcome::Failed {
                    message: "unexpected IPC response to Hello handshake after restart".to_string(),
                },
                client: None,
                config: None,
                status: None,
            };
        }
    };

    let config = match client.send(&IpcRequest::GetConfig) {
        Ok(IpcResponse::Config(remote)) => Some(remote.normalized()),
        _ => None,
    };
    let status = match client.send(&IpcRequest::Status) {
        Ok(IpcResponse::Status(st)) => Some(st),
        _ => None,
    };
    let config_revision = status
        .as_ref()
        .map_or(hello_revision, |st| st.config_revision);
    let pid = read_daemon_lock_pid(runtime_dir);

    DaemonRestartCompletion {
        outcome: DaemonRestartOutcome::Restarted(DaemonReconnectInfo {
            pid,
            telemetry_shm_name,
            config_revision,
        }),
        client: Some(client),
        config,
        status,
    }
}

pub struct GuiEngineBridge {
    mode: RuntimeMode,
    daemon_lifecycle_state: crate::tray::DaemonLifecycleState,
    #[cfg(all(unix, not(target_family = "wasm")))]
    daemon_restart_rx: Option<std::sync::mpsc::Receiver<DaemonRestartCompletion>>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    daemon_restart_controller: Arc<std::sync::Mutex<dyn DaemonRestartController>>,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    config_path: PathBuf,
    config: VoxidConfig,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    pending_save: bool,
    #[cfg(not(target_family = "wasm"))]
    last_dirty_at: Option<Instant>,
    config_save_count: u64,
    #[cfg(test)]
    structural_rebuilds: u64,
    #[cfg(all(test, unix, not(target_family = "wasm")))]
    attached_request_count: std::sync::atomic::AtomicUsize,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    last_written_toml: Option<String>,
    #[cfg(not(target_family = "wasm"))]
    config_watcher: Option<notify::RecommendedWatcher>,
    #[cfg(not(target_family = "wasm"))]
    config_watch_rx: Option<std::sync::mpsc::Receiver<ConfigWatchEvent>>,
    #[cfg(not(target_family = "wasm"))]
    pending_config_reload_at: Option<std::time::Instant>,
    shut_down: bool,
    #[cfg(all(unix, not(target_family = "wasm")))]
    socket_path: PathBuf,
    #[cfg(all(unix, not(target_family = "wasm")))]
    _lock: Option<RuntimeLock>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    ipc_server: Option<IpcServer>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    attached_ipc_client: Option<std::sync::Mutex<PersistentIpcClient>>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    local_bridge: Option<LocalBridgeServer>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    obs_ws_client: Option<ObsWebSocketClient>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    obs_connection_state: ObsConnectionState,
    obs_warnings: Vec<String>,
    runtime: Option<AudioEngineRuntime>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    io_driver: Option<voxid::io::PlatformAudioIoDriver>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    virtual_shm_arena: Option<Arc<voxid::backend::ShmArena>>,
    #[cfg(target_os = "linux")]
    virtual_ring_arena: Option<Arc<voxid::backend::VirtualRingArena>>,
    #[cfg(target_os = "windows")]
    windows_io_driver: Option<voxid::io::PlatformAudioIoDriver>,
    #[cfg(target_os = "windows")]
    windows_shm_arena: Option<Arc<voxid::backend::WindowsShmArena>>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    monitor_switch_rx: Option<std::sync::mpsc::Receiver<MonitorSwitchOutcome>>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    monitor_switch_pending_restart: bool,
    #[cfg(all(unix, not(target_family = "wasm")))]
    io_stall_monitor: voxid::io::IoStallMonitor,
    #[cfg(all(unix, not(target_family = "wasm")))]
    pending_buffer_switch: Option<PendingBufferSwitch>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    attached_wf_tx: Option<WaveformProducer>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    attached_wf_rx: Option<WaveformConsumer>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    telemetry_reader: Option<voxid::engine::TelemetryShmReader>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    attached_telemetry_epoch: u64,
    #[cfg(all(unix, not(target_family = "wasm")))]
    attached_telemetry_seq: u64,
    #[cfg(all(unix, not(target_family = "wasm")))]
    attached_telemetry_poll_enabled: bool,
    #[cfg(all(unix, not(target_family = "wasm")))]
    last_telemetry_poll_at: Option<Instant>,
    config_revision: u64,
    catalog: Box<dyn AudioSourceCatalog>,
    last_catalog: Option<CatalogSnapshot>,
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
    recent_io_warnings: std::collections::VecDeque<String>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    last_attached_status: std::sync::Mutex<Option<AudioEngineStatus>>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    last_attached_io_diagnostics: Option<voxid::engine::IoDiagnosticsSnapshot>,
    #[cfg(all(unix, not(target_family = "wasm")))]
    io_diagnostics_unavailable_over_ipc: bool,
    ipc_recording_dirty: bool,
    structural_graph_swap_count: u64,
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

        state.add_channel(ChannelMixerState {
            id: cid,
            name: inp.name.clone(),
            direction: IoDirection::Input,
            group_id: gid,
            enabled: inp.enabled,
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
        state.add_channel(ChannelMixerState {
            id: cid,
            name: out.name.clone(),
            direction: IoDirection::Output,
            group_id: gid,
            enabled: out.enabled,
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

    state
        .histories
        .retain(|cid, _| state.channels.iter().any(|ch| ch.id == *cid));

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

/// Policy controlling how `voxid-gui` attaches to or starts the audio daemon (ADR 0162).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DaemonAttachPolicy {
    /// Default: attach to running daemon, or auto-start user daemon if not running.
    #[default]
    AttachOrAutoStart,
    /// Attach or auto-start, falling back to `EmbeddedInGui` only if auto-start fails.
    AttachOrAutoStartWithFallback,
    /// Force in-process `EmbeddedInGui` mode (CLI `--embedded` / tests).
    EmbeddedOnly,
}

/// Resolves the [`DaemonAttachPolicy`] from CLI flags and `VOXID_EMBEDDED`.
#[must_use]
pub fn resolve_daemon_attach_policy(
    embedded_flag: bool,
    allow_embedded_fallback: bool,
    env_embedded: Option<&str>,
) -> DaemonAttachPolicy {
    let env_is_embedded = env_embedded.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    });
    if embedded_flag || env_is_embedded {
        DaemonAttachPolicy::EmbeddedOnly
    } else if allow_embedded_fallback {
        DaemonAttachPolicy::AttachOrAutoStartWithFallback
    } else {
        DaemonAttachPolicy::AttachOrAutoStart
    }
}

#[cfg(all(unix, not(target_family = "wasm")))]
struct AttachedDaemonInfo {
    config: VoxidConfig,
    config_revision: u64,
    telemetry_reader: Option<voxid::engine::TelemetryShmReader>,
    poll_enabled: bool,
    client: PersistentIpcClient,
}

#[cfg(all(unix, not(target_family = "wasm")))]
fn try_attach_daemon(
    socket_path: &Path,
    allow_legacy_mock: bool,
    fallback_config: &VoxidConfig,
) -> Result<Option<AttachedDaemonInfo>, EngineError> {
    let mut client = PersistentIpcClient::new(socket_path.to_path_buf())
        .with_legacy_mock_fallback(allow_legacy_mock);
    match client.connect_and_hello() {
        Ok(IpcResponse::Hello {
            protocol_version,
            telemetry_shm_name,
            config_revision,
            ..
        }) => {
            if protocol_version != voxid::engine::IPC_PROTOCOL_VERSION {
                return Err(EngineError::ProtocolMismatch {
                    expected: voxid::engine::IPC_PROTOCOL_VERSION,
                    actual: protocol_version,
                    message: format!(
                        "IPC protocol mismatch: client={}, daemon={protocol_version}",
                        voxid::engine::IPC_PROTOCOL_VERSION
                    ),
                });
            }
            let config = match client.send(&IpcRequest::GetConfig) {
                Ok(IpcResponse::Config(remote)) => remote.normalized(),
                Ok(_) | Err(_) => return Ok(None),
            };
            let telemetry_reader = telemetry_shm_name
                .as_deref()
                .and_then(|spec| voxid::engine::TelemetryShmReader::open_from_spec(spec).ok());
            let poll_enabled = telemetry_reader.is_none();
            Ok(Some(AttachedDaemonInfo {
                config,
                config_revision,
                telemetry_reader,
                poll_enabled,
                client,
            }))
        }
        Ok(IpcResponse::Ok) if allow_legacy_mock => {
            // Backward compatibility for test mock servers that only answer Status/GetConfig.
            if let Ok(IpcResponse::Status(st)) = client.send(&IpcRequest::Status) {
                let config = match client.send(&IpcRequest::GetConfig) {
                    Ok(IpcResponse::Config(remote)) => remote.normalized(),
                    _ => fallback_config.clone(),
                };
                Ok(Some(AttachedDaemonInfo {
                    config,
                    config_revision: st.config_revision,
                    telemetry_reader: None,
                    poll_enabled: false,
                    client,
                }))
            } else {
                Ok(None)
            }
        }
        Ok(IpcResponse::Error { code, .. }) if allow_legacy_mock && code == "invalid_request" => {
            if let Ok(IpcResponse::Status(st)) = client.send(&IpcRequest::Status) {
                let config = match client.send(&IpcRequest::GetConfig) {
                    Ok(IpcResponse::Config(remote)) => remote.normalized(),
                    _ => fallback_config.clone(),
                };
                Ok(Some(AttachedDaemonInfo {
                    config,
                    config_revision: st.config_revision,
                    telemetry_reader: None,
                    poll_enabled: false,
                    client,
                }))
            } else {
                Ok(None)
            }
        }
        Err(EngineError::NotRunning) => Ok(None),
        Err(err) => Err(err),
        Ok(_) => Err(EngineError::Ipc(
            "unexpected IPC response to Hello handshake".to_string(),
        )),
    }
}

#[cfg(all(unix, not(target_family = "wasm")))]
fn spawn_default_detached_daemon(
    config_path: &Path,
    runtime_dir: &Path,
) -> Result<(), EngineError> {
    use std::os::unix::process::CommandExt;

    let candidates = voxid_cli_candidates();

    let mut last_err = None;
    for bin in candidates {
        let mut cmd = std::process::Command::new(&bin);
        apply_windows_no_window(&mut cmd);
        cmd.arg("--config")
            .arg(config_path)
            .arg("run")
            .arg("--foreground")
            .env("VOXID_RUNTIME_DIR", runtime_dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // SAFETY: `setsid` is async-signal-safe and detaches the child daemon.
        unsafe {
            cmd.pre_exec(|| {
                let _ = libc::setsid();
                Ok(())
            });
        }
        match cmd.spawn() {
            Ok(_) => return Ok(()),
            Err(err) => last_err = Some(err),
        }
    }
    Err(EngineError::Ipc(format!(
        "failed to auto-start voxid daemon: {}",
        last_err.map_or_else(|| "voxid binary not found".to_string(), |e| e.to_string())
    )))
}

impl GuiEngineBridge {
    /// Starts `voxid-gui` on native Unix: loads `config.toml`, attaches to an existing
    /// `engine.sock` if responsive (`AttachedClient`), or starts an in-process runtime
    /// with `engine.lock` + `engine.sock` (`EmbeddedInGui`).
    ///
    /// Refuses to fall back on `protocol_mismatch` (ADR 0162 `I2`/`I5`).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn startup(config_path: PathBuf, runtime_dir: PathBuf) -> Result<Self, EngineError> {
        Self::startup_inner(config_path, runtime_dir, false)
    }

    /// Starts `voxid-gui` on native Unix using `policy` (`AttachOrAutoStart`,
    /// `AttachOrAutoStartWithFallback`, or `EmbeddedOnly`) (ADR 0162).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn startup_with_policy(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        policy: DaemonAttachPolicy,
    ) -> Result<Self, EngineError> {
        Self::startup_with_policy_and_spawner(
            config_path,
            runtime_dir,
            policy,
            Duration::from_secs(5),
            spawn_default_detached_daemon,
        )
    }

    /// Starts `voxid-gui` with an explicit [`DaemonAttachPolicy`] and daemon
    /// auto-start callback (used by ADR 0162 integration tests).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn startup_with_policy_and_spawner(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        policy: DaemonAttachPolicy,
        autostart_timeout: Duration,
        spawn_daemon: impl FnOnce(&Path, &Path) -> Result<(), EngineError>,
    ) -> Result<Self, EngineError> {
        let loaded = vfs::load_config(&config_path)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let config = loaded.unwrap_or_default().normalized();
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        let socket_path = socket_file_path(&runtime_dir);
        match policy {
            DaemonAttachPolicy::EmbeddedOnly => {
                Self::startup_embedded_inner(config_path, runtime_dir, config, false)
            }
            DaemonAttachPolicy::AttachOrAutoStart
            | DaemonAttachPolicy::AttachOrAutoStartWithFallback => {
                match try_attach_daemon(&socket_path, false, &config)? {
                    Some(info) => Ok(Self::new_attached(config_path, socket_path, info)),
                    None => {
                        let spawn_res = spawn_daemon(&config_path, &runtime_dir);
                        let waited = spawn_res.and_then(|()| {
                            let deadline = Instant::now() + autostart_timeout;
                            loop {
                                match try_attach_daemon(&socket_path, false, &config) {
                                    Ok(Some(info)) => return Ok(info),
                                    Ok(None) if Instant::now() < deadline => {
                                        std::thread::sleep(Duration::from_millis(25));
                                    }
                                    Ok(None) => {
                                        return Err(EngineError::NotRunning);
                                    }
                                    Err(err) => return Err(err),
                                }
                            }
                        });
                        match waited {
                            Ok(info) => Ok(Self::new_attached(config_path, socket_path, info)),
                            Err(err @ EngineError::ProtocolMismatch { .. }) => Err(err),
                            Err(err @ EngineError::AlreadyRunning) => Err(err),
                            Err(err) => {
                                if policy == DaemonAttachPolicy::AttachOrAutoStartWithFallback {
                                    Self::startup_embedded_inner(
                                        config_path,
                                        runtime_dir,
                                        config,
                                        false,
                                    )
                                } else {
                                    Err(err)
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Starts `voxid-gui` on native Unix with explicit file-backed SHM isolation under
    /// `runtime_dir/voxid-shm-v1` for integration tests compiled without `cfg(test)` (ADR 0145).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn startup_for_test(
        config_path: PathBuf,
        runtime_dir: PathBuf,
    ) -> Result<Self, EngineError> {
        Self::startup_inner(config_path, runtime_dir, true)
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn new_attached(config_path: PathBuf, socket_path: PathBuf, info: AttachedDaemonInfo) -> Self {
        let profiles = vfs::list_profiles(&config_path).unwrap_or_default();
        let config_profiles = vfs::list_config_profiles(&config_path).unwrap_or_default();
        let (wf_tx, wf_rx) = WaveformRing::new(voxid::ui_state::WAVEFORM_RING_CAPACITY);
        let (config_watcher, config_watch_rx) = start_config_watcher(&config_path);
        let attached_telemetry_epoch = info
            .telemetry_reader
            .as_ref()
            .map_or(0, voxid::engine::TelemetryShmReader::last_epoch);
        let runtime_dir = socket_path.parent().unwrap_or_else(|| Path::new("."));
        let initial_pid = read_daemon_lock_pid(runtime_dir);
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
        } = BridgeCore::new(
            RuntimeMode::AttachedClient,
            crate::tray::DaemonLifecycleState::Running { pid: initial_pid },
            config_path,
            info.config,
            None,
        );
        let platform::PlatformProviders {
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
        } = platform::unix::default_providers();
        let mut bridge = Self {
            mode,
            daemon_lifecycle_state,
            daemon_restart_rx: None,
            daemon_restart_controller: Arc::new(std::sync::Mutex::new(CliDaemonRestartController)),
            config_path,
            config,
            pending_save,
            last_dirty_at: None,
            config_save_count,
            #[cfg(test)]
            structural_rebuilds: 0,
            #[cfg(all(test, unix, not(target_family = "wasm")))]
            attached_request_count: std::sync::atomic::AtomicUsize::new(0),
            last_written_toml,
            config_watcher,
            config_watch_rx,
            pending_config_reload_at: None,
            shut_down,
            socket_path,
            _lock: None,
            ipc_server: None,
            attached_ipc_client: Some(std::sync::Mutex::new(info.client)),
            local_bridge: None,
            obs_ws_client: None,
            obs_connection_state: ObsConnectionState::Disabled,
            obs_warnings,
            runtime,
            io_driver: None,
            virtual_shm_arena: None,
            #[cfg(target_os = "linux")]
            virtual_ring_arena: None,
            monitor_switch_rx: None,
            monitor_switch_pending_restart: false,
            io_stall_monitor: voxid::io::IoStallMonitor::new(0, 0, Instant::now()),
            pending_buffer_switch: None,
            attached_wf_tx: Some(wf_tx),
            attached_wf_rx: Some(wf_rx),
            telemetry_reader: info.telemetry_reader,
            attached_telemetry_epoch,
            attached_telemetry_seq: 0,
            attached_telemetry_poll_enabled: info.poll_enabled,
            last_telemetry_poll_at: None,
            config_revision: info.config_revision,
            catalog: Box::new(NativeAudioSourceCatalog::new()),
            last_catalog: None,
            platform: Platform::current(),
            hal_dir: PathBuf::from(HAL_PLUGIN_DIR),
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
            profiles,
            config_profiles,
            backend_warnings: Vec::new(),
            recent_io_warnings: std::collections::VecDeque::new(),
            last_attached_status: std::sync::Mutex::new(None),
            last_attached_io_diagnostics: None,
            io_diagnostics_unavailable_over_ipc: false,
            ipc_recording_dirty: false,
            structural_graph_swap_count: 0,
        };
        if let Ok(IpcResponse::Status(status)) = bridge.send_attached_request(&IpcRequest::Status)
            && let Ok(mut guard) = bridge.last_attached_status.lock()
        {
            *guard = Some(status);
        }
        let _ = bridge.refresh_io_diagnostics();
        bridge
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn startup_inner(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        explicit_isolated_shm: bool,
    ) -> Result<Self, EngineError> {
        let loaded = vfs::load_config(&config_path)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let config = loaded.unwrap_or_default().normalized();
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        let socket_path = socket_file_path(&runtime_dir);
        if let Some(info) = try_attach_daemon(&socket_path, true, &config)? {
            return Ok(Self::new_attached(config_path, socket_path, info));
        }

        Self::startup_embedded_inner(config_path, runtime_dir, config, explicit_isolated_shm)
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn startup_embedded_inner(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        config: VoxidConfig,
        explicit_isolated_shm: bool,
    ) -> Result<Self, EngineError> {
        let profiles = vfs::list_profiles(&config_path).unwrap_or_default();
        let config_profiles = vfs::list_config_profiles(&config_path).unwrap_or_default();
        let socket_path = socket_file_path(&runtime_dir);

        let lock = RuntimeLock::acquire(&runtime_dir)?;
        let ipc_server = IpcServer::bind(&socket_path)?;
        let mut runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::EmbeddedInGui)?;
        let mut backend_warnings = Vec::new();
        #[allow(unused_mut)]
        let mut virtual_shm_arena: Option<Arc<voxid::backend::ShmArena>> = None;
        #[cfg(target_os = "macos")]
        {
            let env_shm_file = std::env::var_os("VOXID_TEST_SHM_FILE");
            let shm_result = match resolve_shm_open_target(
                &runtime_dir,
                cfg!(test),
                explicit_isolated_shm,
                env_shm_file.as_deref(),
            ) {
                ShmOpenTarget::IsolatedFile(path) => {
                    voxid::backend::MacOsShmAudioBackend::open_file(path)
                }
                ShmOpenTarget::Default => voxid::backend::MacOsShmAudioBackend::open_default(),
            };
            match shm_result {
                Ok(backend) => {
                    virtual_shm_arena = Some(backend.shared_arena());
                    runtime.attach_virtual_backend(Box::new(backend));
                    backend_warnings.extend(runtime.take_backend_warnings());
                }
                Err(err) => {
                    backend_warnings
                        .push(format!("virtual audio SHM backend attach failed: {err}"));
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = explicit_isolated_shm;
        #[cfg(target_os = "linux")]
        let (virtual_ring_arena, virtual_device_ids) = {
            let (backend, warning) = voxid_pipewire::linux::PipeWireBackend::open_default();
            let arena = backend.virtual_ring_arena();
            if let Some(w) = warning {
                backend_warnings.push(w);
            }
            runtime.attach_virtual_backend(Box::new(backend));
            backend_warnings.extend(runtime.take_backend_warnings());
            (Some(arena), runtime.virtual_backend_device_ids().clone())
        };
        let mut io_driver = new_io_driver_with_shm(
            config.audio.buffer_frames as usize,
            virtual_shm_arena.as_ref(),
            #[cfg(target_os = "linux")]
            virtual_ring_arena.as_ref(),
            #[cfg(target_os = "linux")]
            &virtual_device_ids,
        );
        if let Some(graph) = runtime.take_graph()
            && let Some(unrecovered) = start_driver_with_fallback(
                &mut io_driver,
                graph,
                &config,
                "audio driver startup",
                &mut backend_warnings,
            )
        {
            runtime.restore_graph(unrecovered);
        }

        let local_bridge = if config.local_bridge.enabled {
            LocalBridgeServer::start_with_token(
                config.local_bridge.port,
                config.local_bridge.auth_token.as_deref(),
            )
            .ok()
        } else {
            None
        };

        let (obs_ws_client, obs_connection_state, initial_obs_warnings) =
            if config.obs_websocket.enabled {
                match ObsWebSocketClient::start(&config.obs_websocket) {
                    Ok(Some(client)) => {
                        let st = client.state();
                        (Some(client), st, Vec::new())
                    }
                    Ok(None) => (None, ObsConnectionState::Disabled, Vec::new()),
                    Err(err) => (
                        None,
                        ObsConnectionState::Disconnected,
                        vec![err.to_string()],
                    ),
                }
            } else {
                (None, ObsConnectionState::Disabled, Vec::new())
            };

        #[cfg(target_os = "macos")]
        voxid::io_macos::ensure_service_restarted_listener_registered();
        let initial_callbacks = voxid::io::AudioIoDriver::stats(&io_driver).callbacks_processed;
        let initial_generation = current_coreaudio_restart_generation();
        let (config_watcher, config_watch_rx) = start_config_watcher(&config_path);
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
        } = BridgeCore::new(
            RuntimeMode::EmbeddedInGui,
            crate::tray::DaemonLifecycleState::Embedded,
            config_path,
            config,
            Some(runtime),
        )
        .with_obs_warnings(initial_obs_warnings);
        let platform::PlatformProviders {
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
        } = platform::unix::default_providers();
        #[cfg_attr(any(target_os = "macos", target_os = "linux"), allow(unused_mut))]
        let mut bridge = Self {
            mode,
            daemon_lifecycle_state,
            daemon_restart_rx: None,
            daemon_restart_controller: Arc::new(std::sync::Mutex::new(CliDaemonRestartController)),
            config_path,
            config,
            pending_save,
            last_dirty_at: None,
            config_save_count,
            #[cfg(test)]
            structural_rebuilds: 0,
            #[cfg(all(test, unix, not(target_family = "wasm")))]
            attached_request_count: std::sync::atomic::AtomicUsize::new(0),
            last_written_toml,
            config_watcher,
            config_watch_rx,
            pending_config_reload_at: None,
            shut_down,
            socket_path,
            _lock: Some(lock),
            ipc_server: Some(ipc_server),
            attached_ipc_client: None,
            local_bridge,
            obs_ws_client,
            obs_connection_state,
            obs_warnings,
            runtime,
            io_driver: Some(io_driver),
            virtual_shm_arena,
            #[cfg(target_os = "linux")]
            virtual_ring_arena,
            monitor_switch_rx: None,
            monitor_switch_pending_restart: false,
            io_stall_monitor: voxid::io::IoStallMonitor::new(
                initial_generation,
                initial_callbacks,
                Instant::now(),
            ),
            pending_buffer_switch: None,
            attached_wf_tx: None,
            attached_wf_rx: None,
            telemetry_reader: None,
            attached_telemetry_epoch: 0,
            attached_telemetry_seq: 0,
            attached_telemetry_poll_enabled: false,
            last_telemetry_poll_at: None,
            config_revision: 0,
            catalog: Box::new(NativeAudioSourceCatalog::new()),
            last_catalog: None,
            platform: Platform::current(),
            hal_dir: PathBuf::from(HAL_PLUGIN_DIR),
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
            profiles,
            config_profiles,
            backend_warnings,
            recent_io_warnings: std::collections::VecDeque::new(),
            last_attached_status: std::sync::Mutex::new(None),
            last_attached_io_diagnostics: None,
            io_diagnostics_unavailable_over_ipc: false,
            ipc_recording_dirty: false,
            structural_graph_swap_count: 0,
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        bridge.attach_default_virtual_backend();
        Ok(bridge)
    }

    /// Starts `voxid-gui` on Windows in `EmbeddedInGui` mode, loading `config.toml`
    /// and attaching [`voxid::backend::WindowsVirtualAudioBackend`].
    #[cfg(target_os = "windows")]
    pub fn startup(config_path: PathBuf, _runtime_dir: PathBuf) -> Result<Self, EngineError> {
        let loaded = vfs::load_config(&config_path)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let config = loaded.unwrap_or_default().normalized();
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        let profiles = vfs::list_profiles(&config_path).unwrap_or_default();
        let config_profiles = vfs::list_config_profiles(&config_path).unwrap_or_default();
        let mut runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::EmbeddedInGui)?;
        let mut backend_warnings = Vec::new();
        let (backend, win_warn) = voxid::backend::WindowsVirtualAudioBackend::open_default();
        if let Some(w) = win_warn {
            backend_warnings.push(w);
        }
        let windows_shm_arena = backend.shared_arena();
        runtime.attach_virtual_backend(Box::new(backend));
        backend_warnings.extend(runtime.take_backend_warnings());
        let shared_arena = windows_shm_arena
            .as_ref()
            .map(|arena| voxid::backend::SharedShmArena::Windows(Arc::clone(arena)));
        let mut windows_io_driver = new_io_driver_with_shared_shm(
            config.audio.buffer_frames as usize,
            shared_arena.as_ref(),
        );
        if let Some(graph) = runtime.take_graph()
            && let Some(unrecovered) = start_driver_with_fallback(
                &mut windows_io_driver,
                graph,
                &config,
                "Windows audio driver startup",
                &mut backend_warnings,
            )
        {
            runtime.restore_graph(unrecovered);
        }
        let (config_watcher, config_watch_rx) = start_config_watcher(&config_path);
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
        } = BridgeCore::new(
            RuntimeMode::EmbeddedInGui,
            crate::tray::DaemonLifecycleState::Embedded,
            config_path,
            config,
            Some(runtime),
        );
        let platform::PlatformProviders {
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
        } = platform::windows::default_providers();
        let bridge = Self {
            mode,
            daemon_lifecycle_state,
            config_path,
            config,
            pending_save,
            last_dirty_at: None,
            config_save_count,
            #[cfg(test)]
            structural_rebuilds: 0,
            last_written_toml,
            config_watcher,
            config_watch_rx,
            pending_config_reload_at: None,
            shut_down,
            config_revision: 0,
            runtime,
            windows_io_driver: Some(windows_io_driver),
            windows_shm_arena,
            catalog: Box::new(NativeAudioSourceCatalog::new()),
            last_catalog: None,
            platform: Platform::current(),
            hal_dir: PathBuf::new(),
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
            profiles,
            config_profiles,
            backend_warnings,
            recent_io_warnings: std::collections::VecDeque::new(),
            obs_warnings,
            ipc_recording_dirty: false,
            structural_graph_swap_count: 0,
        };
        Ok(bridge)
    }

    /// Test-friendly alias for [`Self::startup`] on Windows.
    #[cfg(target_os = "windows")]
    pub fn startup_for_test(
        config_path: PathBuf,
        runtime_dir: PathBuf,
    ) -> Result<Self, EngineError> {
        Self::startup(config_path, runtime_dir)
    }

    /// Creates an in-process bridge for `wasm32` targets without filesystem or IPC.
    pub fn new_wasm(config: VoxidConfig) -> Result<Self, EngineError> {
        let config = config.normalized();
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::WasmInProcess)?;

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
        } = BridgeCore::new(
            RuntimeMode::WasmInProcess,
            crate::tray::DaemonLifecycleState::Embedded,
            PathBuf::from("config.toml"),
            config,
            Some(runtime),
        );
        let platform::PlatformProviders {
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            #[cfg(not(target_family = "wasm"))]
            windows_probe,
        } = platform::wasm::default_providers();
        Ok(Self {
            mode,
            daemon_lifecycle_state,
            #[cfg(all(unix, not(target_family = "wasm")))]
            daemon_restart_rx: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            daemon_restart_controller: Arc::new(std::sync::Mutex::new(CliDaemonRestartController)),
            config_path,
            config,
            pending_save,
            #[cfg(not(target_family = "wasm"))]
            last_dirty_at: None,
            config_save_count,
            #[cfg(test)]
            structural_rebuilds: 0,
            #[cfg(all(test, unix, not(target_family = "wasm")))]
            attached_request_count: std::sync::atomic::AtomicUsize::new(0),
            last_written_toml,
            #[cfg(not(target_family = "wasm"))]
            config_watcher: None,
            #[cfg(not(target_family = "wasm"))]
            config_watch_rx: None,
            #[cfg(not(target_family = "wasm"))]
            pending_config_reload_at: None,
            shut_down,
            #[cfg(all(unix, not(target_family = "wasm")))]
            socket_path: PathBuf::new(),
            #[cfg(all(unix, not(target_family = "wasm")))]
            _lock: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            ipc_server: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_ipc_client: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            local_bridge: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            obs_ws_client: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            obs_connection_state: ObsConnectionState::Disabled,
            obs_warnings,
            runtime,
            #[cfg(all(unix, not(target_family = "wasm")))]
            io_driver: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            virtual_shm_arena: None,
            #[cfg(target_os = "linux")]
            virtual_ring_arena: None,
            #[cfg(target_os = "windows")]
            windows_io_driver: None,
            #[cfg(target_os = "windows")]
            windows_shm_arena: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            monitor_switch_rx: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            monitor_switch_pending_restart: false,
            #[cfg(all(unix, not(target_family = "wasm")))]
            io_stall_monitor: voxid::io::IoStallMonitor::new(0, 0, Instant::now()),
            #[cfg(all(unix, not(target_family = "wasm")))]
            pending_buffer_switch: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_wf_tx: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_wf_rx: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            telemetry_reader: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_telemetry_epoch: 0,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_telemetry_seq: 0,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_telemetry_poll_enabled: false,
            #[cfg(all(unix, not(target_family = "wasm")))]
            last_telemetry_poll_at: None,
            config_revision: 0,
            catalog: Box::new(NativeAudioSourceCatalog::new()),
            last_catalog: None,
            platform: Platform::Other,
            hal_dir: PathBuf::from(HAL_PLUGIN_DIR),
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            #[cfg(not(target_family = "wasm"))]
            windows_probe,
            profiles: Vec::new(),
            config_profiles: Vec::new(),
            backend_warnings: Vec::new(),
            recent_io_warnings: std::collections::VecDeque::new(),
            #[cfg(all(unix, not(target_family = "wasm")))]
            last_attached_status: std::sync::Mutex::new(None),
            #[cfg(all(unix, not(target_family = "wasm")))]
            last_attached_io_diagnostics: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            io_diagnostics_unavailable_over_ipc: false,
            ipc_recording_dirty: false,
            structural_graph_swap_count: 0,
        })
    }

    /// Replaces the daemon log opener used by `TrayAction::OpenLogs` in tests (ADR 0182).
    pub fn set_daemon_log_opener_for_test(&mut self, opener: Box<dyn DaemonLogOpener>) {
        self.log_opener = opener;
    }

    /// Resolves daemon log paths using `self.config.logging` and delegates to `self.log_opener` (ADR 0182).
    pub fn open_daemon_logs(&mut self) -> Result<(), String> {
        let paths = voxid::diagnostics::default_daemon_log_paths(Some(&self.config.logging))
            .ok_or_else(|| {
                "could not resolve daemon log directory (VOXID_LOG_DIR / HOME / XDG_STATE_HOME / LOCALAPPDATA unset)".to_string()
            })?;
        self.log_opener.open_logs(&paths)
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
    #[cfg(all(unix, not(target_family = "wasm")))]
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

    /// Returns `(epoch, last_seq)` of the attached telemetry cursor (ADR 0174).
    #[cfg(all(unix, not(target_family = "wasm")))]
    #[must_use]
    pub fn attached_telemetry_cursor(&self) -> (u64, u64) {
        if let Some(reader) = &self.telemetry_reader {
            (reader.last_epoch(), reader.last_seq())
        } else {
            (self.attached_telemetry_epoch, self.attached_telemetry_seq)
        }
    }

    /// Returns `(recording_active, recording_elapsed_ms)` using a live `IpcRequest::Status`
    /// probe in `AttachedClient` mode (falling back to `cached` if unreachable), or the
    /// in-process runtime status otherwise (ADR 0174, ADR 0175).
    #[must_use]
    pub fn is_recording_active_for_quit(&self, cached: &AudioEngineStatus) -> (bool, u64) {
        if let Some(rt) = &self.runtime {
            let st = rt.status();
            return (st.recording_active, st.recording_elapsed_ms);
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient
            && self.daemon_lifecycle_state.is_connected()
            && let Ok(IpcResponse::Status(st)) = self.send_attached_request(&IpcRequest::Status)
        {
            return (st.recording_active, st.recording_elapsed_ms);
        }
        (cached.recording_active, cached.recording_elapsed_ms)
    }

    /// Probes the resident daemon once with `IpcRequest::Status` without draining
    /// waveform buckets or applying internal throttling (ADR 0185).
    ///
    /// Returns the refreshed [`AudioEngineStatus`] on success while preserving any
    /// known daemon PID, or `None` after forwarding IPC errors through
    /// `observe_ipc_error`. Throttling (1000 ms) is enforced by `VoxidApp::poll_tray_backend`.
    pub fn refresh_tray_status_lightweight(&mut self) -> Option<AudioEngineStatus> {
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if self.mode != RuntimeMode::AttachedClient
                || self.shut_down
                || matches!(
                    self.daemon_lifecycle_state,
                    crate::tray::DaemonLifecycleState::Restarting
                )
            {
                return None;
            }
            match self.send_attached_request(&IpcRequest::Status) {
                Ok(IpcResponse::Status(status)) => {
                    let existing_pid = match self.daemon_lifecycle_state {
                        crate::tray::DaemonLifecycleState::Running { pid } => pid,
                        _ => None,
                    };
                    self.daemon_lifecycle_state =
                        crate::tray::DaemonLifecycleState::Running { pid: existing_pid };
                    if let Ok(mut guard) = self.last_attached_status.lock() {
                        *guard = Some(status.clone());
                    }
                    let _ = self.refresh_io_diagnostics();
                    Some(status)
                }
                Err(err) => {
                    self.observe_ipc_error(&err);
                    None
                }
                Ok(_) => None,
            }
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn observe_ipc_error(&mut self, err: &EngineError) {
        if self.mode != RuntimeMode::AttachedClient
            || matches!(
                self.daemon_lifecycle_state,
                crate::tray::DaemonLifecycleState::Restarting
            )
        {
            return;
        }
        match err {
            EngineError::NotRunning => {
                self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Disconnected;
            }
            EngineError::ProtocolMismatch { message, .. } => {
                self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Error {
                    message: message.clone(),
                };
            }
            _ => {}
        }
    }

    /// Begins a non-blocking daemon restart in `AttachedClient` mode (ADR 0174).
    ///
    /// Flushes any pending `config.toml` save, closes the old `PersistentIpcClient`,
    /// resets telemetry reader state, transitions to `Restarting`, and runs the
    /// [`DaemonRestartController`] plus `Hello` / `GetConfig` / `Status` reconnect
    /// probe on a background thread.
    ///
    /// Returns `Ok(true)` if a restart was started, or `Ok(false)` if not in
    /// `AttachedClient` mode or if a restart is already in progress.
    pub fn begin_daemon_restart(&mut self) -> Result<bool, EngineError> {
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            Ok(false)
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if self.mode != RuntimeMode::AttachedClient
                || matches!(
                    self.daemon_lifecycle_state,
                    crate::tray::DaemonLifecycleState::Restarting
                )
            {
                return Ok(false);
            }
            self.flush_pending_save()?;
            if let Some(ref client) = self.attached_ipc_client
                && let Ok(mut guard) = client.lock()
            {
                guard.close();
            }
            self.telemetry_reader = None;
            self.attached_telemetry_epoch = 0;
            self.attached_telemetry_seq = 0;
            self.attached_telemetry_poll_enabled = false;
            self.last_telemetry_poll_at = None;
            self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Restarting;

            let controller = Arc::clone(&self.daemon_restart_controller);
            let config_path = self.config_path.clone();
            let socket_path = self.socket_path.clone();
            let runtime_dir = socket_path
                .parent()
                .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
            let (tx, rx) = std::sync::mpsc::channel();
            self.daemon_restart_rx = Some(rx);

            std::thread::Builder::new()
                .name("voxid-daemon-restart".to_string())
                .spawn(move || {
                    let completion = run_daemon_restart_worker(
                        &*controller,
                        &config_path,
                        &runtime_dir,
                        &socket_path,
                    );
                    let _ = tx.send(completion);
                })
                .map_err(|err| {
                    self.daemon_restart_rx = None;
                    self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Error {
                        message: format!("failed to spawn restart worker: {err}"),
                    };
                    EngineError::Ipc(err.to_string())
                })?;
            Ok(true)
        }
    }

    /// Polls for completion of an in-flight daemon restart without blocking (ADR 0174).
    ///
    /// On success, replaces `attached_ipc_client`, re-opens `TelemetryShmReader`
    /// (resetting `last_seq` to `0` and tracking the new `epoch`), or enables
    /// `PollTelemetry` fallback if SHM cannot be opened, syncs `config` /
    /// `config_revision`, and transitions to `DaemonLifecycleState::Running`.
    /// On `protocol_mismatch` or failure, transitions to `DaemonLifecycleState::Error`
    /// without falling back to `RuntimeMode::EmbeddedInGui`.
    pub fn poll_daemon_restart(
        &mut self,
    ) -> Option<(DaemonRestartOutcome, Option<AudioEngineStatus>)> {
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            let rx = self.daemon_restart_rx.as_ref()?;
            let completion = match rx.try_recv() {
                Ok(c) => c,
                Err(std::sync::mpsc::TryRecvError::Empty) => return None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.daemon_restart_rx = None;
                    let message = "daemon restart worker exited unexpectedly".to_string();
                    self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Error {
                        message: message.clone(),
                    };
                    return Some((DaemonRestartOutcome::Failed { message }, None));
                }
            };
            self.daemon_restart_rx = None;
            match &completion.outcome {
                DaemonRestartOutcome::Restarted(info) => {
                    if let Some(client) = completion.client {
                        self.attached_ipc_client = Some(std::sync::Mutex::new(client));
                    }
                    let reader = info.telemetry_shm_name.as_deref().and_then(|spec| {
                        voxid::engine::TelemetryShmReader::open_from_spec(spec).ok()
                    });
                    if let Some(r) = reader {
                        self.attached_telemetry_epoch = r.last_epoch();
                        self.attached_telemetry_seq = 0;
                        self.attached_telemetry_poll_enabled = false;
                        self.telemetry_reader = Some(r);
                    } else {
                        self.telemetry_reader = None;
                        self.attached_telemetry_epoch = 0;
                        self.attached_telemetry_seq = 0;
                        self.attached_telemetry_poll_enabled = true;
                    }
                    self.last_telemetry_poll_at = None;
                    if let Some(cfg) = completion.config {
                        self.config = cfg;
                    }
                    self.config_revision = completion
                        .status
                        .as_ref()
                        .map_or(info.config_revision, |st| st.config_revision);
                    self.daemon_lifecycle_state =
                        crate::tray::DaemonLifecycleState::Running { pid: info.pid };
                    if let Ok(mut guard) = self.last_attached_status.lock() {
                        *guard = completion.status.clone();
                    }
                    let _ = self.refresh_io_diagnostics();
                }
                DaemonRestartOutcome::ProtocolMismatch { message, .. }
                | DaemonRestartOutcome::Failed { message } => {
                    self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Error {
                        message: message.clone(),
                    };
                }
            }
            Some((completion.outcome, completion.status))
        }
    }

    #[must_use]
    pub const fn config(&self) -> &VoxidConfig {
        &self.config
    }

    /// Returns whether there are unsaved configuration edits pending debounced flush.
    #[must_use]
    pub const fn pending_save(&self) -> bool {
        self.pending_save
    }

    /// Returns the number of times `config.toml` has been persisted by this bridge.
    #[must_use]
    pub const fn config_save_count(&self) -> u64 {
        self.config_save_count
    }

    /// Backdates `last_dirty_at` for tests so 5s debounce expiry can be verified without sleeping.
    #[cfg(not(target_family = "wasm"))]
    pub fn backdate_dirty_for_test(&mut self, elapsed: Duration) {
        if self.pending_save {
            self.last_dirty_at = Instant::now().checked_sub(elapsed);
        }
    }

    #[must_use]
    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// Returns the in-process runtime's current config snapshot, if running in-process.
    #[must_use]
    pub fn runtime_config(&self) -> Option<&VoxidConfig> {
        self.runtime.as_ref().map(AudioEngineRuntime::config)
    }

    /// Replaces the preflight and driver-action providers (primarily for automated tests).
    pub fn set_preflight_environment(
        &mut self,
        platform: Platform,
        hal_dir: PathBuf,
        mic_provider: Box<dyn MicrophonePermissionProvider>,
        sys_audio_provider: Box<dyn SystemAudioPermissionProvider>,
        driver_installer: Box<dyn GuiDriverInstaller>,
        settings_opener: Box<dyn SystemSettingsOpener>,
    ) {
        self.platform = platform;
        self.hal_dir = hal_dir;
        self.mic_provider = mic_provider;
        self.sys_audio_provider = sys_audio_provider;
        self.driver_installer = driver_installer;
        self.settings_opener = settings_opener;
    }

    /// Injects or clears the Windows driver installation probe (ADR 0191).
    #[cfg(not(target_family = "wasm"))]
    pub fn set_windows_driver_probe(&mut self, probe: Option<Box<dyn WindowsDriverProbe>>) {
        self.windows_probe = probe;
    }

    /// Returns the configured target [`Platform`] for this bridge (ADR 0189).
    #[must_use]
    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// Returns the full read-only [`DriverStatus`] snapshot for this bridge (ADR 0189, ADR 0191).
    #[must_use]
    pub fn driver_status(&self) -> DriverStatus {
        #[cfg(not(target_family = "wasm"))]
        {
            let pipewire = if self.platform == Platform::Linux {
                voxid::driver::inspect::inspect_pipewire_status()
            } else {
                None
            };
            collect_status_with_windows_bridge(
                self.platform,
                &self.hal_dir,
                self.mic_provider.as_ref(),
                self.sys_audio_provider.as_ref(),
                pipewire,
                self.windows_probe.as_deref(),
            )
        }
        #[cfg(target_family = "wasm")]
        {
            DriverStatus {
                platform: self.platform,
                install: DriverInstallState::NotApplicable,
                engine_version: voxid::VERSION.to_string(),
                engine_protocol_version: SHM_PROTOCOL_VERSION,
                compatibility: Compatibility::NotApplicable,
                microphone: MicrophonePermission::NotApplicable,
                system_audio: SystemAudioPermission::NotApplicable,
                pipewire: None,
            }
        }
    }

    /// Evaluates current driver installation and OS TCC permission state without prompting.
    #[must_use]
    pub fn refresh_preflight(&self) -> PreflightReport {
        #[cfg(not(target_family = "wasm"))]
        {
            let status = self.driver_status();
            evaluate_preflight(&status, &self.config)
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = evaluate_preflight;
            PreflightReport {
                compatibility: Compatibility::NotApplicable,
                microphone: MicrophonePermission::NotApplicable,
                system_audio: SystemAudioPermission::NotApplicable,
                warnings: Vec::new(),
                virtual_routing_ready: true,
            }
        }
    }

    /// Returns the bound loopback address of `LocalBridgeServer` when active.
    #[must_use]
    pub fn local_bridge_addr(&self) -> Option<std::net::SocketAddr> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.local_bridge.as_ref().map(|b| b.local_addr())
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
    }

    /// Triggers privileged `Voxid.driver` installation or update via the configured installer.
    pub fn install_or_update_driver(&mut self) -> GuiDriverInstallOutcome {
        self.driver_installer.install_driver()
    }

    /// Spawns privileged `Voxid.driver` installation or update in a background thread when supported.
    #[cfg(not(target_family = "wasm"))]
    pub fn spawn_install_or_update_driver(
        &mut self,
    ) -> Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>> {
        self.driver_installer.spawn_install()
    }

    /// Triggers privileged driver uninstallation via the configured installer (ADR 0189).
    pub fn uninstall_driver(&mut self) -> GuiDriverUninstallOutcome {
        self.driver_installer.uninstall_driver()
    }

    /// Spawns privileged driver uninstallation in a background thread when supported (ADR 0189).
    #[cfg(not(target_family = "wasm"))]
    pub fn spawn_uninstall_driver(
        &mut self,
    ) -> Option<std::sync::mpsc::Receiver<GuiDriverUninstallOutcome>> {
        self.driver_installer.spawn_uninstall()
    }

    /// Requests macOS microphone permission when `NotDetermined`.
    pub fn request_microphone_access(&mut self) -> MicrophonePermission {
        self.mic_provider.request_access()
    }

    /// Requests macOS system audio recording permission.
    pub fn request_system_audio_access(&mut self) -> SystemAudioPermission {
        self.sys_audio_provider.request_access()
    }

    /// Opens macOS System Settings to Privacy & Security -> Microphone.
    pub fn open_microphone_settings(&mut self) -> Result<(), String> {
        self.settings_opener
            .open_pane(SystemSettingsPane::Microphone)
    }

    /// Opens macOS System Settings to Privacy & Security -> Screen & System Audio Recording.
    pub fn open_system_audio_settings(&mut self) -> Result<(), String> {
        self.settings_opener
            .open_pane(SystemSettingsPane::ScreenAndSystemAudio)
    }

    #[must_use]
    pub fn status(&self) -> AudioEngineStatus {
        if let Some(rt) = &self.runtime {
            #[cfg_attr(not(all(unix, not(target_family = "wasm"))), allow(unused_mut))]
            let mut status = rt.status();
            #[cfg(all(unix, not(target_family = "wasm")))]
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
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient
            && let Ok(IpcResponse::Status(status)) = self.send_attached_request(&IpcRequest::Status)
        {
            if let Ok(mut guard) = self.last_attached_status.lock() {
                *guard = Some(status.clone());
            }
            return status;
        }
        let sr = self.config.audio.sample_rate.max(1);
        let frames = self.config.audio.buffer_frames;
        #[cfg(all(unix, not(target_family = "wasm")))]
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
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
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
            config_revision: self.config_revision,
        }
    }

    /// Returns the configured block size of the active `PlatformAudioIoDriver`, if any.
    #[cfg(all(unix, not(target_family = "wasm")))]
    #[must_use]
    pub fn io_block_frames(&self) -> Option<usize> {
        self.io_driver.as_ref().map(|d| d.block_frames())
    }

    /// Safely updates `audio.buffer_frames` outside the real-time audio thread by stopping
    /// the active I/O driver, resizing the recovered `AudioGraph`, persisting the config,
    /// and restarting the driver with the new hardware buffer size (ADR 0023).
    pub fn set_buffer_frames(
        &mut self,
        buffer_frames: u32,
    ) -> Result<AudioEngineStatus, EngineError> {
        let mut next = self.config.clone();
        next.audio.buffer_frames = buffer_frames;
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        if self.config.audio.buffer_frames == buffer_frames {
            return Ok(self.status());
        }

        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            let norm = next.normalized();
            self.send_full_config_commit(norm)?;
            let _ = self.save_config_now();
            let _ = self.refresh_io_diagnostics();
            return Ok(self.status());
        }

        #[cfg(all(unix, not(target_family = "wasm")))]
        let recovered_graph = if self.mode == RuntimeMode::EmbeddedInGui
            && let Some(mut driver) = self.io_driver.take()
        {
            use voxid::io::AudioIoDriver;
            driver.stop()?
        } else {
            None
        };

        self.config.audio.buffer_frames = buffer_frames;
        if let Some(rt) = &mut self.runtime {
            rt.update_buffer_frames(buffer_frames)?;
        }

        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::EmbeddedInGui {
            let mut graph_opt =
                recovered_graph.or_else(|| self.runtime.as_mut().and_then(|rt| rt.take_graph()));
            if let Some(ref mut graph) = graph_opt {
                graph.set_max_block_frames(buffer_frames as usize);
            }
            #[cfg(target_os = "linux")]
            let virtual_device_ids = self.current_virtual_device_ids();
            let mut new_driver = new_io_driver_with_shm(
                buffer_frames as usize,
                self.virtual_shm_arena.as_ref(),
                #[cfg(target_os = "linux")]
                self.virtual_ring_arena.as_ref(),
                #[cfg(target_os = "linux")]
                &virtual_device_ids,
            );
            if let Some(graph) = graph_opt
                && let Some(unrecovered) = start_driver_with_fallback(
                    &mut new_driver,
                    graph,
                    &self.config,
                    "audio driver buffer update",
                    &mut self.backend_warnings,
                )
                && let Some(rt) = &mut self.runtime
            {
                rt.restore_graph(unrecovered);
            }
            self.io_driver = Some(new_driver);
        }

        let _ = self.save_config_now();
        Ok(self.status())
    }

    /// Returns `true` while an asynchronous buffer size switch is in progress (ADR 0087).
    #[must_use]
    pub fn has_pending_buffer_switch(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.pending_buffer_switch.is_some()
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }

    /// Starts an asynchronous `PlatformAudioIoDriver` stop/restart on a background worker thread
    /// and returns `Ok(true)` in `EmbeddedInGui` on native Unix, or completes synchronously and
    /// returns `Ok(false)` for `AttachedClient` or `wasm32` (ADR 0087).
    pub fn begin_buffer_frames_switch(&mut self, buffer_frames: u32) -> Result<bool, EngineError> {
        let mut next_config = self.config.clone();
        next_config.audio.buffer_frames = buffer_frames;
        next_config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        if self.has_pending_buffer_switch() {
            return Err(EngineError::AlreadyRunning);
        }
        if self.config.audio.buffer_frames == buffer_frames {
            return Ok(false);
        }

        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::EmbeddedInGui {
            let old_driver = self.io_driver.take();
            let rt_graph = self.runtime.as_mut().and_then(|rt| rt.take_graph());
            let prev_config = self.config.clone();
            let prev_frames = prev_config.audio.buffer_frames;
            let virtual_shm_arena = self.virtual_shm_arena.clone();
            #[cfg(target_os = "linux")]
            let virtual_ring_arena = self.virtual_ring_arena.clone();
            #[cfg(target_os = "linux")]
            let virtual_device_ids = self.current_virtual_device_ids();
            let (tx, rx) = std::sync::mpsc::channel::<BufferSwitchOutcome>();

            let handle = std::thread::Builder::new()
                .name("voxid-buf-switch".to_string())
                .spawn(move || {
                    let stopped_graph = match old_driver {
                        Some(mut driver) => match voxid::io::AudioIoDriver::stop(&mut driver) {
                            Ok(g) => g,
                            Err(err) => {
                                let _ = tx.send(BufferSwitchOutcome::RolledBack {
                                    restored_frames: prev_frames,
                                    driver: None,
                                    error: err.to_string(),
                                });
                                return;
                            }
                        },
                        None => None,
                    };

                    let Some(mut graph) = stopped_graph.or(rt_graph) else {
                        let new_driver = new_io_driver_with_shm(
                            buffer_frames as usize,
                            virtual_shm_arena.as_ref(),
                            #[cfg(target_os = "linux")]
                            virtual_ring_arena.as_ref(),
                            #[cfg(target_os = "linux")]
                            &virtual_device_ids,
                        );
                        let _ = tx.send(BufferSwitchOutcome::Switched {
                            buffer_frames,
                            driver: new_driver,
                        });
                        return;
                    };

                    graph.set_max_block_frames(buffer_frames as usize);
                    let mut new_driver = new_io_driver_with_shm(
                        buffer_frames as usize,
                        virtual_shm_arena.as_ref(),
                        #[cfg(target_os = "linux")]
                        virtual_ring_arena.as_ref(),
                        #[cfg(target_os = "linux")]
                        &virtual_device_ids,
                    );
                    match new_driver.start_with_config_recoverable(graph, &next_config) {
                        Ok(()) => {
                            let _ = tx.send(BufferSwitchOutcome::Switched {
                                buffer_frames,
                                driver: new_driver,
                            });
                        }
                        Err((mut recovered_graph, err)) => {
                            recovered_graph.set_max_block_frames(prev_frames as usize);
                            let mut prev_driver = new_io_driver_with_shm(
                                prev_frames as usize,
                                virtual_shm_arena.as_ref(),
                                #[cfg(target_os = "linux")]
                                virtual_ring_arena.as_ref(),
                                #[cfg(target_os = "linux")]
                                &virtual_device_ids,
                            );
                            let recovered_driver = match prev_driver
                                .start_with_config_recoverable(recovered_graph, &prev_config)
                            {
                                Ok(()) => Some(prev_driver),
                                Err((fallback_graph, _)) => {
                                    let mut fb_driver = new_io_driver_with_shm(
                                        prev_frames as usize,
                                        virtual_shm_arena.as_ref(),
                                        #[cfg(target_os = "linux")]
                                        virtual_ring_arena.as_ref(),
                                        #[cfg(target_os = "linux")]
                                        &virtual_device_ids,
                                    );
                                    if fb_driver
                                        .start_timer_fallback(fallback_graph, &prev_config)
                                        .is_ok()
                                    {
                                        Some(fb_driver)
                                    } else {
                                        None
                                    }
                                }
                            };
                            let _ = tx.send(BufferSwitchOutcome::RolledBack {
                                restored_frames: prev_frames,
                                driver: recovered_driver,
                                error: err.to_string(),
                            });
                        }
                    }
                })
                .map_err(|e| EngineError::Ipc(format!("spawn buffer switch worker: {e}")))?;

            self.pending_buffer_switch = Some(PendingBufferSwitch {
                target_frames: buffer_frames,
                rx,
                join_handle: Some(handle),
            });
            return Ok(true);
        }

        self.set_buffer_frames(buffer_frames)?;
        Ok(false)
    }

    /// Non-blockingly polls an in-flight asynchronous buffer size switch, updating bridge
    /// state and persisting `config.toml` immediately on success (ADR 0087, ADR 0072).
    pub fn poll_buffer_frames_switch(&mut self) -> Option<BufferSwitchPoll> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            let poll_res = {
                let pending = self.pending_buffer_switch.as_ref()?;
                pending.rx.try_recv()
            };
            match poll_res {
                Err(std::sync::mpsc::TryRecvError::Empty) => Some(BufferSwitchPoll::Pending),
                Ok(outcome) => {
                    if let Some(mut pending) = self.pending_buffer_switch.take()
                        && let Some(handle) = pending.join_handle.take()
                    {
                        let _ = handle.join();
                    }
                    match outcome {
                        BufferSwitchOutcome::Switched {
                            buffer_frames,
                            mut driver,
                        } => {
                            self.backend_warnings.extend(driver.take_warnings());
                            let callbacks =
                                voxid::io::AudioIoDriver::stats(&driver).callbacks_processed;
                            self.io_stall_monitor.reset(
                                current_coreaudio_restart_generation(),
                                callbacks,
                                Instant::now(),
                            );
                            self.io_driver = Some(driver);
                            self.config.audio.buffer_frames = buffer_frames;
                            if let Some(rt) = &mut self.runtime {
                                let _ = rt.update_buffer_frames(buffer_frames);
                            }
                            let _ = self.save_config_now();
                            Some(BufferSwitchPoll::Completed(self.status()))
                        }
                        BufferSwitchOutcome::RolledBack {
                            restored_frames,
                            driver,
                            error,
                        } => {
                            if let Some(mut d) = driver {
                                self.backend_warnings.extend(d.take_warnings());
                                let callbacks =
                                    voxid::io::AudioIoDriver::stats(&d).callbacks_processed;
                                self.io_stall_monitor.reset(
                                    current_coreaudio_restart_generation(),
                                    callbacks,
                                    Instant::now(),
                                );
                                self.io_driver = Some(d);
                            }
                            self.config.audio.buffer_frames = restored_frames;
                            if let Some(rt) = &mut self.runtime {
                                let _ = rt.update_buffer_frames(restored_frames);
                            }
                            Some(BufferSwitchPoll::FailedRecovered {
                                status: self.status(),
                                error,
                            })
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if let Some(mut pending) = self.pending_buffer_switch.take()
                        && let Some(handle) = pending.join_handle.take()
                    {
                        let _ = handle.join();
                    }
                    Some(BufferSwitchPoll::Disconnected(
                        "Buffer size switch worker disconnected unexpectedly.".to_string(),
                    ))
                }
            }
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
    }

    /// Injects a test receiver for an in-flight asynchronous buffer size switch (ADR 0087).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn inject_buffer_switch_rx_for_test(
        &mut self,
        target_frames: u32,
        rx: std::sync::mpsc::Receiver<BufferSwitchOutcome>,
    ) {
        self.pending_buffer_switch = Some(PendingBufferSwitch {
            target_frames,
            rx,
            join_handle: None,
        });
    }

    /// Polls the embedded IPC server and local HTTP/WebSocket bridge when running in `EmbeddedInGui` mode.
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn poll_ipc(&mut self) {
        self.poll_monitor_device_switch();
        self.poll_io_stall_recovery();
        if let Some(server) = self.ipc_server.take() {
            let _ = server.poll(|req| self.handle_embedded_ipc(req));
            self.ipc_server = Some(server);
        }
        if let Some(bridge) = self.local_bridge.take() {
            let _ = bridge.poll(|req| self.handle_embedded_ipc(req));
            self.local_bridge = Some(bridge);
        }
        self.poll_obs_events();
    }

    /// Returns a human-readable OBS WebSocket connection lifecycle label.
    #[must_use]
    pub fn obs_connection_state_label(&self) -> &'static str {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.obs_connection_state.label()
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            if self.config.obs_websocket.enabled {
                "Disconnected"
            } else {
                "Disabled"
            }
        }
    }

    /// Returns recent redacted OBS WebSocket warnings.
    #[must_use]
    pub fn obs_warnings(&self) -> &[String] {
        &self.obs_warnings
    }

    /// Updates `[obs_websocket]` settings, validates invariants, and restarts the worker thread.
    pub fn update_obs_websocket_config(
        &mut self,
        obs_cfg: voxid::config::ObsWebSocketConfig,
    ) -> Result<(), EngineError> {
        voxid::config::validate_obs_websocket_config(&obs_cfg)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let mut next = self.config.clone();
        next.obs_websocket = obs_cfg.clone();
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config = next.normalized();
        if let Some(rt) = self.runtime.as_mut() {
            rt.sync_config(self.config.clone());
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.obs_ws_client = None;
            if obs_cfg.enabled {
                match ObsWebSocketClient::start(&obs_cfg) {
                    Ok(Some(client)) => {
                        self.obs_connection_state = client.state();
                        self.obs_ws_client = Some(client);
                    }
                    Ok(None) => {
                        self.obs_connection_state = ObsConnectionState::Disabled;
                    }
                    Err(err) => {
                        self.obs_connection_state = ObsConnectionState::Disconnected;
                        self.push_obs_warning(err.to_string());
                        self.mark_dirty();
                        return Err(err);
                    }
                }
            } else {
                self.obs_connection_state = ObsConnectionState::Disabled;
            }
        }
        self.mark_dirty();
        Ok(())
    }

    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    fn push_obs_warning(&mut self, msg: String) {
        if self.obs_warnings.len() >= 16 {
            self.obs_warnings.remove(0);
        }
        self.obs_warnings.push(msg);
    }

    /// Non-blockingly drains pending OBS WebSocket events and applies scene bindings
    /// through `EngineReconciler::diff_with_crossfade` / `commit_config_on_runtime_with_crossfade`.
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn poll_obs_events(&mut self) {
        let mut events = Vec::new();
        if let Some(client) = self.obs_ws_client.as_ref() {
            client.poll(|ev| events.push(ev));
        }
        for ev in events {
            self.handle_obs_event(ev);
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn handle_obs_event(&mut self, event: ObsInboundEvent) {
        match event {
            ObsInboundEvent::StateChanged(st) => {
                self.obs_connection_state = st;
            }
            ObsInboundEvent::Warning { message } => {
                self.push_obs_warning(message);
            }
            ObsInboundEvent::Disconnected { reason } => {
                if self.obs_connection_state == ObsConnectionState::Connected {
                    self.obs_connection_state = ObsConnectionState::Disconnected;
                }
                if let Err(err) = self.apply_obs_disconnect() {
                    self.push_obs_warning(format!(
                        "OBS disconnect policy skipped ({reason}): {err}"
                    ));
                }
            }
            ObsInboundEvent::ProgramSceneChanged { scene_name } => {
                if let Err(err) = self.apply_obs_scene(&scene_name) {
                    self.push_obs_warning(format!("OBS scene `{scene_name}` switch failed: {err}"));
                }
            }
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn apply_obs_scene(&mut self, scene_name: &str) -> Result<(), EngineError> {
        let Some(binding) = find_obs_scene_binding(&self.config.obs_websocket, scene_name).cloned()
        else {
            return Ok(());
        };
        let config_profile = if let Some(ref cp_id) = binding.config_profile_id {
            Some(
                vfs::load_config_profile(&self.config_path, cp_id)
                    .map_err(|e| EngineError::InvalidConfig(e.to_string()))?,
            )
        } else {
            None
        };
        let snapshot = if let Some(ref snap_id) = binding.snapshot_id {
            Some(
                vfs::load_snapshot(&self.config_path, snap_id)
                    .map_err(|e| EngineError::InvalidConfig(e.to_string()))?,
            )
        } else {
            None
        };
        let profile = if let Some(ref prof_id) = binding.profile_id {
            Some(
                vfs::load_profile(&self.config_path, prof_id)
                    .map_err(|e| EngineError::InvalidConfig(e.to_string()))?,
            )
        } else {
            None
        };
        let Some(desired) = apply_obs_scene_binding_with_config_profile(
            &self.config,
            scene_name,
            config_profile.as_ref(),
            snapshot.as_ref(),
            profile.as_ref(),
        )?
        else {
            return Ok(());
        };
        let crossfade_ms = self.config.obs_websocket.crossfade_ms;
        if let Some(rt) = self.runtime.as_mut() {
            let plan = commit_config_on_runtime_with_crossfade(
                rt,
                desired.clone(),
                self.io_driver.as_mut(),
                Some(crossfade_ms),
            )?;
            if matches!(plan, voxid::engine::ReconcilePlan::Structural { .. }) {
                self.structural_graph_swap_count = self.structural_graph_swap_count.wrapping_add(1);
            }
            self.config = rt.config().clone();
            self.mark_dirty();
        } else {
            self.config = desired.normalized();
            self.mark_dirty();
        }
        Ok(())
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn apply_obs_disconnect(&mut self) -> Result<(), EngineError> {
        if self.config.obs_websocket.on_disconnect
            == voxid::config::ObsDisconnectPolicy::KeepCurrent
        {
            return Ok(());
        }
        let fallback_snap = if let Some(ref snap_id) = self.config.obs_websocket.fallback_snapshot {
            Some(
                vfs::load_snapshot(&self.config_path, snap_id)
                    .map_err(|e| EngineError::InvalidConfig(e.to_string()))?,
            )
        } else {
            None
        };
        let Some(desired) = apply_obs_disconnect_policy(&self.config, fallback_snap.as_ref())?
        else {
            return Ok(());
        };
        let crossfade_ms = self.config.obs_websocket.crossfade_ms;
        if let Some(rt) = self.runtime.as_mut() {
            let plan = commit_config_on_runtime_with_crossfade(
                rt,
                desired.clone(),
                self.io_driver.as_mut(),
                Some(crossfade_ms),
            )?;
            if matches!(plan, voxid::engine::ReconcilePlan::Structural { .. }) {
                self.structural_graph_swap_count = self.structural_graph_swap_count.wrapping_add(1);
            }
            self.config = rt.config().clone();
            self.mark_dirty();
        } else {
            self.config = desired.normalized();
            self.mark_dirty();
        }
        Ok(())
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn ipc_engine_result(res: Result<(), EngineError>) -> IpcResponse {
        match res {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error {
                code: "engine_error".to_string(),
                message: e.to_string(),
            },
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn ipc_not_found(code: &str, kind: &str, id: &str) -> IpcResponse {
        IpcResponse::Error {
            code: code.to_string(),
            message: format!("unknown {kind} `{id}`"),
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn handle_embedded_ipc(&mut self, req: IpcRequest) -> IpcResponse {
        if let Some(rt) = self.runtime.as_mut()
            && let Some(resp) = rt.handle_bgm_se_ipc_request(&req)
        {
            self.config.bgm_deck = rt.config().bgm_deck.clone();
            self.mark_dirty();
            return resp;
        }
        match req {
            IpcRequest::Hello { protocol_version } => voxid::engine::negotiate_hello_response(
                protocol_version,
                None,
                self.config_revision(),
            ),
            IpcRequest::PollTelemetry { epoch, .. } => IpcResponse::TelemetryBatch {
                epoch,
                latest_seq: 0,
                buckets: Vec::new(),
            },
            IpcRequest::Status => IpcResponse::Status(self.status()),
            IpcRequest::DevicesList { .. } | IpcRequest::GetConfig => {
                IpcResponse::Config(self.config.clone())
            }
            IpcRequest::CatalogList => match self.refresh_catalog() {
                Ok(snap) => IpcResponse::Catalog(snap),
                Err(e) => IpcResponse::Error {
                    code: "catalog_error".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::SendCommand(cmd) => Self::ipc_engine_result(self.dispatch_command(cmd)),
            IpcRequest::DevicesMute { id, kind, muted } => {
                if kind.as_deref() != Some("output")
                    && let Some(idx) = self.config.inputs.iter().position(|d| d.id == id)
                {
                    Self::ipc_engine_result(self.set_input_mute(ChannelId(idx as u32), muted))
                } else if kind.as_deref() != Some("input")
                    && let Some(idx) = self.config.outputs.iter().position(|d| d.id == id)
                {
                    Self::ipc_engine_result(
                        self.set_bus_mute(ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32), muted),
                    )
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::BusMute { id, muted } => {
                if let Some(idx) = self.config.outputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(
                        self.set_bus_mute(ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32), muted),
                    )
                } else {
                    Self::ipc_not_found("bus_not_found", "bus", &id)
                }
            }
            IpcRequest::GroupEnabled { id, enabled } => {
                if let Some(idx) = self.config.groups.iter().position(|g| g.id == id) {
                    Self::ipc_engine_result(self.set_group_enabled(GroupId(idx as u32), enabled))
                } else {
                    Self::ipc_not_found("group_not_found", "group", &id)
                }
            }
            IpcRequest::DevicesPan { id, pan } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(self.set_input_pan(ChannelId(idx as u32), pan))
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::DevicesSolo { id, solo } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(self.set_input_solo_mode(ChannelId(idx as u32), solo))
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::DevicesPhase { id, phase_invert } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(
                        self.set_input_phase_invert(ChannelId(idx as u32), phase_invert),
                    )
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::DevicesDelay { id, ms } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(self.set_input_delay_ms(ChannelId(idx as u32), ms))
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::DevicesBypass { id, bypass } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(self.set_input_bypass(ChannelId(idx as u32), bypass))
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::GroupGain { id, db } => {
                if let Some(idx) = self.config.groups.iter().position(|g| g.id == id) {
                    Self::ipc_engine_result(self.set_group_gain_db(GroupId(idx as u32), db))
                } else {
                    Self::ipc_not_found("group_not_found", "group", &id)
                }
            }
            IpcRequest::GroupSolo { id, solo } => {
                if let Some(idx) = self.config.groups.iter().position(|g| g.id == id) {
                    Self::ipc_engine_result(self.set_group_solo(GroupId(idx as u32), solo))
                } else {
                    Self::ipc_not_found("group_not_found", "group", &id)
                }
            }
            IpcRequest::BusGain { id, db } => {
                if let Some(idx) = self.config.outputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(
                        self.set_bus_gain_db(ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32), db),
                    )
                } else {
                    Self::ipc_not_found("bus_not_found", "bus", &id)
                }
            }
            IpcRequest::SendSet {
                input_id,
                output_id,
                level_db,
                tap,
            } => {
                if let (Some(in_idx), Some(out_idx)) = (
                    self.config.inputs.iter().position(|d| d.id == input_id),
                    self.config.outputs.iter().position(|d| d.id == output_id),
                ) {
                    let existing = self
                        .config
                        .sends
                        .iter()
                        .find(|s| s.input_id == input_id && s.output_id == output_id);
                    let mode = match tap.or_else(|| existing.map(|s| s.tap)) {
                        Some(ConfigSendTap::PreFader) => PrePostMode::PreFader,
                        _ => PrePostMode::PostFader,
                    };
                    let enabled = existing.is_none_or(|s| s.enabled);
                    Self::ipc_engine_result(self.set_send(
                        ChannelId(in_idx as u32),
                        BusId(out_idx as u32),
                        level_db,
                        mode,
                        enabled,
                    ))
                } else {
                    IpcResponse::Error {
                        code: "send_not_found".to_string(),
                        message: format!("unknown send `{input_id}` -> `{output_id}`"),
                    }
                }
            }
            IpcRequest::ReloadConfig
            | IpcRequest::ProfileUse { .. }
            | IpcRequest::SnapshotApply { .. } => match vfs::load_config(&self.config_path) {
                Ok(Some(cfg)) => match self.apply_structural_config(cfg) {
                    Ok(()) => IpcResponse::Ok,
                    Err(e) => IpcResponse::Error {
                        code: "reload_failed".to_string(),
                        message: e.to_string(),
                    },
                },
                Ok(None) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    code: "reload_failed".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::DevicesGain { id, db } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    match self.set_input_gain_db(ChannelId(idx as u32), db) {
                        Ok(()) => IpcResponse::Ok,
                        Err(e) => IpcResponse::Error {
                            code: "engine_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                } else if let Some(idx) = self.config.outputs.iter().position(|d| d.id == id) {
                    match self.set_bus_gain_db(ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32), db)
                    {
                        Ok(()) => IpcResponse::Ok,
                        Err(e) => IpcResponse::Error {
                            code: "engine_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                } else {
                    IpcResponse::Error {
                        code: "device_not_found".to_string(),
                        message: format!("unknown device `{id}`"),
                    }
                }
            }
            IpcRequest::MonitorSet { device } => match self.set_monitor_device(device) {
                Ok(()) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    code: "engine_error".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::BusMonitor { id, enabled } => {
                if let Some(idx) = self.config.outputs.iter().position(|d| d.id == id) {
                    match self
                        .set_bus_monitor(ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32), enabled)
                    {
                        Ok(()) => IpcResponse::Ok,
                        Err(e) => IpcResponse::Error {
                            code: "engine_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                } else {
                    IpcResponse::Error {
                        code: "bus_not_found".to_string(),
                        message: format!("unknown bus `{id}`"),
                    }
                }
            }
            IpcRequest::InputTrigger { id } => match self.trigger_one_shot(&id) {
                Ok(()) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    code: "engine_error".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::InputStop { id } => match self.stop_file_source(&id) {
                Ok(()) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    code: "engine_error".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::InputLoopPlay { id, playing } => {
                match self.set_loop_playing(&id, playing) {
                    Ok(()) => IpcResponse::Ok,
                    Err(e) => IpcResponse::Error {
                        code: "engine_error".to_string(),
                        message: e.to_string(),
                    },
                }
            }
            IpcRequest::Shutdown => IpcResponse::Ok,
            IpcRequest::ProfilerStatus => {
                if let Some(rt) = self.runtime.as_mut() {
                    IpcResponse::ProfilerReport(rt.profiler_report(15))
                } else {
                    let mut agg = voxid::profiler::ProfilerAggregator::new(2_666_667);
                    voxid::profiler::drain_global_samples(&mut agg);
                    IpcResponse::ProfilerReport(agg.report(15))
                }
            }
            IpcRequest::ProfilerControl { enabled, reset } => {
                if let Some(rt) = self.runtime.as_mut() {
                    rt.set_profiler_enabled(enabled);
                    if reset {
                        rt.reset_profiler();
                    }
                } else {
                    voxid::profiler::set_enabled(enabled);
                    if reset {
                        voxid::profiler::reset_global_profiler();
                    }
                }
                IpcResponse::Ok
            }
            IpcRequest::ProfilerReport { top_n } => {
                if let Some(rt) = self.runtime.as_mut() {
                    IpcResponse::ProfilerReport(rt.profiler_report(top_n))
                } else {
                    let mut agg = voxid::profiler::ProfilerAggregator::new(2_666_667);
                    voxid::profiler::drain_global_samples(&mut agg);
                    IpcResponse::ProfilerReport(agg.report(top_n))
                }
            }
            IpcRequest::ProfilerTrace => {
                if let Some(rt) = self.runtime.as_mut() {
                    IpcResponse::ProfilerTraceJson(rt.profiler_trace_json())
                } else {
                    let mut agg = voxid::profiler::ProfilerAggregator::new(2_666_667);
                    voxid::profiler::drain_global_samples(&mut agg);
                    IpcResponse::ProfilerTraceJson(agg.to_chrome_trace_json())
                }
            }
            IpcRequest::IoDiagnostics => {
                IpcResponse::IoDiagnostics(self.local_io_diagnostics_snapshot().unwrap_or_default())
            }
            IpcRequest::SetHowlingProtectionMode { mode } => {
                match self.set_howling_protection_mode(mode) {
                    Ok(()) => IpcResponse::Ok,
                    Err(e) => IpcResponse::Error {
                        code: "engine_error".to_string(),
                        message: e.to_string(),
                    },
                }
            }
            IpcRequest::ResetHowlingGuard => match self.reset_howling_guard() {
                Ok(()) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    code: "engine_error".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::StartRecording { target } => {
                if let Some(rt) = self.runtime.as_mut() {
                    match rt.start_recording(&self.config_path, target) {
                        Ok(_) => {
                            self.ipc_recording_dirty = true;
                            IpcResponse::Status(self.status())
                        }
                        Err(e) => IpcResponse::Error {
                            code: "engine_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                } else {
                    IpcResponse::Error {
                        code: "not_running".to_string(),
                        message: "embedded runtime is not active".to_string(),
                    }
                }
            }
            IpcRequest::StopRecording => {
                if let Some(rt) = self.runtime.as_mut() {
                    match rt.stop_recording() {
                        Ok(_) => {
                            self.ipc_recording_dirty = true;
                            IpcResponse::Status(self.status())
                        }
                        Err(e) => IpcResponse::Error {
                            code: "engine_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                } else {
                    IpcResponse::Error {
                        code: "not_running".to_string(),
                        message: "embedded runtime is not active".to_string(),
                    }
                }
            }
            IpcRequest::SetRecordingOutputDir { output_dir } => {
                let mut next = self.config.clone();
                next.recording.output_dir = output_dir.clone();
                if let Err(e) = next.validate() {
                    return IpcResponse::Error {
                        code: "invalid_config".to_string(),
                        message: e.to_string(),
                    };
                }
                if let Some(rt) = self.runtime.as_mut()
                    && let Err(e) = rt.set_recording_output_dir(output_dir)
                {
                    return IpcResponse::Error {
                        code: "engine_error".to_string(),
                        message: e.to_string(),
                    };
                }
                self.config = next;
                self.sync_runtime_config();
                self.ipc_recording_dirty = true;
                IpcResponse::Ok
            }
            IpcRequest::CommitConfig { config } => match self.commit(*config) {
                Ok(()) => IpcResponse::Config(self.config.clone()),
                Err(err) => IpcResponse::Error {
                    code: "commit_failed".to_string(),
                    message: err.to_string(),
                },
            },
            IpcRequest::LiveCommit(payload) => {
                if let Some(rt) = self.runtime.as_mut() {
                    match voxid::engine::apply_live_commit_on_runtime(
                        rt,
                        &payload,
                        self.io_driver.as_mut(),
                    ) {
                        Ok(Ok(ack)) => {
                            self.backend_warnings.extend(rt.take_backend_warnings());
                            self.config = rt.config().clone();
                            self.config_revision = ack.config_revision;
                            self.mark_dirty();
                            IpcResponse::Ack(ack)
                        }
                        Ok(Err(mismatch)) => IpcResponse::RevisionMismatch(mismatch),
                        Err(err) => Self::ipc_engine_result(Err(err)),
                    }
                } else {
                    Self::ipc_engine_result(Err(EngineError::NotRunning))
                }
            }
            IpcRequest::BgmPlay { .. }
            | IpcRequest::BgmStop { .. }
            | IpcRequest::BgmSwitch { .. }
            | IpcRequest::BgmSetFade { .. }
            | IpcRequest::SeEnqueue { .. }
            | IpcRequest::SeClearQueue { .. }
            | IpcRequest::SeQueueStatus { .. } => IpcResponse::Error {
                code: "not_running".to_string(),
                message: "audio engine runtime is not active".to_string(),
            },
        }
    }

    /// Exposes IPC request handling for integration tests.
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn handle_ipc_request_for_test(&mut self, req: IpcRequest) -> IpcResponse {
        self.handle_embedded_ipc(req)
    }

    /// Exposes the most recent `IoDriver::set_output_enabled` call for integration tests.
    #[cfg(all(unix, not(target_family = "wasm")))]
    #[must_use]
    pub fn last_output_enabled_call_for_test(&self) -> Option<(usize, bool)> {
        self.io_driver
            .as_ref()
            .and_then(|d| d.last_output_enabled_call())
    }

    /// Returns the in-process runtime's current [`VoxidConfig`] for integration tests (ADR 0158).
    #[must_use]
    pub fn runtime_config_for_test(&self) -> Option<&VoxidConfig> {
        self.runtime.as_ref().map(AudioEngineRuntime::config)
    }

    #[cfg(not(target_family = "wasm"))]
    fn save_config_and_record(&mut self, cfg: &VoxidConfig) -> Result<(), EngineError> {
        save_config_and_record_parts(
            &self.config_path,
            cfg,
            &mut self.config_profiles,
            &mut self.last_written_toml,
            &mut self.config_save_count,
        )
    }

    fn take_core(&mut self) -> BridgeCore {
        BridgeCore {
            mode: self.mode,
            daemon_lifecycle_state: std::mem::replace(
                &mut self.daemon_lifecycle_state,
                crate::tray::DaemonLifecycleState::Stopped,
            ),
            config_path: std::mem::take(&mut self.config_path),
            config: std::mem::take(&mut self.config),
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
        self.config = config;
        self.pending_save = pending_save;
        self.config_save_count = config_save_count;
        self.last_written_toml = last_written_toml;
        self.shut_down = shut_down;
        self.obs_warnings = obs_warnings;
        self.runtime = runtime;
    }

    /// Injects a test `ConfigWatchEvent` receiver to simulate OS file notifications without waiting.
    #[cfg(not(target_family = "wasm"))]
    pub fn inject_config_watch_rx_for_test(
        &mut self,
        rx: std::sync::mpsc::Receiver<ConfigWatchEvent>,
    ) {
        self.config_watch_rx = Some(rx);
    }

    /// Polls the non-blocking `config.toml` watcher channel and applies updates after
    /// `CONFIG_WATCH_DEBOUNCE` (150 ms) has elapsed since the last event.
    pub fn poll_config_watch(&mut self) -> Option<ConfigReloadOutcome> {
        #[cfg(not(target_family = "wasm"))]
        {
            let mut received_any = false;
            if let Some(rx) = &self.config_watch_rx {
                while rx.try_recv().is_ok() {
                    received_any = true;
                }
            }
            if received_any {
                self.pending_config_reload_at = Some(std::time::Instant::now());
                return None;
            }
            let triggered_at = self.pending_config_reload_at?;
            if triggered_at.elapsed() < CONFIG_WATCH_DEBOUNCE {
                return None;
            }
            self.pending_config_reload_at = None;
            let raw_text = match std::fs::read_to_string(&self.config_path) {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return None;
                }
                Err(err) => {
                    return Some(ConfigReloadOutcome::Rejected(format!(
                        "failed to read config.toml: {err}"
                    )));
                }
            };
            Some(self.apply_external_config_str(&raw_text))
        }
        #[cfg(target_family = "wasm")]
        {
            None
        }
    }

    /// Parses, validates, and applies an externally modified `config.toml` string
    /// without writing back to disk.
    pub fn apply_external_config_str(&mut self, raw_text: &str) -> ConfigReloadOutcome {
        if self.last_written_toml.as_deref() == Some(raw_text) {
            return ConfigReloadOutcome::Ignored;
        }
        let next = match VoxidConfig::from_toml_str(raw_text) {
            Ok(cfg) => cfg,
            Err(err) => {
                return ConfigReloadOutcome::Rejected(format!(
                    "failed to parse config.toml: {err}"
                ));
            }
        };
        if let Err(err) = next.validate() {
            return ConfigReloadOutcome::Rejected(format!("invalid config.toml: {err}"));
        }
        let norm = next.normalized();
        if norm == self.config.normalized() {
            return ConfigReloadOutcome::Ignored;
        }

        let ui_layout_changed =
            self.config.ui_layout != norm.ui_layout || self.config.se_queues != norm.se_queues;
        if config_requires_audio_reload(&self.config, &norm) {
            if let Err(err) = self.apply_structural_config_impl(norm, false) {
                return ConfigReloadOutcome::Rejected(format!(
                    "failed to apply config.toml: {err}"
                ));
            }
        } else {
            self.config = norm;
            self.sync_runtime_config();
            self.pending_save = false;
            #[cfg(not(target_family = "wasm"))]
            {
                self.last_dirty_at = None;
            }
        }

        ConfigReloadOutcome::Applied { ui_layout_changed }
    }

    /// Flushes pending debounced `config.toml` saves if `SAVE_DEBOUNCE` (5 s) has elapsed.
    pub fn flush_debounced_save(&mut self) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            if self.pending_save
                && let Some(dirty_at) = self.last_dirty_at
                && dirty_at.elapsed() >= SAVE_DEBOUNCE
            {
                let cfg = self.config.clone();
                self.save_config_and_record(&cfg)?;
                self.pending_save = false;
                self.last_dirty_at = None;
            }
        }
        Ok(())
    }

    /// Immediately flushes any pending debounced save to `config.toml`.
    pub fn flush_pending_save(&mut self) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            if self.pending_save {
                let cfg = self.config.clone();
                self.save_config_and_record(&cfg)?;
                self.pending_save = false;
                self.last_dirty_at = None;
            }
        }
        Ok(())
    }

    /// Pushes an externally received [`WaveformBucket`] into the attached client ring.
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn push_attached_waveform_bucket(&mut self, bucket: WaveformBucket) -> bool {
        self.attached_wf_tx
            .as_mut()
            .is_some_and(|tx| tx.try_push(bucket))
    }

    /// Returns the last observed configuration revision counter (ADR 0162).
    #[must_use]
    pub fn config_revision(&self) -> u64 {
        self.runtime
            .as_ref()
            .map_or(self.config_revision, AudioEngineRuntime::config_revision)
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn send_attached_request(&self, req: &IpcRequest) -> Result<IpcResponse, EngineError> {
        #[cfg(test)]
        self.attached_request_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(ref client) = self.attached_ipc_client {
            return client
                .lock()
                .map_err(|_| EngineError::Ipc("attached IPC client lock poisoned".to_string()))?
                .send(req);
        }
        send_ipc_request(&self.socket_path, req)
    }

    #[cfg(all(test, unix, not(target_family = "wasm")))]
    pub(crate) fn attached_request_count(&self) -> usize {
        self.attached_request_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(all(test, unix, not(target_family = "wasm")))]
    pub(crate) fn reset_attached_request_count(&self) {
        self.attached_request_count
            .store(0, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn build_live_commit_payload(
        committed: &VoxidConfig,
        desired: &VoxidConfig,
        expected_revision: u64,
        commands: &[EngineCommand],
        input_driver_toggles: &[(usize, bool)],
        output_driver_toggles: &[(usize, bool)],
    ) -> Option<voxid::engine::LiveCommitPayload> {
        if commands.len() > voxid::engine::MAX_LIVE_COMMANDS
            || input_driver_toggles.len() > voxid::engine::MAX_DRIVER_TOGGLES
            || output_driver_toggles.len() > voxid::engine::MAX_DRIVER_TOGGLES
        {
            return None;
        }
        if !commands.iter().all(voxid::engine::is_live_commit_encodable) {
            return None;
        }
        // `SetBusMute` only encodes `!enabled || mute`; fall back to full config when
        // an output's mute flag changes while disabled so the daemon config stays exact.
        for (c_out, d_out) in committed.outputs.iter().zip(desired.outputs.iter()) {
            if !d_out.enabled && c_out.mute != d_out.mute {
                return None;
            }
        }
        let mut in_toggles = Vec::with_capacity(input_driver_toggles.len());
        for &(idx, enabled) in input_driver_toggles {
            in_toggles.push((u32::try_from(idx).ok()?, enabled));
        }
        let mut out_toggles = Vec::with_capacity(output_driver_toggles.len());
        for &(idx, enabled) in output_driver_toggles {
            out_toggles.push((u32::try_from(idx).ok()?, enabled));
        }
        Some(voxid::engine::LiveCommitPayload {
            expected_revision,
            commands: commands.to_vec(),
            input_driver_toggles: in_toggles,
            output_driver_toggles: out_toggles,
        })
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn send_full_config_commit(&mut self, norm: VoxidConfig) -> Result<(), EngineError> {
        match self.send_attached_request(&IpcRequest::CommitConfig {
            config: Box::new(norm.clone()),
        })? {
            IpcResponse::Config(committed) => {
                self.config = committed;
                if let Ok(IpcResponse::Status(st)) = self.send_attached_request(&IpcRequest::Status)
                {
                    self.config_revision = st.config_revision;
                }
                self.mark_dirty();
                Ok(())
            }
            IpcResponse::Ok => {
                self.config = norm;
                self.mark_dirty();
                Ok(())
            }
            IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
            _ => {
                self.config = norm;
                Ok(())
            }
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn resync_and_retry_commit(&mut self, desired: VoxidConfig) -> Result<(), EngineError> {
        let remote = match self.send_attached_request(&IpcRequest::GetConfig)? {
            IpcResponse::Config(cfg) => cfg.normalized(),
            IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
            _ => {
                return Err(EngineError::Ipc(
                    "unexpected response to GetConfig during revision resync".to_string(),
                ));
            }
        };
        let status_rev = match self.send_attached_request(&IpcRequest::Status)? {
            IpcResponse::Status(st) => st.config_revision,
            IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
            _ => {
                return Err(EngineError::Ipc(
                    "unexpected response to Status during revision resync".to_string(),
                ));
            }
        };
        self.config = remote;
        self.config_revision = status_rev;

        let retry_plan = voxid::engine::EngineReconciler::diff(&self.config, &desired)?;
        let norm = desired.normalized();
        match &retry_plan {
            voxid::engine::ReconcilePlan::NoOp => {
                if self.config != norm {
                    self.config = norm;
                    self.mark_dirty();
                }
                Ok(())
            }
            voxid::engine::ReconcilePlan::LiveCommands {
                commands,
                output_driver_toggles,
                input_driver_toggles,
            } => {
                if let Some(payload) = Self::build_live_commit_payload(
                    &self.config,
                    &norm,
                    self.config_revision,
                    commands,
                    input_driver_toggles,
                    output_driver_toggles,
                ) {
                    match self.send_attached_request(&IpcRequest::LiveCommit(payload))? {
                        IpcResponse::Ack(ack) => {
                            self.config = norm;
                            self.config_revision = ack.config_revision;
                            self.mark_dirty();
                            Ok(())
                        }
                        IpcResponse::RevisionMismatch(mm) => Err(EngineError::Ipc(format!(
                            "config revision conflict after resync (current={})",
                            mm.current_revision
                        ))),
                        IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                        _ => Err(EngineError::Ipc(
                            "unexpected response to retried LiveCommit".to_string(),
                        )),
                    }
                } else {
                    self.send_full_config_commit(norm)
                }
            }
            voxid::engine::ReconcilePlan::Structural { .. } => self.send_full_config_commit(norm),
        }
    }

    /// Synchronizes local `config` and `config_revision` from the resident daemon
    /// if the daemon reports a newer revision (ADR 0162).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn sync_remote_config_if_stale(&mut self) -> Result<bool, EngineError> {
        if self.mode != RuntimeMode::AttachedClient {
            return Ok(false);
        }
        let status = match self.send_attached_request(&IpcRequest::Status) {
            Ok(IpcResponse::Status(st)) => st,
            Ok(_) => return Ok(false),
            Err(err) => {
                self.observe_ipc_error(&err);
                return Err(err);
            }
        };
        if status.config_revision == self.config_revision {
            return Ok(false);
        }
        if let IpcResponse::Config(remote) = self.send_attached_request(&IpcRequest::GetConfig)? {
            self.config = remote.normalized();
            self.config_revision = status.config_revision;
            return Ok(true);
        }
        Ok(false)
    }

    /// Drains all available [`WaveformBucket`]s from the active engine, attached ring,
    /// `TelemetryShmRing`, or `IpcRequest::PollTelemetry` fallback (ADR 0162).
    pub fn drain_waveform_buckets(&mut self, mut f: impl FnMut(WaveformBucket)) {
        if let Some(rt) = &mut self.runtime {
            rt.drain_waveform_buckets(&mut f);
            return;
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if let Some(rx) = &mut self.attached_wf_rx {
                rx.drain_into(&mut f);
            }
            if let Some(reader) = &mut self.telemetry_reader {
                reader.drain_into(&mut f);
                self.attached_telemetry_epoch = reader.last_epoch();
                self.attached_telemetry_seq = reader.last_seq();
            } else if self.mode == RuntimeMode::AttachedClient
                && self.attached_telemetry_poll_enabled
            {
                let should_poll = self
                    .last_telemetry_poll_at
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(25));
                if should_poll {
                    self.last_telemetry_poll_at = Some(Instant::now());
                    match self.send_attached_request(&IpcRequest::PollTelemetry {
                        epoch: self.attached_telemetry_epoch,
                        since_seq: self.attached_telemetry_seq,
                        max_buckets: 512,
                    }) {
                        Ok(IpcResponse::TelemetryBatch {
                            epoch,
                            latest_seq,
                            buckets,
                        }) => {
                            self.attached_telemetry_epoch = epoch;
                            self.attached_telemetry_seq = latest_seq;
                            for b in buckets {
                                f(b);
                            }
                        }
                        Err(err) => {
                            self.observe_ipc_error(&err);
                        }
                        Ok(_) => {}
                    }
                }
            }
        }
    }

    /// Explicitly stops the resident daemon via `IpcRequest::Shutdown` and then
    /// shuts down the local bridge (used only by explicit "Stop Engine & Quit" actions).
    pub fn stop_engine_and_shutdown(&mut self) -> Result<(), EngineError> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            let _ = self.send_attached_request(&IpcRequest::Shutdown);
        }
        self.shutdown()
    }

    /// Gracefully shuts down the bridge.
    ///
    /// In `EmbeddedInGui`, stops `AudioEngineRuntime`, releases `engine.lock` and
    /// `engine.sock`, and flushes any pending `config.toml` save atomically.
    /// In `AttachedClient`, leaves the background daemon running and flushes any
    /// pending `config.toml` save atomically before closing local state.
    pub fn shutdown(&mut self) -> Result<(), EngineError> {
        if self.shut_down {
            return Ok(());
        }
        #[cfg(not(target_family = "wasm"))]
        {
            self.config_watcher.take();
            self.config_watch_rx.take();
            self.pending_config_reload_at = None;
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::EmbeddedInGui {
            self.wait_for_monitor_device_switch();
        }
        let mut core = self.take_core();
        #[cfg(not(target_family = "wasm"))]
        let mut config_profiles = std::mem::take(&mut self.config_profiles);
        #[cfg(not(target_family = "wasm"))]
        let mut last_dirty_at = self.last_dirty_at.take();

        #[cfg(all(unix, not(target_family = "wasm")))]
        let result = {
            let mut pending_buffer_switch = self.pending_buffer_switch.take();
            let mut io_driver = self.io_driver.take();
            let mut ipc_server = self.ipc_server.take();
            let mut lock = self._lock.take();
            let socket_path = self.socket_path.clone();
            let mut telemetry_reader = self.telemetry_reader.take();
            let mut adapter = platform::unix::UnixBridgePlatformAdapter::default()
                .with_embedded_hooks(
                    |core| {
                        if let Some(mut pending) = pending_buffer_switch.take() {
                            if let Some(handle) = pending.join_handle.take() {
                                let _ = handle.join();
                            }
                            if let Ok(outcome) = pending.rx.try_recv() {
                                match outcome {
                                    BufferSwitchOutcome::Switched { mut driver, .. }
                                    | BufferSwitchOutcome::RolledBack {
                                        driver: Some(mut driver),
                                        ..
                                    } => {
                                        if let Ok(Some(graph)) =
                                            voxid::io::AudioIoDriver::stop(&mut driver)
                                            && let Some(rt) = &mut core.runtime
                                        {
                                            rt.restore_graph(graph);
                                        }
                                    }
                                    BufferSwitchOutcome::RolledBack { driver: None, .. } => {}
                                }
                            }
                        }
                        if let Some(mut driver) = io_driver.take()
                            && let Ok(Some(graph)) = voxid::io::AudioIoDriver::stop(&mut driver)
                            && let Some(rt) = &mut core.runtime
                        {
                            rt.restore_graph(graph);
                        }
                    },
                    |_core| {
                        ipc_server.take();
                        lock.take();
                        let _ = fs_remove_if_exists(&socket_file_path_from_self(&socket_path));
                    },
                )
                .with_detach_hook(|_core| {
                    telemetry_reader.take();
                })
                .with_flush_hook(|core| {
                    if core.pending_save {
                        let cfg = core.config.clone();
                        save_config_and_record_parts(
                            &core.config_path,
                            &cfg,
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
            self.pending_buffer_switch = pending_buffer_switch;
            self.io_driver = io_driver;
            self.ipc_server = ipc_server;
            self._lock = lock;
            self.telemetry_reader = telemetry_reader;
            res
        };

        #[cfg(target_os = "windows")]
        let result = {
            let mut windows_io_driver = self.windows_io_driver.take();
            let mut windows_shm_arena = self.windows_shm_arena.take();
            let mut adapter = platform::windows::WindowsBridgePlatformAdapter::default()
                .with_embedded_hooks(
                    |core| {
                        if let Some(mut driver) = windows_io_driver.take()
                            && let Ok(Some(graph)) = voxid::io::AudioIoDriver::stop(&mut driver)
                            && let Some(rt) = &mut core.runtime
                        {
                            rt.restore_graph(graph);
                        }
                    },
                    |_core| {
                        let _ = windows_shm_arena.take();
                    },
                )
                .with_flush_hook(|core| {
                    if core.pending_save {
                        let cfg = core.config.clone();
                        save_config_and_record_parts(
                            &core.config_path,
                            &cfg,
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
            self.windows_io_driver = windows_io_driver;
            self.windows_shm_arena = windows_shm_arena;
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

    /// Resolves a UI `ChannelId` back to its persistent config device ID.
    pub fn channel_config_id(&self, cid: ChannelId) -> Option<String> {
        if let Some(bus_idx) = cid.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) {
            self.config
                .outputs
                .get(bus_idx as usize)
                .map(|d| d.id.clone())
        } else {
            self.config.inputs.get(cid.0 as usize).map(|d| d.id.clone())
        }
    }

    /// Resolves a UI `GroupId` back to its persistent config group ID.
    pub fn group_config_id(&self, gid: GroupId) -> Option<String> {
        self.config.groups.get(gid.0 as usize).map(|g| g.id.clone())
    }

    /// Generates an unused `(id, display_name)` pair for a new input device.
    pub fn next_unique_input_id(&self) -> (String, String) {
        let mut n = self.config.inputs.len() + 1;
        loop {
            let id = format!("in-{n}");
            if !self.config.inputs.iter().any(|d| d.id == id)
                && !self.config.outputs.iter().any(|d| d.id == id)
            {
                return (id, format!("Input {n:02}"));
            }
            n += 1;
        }
    }

    /// Generates an unused `(id, display_name)` pair for a new virtual output device.
    pub fn next_unique_output_id(&self) -> (String, String) {
        let mut n = self.config.outputs.len() + 1;
        loop {
            let id = format!("out-{n}");
            if !self.config.outputs.iter().any(|d| d.id == id)
                && !self.config.inputs.iter().any(|d| d.id == id)
            {
                return (id, format!("Virtual Out {n:02}"));
            }
            n += 1;
        }
    }

    /// Generates an unused `(id, display_name)` pair for a new channel group of the given kind.
    pub fn next_unique_group_id_for_kind(&self, kind: GroupKind) -> (String, String) {
        let (id_prefix, name_prefix) = match kind {
            GroupKind::Output => ("out-grp-", "Out Group"),
            GroupKind::Dca | GroupKind::Link => ("grp-", "Group"),
        };
        let mut n = self.config.groups.iter().filter(|g| g.kind == kind).count() + 1;
        loop {
            let id = format!("{id_prefix}{n}");
            if !self.config.groups.iter().any(|g| g.id == id) {
                return (id, format!("{name_prefix} {n}"));
            }
            n += 1;
        }
    }

    /// Generates an unused `(id, display_name)` pair for a new DCA group.
    pub fn next_unique_group_id(&self) -> (String, String) {
        self.next_unique_group_id_for_kind(GroupKind::Dca)
    }

    /// Generates an unused `(queue_id, display_name)` pair for a new SE queue (ADR 0076).
    pub fn next_unique_se_queue_id(&self) -> (String, String) {
        let mut n = self.config.se_queues.len() + 1;
        loop {
            let id = format!("se-queue-{n}");
            if !self.config.se_queues.iter().any(|q| q.id == id)
                && !self.config.inputs.iter().any(|d| d.id == id)
                && !self.config.outputs.iter().any(|d| d.id == id)
            {
                return (id, format!("SE Queue {n}"));
            }
            n += 1;
        }
    }

    /// Generates an unused `SeButtonConfig.id` derived from `base_name` (ADR 0076).
    pub fn next_unique_se_button_id(&self, base_name: &str) -> String {
        let mut slug = String::new();
        let mut last_dash = false;
        for ch in base_name.chars() {
            if ch.is_ascii_alphanumeric() {
                slug.push(ch.to_ascii_lowercase());
                last_dash = false;
            } else if !last_dash && !slug.is_empty() {
                slug.push('-');
                last_dash = true;
            }
        }
        while slug.ends_with('-') {
            slug.pop();
        }
        if slug.is_empty() {
            slug.push_str("pad");
        }
        let base = format!("se-pad-{slug}");
        if !self.config.se_buttons.iter().any(|b| b.id == base) {
            return base;
        }
        let mut n = 2usize;
        loop {
            let candidate = format!("{base}-{n}");
            if !self.config.se_buttons.iter().any(|b| b.id == candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Returns existing `SeQueueConfig` entries that are not yet linked to any input or output device (ADR 0076).
    pub fn unlinked_se_queues(&self) -> Vec<SeQueueConfig> {
        self.config
            .se_queues
            .iter()
            .filter(|q| {
                !self.config.inputs.iter().any(|d| d.id == q.id)
                    && !self.config.outputs.iter().any(|d| d.id == q.id)
            })
            .cloned()
            .collect()
    }

    pub fn set_master_bypass(&mut self, bypass: bool) -> Result<(), EngineError> {
        self.dispatch_command(EngineCommand::SetMasterBypass(bypass))
    }

    pub fn set_howling_protection_mode(
        &mut self,
        mode: HowlingProtectionMode,
    ) -> Result<(), EngineError> {
        self.config.howling_guard.mode = mode;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetHowlingProtectionMode(mode))
    }

    pub fn reset_howling_guard(&mut self) -> Result<(), EngineError> {
        self.dispatch_command(EngineCommand::ResetHowlingGuard)
    }

    fn sync_endpoint_nodes_enabled(
        &mut self,
        kind: voxid::config::GraphNodeKind,
        device_id: &str,
        enabled: bool,
    ) -> Vec<String> {
        let Some(graph) = self.config.graph.as_mut() else {
            return Vec::new();
        };
        let mut updated_ids = Vec::new();
        for node in &mut graph.nodes {
            if node.kind == kind && node.device_id.as_deref() == Some(device_id) {
                node.enabled = enabled;
                updated_ids.push(node.id.clone());
            }
        }
        updated_ids
    }

    fn dispatch_graph_nodes_enabled(
        &mut self,
        node_ids: &[String],
        enabled: bool,
    ) -> Result<(), EngineError> {
        let indices: Vec<usize> = node_ids
            .iter()
            .filter_map(|id| self.resolve_graph_node_index(id))
            .collect();
        for node_index in indices {
            self.dispatch_command(EngineCommand::SetGraphNodeEnabled {
                node_index,
                enabled,
            })?;
        }
        Ok(())
    }

    /// Returns the configuration currently committed to the audio engine (ADR 0158).
    #[must_use]
    pub const fn committed_config(&self) -> &VoxidConfig {
        &self.config
    }

    /// Reconciles `desired` against `self.config` (`committed_config`) using
    /// [`voxid::engine::EngineReconciler::diff`] and applies the minimal plan to
    /// either the in-process runtime or the attached IPC daemon (ADR 0158).
    pub fn commit(&mut self, desired: VoxidConfig) -> Result<(), EngineError> {
        let plan = voxid::engine::EngineReconciler::diff(&self.config, &desired)?;
        let norm = desired.normalized();
        if matches!(plan, voxid::engine::ReconcilePlan::NoOp) {
            if self.config != norm {
                self.config = norm;
                self.sync_runtime_config();
                self.mark_dirty();
            }
            return Ok(());
        }

        let requires_stream_rebuild = matches!(
            plan,
            voxid::engine::ReconcilePlan::Structural {
                requires_stream_rebuild: true,
                ..
            }
        );
        if matches!(plan, voxid::engine::ReconcilePlan::Structural { .. }) {
            self.structural_graph_swap_count = self.structural_graph_swap_count.wrapping_add(1);
        }
        #[cfg(test)]
        if requires_stream_rebuild {
            self.structural_rebuilds = self.structural_rebuilds.saturating_add(1);
        }

        #[cfg(all(unix, not(target_family = "wasm")))]
        if requires_stream_rebuild && self.runtime.is_some() {
            self.wait_for_monitor_device_switch();
            if let Some(driver) = &mut self.io_driver {
                if let Some(ref arena) = self.virtual_shm_arena {
                    driver.set_virtual_shm_arena(Arc::clone(arena));
                }
                #[cfg(target_os = "linux")]
                if let Some(ref arena) = self.virtual_ring_arena {
                    driver.set_virtual_ring_arena(Arc::clone(arena));
                }
            }
        }

        if let Some(rt) = &mut self.runtime {
            #[cfg(all(unix, not(target_family = "wasm")))]
            voxid::engine::commit_config_on_runtime(rt, norm.clone(), self.io_driver.as_mut())?;
            #[cfg(all(not(unix), not(target_family = "wasm")))]
            voxid::engine::commit_config_on_runtime(rt, norm.clone(), None)?;
            #[cfg(target_family = "wasm")]
            voxid::engine::commit_config_on_runtime(rt, norm.clone())?;
            self.backend_warnings.extend(rt.take_backend_warnings());
            self.config = rt.config().clone();
            self.mark_dirty();
            return Ok(());
        }

        #[cfg(all(unix, not(target_family = "wasm")))]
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
                match self.send_attached_request(&IpcRequest::LiveCommit(payload))? {
                    IpcResponse::Ack(ack) => {
                        self.config = norm;
                        self.config_revision = ack.config_revision;
                        self.mark_dirty();
                        return Ok(());
                    }
                    IpcResponse::RevisionMismatch(_mm) => {
                        return self.resync_and_retry_commit(norm);
                    }
                    IpcResponse::Ok => {
                        self.config = norm;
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

        self.config = norm;
        self.mark_dirty();
        Ok(())
    }

    pub fn set_input_enabled(&mut self, id: ChannelId, enabled: bool) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let device_id = {
            let Some(dev) = self.config.inputs.get_mut(idx) else {
                return Err(EngineError::InvalidConfig(format!(
                    "unknown input {}",
                    id.0
                )));
            };
            dev.enabled = enabled;
            dev.id.clone()
        };
        let updated_node_ids = self.sync_endpoint_nodes_enabled(
            voxid::config::GraphNodeKind::Input,
            &device_id,
            enabled,
        );
        self.mark_dirty();
        #[cfg(all(unix, not(target_family = "wasm")))]
        if let Some(driver) = &mut self.io_driver {
            let _ = driver.set_input_enabled(idx, enabled);
        }
        self.dispatch_command(EngineCommand::SetInputEnabled {
            id: InputId(id.0),
            enabled,
        })?;
        self.dispatch_graph_nodes_enabled(&updated_node_ids, enabled)
    }

    pub fn set_input_mute(&mut self, id: ChannelId, muted: bool) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.mute = muted;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputMute {
            id: InputId(id.0),
            muted,
        })
    }

    pub fn set_input_solo_mode(
        &mut self,
        id: ChannelId,
        solo: InputSoloMode,
    ) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.solo = solo;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputSolo {
            id: InputId(id.0),
            solo: match solo {
                InputSoloMode::Off => SoloMode::Off,
                InputSoloMode::Pfl => SoloMode::Pfl,
                InputSoloMode::Afl => SoloMode::Afl,
            },
        })
    }

    pub fn set_input_gain_db(&mut self, id: ChannelId, gain_db: f32) -> Result<(), EngineError> {
        let clamped = clamp_gain_db(gain_db);
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.gain_db = clamped;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputGainDb {
            id: InputId(id.0),
            gain_db: clamped,
        })
    }

    pub fn set_input_pan(&mut self, id: ChannelId, ui_pan: f32) -> Result<(), EngineError> {
        let cfg_pan = if ui_pan.is_finite() {
            clamp_pan(ui_pan)
        } else {
            0.0
        };
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.pan = cfg_pan;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputPan {
            id: InputId(id.0),
            pan: cfg_pan * 100.0,
        })
    }

    pub fn set_input_delay_ms(&mut self, id: ChannelId, delay_ms: f32) -> Result<(), EngineError> {
        let clamped = clamp_delay_ms(delay_ms);
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.delay_ms = clamped;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputDelayMs {
            id: InputId(id.0),
            delay_ms: clamped,
        })
    }

    pub fn set_input_phase_invert(
        &mut self,
        id: ChannelId,
        phase_invert: bool,
    ) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.phase_invert = phase_invert;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputPhaseInvert {
            id: InputId(id.0),
            phase_invert,
        })
    }

    /// Updates `InputChannelMode` for an input channel, marks dirty for 5s debounced save (ADR 0072),
    /// and dispatches `EngineCommand::SetInputChannelMode` immediately (ADR 0077).
    pub fn set_input_channel_mode(
        &mut self,
        id: ChannelId,
        channel_mode: InputChannelMode,
    ) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        if dev.channel_mode == channel_mode {
            return Ok(());
        }
        dev.channel_mode = channel_mode;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputChannelMode {
            id: InputId(id.0),
            channel_mode,
        })
    }

    /// Updates `mute_system_output` (`CATapMuted`) for a `SystemAudio` input and reapplies
    /// structural audio I/O configuration so the process tap reopens with the new mute behavior
    /// (ADR 0132).
    pub fn set_system_audio_mute_direct(
        &mut self,
        id: ChannelId,
        mute_system_output: bool,
    ) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        if dev.source_kind != InputSourceKind::SystemAudio {
            return Err(EngineError::InvalidConfig(format!(
                "input `{}` is not SystemAudio",
                dev.id
            )));
        }
        if dev.mute_system_output == mute_system_output {
            return Ok(());
        }
        let mut next = self.config.clone();
        next.inputs[idx].mute_system_output = mute_system_output;
        self.apply_structural_config(next)
    }

    pub fn set_input_solo(&mut self, id: ChannelId, solo: bool) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.solo = if solo {
            InputSoloMode::Afl
        } else {
            InputSoloMode::Off
        };
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputSolo {
            id: InputId(id.0),
            solo: if solo { SoloMode::Afl } else { SoloMode::Off },
        })
    }

    pub fn set_input_bypass(&mut self, id: ChannelId, bypass: bool) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.bypass = bypass;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputBypass {
            id: InputId(id.0),
            bypass,
        })
    }

    pub fn set_input_eq(
        &mut self,
        id: ChannelId,
        eq: voxid::config::ParametricEqConfig,
    ) -> Result<(), EngineError> {
        let norm_eq = eq.normalized();
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.eq = norm_eq.clone();
        self.mark_dirty();
        let snap = voxid::engine::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.dispatch_command(EngineCommand::SetInputEq {
            id: InputId(id.0),
            eq: snap,
        })
    }

    pub fn set_bus_eq(
        &mut self,
        id: ChannelId,
        eq: voxid::config::ParametricEqConfig,
    ) -> Result<(), EngineError> {
        let norm_eq = eq.normalized();
        let Some(bus_idx) = id.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        let Some(dev) = self.config.outputs.get_mut(bus_idx as usize) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        dev.eq = norm_eq.clone();
        self.mark_dirty();
        let snap = voxid::engine::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.dispatch_command(EngineCommand::SetBusEq {
            id: EngineBusId(bus_idx),
            eq: snap,
        })
    }

    pub fn set_master_eq(
        &mut self,
        eq: voxid::config::ParametricEqConfig,
    ) -> Result<(), EngineError> {
        let norm_eq = eq.normalized();
        self.config.master_eq = norm_eq.clone();
        self.mark_dirty();
        let snap = voxid::engine::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.dispatch_command(EngineCommand::SetMasterEq { eq: snap })
    }

    pub fn set_bus_enabled(&mut self, id: ChannelId, enabled: bool) -> Result<(), EngineError> {
        let Some(bus_idx) = id.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        let (device_id, muted) = {
            let Some(dev) = self.config.outputs.get_mut(bus_idx as usize) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
            };
            dev.enabled = enabled;
            (dev.id.clone(), !enabled || dev.mute)
        };
        #[cfg(all(unix, not(target_family = "wasm")))]
        if let Some(driver) = &mut self.io_driver {
            let _ = driver.set_output_enabled(bus_idx as usize, enabled);
        }
        let updated_node_ids = self.sync_endpoint_nodes_enabled(
            voxid::config::GraphNodeKind::Output,
            &device_id,
            enabled,
        );
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetBusMute {
            id: EngineBusId(bus_idx),
            muted,
        })?;
        self.dispatch_graph_nodes_enabled(&updated_node_ids, enabled)
    }

    pub fn set_bus_mute(&mut self, id: ChannelId, muted: bool) -> Result<(), EngineError> {
        let Some(bus_idx) = id.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        let effective_muted = {
            let Some(dev) = self.config.outputs.get_mut(bus_idx as usize) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
            };
            dev.mute = muted;
            !dev.enabled || muted
        };
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetBusMute {
            id: EngineBusId(bus_idx),
            muted: effective_muted,
        })
    }

    pub fn set_bus_gain_db(&mut self, id: ChannelId, gain_db: f32) -> Result<(), EngineError> {
        let clamped = clamp_gain_db(gain_db);
        let Some(bus_idx) = id.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        let Some(dev) = self.config.outputs.get_mut(bus_idx as usize) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        dev.gain_db = clamped;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetBusGainDb {
            id: EngineBusId(bus_idx),
            gain_db: clamped,
        })
    }

    pub fn set_bus_monitor(&mut self, id: ChannelId, monitor: bool) -> Result<(), EngineError> {
        let Some(bus_idx) = id.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        let Some(dev) = self.config.outputs.get_mut(bus_idx as usize) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        dev.monitor = monitor;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetBusMonitor {
            id: EngineBusId(bus_idx),
            monitor,
        })
    }

    pub fn set_send(
        &mut self,
        input_id: ChannelId,
        bus_id: BusId,
        level_db: f32,
        mode: PrePostMode,
        enabled: bool,
    ) -> Result<(), EngineError> {
        let clamped = clamp_gain_db(level_db);
        let Some(inp_str) = self
            .config
            .inputs
            .get(input_id.0 as usize)
            .map(|d| d.id.clone())
        else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                input_id.0
            )));
        };
        let Some(out_str) = self
            .config
            .outputs
            .get(bus_id.0 as usize)
            .map(|d| d.id.clone())
        else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown bus {}",
                bus_id.0
            )));
        };
        let cfg_tap = match mode {
            PrePostMode::PreFader => ConfigSendTap::PreFader,
            PrePostMode::PostFader => ConfigSendTap::PostFader,
        };
        if let Some(existing) = self
            .config
            .sends
            .iter_mut()
            .find(|s| s.input_id == inp_str && s.output_id == out_str)
        {
            existing.level_db = clamped;
            existing.tap = cfg_tap;
            existing.enabled = enabled;
        } else {
            self.config.sends.push(MixerSend {
                input_id: inp_str,
                output_id: out_str,
                level_db: clamped,
                tap: cfg_tap,
                enabled,
            });
        }
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetSend {
            input_id: InputId(input_id.0),
            bus_id: EngineBusId(bus_id.0),
            level_db: clamped,
            tap: match mode {
                PrePostMode::PreFader => SendTap::PreFader,
                PrePostMode::PostFader => SendTap::PostFader,
            },
            enabled,
        })
    }

    pub fn set_group_enabled(&mut self, id: GroupId, enabled: bool) -> Result<(), EngineError> {
        let Some(grp) = self.config.groups.get_mut(id.0 as usize) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown group {}",
                id.0
            )));
        };
        grp.enabled = enabled;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetGroupEnabled {
            id: EngineGroupId(id.0),
            enabled,
        })
    }

    pub fn set_group_solo(&mut self, id: GroupId, solo: bool) -> Result<(), EngineError> {
        let Some(grp) = self.config.groups.get_mut(id.0 as usize) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown group {}",
                id.0
            )));
        };
        if grp.kind.is_output() {
            return Err(EngineError::InvalidConfig(format!(
                "group `{}` is an output group and does not support solo",
                grp.id
            )));
        }
        grp.solo = solo;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetGroupSolo {
            id: EngineGroupId(id.0),
            solo,
        })
    }

    pub fn set_group_monitor(&mut self, id: GroupId, monitor: bool) -> Result<(), EngineError> {
        let Some(grp) = self.config.groups.get_mut(id.0 as usize) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown group {}",
                id.0
            )));
        };
        if !grp.kind.is_output() {
            return Err(EngineError::InvalidConfig(format!(
                "group `{}` is not an output group",
                grp.id
            )));
        }
        grp.monitor = monitor;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetGroupMonitor {
            id: EngineGroupId(id.0),
            monitor,
        })
    }

    pub fn set_group_gain_db(&mut self, id: GroupId, gain_db: f32) -> Result<(), EngineError> {
        let clamped = clamp_gain_db(gain_db);
        let Some(grp) = self.config.groups.get_mut(id.0 as usize) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown group {}",
                id.0
            )));
        };
        grp.gain_db = clamped;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetGroupGainDb {
            id: EngineGroupId(id.0),
            gain_db: clamped,
        })
    }

    #[must_use]
    pub fn ducking_rules(&self) -> &[SidechainDuckingConfig] {
        &self.config.ducking
    }

    #[must_use]
    pub fn channel_ducking_target(&self, cid: ChannelId) -> Option<DuckingTarget> {
        if let Some(bus_idx) = cid.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) {
            self.config
                .outputs
                .get(bus_idx as usize)
                .map(|o| DuckingTarget::OutputBus(o.id.clone()))
        } else {
            self.config
                .inputs
                .get(cid.0 as usize)
                .map(|i| DuckingTarget::Input(i.id.clone()))
        }
    }

    #[must_use]
    pub fn ducking_rules_for_channel(&self, cid: ChannelId) -> Vec<SidechainDuckingConfig> {
        let Some(target) = self.channel_ducking_target(cid) else {
            return Vec::new();
        };
        self.config
            .ducking
            .iter()
            .filter(|r| r.target_id == target)
            .cloned()
            .collect()
    }

    #[must_use]
    pub fn eligible_ducking_triggers(&self, cid: ChannelId) -> Vec<(String, String)> {
        let self_input_id = if cid.0 < OUTPUT_CHANNEL_ID_OFFSET {
            self.config
                .inputs
                .get(cid.0 as usize)
                .map(|i| i.id.as_str())
        } else {
            None
        };
        self.config
            .inputs
            .iter()
            .filter(|i| Some(i.id.as_str()) != self_input_id)
            .map(|i| (i.id.clone(), i.name.clone()))
            .collect()
    }

    #[must_use]
    pub fn next_unique_ducking_id(&self, prefix: &str) -> String {
        let mut idx = 1usize;
        loop {
            let candidate = format!("{prefix}-{idx}");
            if !self.config.ducking.iter().any(|r| r.id == candidate) {
                return candidate;
            }
            idx += 1;
        }
    }

    pub fn add_ducking_rule(&mut self, rule: SidechainDuckingConfig) -> Result<(), EngineError> {
        let next = edit::add_ducking_rule(&self.config, rule)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    pub fn update_ducking_rule(
        &mut self,
        id: &str,
        update: DuckingRuleUpdate,
    ) -> Result<(), EngineError> {
        let next = edit::set_ducking_rule(&self.config, id, update)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let index = self.resolve_ducking_rule_index(id).or_else(|| {
            next.ducking
                .iter()
                .take(MAX_DUCKING_RULES)
                .position(|r| r.id == id)
        });
        let norm = next.normalized();
        let compiled_rule = index.and_then(|idx| compile_ducking_rules(&norm).into_iter().nth(idx));
        self.config = next;
        self.mark_dirty();
        if let (Some(index), Some(rule)) = (index, compiled_rule) {
            self.dispatch_command(EngineCommand::SetDuckingRule { index, rule })?;
        }
        Ok(())
    }

    fn resolve_ducking_rule_index(&self, id: &str) -> Option<usize> {
        if let Some(rt) = &self.runtime {
            return rt.ducking_rule_index(id);
        }
        self.config
            .ducking
            .iter()
            .take(MAX_DUCKING_RULES)
            .position(|r| r.id == id)
    }

    pub fn set_ducking_rule_enabled(&mut self, id: &str, enabled: bool) -> Result<(), EngineError> {
        let next = edit::set_ducking_rule_enabled(&self.config, id, enabled)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let index = self.resolve_ducking_rule_index(id).or_else(|| {
            next.ducking
                .iter()
                .take(MAX_DUCKING_RULES)
                .position(|r| r.id == id)
        });
        self.config = next;
        self.mark_dirty();
        if let Some(index) = index {
            self.dispatch_command(EngineCommand::SetDuckingRuleEnabled { index, enabled })?;
        }
        Ok(())
    }

    pub fn remove_ducking_rule(&mut self, id: &str) -> Result<(), EngineError> {
        let next = edit::remove_ducking_rule(&self.config, id)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Returns whether an asynchronous monitor-device driver restart is in progress.
    #[must_use]
    pub fn is_monitor_device_switch_in_progress(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.monitor_switch_rx.is_some()
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }

    /// Polls a background monitor-device driver restart and restores `io_driver` on completion.
    pub fn poll_monitor_device_switch(&mut self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            let Some(rx) = &self.monitor_switch_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(outcome) => {
                    self.monitor_switch_rx = None;
                    self.backend_warnings.extend(outcome.warnings);
                    if let Some(graph) = outcome.restored_graph
                        && let Some(rt) = &mut self.runtime
                    {
                        rt.restore_graph(graph);
                    }
                    if self.monitor_switch_pending_restart && self.runtime.is_some() {
                        self.monitor_switch_pending_restart = false;
                        self.spawn_monitor_driver_restart(outcome.driver);
                    } else {
                        self.monitor_switch_pending_restart = false;
                        let callbacks =
                            voxid::io::AudioIoDriver::stats(&outcome.driver).callbacks_processed;
                        self.io_stall_monitor.reset(
                            current_coreaudio_restart_generation(),
                            callbacks,
                            Instant::now(),
                        );
                        self.io_driver = Some(outcome.driver);
                    }
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.monitor_switch_rx = None;
                    self.monitor_switch_pending_restart = false;
                    true
                }
            }
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn poll_io_stall_recovery(&mut self) {
        if self.runtime.is_none()
            || self.monitor_switch_rx.is_some()
            || self.pending_buffer_switch.is_some()
        {
            return;
        }
        let Some(driver) = self.io_driver.as_ref() else {
            return;
        };
        let stats = voxid::io::AudioIoDriver::stats(driver);
        let generation = current_coreaudio_restart_generation();
        if self.io_stall_monitor.evaluate(
            stats.clock_mode,
            stats.callbacks_processed,
            generation,
            Instant::now(),
            false,
        ) {
            self.restart_io_driver_async();
        }
    }

    #[cfg(target_os = "linux")]
    fn current_virtual_device_ids(
        &self,
    ) -> std::collections::BTreeMap<
        (voxid::backend::DeviceDirection, String),
        voxid::backend::DeviceId,
    > {
        self.runtime
            .as_ref()
            .map(|rt| rt.virtual_backend_device_ids().clone())
            .unwrap_or_default()
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn spawn_monitor_driver_restart(&mut self, mut driver: voxid::io::PlatformAudioIoDriver) {
        if let Some(ref arena) = self.virtual_shm_arena {
            driver.set_virtual_shm_arena(Arc::clone(arena));
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(ref arena) = self.virtual_ring_arena {
                driver.set_virtual_ring_arena(Arc::clone(arena));
            }
            driver.set_virtual_device_ids(self.current_virtual_device_ids());
        }
        let config_snapshot = self.config.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.monitor_switch_rx = Some(rx);
        std::thread::spawn(move || {
            let mut warnings = Vec::new();
            let mut restored_graph = None;
            if let Ok(Some(graph)) = voxid::io::AudioIoDriver::stop(&mut driver) {
                #[cfg(target_os = "macos")]
                let device_ready = voxid::io_macos::wait_for_default_output_device().is_some();
                #[cfg(not(target_os = "macos"))]
                let device_ready = true;

                if device_ready {
                    restored_graph = start_driver_with_fallback(
                        &mut driver,
                        graph,
                        &config_snapshot,
                        "monitor device switch driver restart",
                        &mut warnings,
                    );
                } else {
                    warnings.push(
                        "coreaudiod restart wait timed out; falling back to timer mode".to_string(),
                    );
                    if let Err((unrecovered, fb_err)) =
                        driver.start_timer_fallback(graph, &config_snapshot)
                    {
                        warnings.push(format!(
                            "coreaudiod restart timer fallback failed ({fb_err})"
                        ));
                        restored_graph = Some(unrecovered);
                    }
                    warnings.extend(driver.take_warnings());
                }
            }
            let _ = tx.send(MonitorSwitchOutcome {
                driver,
                restored_graph,
                warnings,
            });
        });
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn wait_for_monitor_device_switch(&mut self) {
        if let Some(rx) = self.monitor_switch_rx.take() {
            self.monitor_switch_pending_restart = false;
            if let Ok(outcome) = rx.recv() {
                self.backend_warnings.extend(outcome.warnings);
                if let Some(graph) = outcome.restored_graph
                    && let Some(rt) = &mut self.runtime
                {
                    rt.restore_graph(graph);
                }
                let callbacks =
                    voxid::io::AudioIoDriver::stats(&outcome.driver).callbacks_processed;
                self.io_stall_monitor.reset(
                    current_coreaudio_restart_generation(),
                    callbacks,
                    Instant::now(),
                );
                self.io_driver = Some(outcome.driver);
            }
        }
    }

    pub fn set_monitor_device(&mut self, device: Option<String>) -> Result<(), EngineError> {
        self.config.monitor_device = device.clone();
        self.mark_dirty();
        let res = self.dispatch_command(EngineCommand::SetMonitorDevice(device));
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.runtime.is_some() {
            if let Some(driver) = self.io_driver.take() {
                self.spawn_monitor_driver_restart(driver);
            } else if self.monitor_switch_rx.is_some() {
                self.monitor_switch_pending_restart = true;
            }
        }
        res
    }

    /// ドライバ導入または更新後に、メインスレッドをブロックせず `io_driver` を再起動する。
    pub fn restart_io_driver_async(&mut self) {
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.runtime.is_some() {
            if let Some(driver) = self.io_driver.take() {
                self.spawn_monitor_driver_restart(driver);
            } else if self.monitor_switch_rx.is_some() {
                self.monitor_switch_pending_restart = true;
            }
        } else if self.mode == RuntimeMode::AttachedClient {
            let _ = self.send_attached_request(&IpcRequest::ReloadConfig);
        }
    }

    /// Returns `true` when an in-process `io_driver` is currently held by the bridge.
    #[must_use]
    pub const fn has_io_driver(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.io_driver.is_some()
        }
        #[cfg(target_os = "windows")]
        {
            self.windows_io_driver.is_some()
        }
        #[cfg(not(any(all(unix, not(target_family = "wasm")), target_os = "windows")))]
        {
            false
        }
    }

    /// Returns the active `IoClockMode` of the in-process `io_driver`, if held.
    #[must_use]
    pub fn io_clock_mode(&self) -> Option<voxid::io::IoClockMode> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.io_driver
                .as_ref()
                .map(|d| voxid::io::AudioIoDriver::stats(d).clock_mode)
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
    }

    /// Test helper to backdate the I/O stall monitor progress timestamp (ADR 0124).
    #[doc(hidden)]
    pub fn backdate_io_stall_for_test(&mut self, elapsed: std::time::Duration) {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if let Some(driver) = self.io_driver.as_ref() {
                self.io_stall_monitor.last_callbacks_processed =
                    voxid::io::AudioIoDriver::stats(driver).callbacks_processed;
            }
            self.io_stall_monitor.last_progress_at = Instant::now() - elapsed;
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            let _ = elapsed;
        }
    }

    /// Returns `true` while a background `io_driver` restart is in flight.
    #[must_use]
    pub const fn is_io_driver_restarting(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.monitor_switch_rx.is_some()
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }

    /// Returns `true` when another restart is queued behind an in-flight restart.
    #[must_use]
    pub const fn is_monitor_switch_pending_restart(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.monitor_switch_pending_restart
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }

    /// Replaces the [`AudioSourceCatalog`] implementation (useful for mock testing).
    pub fn set_catalog(&mut self, catalog: Box<dyn AudioSourceCatalog>) {
        self.catalog = catalog;
        self.last_catalog = None;
    }

    /// Returns the most recently fetched [`CatalogSnapshot`], if any.
    #[must_use]
    pub const fn catalog_snapshot(&self) -> Option<&CatalogSnapshot> {
        self.last_catalog.as_ref()
    }

    /// Refreshes and caches the [`CatalogSnapshot`] from the engine IPC or local catalog.
    pub fn refresh_catalog(&mut self) -> Result<CatalogSnapshot, EngineError> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient
            && let Ok(IpcResponse::Catalog(snap)) =
                self.send_attached_request(&IpcRequest::CatalogList)
        {
            self.last_catalog = Some(snap.clone());
            return Ok(snap);
        }
        let snap = self
            .catalog
            .snapshot()
            .map_err(|e| EngineError::Ipc(e.to_string()))?;
        self.last_catalog = Some(snap.clone());
        Ok(snap)
    }

    /// Validates catalog capability support and adds a typed input source.
    pub fn add_input_from_source(
        &mut self,
        id: &str,
        name: &str,
        source_kind: InputSourceKind,
        driver_device: Option<String>,
        app_selector: Option<AppAudioSelector>,
    ) -> Result<(), EngineError> {
        let snap = match self.last_catalog.clone() {
            Some(s) => s,
            None => self.refresh_catalog()?,
        };
        let next = add_input_from_catalog(
            &self.config,
            &snap,
            id,
            name,
            source_kind,
            driver_device,
            app_selector,
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Validates catalog capability support and adds a typed output target.
    pub fn add_output_from_target(
        &mut self,
        id: &str,
        name: &str,
        target_kind: OutputTargetKind,
        driver_device: Option<String>,
    ) -> Result<(), EngineError> {
        let snap = match self.last_catalog.clone() {
            Some(s) => s,
            None => self.refresh_catalog()?,
        };
        let next =
            add_output_from_catalog(&self.config, &snap, id, name, target_kind, driver_device)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    pub fn add_input_device(&mut self, id: &str, name: &str) -> Result<(), EngineError> {
        let next = edit::add_device(&self.config, DeviceKind::Input, id, name)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Resolves a UI [`ChannelId`] to `(device_id, is_input)`.
    #[must_use]
    pub fn resolve_channel_device(&self, cid: ChannelId) -> Option<(&str, bool)> {
        if let Some(out_idx) = cid.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) {
            self.config
                .outputs
                .get(out_idx as usize)
                .map(|o| (o.id.as_str(), false))
        } else {
            self.config
                .inputs
                .get(cid.0 as usize)
                .map(|i| (i.id.as_str(), true))
        }
    }

    /// Adds a loop (`LoopAudio`) or one-shot (`OneShotAudio`) file audio source.
    pub fn add_file_audio_input(
        &mut self,
        id: &str,
        name: &str,
        source_kind: InputSourceKind,
        path: &str,
        auto_play: bool,
    ) -> Result<(), EngineError> {
        let next = edit::add_file_audio_input(&self.config, id, name, source_kind, path, auto_play)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Returns `base_dir(&self.config_path)`, the asset library including the effective
    /// recording directory, and scan depth options (ADR 0070).
    #[must_use]
    pub fn asset_scan_spec(&self) -> (Option<PathBuf>, AudioAssetLibraryConfig, AssetScanOptions) {
        let base_dir = {
            #[cfg(all(unix, not(target_family = "wasm")))]
            {
                Some(vfs::base_dir(&self.config_path).to_path_buf())
            }
            #[cfg(not(all(unix, not(target_family = "wasm"))))]
            {
                None
            }
        };
        let library = self.asset_library_with_recording_dir();
        let mut options = AssetScanOptions::default();

        let output_dir_unset = self
            .config
            .recording
            .output_dir
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty);
        if output_dir_unset {
            let rec_dir = self.effective_recording_dir();
            let rec_norm = normalize_asset_path(&rec_dir.to_string_lossy());
            let explicitly_listed = self.config.assets.asset_dirs.recorded.iter().any(|dir| {
                let trimmed = dir.trim();
                if trimmed.is_empty() {
                    return false;
                }
                let p = Path::new(trimmed);
                let resolved = if p.is_absolute() {
                    p.to_path_buf()
                } else if let Some(root) = base_dir.as_deref() {
                    let root_path: &std::path::Path = root;
                    root_path.join(p)
                } else {
                    p.to_path_buf()
                };
                normalize_asset_path(&resolved.to_string_lossy()) == rec_norm
            });
            if !explicitly_listed {
                options.shallow_recorded_dirs.push(rec_norm);
            }
        }

        (base_dir, library, options)
    }

    /// Scans configured asset directories and manual entries into an [`AudioAssetCatalog`] (ADR 0019, ADR 0026, ADR 0070).
    #[must_use]
    pub fn scan_audio_assets(&self) -> AudioAssetCatalog {
        let (base_dir, library, options) = self.asset_scan_spec();
        AudioAssetCatalog::scan_from_config_dir(base_dir.as_deref(), &library, &options)
    }

    /// Non-destructively copies externally dropped audio files into `category` (ADR 0020, ADR 0126).
    #[cfg(not(target_family = "wasm"))]
    pub fn import_external_assets(
        &self,
        category: AudioAssetCategory,
        source_paths: &[PathBuf],
    ) -> Result<vfs::AssetImportReport, EngineError> {
        vfs::import_external_assets(
            &self.config_path,
            &self.config.assets.asset_dirs,
            category,
            source_paths,
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))
    }

    /// Registers a manual audio asset entry in `config.toml` without disturbing active audio (ADR 0019).
    pub fn register_manual_asset(
        &mut self,
        name: &str,
        path: &str,
        category: AudioAssetCategory,
    ) -> Result<(), EngineError> {
        let next = edit::register_manual_asset(&self.config, name, path, category)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.persist_metadata_only(next)
    }

    /// Unregisters a manual audio asset entry from `config.toml` without disturbing active audio (ADR 0019).
    pub fn unregister_manual_asset(&mut self, path: &str) -> Result<(), EngineError> {
        let next = edit::unregister_manual_asset(&self.config, path)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.persist_metadata_only(next)
    }

    /// Adds a file audio input from a catalog asset entry, validating the audio file before mutating state (ADR 0019, ADR 0126).
    pub fn add_file_audio_input_from_asset(
        &mut self,
        asset: &AudioAssetEntry,
        group_id: Option<&str>,
        loop_override: Option<bool>,
    ) -> Result<String, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            SymphoniaAudioDecoder.decode_stereo_48khz(Path::new(&asset.path))?;
        }
        let (source_kind, auto_play) = resolve_drop_source_kind(asset.category, loop_override);
        let (id, _) = self.next_unique_input_id();
        let mut next = edit::add_file_audio_input(
            &self.config,
            &id,
            &asset.name,
            source_kind,
            &asset.path,
            auto_play,
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if let Some(gid) = group_id {
            next = edit::assign_device_group(&next, Some(DeviceKind::Input), &id, Some(gid))
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        }
        self.apply_structural_config(next)?;
        Ok(id)
    }

    /// Adds an `SeQueue` input channel, creating a new `SeQueueConfig` when `queue_id` is `None` or unconfigured (ADR 0076).
    pub fn add_se_queue_input(
        &mut self,
        queue_id: Option<&str>,
        name: Option<&str>,
    ) -> Result<String, EngineError> {
        let (resolved_id, resolved_name) = match queue_id {
            Some(id) => {
                let fallback = self
                    .config
                    .se_queues
                    .iter()
                    .find(|q| q.id == id)
                    .map(|q| q.name.as_str())
                    .unwrap_or(id);
                (id.to_string(), name.unwrap_or(fallback).to_string())
            }
            None => {
                let (gen_id, gen_name) = self.next_unique_se_queue_id();
                (gen_id, name.map_or(gen_name, str::to_string))
            }
        };
        let max_queue_len = self
            .config
            .se_queues
            .iter()
            .find(|q| q.id == resolved_id)
            .map_or(DEFAULT_SE_QUEUE_CAPACITY, |q| q.max_queue_len);
        let next =
            edit::add_se_queue_input(&self.config, &resolved_id, &resolved_name, max_queue_len)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)?;
        Ok(resolved_id)
    }

    /// Registers an audio asset as an SE pad button, resolving or creating an enabled `SeQueue` input (ADR 0076).
    pub fn add_se_button_from_asset(
        &mut self,
        asset: &AudioAssetEntry,
        preferred_queue_id: Option<&str>,
    ) -> Result<SeButtonConfig, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            SymphoniaAudioDecoder.decode_stereo_48khz(Path::new(&asset.path))?;
        }

        let mut next = self.config.clone();
        let target_queue_id = if let Some(qid) = preferred_queue_id
            && self.config.se_queues.iter().any(|q| q.id == qid)
            && self.config.is_se_queue_input_enabled(qid)
        {
            qid.to_string()
        } else if let Some(q) = self
            .config
            .se_queues
            .iter()
            .find(|q| self.config.is_se_queue_input_enabled(&q.id))
        {
            q.id.clone()
        } else if let Some(unlinked) = self.unlinked_se_queues().into_iter().next() {
            next = edit::add_se_queue_input(
                &next,
                &unlinked.id,
                &unlinked.name,
                unlinked.max_queue_len,
            )
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            unlinked.id
        } else {
            let (new_qid, new_qname) = self.next_unique_se_queue_id();
            next = edit::add_se_queue_input(&next, &new_qid, &new_qname, DEFAULT_SE_QUEUE_CAPACITY)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            new_qid
        };

        let btn_id = self.next_unique_se_button_id(&asset.name);
        let label = if asset.name.trim().is_empty() {
            btn_id.clone()
        } else {
            asset.name.clone()
        };
        let button = SeButtonConfig {
            id: btn_id,
            label,
            queue_id: target_queue_id,
            asset_path: asset.path.clone(),
            shortcut: None,
        };
        next = edit::add_se_button(&next, button.clone())
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)?;
        Ok(button)
    }

    #[doc(hidden)]
    pub fn apply_structural_config_for_test(
        &mut self,
        next: VoxidConfig,
    ) -> Result<(), EngineError> {
        self.apply_structural_config(next)
    }

    /// Switches a file audio input between loop (`LoopAudio`) and one-shot (`OneShotAudio`) mode (ADR 0019).
    pub fn set_file_playback_loop_enabled(
        &mut self,
        id: &str,
        loop_enabled: bool,
    ) -> Result<(), EngineError> {
        let next = edit::set_file_playback_loop_enabled(&self.config, id, loop_enabled)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)?;
        self.set_loop_playing(id, loop_enabled)
    }

    /// Triggers playback from frame 0 for a file audio input (`OneShotAudio` or `LoopAudio`).
    pub fn trigger_one_shot(&mut self, id: &str) -> Result<(), EngineError> {
        if let Some(rt) = &mut self.runtime {
            let Some(input_id) = rt.input_id(id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            return rt.send_command(EngineCommand::TriggerOneShot { id: input_id });
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self
                .send_attached_request(&IpcRequest::InputTrigger { id: id.to_string() })?
            {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    /// Stops playback for a file audio input (`OneShotAudio` or `LoopAudio`).
    pub fn stop_file_source(&mut self, id: &str) -> Result<(), EngineError> {
        if let Some(rt) = &mut self.runtime {
            let Some(input_id) = rt.input_id(id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            return rt.send_command(EngineCommand::StopFileSource { id: input_id });
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self
                .send_attached_request(&IpcRequest::InputStop { id: id.to_string() })?
            {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    fn ensure_bgm_deck_enabled(&self) -> Result<(), EngineError> {
        if !self.config.has_enabled_loop_audio_input() {
            return Err(EngineError::InvalidConfig(
                "no enabled LoopAudio input configured for BGM deck".to_string(),
            ));
        }
        Ok(())
    }

    fn ensure_loop_audio_track_enabled(&self, track_id: &str) -> Result<(), EngineError> {
        if !self.config.is_loop_audio_input_enabled(track_id) {
            return Err(EngineError::InvalidConfig(format!(
                "BGM track `{track_id}` is disabled or not a LoopAudio input"
            )));
        }
        Ok(())
    }

    fn ensure_se_queue_enabled(&self, queue_id: &str) -> Result<(), EngineError> {
        if !self.config.is_se_queue_input_enabled(queue_id) {
            return Err(EngineError::InvalidConfig(format!(
                "no enabled SeQueue input configured for queue `{queue_id}`"
            )));
        }
        Ok(())
    }

    /// Starts or resumes BGM deck playback and persists active track/mode/fade settings (ADR 0041).
    pub fn bgm_play(
        &mut self,
        track_id: Option<&str>,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    ) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        if let Some(id) = track_id {
            self.ensure_loop_audio_track_enabled(id)?;
        }
        if let Some(id) = track_id {
            self.config.bgm_deck.active_track_id = Some(id.to_string());
        }
        if let Some(m) = mode {
            self.config.bgm_deck.transition_mode = m;
        }
        if let Some(sec) = fade_seconds {
            self.config.bgm_deck.fade_seconds = BgmDeckConfig::clamp_fade_seconds(sec);
        }
        if let Some(rt) = &mut self.runtime {
            rt.bgm_play(track_id, mode, fade_seconds)?;
            self.config.bgm_deck = rt.config().bgm_deck.clone();
            self.mark_dirty();
            return Ok(());
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            match self.send_attached_request(&IpcRequest::BgmPlay {
                track_id: track_id.map(str::to_string),
                mode,
                fade_seconds,
            })? {
                IpcResponse::Ok => {}
                IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                _ => {}
            }
        }
        self.mark_dirty();
        Ok(())
    }

    /// Stops BGM deck playback (instant or fade out) (ADR 0041).
    pub fn bgm_stop(
        &mut self,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    ) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        if let Some(rt) = &mut self.runtime {
            return rt.bgm_stop(mode, fade_seconds);
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::BgmStop { mode, fade_seconds })? {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    /// Switches the active BGM track and persists config (ADR 0041).
    pub fn bgm_switch(
        &mut self,
        track_id: &str,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    ) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        self.ensure_loop_audio_track_enabled(track_id)?;
        self.config.bgm_deck.active_track_id = Some(track_id.to_string());
        if let Some(m) = mode {
            self.config.bgm_deck.transition_mode = m;
        }
        if let Some(sec) = fade_seconds {
            self.config.bgm_deck.fade_seconds = BgmDeckConfig::clamp_fade_seconds(sec);
        }
        if let Some(rt) = &mut self.runtime {
            rt.bgm_switch(track_id, mode, fade_seconds)?;
            self.config.bgm_deck = rt.config().bgm_deck.clone();
            self.mark_dirty();
            return Ok(());
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            match self.send_attached_request(&IpcRequest::BgmSwitch {
                track_id: track_id.to_string(),
                mode,
                fade_seconds,
            })? {
                IpcResponse::Ok => {}
                IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                _ => {}
            }
        }
        self.mark_dirty();
        Ok(())
    }

    /// Sets the BGM fade duration (clamped to `0.1..=10.0`s) and persists config (ADR 0041).
    pub fn bgm_set_fade(&mut self, fade_seconds: f32) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        let clamped = BgmDeckConfig::clamp_fade_seconds(fade_seconds);
        self.config.bgm_deck.fade_seconds = clamped;
        if let Some(rt) = &mut self.runtime {
            rt.bgm_set_fade(clamped)?;
            self.config.bgm_deck = rt.config().bgm_deck.clone();
            self.mark_dirty();
            return Ok(());
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            match self.send_attached_request(&IpcRequest::BgmSetFade {
                fade_seconds: clamped,
            })? {
                IpcResponse::Ok => {}
                IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                _ => {}
            }
        }
        self.mark_dirty();
        Ok(())
    }

    /// Sets the BGM transition mode (`Instant` or `Fade`) and persists config (ADR 0041).
    pub fn bgm_set_transition_mode(&mut self, mode: BgmTransitionMode) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        self.config.bgm_deck.transition_mode = mode;
        self.mark_dirty();
        Ok(())
    }

    /// Enqueues an SE clip onto `queue_id` by button id or asset path (ADR 0041).
    pub fn se_enqueue(
        &mut self,
        queue_id: &str,
        button_or_asset_id: &str,
    ) -> Result<(), EngineError> {
        self.ensure_se_queue_enabled(queue_id)?;
        if let Some(rt) = &mut self.runtime {
            return rt.se_enqueue(queue_id, button_or_asset_id);
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::SeEnqueue {
                queue_id: queue_id.to_string(),
                button_or_asset_id: button_or_asset_id.to_string(),
            })? {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    /// Clears queued waiting SE items in `queue_id` (ADR 0041).
    pub fn se_clear_queue(&mut self, queue_id: &str) -> Result<(), EngineError> {
        self.ensure_se_queue_enabled(queue_id)?;
        if let Some(rt) = &mut self.runtime {
            return rt.se_clear_queue(queue_id);
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::SeClearQueue {
                queue_id: queue_id.to_string(),
            })? {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    /// Returns live SE queue status entries (active + queued counts) (ADR 0041).
    pub fn se_queue_status(
        &self,
        queue_id: Option<&str>,
    ) -> Result<Vec<SeQueueStatusEntry>, EngineError> {
        if let Some(rt) = &self.runtime {
            return rt.se_queue_status(queue_id);
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::SeQueueStatus {
                queue_id: queue_id.map(str::to_string),
            })? {
                IpcResponse::SeQueueStatus(entries) => Ok(entries),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(Vec::new()),
            };
        }
        Ok(self
            .config
            .se_queues
            .iter()
            .filter(|q| queue_id.is_none_or(|id| id == q.id))
            .map(|q| SeQueueStatusEntry {
                queue_id: q.id.clone(),
                name: q.name.clone(),
                active: 0,
                queued: 0,
                capacity: q.max_queue_len,
                rejected: 0,
            })
            .collect())
    }

    /// Starts or stops loop playback for a `LoopAudio` input.
    pub fn set_loop_playing(&mut self, id: &str, playing: bool) -> Result<(), EngineError> {
        if let Some(rt) = &mut self.runtime {
            let Some(input_id) = rt.input_id(id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            return rt.send_command(EngineCommand::SetLoopPlaying {
                id: input_id,
                playing,
            });
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::InputLoopPlay {
                id: id.to_string(),
                playing,
            })? {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    pub fn add_output_device(&mut self, id: &str, name: &str) -> Result<(), EngineError> {
        let next = edit::add_device(&self.config, DeviceKind::Output, id, name)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    pub fn remove_device(&mut self, id: &str) -> Result<(), EngineError> {
        let next = edit::remove_device(&self.config, None, id)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    pub fn add_group_with_kind(
        &mut self,
        id: &str,
        name: &str,
        kind: GroupKind,
    ) -> Result<(), EngineError> {
        let next = edit::create_group(&self.config, id, name, kind)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    pub fn add_group(&mut self, id: &str, name: &str) -> Result<(), EngineError> {
        self.add_group_with_kind(id, name, GroupKind::Dca)
    }

    pub fn remove_group(&mut self, id: &str) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        let before = next.groups.len();
        next.groups.retain(|g| g.id != id);
        if next.groups.len() == before {
            return Err(EngineError::InvalidConfig(format!("unknown group `{id}`")));
        }
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Attaches the platform default OS virtual audio device backend when running
    /// on Linux (PipeWire) or Windows (`WindowsVirtualAudioBackend`).
    pub fn attach_default_virtual_backend(&mut self) {
        #[cfg(target_os = "linux")]
        {
            let (backend, warning) = voxid_pipewire::linux::PipeWireBackend::open_default();
            if let Some(w) = warning {
                self.backend_warnings.push(w);
            }
            self.attach_virtual_backend(Box::new(backend));
        }
        #[cfg(target_os = "windows")]
        {
            let (backend, warning) = voxid::backend::WindowsVirtualAudioBackend::open_default();
            if let Some(w) = warning {
                self.backend_warnings.push(w);
            }
            self.attach_virtual_backend(Box::new(backend));
        }
    }

    /// Attaches an OS virtual audio device backend to the embedded runtime (non-audio thread).
    pub fn attach_virtual_backend(&mut self, backend: Box<dyn voxid::backend::AudioBackend>) {
        if let Some(rt) = &mut self.runtime {
            rt.attach_virtual_backend(backend);
            self.backend_warnings.extend(rt.take_backend_warnings());
        }
    }

    /// Drains non-fatal OS virtual device and audio driver warnings (ADR 0111, ADR 0192).
    pub fn take_warnings(&mut self) -> Vec<String> {
        if let Some(rt) = &mut self.runtime {
            self.backend_warnings.extend(rt.take_backend_warnings());
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        if let Some(driver) = &mut self.io_driver {
            self.backend_warnings.extend(driver.take_warnings());
        }
        #[cfg(target_os = "windows")]
        if let Some(driver) = &mut self.windows_io_driver {
            self.backend_warnings.extend(driver.take_warnings());
        }
        let warnings = core::mem::take(&mut self.backend_warnings);
        for w in &warnings {
            crate::degraded::push_recent_io_warning(&mut self.recent_io_warnings, w.clone());
        }
        warnings
    }

    /// Returns the cached `IoDiagnosticsSnapshot` retrieved from an attached daemon, if any (ADR 0192).
    #[must_use]
    pub fn cached_io_diagnostics(&self) -> Option<&voxid::engine::IoDiagnosticsSnapshot> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.last_attached_io_diagnostics.as_ref()
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
    }

    /// Returns `true` when the last `IpcRequest::IoDiagnostics` attempt failed over IPC (ADR 0192).
    #[must_use]
    pub const fn io_diagnostics_unavailable_over_ipc(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.io_diagnostics_unavailable_over_ipc
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }

    /// Returns the non-destructive local or cached `IoDiagnosticsSnapshot` without issuing IPC (ADR 0192).
    #[must_use]
    pub fn local_io_diagnostics_snapshot(&self) -> Option<voxid::engine::IoDiagnosticsSnapshot> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if self.mode == RuntimeMode::AttachedClient {
                return self.last_attached_io_diagnostics.clone();
            }
            if let Some(driver) = &self.io_driver {
                use voxid::io::AudioIoDriver;
                let stats = driver.stats();
                return Some(voxid::engine::IoDiagnosticsSnapshot {
                    clock_mode: stats.clock_mode,
                    faulted_slots: stats.faulted_slots,
                    recent_warnings: self.recent_io_warnings.iter().cloned().collect(),
                    capture_stream_metrics: driver.capture_stream_metrics().to_vec(),
                });
            }
            if !self.recent_io_warnings.is_empty() {
                return Some(voxid::engine::IoDiagnosticsSnapshot {
                    recent_warnings: self.recent_io_warnings.iter().cloned().collect(),
                    ..Default::default()
                });
            }
            None
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            if !self.recent_io_warnings.is_empty() {
                Some(voxid::engine::IoDiagnosticsSnapshot {
                    recent_warnings: self.recent_io_warnings.iter().cloned().collect(),
                    ..Default::default()
                })
            } else {
                None
            }
        }
    }

    /// Refreshes the cached `IoDiagnosticsSnapshot` from the attached daemon (or local driver) (ADR 0192).
    pub fn refresh_io_diagnostics(&mut self) -> Option<voxid::engine::IoDiagnosticsSnapshot> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::IoDiagnostics) {
                Ok(IpcResponse::IoDiagnostics(snap)) => {
                    self.recent_io_warnings.clear();
                    for w in &snap.recent_warnings {
                        crate::degraded::push_recent_io_warning(
                            &mut self.recent_io_warnings,
                            w.clone(),
                        );
                    }
                    self.io_diagnostics_unavailable_over_ipc = false;
                    self.last_attached_io_diagnostics = Some(snap.clone());
                    Some(snap)
                }
                Ok(_) | Err(_) => {
                    self.last_attached_io_diagnostics = None;
                    self.io_diagnostics_unavailable_over_ipc = true;
                    None
                }
            };
        }
        self.local_io_diagnostics_snapshot()
    }

    /// Clears retained recent I/O warnings after a verified healthy recovery (ADR 0192).
    pub fn clear_recent_io_warnings(&mut self) {
        self.recent_io_warnings.clear();
        #[cfg(all(unix, not(target_family = "wasm")))]
        if let Some(diag) = &mut self.last_attached_io_diagnostics {
            diag.recent_warnings.clear();
        }
    }

    /// Returns a snapshot of retained recent I/O warnings (ADR 0192).
    #[must_use]
    pub fn recent_io_warnings(&self) -> Vec<String> {
        self.recent_io_warnings.iter().cloned().collect()
    }

    /// Collects secrets used to redact diagnostic text and clipboard summaries (ADR 0182, ADR 0192).
    #[must_use]
    pub fn diagnostic_redaction_secrets(&self) -> Vec<String> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        let generated_token = self
            .local_bridge
            .as_ref()
            .map(LocalBridgeServer::auth_token);
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        let generated_token: Option<&str> = None;
        voxid::diagnostics::collect_config_secrets(&self.config, generated_token)
    }

    /// Returns `true` when the embedded audio driver (or cached `AttachedClient` diagnostics)
    /// has faulted capture slots or fell back to `TimerFallback` despite physical outputs being
    /// configured (ADR 0111, ADR 0192). Never issues synchronous IPC.
    #[must_use]
    pub fn is_audio_degraded(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if let Some(driver) = &self.io_driver {
                use voxid::io::AudioIoDriver;
                let stats = driver.stats();
                if stats.faulted_slots > 0 {
                    return true;
                }
                if stats.clock_mode == voxid::ui_state::IoClockMode::TimerFallback {
                    let planned =
                        voxid::io::select_clock_plan_with_resolver(&self.config, |_| None);
                    if planned.mode != voxid::ui_state::IoClockMode::TimerFallback {
                        return true;
                    }
                }
                return false;
            }
            if self.mode == RuntimeMode::AttachedClient {
                let planned_mode =
                    voxid::io::select_clock_plan_with_resolver(&self.config, |_| None).mode;
                let cached_status = self
                    .last_attached_status
                    .lock()
                    .ok()
                    .and_then(|g| g.clone());
                let is_running = cached_status.as_ref().is_some_and(|s| s.running);
                if let Some(diag) = &self.last_attached_io_diagnostics {
                    if diag.faulted_slots > 0 {
                        return true;
                    }
                    if is_running
                        && diag.clock_mode == voxid::ui_state::IoClockMode::TimerFallback
                        && planned_mode != voxid::ui_state::IoClockMode::TimerFallback
                    {
                        return true;
                    }
                }
                if let Some(status) = cached_status
                    && status.running
                    && status.clock_mode == voxid::ui_state::IoClockMode::TimerFallback
                    && planned_mode != voxid::ui_state::IoClockMode::TimerFallback
                {
                    return true;
                }
            }
        }
        false
    }

    /// Returns `true` when the embedded `PlatformAudioIoDriver` or cached `AttachedClient`
    /// daemon state is currently running in `TimerFallback` mode (ADR 0192).
    #[must_use]
    pub fn is_timer_fallback_active(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if let Some(driver) = &self.io_driver {
                return driver.uses_timer_thread();
            }
            if self.mode == RuntimeMode::AttachedClient {
                let cached_status = self
                    .last_attached_status
                    .lock()
                    .ok()
                    .and_then(|g| g.clone());
                if cached_status.as_ref().is_some_and(|s| !s.running) {
                    return false;
                }
                if let Some(diag) = &self.last_attached_io_diagnostics
                    && diag.clock_mode == voxid::ui_state::IoClockMode::TimerFallback
                {
                    return true;
                }
                if let Some(status) = cached_status
                    && status.running
                    && status.clock_mode == voxid::ui_state::IoClockMode::TimerFallback
                {
                    return true;
                }
            }
            false
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }

    /// Renames the device mapped to `cid`, persists `config.toml`, and reloads the engine.
    pub fn rename_device(&mut self, cid: ChannelId, new_name: &str) -> Result<(), EngineError> {
        let id = self
            .channel_config_id(cid)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown channel `{}`", cid.0)))?;
        let kind = if cid.0 >= OUTPUT_CHANNEL_ID_OFFSET {
            DeviceKind::Output
        } else {
            DeviceKind::Input
        };
        let next = edit::rename_device(&self.config, Some(kind), &id, new_name)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Renames the group mapped to `gid`, persists `config.toml`, and reloads the engine.
    pub fn rename_group(&mut self, gid: GroupId, new_name: &str) -> Result<(), EngineError> {
        let id = self
            .group_config_id(gid)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown group `{}`", gid.0)))?;
        let next = edit::rename_group(&self.config, &id, new_name)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Assigns the channel mapped to `cid` to `gid` (or unassigns when `None`),
    /// persists `config.toml`, and reloads the engine.
    pub fn assign_device_group(
        &mut self,
        cid: ChannelId,
        gid: Option<GroupId>,
    ) -> Result<(), EngineError> {
        let device_id = self
            .channel_config_id(cid)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown channel `{}`", cid.0)))?;
        let kind = if cid.0 >= OUTPUT_CHANNEL_ID_OFFSET {
            DeviceKind::Output
        } else {
            DeviceKind::Input
        };
        let group_id =
            match gid {
                Some(g) => Some(self.group_config_id(g).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("unknown group `{}`", g.0))
                })?),
                None => None,
            };
        let next =
            edit::assign_device_group(&self.config, Some(kind), &device_id, group_id.as_deref())
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Reorders an input or output channel's UI display order and optionally updates its
    /// group membership without altering canonical `ChannelId` / `InputId` / `BusId` mappings
    /// (ADR 0078, ADR 0099).
    pub fn reorder_channel(
        &mut self,
        cid: ChannelId,
        placement: ReorderPlacement,
        target_group: Option<Option<GroupId>>,
    ) -> Result<ReorderChannelOutcome, EngineError> {
        let is_output = cid.0 >= OUTPUT_CHANNEL_ID_OFFSET;
        let direction = if is_output {
            DeviceKind::Output
        } else {
            DeviceKind::Input
        };
        let source_id = self
            .channel_config_id(cid)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown channel `{}`", cid.0)))?;
        let resolve_anchor = |anchor_cid: ChannelId| -> Result<String, EngineError> {
            if (anchor_cid.0 >= OUTPUT_CHANNEL_ID_OFFSET) != is_output {
                return Err(EngineError::InvalidConfig(format!(
                    "cannot anchor reorder on channel `{}` from opposite direction",
                    anchor_cid.0
                )));
            }
            self.channel_config_id(anchor_cid).ok_or_else(|| {
                EngineError::InvalidConfig(format!("unknown channel `{}`", anchor_cid.0))
            })
        };
        let target = match placement {
            ReorderPlacement::Top => ChannelReorderTarget::Top,
            ReorderPlacement::Bottom => ChannelReorderTarget::Bottom,
            ReorderPlacement::Before(anchor_cid) => {
                ChannelReorderTarget::Before(resolve_anchor(anchor_cid)?)
            }
            ReorderPlacement::After(anchor_cid) => {
                ChannelReorderTarget::After(resolve_anchor(anchor_cid)?)
            }
        };
        let target_group_id: Option<Option<String>> = match target_group {
            None => None,
            Some(None) => Some(None),
            Some(Some(gid)) => Some(Some(self.group_config_id(gid).ok_or_else(|| {
                EngineError::InvalidConfig(format!("unknown group `{}`", gid.0))
            })?)),
        };

        let next = edit::reorder_channel_and_group(
            &self.config,
            direction,
            &source_id,
            &target,
            target_group_id.as_ref().map(|o| o.as_deref()),
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        let order_changed = match direction {
            DeviceKind::Input => {
                self.config.effective_input_order() != next.effective_input_order()
            }
            DeviceKind::Output => {
                self.config.effective_output_order() != next.effective_output_order()
            }
        };
        let group_changed = self.config.groups != next.groups;
        if !order_changed && !group_changed {
            return Ok(ReorderChannelOutcome {
                changed: false,
                group_changed: false,
            });
        }

        if group_changed {
            self.apply_structural_config(next)?;
        } else {
            self.config = next.normalized();
            self.mark_dirty();
        }

        Ok(ReorderChannelOutcome {
            changed: true,
            group_changed,
        })
    }

    /// Reorders an input channel's UI display order and optionally updates its group
    /// membership without altering canonical `ChannelId` / `InputId` mappings (ADR 0078).
    pub fn reorder_input_channel(
        &mut self,
        cid: ChannelId,
        placement: ShellInputPlacement,
        target_group: Option<Option<GroupId>>,
    ) -> Result<ReorderInputOutcome, EngineError> {
        if cid.0 >= OUTPUT_CHANNEL_ID_OFFSET {
            return Err(EngineError::InvalidConfig(format!(
                "cannot reorder output channel `{}`",
                cid.0
            )));
        }
        self.reorder_channel(cid, placement, target_group)
    }

    pub fn switch_snapshot(&mut self, snapshot_id: &str) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        next.active_snapshot = Some(snapshot_id.to_string());
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if self.config.active_snapshot.as_deref() == Some(snapshot_id)
            && next.normalized() == self.config
        {
            return Ok(());
        }
        self.apply_structural_config(next)
    }

    /// Replaces `config.graph` atomically, validating and recompiling on success.
    pub fn set_graph(&mut self, graph: AudioGraphConfig) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        for input in &mut next.inputs {
            if let Some(node) = graph.nodes.iter().find(|n| {
                n.kind == voxid::config::GraphNodeKind::Input
                    && n.device_id.as_deref() == Some(input.id.as_str())
            }) {
                input.enabled = node.enabled;
            }
        }
        for output in &mut next.outputs {
            if let Some(node) = graph.nodes.iter().find(|n| {
                n.kind == voxid::config::GraphNodeKind::Output
                    && n.device_id.as_deref() == Some(output.id.as_str())
            }) {
                output.enabled = node.enabled;
            }
        }
        next.graph = Some(graph);
        self.structural_graph_swap_count = self.structural_graph_swap_count.wrapping_add(1);
        self.apply_structural_config(next)
    }

    /// Returns the number of structural graph swaps (`set_graph`) executed by this bridge.
    #[must_use]
    pub const fn structural_graph_swap_count(&self) -> u64 {
        self.structural_graph_swap_count
    }

    /// Returns cached voice conversion profiles.
    #[must_use]
    pub fn profiles(&self) -> &[VoiceProfileConfig] {
        &self.profiles
    }

    /// Returns the active voice conversion profile id, if any.
    #[must_use]
    pub fn active_profile_id(&self) -> Option<&str> {
        self.config.active_profile.as_deref()
    }

    /// Reloads `profiles/*.toml` from disk on native targets.
    pub fn refresh_profiles(&mut self) {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if let Ok(list) = vfs::list_profiles(&self.config_path) {
                self.profiles = list;
            }
        }
    }

    /// Creates a new plain-text voice profile (`profiles/<id>.toml`) and caches it.
    pub fn create_profile(
        &mut self,
        id: &str,
        name: Option<&str>,
        mode: VoiceTuningMode,
    ) -> Result<VoiceProfileConfig, EngineError> {
        if self.profiles.iter().any(|p| p.id == id) {
            return Err(EngineError::InvalidConfig(format!(
                "voice profile `{id}` already exists"
            )));
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            let path = vfs::profile_path(&self.config_path, id)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            if path.exists() {
                return Err(EngineError::InvalidConfig(format!(
                    "voice profile `{id}` already exists"
                )));
            }
        }
        let profile = edit::create_voice_profile(id, name, mode)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            vfs::save_profile(&self.config_path, &profile)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        }
        self.profiles.push(profile.clone());
        self.profiles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(profile)
    }

    /// Creates `profiles/<preset.id>.toml` if absent without overwriting an existing profile (ADR 0069).
    pub fn ensure_preset_profile(
        &mut self,
        preset: BuiltInVoicePreset,
    ) -> Result<VoiceProfileConfig, EngineError> {
        let id = preset.id();
        if let Some(existing) = self.profiles.iter().find(|p| p.id == id).cloned() {
            return Ok(existing);
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            let path = vfs::profile_path(&self.config_path, id)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            if path.exists() {
                let existing = vfs::load_profile(&self.config_path, id)
                    .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
                self.profiles.push(existing.clone());
                self.profiles.sort_by(|a, b| a.id.cmp(&b.id));
                return Ok(existing);
            }
        }
        let profile = edit::create_voice_profile_from_preset(preset, None, None)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            vfs::save_profile(&self.config_path, &profile)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        }
        self.profiles.push(profile.clone());
        self.profiles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(profile)
    }

    /// Ensures the built-in preset exists and switches `active_profile` to it (ADR 0069).
    pub fn activate_preset_profile(
        &mut self,
        preset: BuiltInVoicePreset,
    ) -> Result<VoiceProfileConfig, EngineError> {
        let _ = self.ensure_preset_profile(preset)?;
        self.switch_profile(preset.id())
    }

    /// Duplicates an existing voice profile to `new_id`.
    pub fn duplicate_profile(
        &mut self,
        source_id: &str,
        new_id: &str,
        new_name: Option<&str>,
    ) -> Result<VoiceProfileConfig, EngineError> {
        let source = self
            .profiles
            .iter()
            .find(|p| p.id == source_id)
            .cloned()
            .ok_or_else(|| {
                EngineError::InvalidConfig(format!("voice profile `{source_id}` not found"))
            })?;
        let mut cloned = edit::create_voice_profile(new_id, new_name, source.mode)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        cloned.description = source.description;
        cloned.params = source.params;
        cloned.target_f0_hz = source.target_f0_hz;
        cloned.baseline = source.baseline;
        cloned.stages = source.stages;
        cloned
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            vfs::save_profile(&self.config_path, &cloned)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        }
        self.profiles.push(cloned.clone());
        self.profiles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(cloned)
    }

    /// Renames an existing voice profile.
    pub fn rename_profile(
        &mut self,
        id: &str,
        new_name: &str,
    ) -> Result<VoiceProfileConfig, EngineError> {
        let current = self
            .profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| EngineError::InvalidConfig(format!("voice profile `{id}` not found")))?;
        let renamed = edit::rename_voice_profile(&current, new_name)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            vfs::save_profile(&self.config_path, &renamed)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        }
        if let Some(slot) = self.profiles.iter_mut().find(|p| p.id == id) {
            *slot = renamed.clone();
        }
        Ok(renamed)
    }

    /// Deletes an inactive voice profile.
    pub fn delete_profile(&mut self, id: &str) -> Result<(), EngineError> {
        if self.config.active_profile.as_deref() == Some(id) {
            return Err(EngineError::InvalidConfig(format!(
                "cannot delete active voice profile `{id}`"
            )));
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            vfs::delete_profile(&self.config_path, id, &self.config)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        }
        self.profiles.retain(|p| p.id != id);
        Ok(())
    }

    /// Switches `VoxidConfig::active_profile` to `id` and applies its parameters to
    /// `VoiceConversion` nodes via live parameter commands without restarting audio I/O (ADR 0059).
    pub fn switch_profile(&mut self, id: &str) -> Result<VoiceProfileConfig, EngineError> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        let profile = vfs::load_profile(&self.config_path, id)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        let profile = self
            .profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| EngineError::InvalidConfig(format!("voice profile `{id}` not found")))?;

        let already_active_and_synced = self.config.active_profile.as_deref() == Some(id)
            && self.config.graph.as_ref().is_none_or(|g| {
                g.nodes
                    .iter()
                    .filter(|n| n.kind == GraphNodeKind::VoiceConversion)
                    .all(|n| voice_conversion_node_matches_profile(n, &profile))
            });
        if already_active_and_synced {
            return Ok(profile);
        }

        let next = edit::apply_voice_profile_to_config(&self.config, &profile)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config = next.normalized();

        let vc_node_ids: Vec<String> = self
            .config
            .graph
            .as_ref()
            .map(|g| {
                g.nodes
                    .iter()
                    .filter(|n| n.kind == GraphNodeKind::VoiceConversion)
                    .map(|n| n.id.clone())
                    .collect()
            })
            .unwrap_or_default();

        for node_id in vc_node_ids {
            if let Some(node_index) = self.resolve_graph_node_index(&node_id) {
                self.dispatch_voice_profile_params(node_index, &profile)?;
            }
        }

        if let Some(slot) = self.profiles.iter_mut().find(|p| p.id == id) {
            *slot = profile.clone();
        } else {
            self.profiles.push(profile.clone());
            self.profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
        self.mark_dirty();
        Ok(profile)
    }

    /// Returns the cached configuration profiles (`config-profiles/*.toml`, ADR 0167).
    #[must_use]
    pub fn config_profiles(&self) -> &[ConfigProfile] {
        &self.config_profiles
    }

    /// Returns the active configuration profile ID, if any (`None` = inline mode).
    #[must_use]
    pub fn active_config_profile_id(&self) -> Option<&str> {
        self.config.active_config_profile.as_deref()
    }

    /// Returns the display label for the active configuration profile (`(inline)` when unset).
    #[must_use]
    pub fn active_config_profile_label(&self) -> String {
        match self.config.active_config_profile.as_deref() {
            Some(id) => self
                .config_profiles
                .iter()
                .find(|p| p.id == id)
                .map_or_else(|| id.to_string(), |p| p.name.clone()),
            None => "(inline)".to_string(),
        }
    }

    /// Reloads `config-profiles/*.toml` from disk (no-op on wasm32).
    pub fn refresh_config_profiles(&mut self) {
        #[cfg(not(target_family = "wasm"))]
        if let Ok(list) = vfs::list_config_profiles(&self.config_path) {
            self.config_profiles = list;
        }
    }

    /// Saves the current audio configuration section back into the active `config-profiles/<id>.toml`.
    pub fn save_active_config_profile(&mut self) -> Result<ConfigProfile, EngineError> {
        let Some(id) = self.config.active_config_profile.clone() else {
            return Err(EngineError::InvalidConfig(
                "no active configuration profile; use Save As".to_string(),
            ));
        };
        #[cfg(not(target_family = "wasm"))]
        let (name, description, include_audio) = {
            let existing = vfs::load_config_profile(&self.config_path, &id)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            (
                existing.name,
                existing.description,
                existing.audio.is_some(),
            )
        };
        #[cfg(target_family = "wasm")]
        let (name, description, include_audio) = {
            let existing = self
                .config_profiles
                .iter()
                .find(|p| p.id == id)
                .ok_or_else(|| {
                    EngineError::InvalidConfig(format!("configuration profile `{id}` not found"))
                })?;
            (
                existing.name.clone(),
                existing.description.clone(),
                existing.audio.is_some(),
            )
        };
        self.save_config_profile_as(&id, &name, description, include_audio, false, true)
    }

    /// Saves the current audio configuration section as `config-profiles/<id>.toml` (ADR 0167).
    pub fn save_config_profile_as(
        &mut self,
        id: &str,
        name: &str,
        description: Option<String>,
        include_audio: bool,
        activate: bool,
        force: bool,
    ) -> Result<ConfigProfile, EngineError> {
        let profile =
            ConfigProfile::from_config(id, name, description, include_audio, &self.config);
        profile
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(not(target_family = "wasm"))]
        vfs::save_config_profile_with_overwrite(&self.config_path, &profile, force)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(target_family = "wasm")]
        {
            if !force && self.config_profiles.iter().any(|p| p.id == id) {
                return Err(EngineError::InvalidConfig(format!(
                    "configuration profile `{id}` already exists"
                )));
            }
        }
        if let Some(slot) = self.config_profiles.iter_mut().find(|p| p.id == id) {
            *slot = profile.clone();
        } else {
            self.config_profiles.push(profile.clone());
            self.config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
        if activate {
            let mut next = self.config.clone();
            next.active_config_profile = Some(id.to_string());
            #[cfg(all(unix, not(target_family = "wasm")))]
            self.save_config_and_record(&next)?;
            self.config = next.normalized();
        }
        Ok(profile)
    }

    /// Saves the audio section of an arbitrary validated `candidate` configuration as
    /// `config-profiles/<id>.toml` without copying machine-local settings (ADR 0167/0170).
    pub fn save_config_profile_from_config(
        &mut self,
        id: &str,
        name: &str,
        description: Option<String>,
        candidate: &VoxidConfig,
        force: bool,
    ) -> Result<ConfigProfile, EngineError> {
        let profile = ConfigProfile::from_config(id, name, description, false, candidate);
        profile
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(not(target_family = "wasm"))]
        vfs::save_config_profile_with_overwrite(&self.config_path, &profile, force)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(target_family = "wasm")]
        {
            if !force && self.config_profiles.iter().any(|p| p.id == id) {
                return Err(EngineError::InvalidConfig(format!(
                    "configuration profile `{id}` already exists"
                )));
            }
        }
        if let Some(slot) = self.config_profiles.iter_mut().find(|p| p.id == id) {
            *slot = profile.clone();
        } else {
            self.config_profiles.push(profile.clone());
            self.config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
        Ok(profile)
    }

    /// Saves an embedded voice profile only when no local profile with the same `id` exists (ADR 0170).
    pub fn save_embedded_voice_profile_if_missing(
        &mut self,
        profile: &VoiceProfileConfig,
    ) -> Result<bool, EngineError> {
        if self.profiles.iter().any(|p| p.id == profile.id) {
            return Ok(false);
        }
        profile
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(not(target_family = "wasm"))]
        vfs::save_profile(&self.config_path, profile)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.profiles.push(profile.clone());
        self.profiles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(true)
    }

    /// Switches to `config-profiles/<id>.toml` atomically via `EngineReconciler::diff_with_crossfade`
    /// while preserving machine-local settings. Rolls back completely on any failure (ADR 0167).
    pub fn switch_config_profile(
        &mut self,
        id: &str,
        crossfade_ms: Option<f32>,
    ) -> Result<voxid::engine::ReconcilePlan, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        let profile = vfs::load_config_profile(&self.config_path, id)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(target_family = "wasm")]
        let profile = self
            .config_profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| {
                EngineError::InvalidConfig(format!("configuration profile `{id}` not found"))
            })?;

        let prev_config = self.config.clone();
        let mut candidate = voxid::config::merge_config_profile(&prev_config, &profile);
        candidate.active_config_profile = Some(id.to_string());
        candidate
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        #[cfg(all(unix, not(target_family = "wasm")))]
        let prev_swap_count = self.structural_graph_swap_count;
        let plan = if let Some(rt) = self.runtime.as_mut() {
            #[cfg(all(unix, not(target_family = "wasm")))]
            let p = commit_config_on_runtime_with_crossfade(
                rt,
                candidate.clone(),
                self.io_driver.as_mut(),
                crossfade_ms,
            )?;
            #[cfg(all(not(unix), not(target_family = "wasm")))]
            let p =
                commit_config_on_runtime_with_crossfade(rt, candidate.clone(), None, crossfade_ms)?;
            #[cfg(target_family = "wasm")]
            let p = commit_config_on_runtime_with_crossfade(rt, candidate.clone(), crossfade_ms)?;
            if matches!(p, voxid::engine::ReconcilePlan::Structural { .. }) {
                self.structural_graph_swap_count = self.structural_graph_swap_count.wrapping_add(1);
            }
            p
        } else {
            voxid::engine::EngineReconciler::diff_with_crossfade(
                &prev_config,
                &candidate,
                crossfade_ms,
            )?
        };

        let norm = self
            .runtime
            .as_ref()
            .map_or_else(|| candidate.normalized(), |rt| rt.config().clone());
        #[cfg(all(unix, not(target_family = "wasm")))]
        match vfs::save_config(&self.config_path, &norm) {
            Ok(()) => {
                if let Ok(toml_str) = norm.to_toml_string() {
                    self.last_written_toml = Some(toml_str);
                }
                self.config_save_count = self.config_save_count.saturating_add(1);
            }
            Err(err) => {
                if let Some(rt) = self.runtime.as_mut() {
                    let _ = commit_config_on_runtime_with_crossfade(
                        rt,
                        prev_config,
                        self.io_driver.as_mut(),
                        crossfade_ms,
                    );
                }
                self.structural_graph_swap_count = prev_swap_count;
                return Err(EngineError::InvalidConfig(err.to_string()));
            }
        }
        self.config = norm;
        self.refresh_config_profiles();
        Ok(plan)
    }

    /// Duplicates `source_id` to `target_id` without switching the active configuration profile.
    pub fn duplicate_config_profile(
        &mut self,
        source_id: &str,
        target_id: &str,
        new_name: Option<&str>,
        force: bool,
    ) -> Result<ConfigProfile, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        let dup =
            vfs::duplicate_config_profile(&self.config_path, source_id, target_id, new_name, force)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(target_family = "wasm")]
        let dup = {
            if !voxid::config::is_valid_config_profile_id(target_id) {
                return Err(EngineError::InvalidConfig(format!(
                    "invalid configuration profile id `{target_id}`"
                )));
            }
            if !force && self.config_profiles.iter().any(|p| p.id == target_id) {
                return Err(EngineError::InvalidConfig(format!(
                    "configuration profile `{target_id}` already exists"
                )));
            }
            let mut src = self
                .config_profiles
                .iter()
                .find(|p| p.id == source_id)
                .cloned()
                .ok_or_else(|| {
                    EngineError::InvalidConfig(format!(
                        "configuration profile `{source_id}` not found"
                    ))
                })?;
            src.id = target_id.to_string();
            if let Some(name) = new_name {
                src.name = name.to_string();
            }
            src.validate()
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            src
        };
        if let Some(slot) = self.config_profiles.iter_mut().find(|p| p.id == dup.id) {
            *slot = dup.clone();
        } else {
            self.config_profiles.push(dup.clone());
            self.config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
        Ok(dup)
    }

    /// Renames `old_id` to `new_id`, updating `active_config_profile` and OBS scene bindings.
    pub fn rename_config_profile(
        &mut self,
        old_id: &str,
        new_id: &str,
        new_name: Option<&str>,
    ) -> Result<ConfigProfile, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        let (renamed, updated_cfg) =
            vfs::rename_config_profile(&self.config_path, old_id, new_id, new_name)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(not(target_family = "wasm"))]
        if let Some(cfg) = updated_cfg {
            self.config = cfg.normalized();
            if let Some(rt) = self.runtime.as_mut() {
                rt.sync_config(self.config.clone());
            }
        }
        #[cfg(target_family = "wasm")]
        let renamed = {
            if !voxid::config::is_valid_config_profile_id(new_id) {
                return Err(EngineError::InvalidConfig(format!(
                    "invalid configuration profile id `{new_id}`"
                )));
            }
            let Some(pos) = self.config_profiles.iter().position(|p| p.id == old_id) else {
                return Err(EngineError::InvalidConfig(format!(
                    "configuration profile `{old_id}` not found"
                )));
            };
            let mut p = self.config_profiles[pos].clone();
            p.id = new_id.to_string();
            if let Some(name) = new_name {
                p.name = name.to_string();
            }
            p.validate()
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            if self.config.active_config_profile.as_deref() == Some(old_id) {
                self.config.active_config_profile = Some(new_id.to_string());
            }
            for b in &mut self.config.obs_websocket.scene_bindings {
                if b.config_profile_id.as_deref() == Some(old_id) {
                    b.config_profile_id = Some(new_id.to_string());
                }
            }
            p
        };
        self.config_profiles
            .retain(|p| p.id != old_id && p.id != new_id);
        self.config_profiles.push(renamed.clone());
        self.config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(renamed)
    }

    /// Deletes a configuration profile, rejecting the active one unless `fallback_inline` is `true`.
    pub fn delete_config_profile(
        &mut self,
        id: &str,
        fallback_inline: bool,
    ) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        if let Some(updated_cfg) =
            vfs::delete_config_profile(&self.config_path, id, &self.config, fallback_inline)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?
        {
            self.config = updated_cfg.normalized();
            if let Some(rt) = self.runtime.as_mut() {
                rt.sync_config(self.config.clone());
            }
        }
        #[cfg(target_family = "wasm")]
        {
            if self.config.active_config_profile.as_deref() == Some(id) {
                if !fallback_inline {
                    return Err(EngineError::InvalidConfig(format!(
                        "cannot delete active configuration profile `{id}`"
                    )));
                }
                self.config.active_config_profile = None;
            }
        }
        self.config_profiles.retain(|p| p.id != id);
        Ok(())
    }

    /// Exports a validated configuration profile to `output_path`.
    #[cfg(not(target_family = "wasm"))]
    pub fn export_config_profile(
        &mut self,
        id: &str,
        output_path: &Path,
    ) -> Result<ConfigProfile, EngineError> {
        vfs::export_config_profile(&self.config_path, id, output_path)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))
    }

    /// Imports an external TOML configuration profile without modifying `config.toml`.
    #[cfg(not(target_family = "wasm"))]
    pub fn import_config_profile(
        &mut self,
        input_path: &Path,
        id_override: Option<&str>,
        name_override: Option<&str>,
        force: bool,
    ) -> Result<ConfigProfile, EngineError> {
        let imported = vfs::import_config_profile(
            &self.config_path,
            input_path,
            id_override,
            name_override,
            force,
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if let Some(slot) = self
            .config_profiles
            .iter_mut()
            .find(|p| p.id == imported.id)
        {
            *slot = imported.clone();
        } else {
            self.config_profiles.push(imported.clone());
            self.config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
        Ok(imported)
    }

    fn dispatch_voice_profile_params(
        &mut self,
        node_index: usize,
        profile: &VoiceProfileConfig,
    ) -> Result<(), EngineError> {
        let mut params = Vec::with_capacity(10);
        params.push((
            voxid::engine::GraphNodeParamKey::VoiceTuningMode,
            profile.mode.to_param_f32(),
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::LatencyMode,
            profile.params.latency_mode.to_param_f32(),
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::PitchSemitones,
            profile.params.pitch_semitones,
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::FormantShiftSt,
            profile.params.formant_shift_st,
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::StereoWidthPct,
            profile.params.stereo_width_pct,
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::MixPct,
            profile.params.mix_pct,
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::BreathinessPct,
            profile.params.breathiness_pct,
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::SpectralTiltDb,
            profile.params.spectral_tilt_db,
        ));
        if let Some(target_f0) = profile.target_f0_hz {
            params.push((voxid::engine::GraphNodeParamKey::TargetF0Hz, target_f0));
        }
        if let Some(baseline) = profile.baseline {
            params.push((
                voxid::engine::GraphNodeParamKey::BaselineF0Hz,
                baseline.f0_median_hz,
            ));
        }
        for (key, value) in params {
            self.dispatch_command(EngineCommand::SetGraphNodeParam {
                node_index,
                key,
                value,
            })?;
        }
        Ok(())
    }

    /// Applies `profile` to a single `VoiceProfile` node and dispatches live
    /// `SetGraphNodeParam` commands without restarting audio I/O (ADR 0122).
    pub fn set_voice_profile_node(
        &mut self,
        node_id: &str,
        profile: &VoiceProfileConfig,
    ) -> Result<(), EngineError> {
        let next = edit::apply_voice_profile_to_node(&self.config, node_id, profile)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config = next.normalized();
        self.mark_dirty();
        if let Some(node_index) = self.resolve_graph_node_index(node_id) {
            self.dispatch_voice_profile_params(node_index, profile)?;
        }
        Ok(())
    }

    fn resolve_graph_node_index(&self, node_id: &str) -> Option<usize> {
        if let Some(rt) = &self.runtime {
            return rt.graph_node_index(node_id);
        }
        let graph = self.config.graph.as_ref()?;
        let sorted = graph
            .sorted_node_ids(&self.config.inputs, &self.config.outputs)
            .ok()?;
        sorted.iter().position(|id| id == node_id)
    }

    fn resolve_graph_node_group_index(&self, group_id: &str) -> Option<usize> {
        self.runtime
            .as_ref()
            .and_then(|rt| rt.graph_node_group_index(group_id))
            .or_else(|| {
                self.config
                    .graph
                    .as_ref()
                    .and_then(|g| g.node_groups.iter().position(|gr| gr.id == group_id))
            })
    }

    fn set_node_group_flag(
        &mut self,
        group_id: &str,
        update: impl FnOnce(&mut voxid::config::NodeGroupConfig),
        make_cmd: impl FnOnce(usize) -> EngineCommand,
    ) -> Result<(), EngineError> {
        let group = self
            .config
            .graph
            .as_mut()
            .and_then(|g| g.node_groups.iter_mut().find(|gr| gr.id == group_id))
            .ok_or_else(|| {
                EngineError::InvalidConfig(format!("node group `{group_id}` not found"))
            })?;
        update(group);
        self.mark_dirty();
        if let Some(group_index) = self.resolve_graph_node_group_index(group_id) {
            self.dispatch_command(make_cmd(group_index))?;
        }
        Ok(())
    }

    /// Updates a node group's `enabled` state with a lightweight audio command (ADR 0155).
    pub fn set_node_group_enabled(
        &mut self,
        group_id: &str,
        enabled: bool,
    ) -> Result<(), EngineError> {
        self.set_node_group_flag(
            group_id,
            |group| group.enabled = enabled,
            |group_index| EngineCommand::SetNodeGroupEnabled {
                group_index,
                enabled,
            },
        )
    }

    /// Updates a node group's `bypass` state with a lightweight audio command (ADR 0155).
    pub fn set_node_group_bypass(
        &mut self,
        group_id: &str,
        bypass: bool,
    ) -> Result<(), EngineError> {
        self.set_node_group_flag(
            group_id,
            |group| group.bypass = bypass,
            |group_index| EngineCommand::SetNodeGroupBypass {
                group_index,
                bypass,
            },
        )
    }

    /// Runs speaker baseline calibration on `samples` and updates the node (and active profile if any).
    pub fn calibrate_voice_conversion_node(
        &mut self,
        node_id: &str,
        samples: &[f32],
        sample_rate_hz: u32,
    ) -> Result<SpeakerBaseline, EngineError> {
        let baseline = voxid::engine::calibrate_speaker_baseline(samples, sample_rate_hz)
            .ok_or_else(|| {
                EngineError::InvalidConfig("failed to extract voiced F0 baseline".to_string())
            })?;
        self.apply_voice_conversion_calibration(node_id, baseline)
    }

    /// 抽出済みの `SpeakerBaseline` を対象ノード（`SetGraphNodeParam` 経由）と
    /// アクティブプロファイルへ適用して保存する。
    pub fn apply_voice_conversion_calibration(
        &mut self,
        node_id: &str,
        baseline: SpeakerBaseline,
    ) -> Result<SpeakerBaseline, EngineError> {
        self.set_graph_node_param(
            node_id,
            "baseline_f0_hz",
            toml::Value::Float(f64::from(baseline.f0_median_hz)),
        )?;
        self.set_graph_node_param(
            node_id,
            "voice_tuning_mode",
            toml::Value::String(VoiceTuningMode::Sampled.as_str().to_string()),
        )?;
        if let Some(active_id) = self.config.active_profile.clone()
            && let Some(idx) = self.profiles.iter().position(|p| p.id == active_id)
        {
            let mut updated = edit::set_voice_profile_baseline(&self.profiles[idx], baseline, None)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            updated.mode = VoiceTuningMode::Sampled;
            #[cfg(all(unix, not(target_family = "wasm")))]
            {
                vfs::save_profile(&self.config_path, &updated)
                    .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            }
            self.profiles[idx] = updated;
        }
        Ok(baseline)
    }

    /// Materializes `config.graph` from legacy `sends` if it is currently `None`.
    pub fn ensure_graph(&mut self) -> Result<(), EngineError> {
        if self.config.graph.is_some() {
            return Ok(());
        }
        let mut next = self.config.clone();
        next.graph = Some(AudioGraphConfig::from_legacy_sends(&next));
        self.apply_structural_config(next)
    }

    /// Adds a node to the audio graph, validating and recompiling on success.
    pub fn add_graph_node(&mut self, node: GraphNodeConfig) -> Result<(), EngineError> {
        let next = edit::add_graph_node(&self.config, node)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Removes a node and its incident edges from the audio graph.
    pub fn remove_graph_node(&mut self, node_id: &str) -> Result<(), EngineError> {
        let next = edit::remove_graph_node(&self.config, node_id)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Adds a directed edge to the audio graph, rejecting cycles or invalid ports.
    pub fn add_graph_edge(&mut self, edge: GraphEdgeConfig) -> Result<(), EngineError> {
        let next = edit::add_graph_edge(&self.config, edge)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Removes a directed edge from the audio graph.
    pub fn remove_graph_edge(
        &mut self,
        from: &GraphPortRef,
        to: &GraphPortRef,
    ) -> Result<(), EngineError> {
        let next = edit::remove_graph_edge(&self.config, from, to)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Updates a node's 2D canvas position without recompiling or sending audio commands.
    pub fn move_graph_node(
        &mut self,
        node_id: &str,
        position: NodePosition,
    ) -> Result<(), EngineError> {
        let next = edit::move_graph_node(&self.config, node_id, position)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config = next;
        self.mark_dirty();
        Ok(())
    }

    /// グループ座標と所属メンバーノード座標を音声エンジンを止めずにライブ更新する。
    pub fn move_node_group(
        &mut self,
        group_id: &str,
        position: NodePosition,
    ) -> Result<(), EngineError> {
        if !position.x.is_finite() || !position.y.is_finite() {
            return Err(EngineError::InvalidConfig(
                "node group position must be finite".to_string(),
            ));
        }
        let mut next = self.config.clone();
        let Some(graph) = next.graph.as_mut() else {
            return Err(EngineError::InvalidConfig(
                "no audio graph configured".to_string(),
            ));
        };
        let Some(group) = graph.node_groups.iter_mut().find(|g| g.id == group_id) else {
            return Err(EngineError::InvalidConfig(format!(
                "node group `{group_id}` not found"
            )));
        };
        group.position = position;
        let group_cloned = group.clone();
        crate::node_editor::layout_group_members(&group_cloned, &mut graph.nodes);
        self.config = next;
        self.mark_dirty();
        Ok(())
    }

    /// 現在のグラフ位置変更を音声エンジンを止めずに検証して保存する。
    pub fn persist_graph_positions(&mut self) -> Result<(), EngineError> {
        let next = self.config.clone();
        self.persist_metadata_only(next)
    }

    /// Updates a graph node's display label without recompiling the audio engine.
    pub fn rename_graph_node(&mut self, node_id: &str, label: &str) -> Result<(), EngineError> {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            return Err(EngineError::InvalidConfig(
                "node label cannot be empty".to_string(),
            ));
        }
        let mut next = self.config.clone();
        let Some(graph) = next.graph.as_mut() else {
            return Err(EngineError::InvalidConfig(
                "no audio graph configured".to_string(),
            ));
        };
        let Some(node) = graph.nodes.iter_mut().find(|n| n.id == node_id) else {
            return Err(EngineError::InvalidConfig(format!(
                "graph node `{node_id}` not found"
            )));
        };
        node.label = Some(trimmed.to_string());
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.persist_metadata_only(next)
    }

    /// Persists the current in-memory configuration to `config.toml` immediately
    /// without restarting the audio engine.
    pub fn save_config_now(&mut self) -> Result<(), EngineError> {
        let next = self.config.clone();
        self.persist_metadata_only(next)
    }

    /// Updates desktop window bounds in memory and schedules debounced save (ADR 0072).
    pub fn set_window_bounds(
        &mut self,
        bounds: voxid::config::WindowBoundsConfig,
    ) -> Result<(), EngineError> {
        let mut core = self.take_core();
        #[cfg(not(target_family = "wasm"))]
        let mut became_dirty = false;
        #[cfg(all(unix, not(target_family = "wasm")))]
        let mut adapter = platform::unix::UnixBridgePlatformAdapter::default()
            .with_dirty_hook(|_| became_dirty = true);
        #[cfg(target_os = "windows")]
        let mut adapter = platform::windows::WindowsBridgePlatformAdapter::default()
            .with_dirty_hook(|_| became_dirty = true);
        #[cfg(target_family = "wasm")]
        let mut adapter = platform::wasm::WasmBridgePlatformAdapter;
        core.set_window_bounds_with(&mut adapter, bounds);
        drop(adapter);
        self.restore_core(core);
        #[cfg(not(target_family = "wasm"))]
        if became_dirty {
            self.last_dirty_at = Some(Instant::now());
        }
        Ok(())
    }

    /// Updates `config.ui_layout` (clamped) and schedules async persistence via `pending_save` (ADR 0060, ADR 0094).
    pub fn set_ui_layout(&mut self, layout: UiLayoutConfig) {
        let clamped = layout.clamped();
        if self.config.ui_layout == clamped {
            return;
        }
        self.config.ui_layout = clamped;
        self.mark_dirty();
    }

    /// Updates a group's `collapsed` state in memory and schedules debounced save (ADR 0094).
    pub fn set_group_collapsed(&mut self, id: GroupId, collapsed: bool) -> Result<(), EngineError> {
        let Some(grp) = self.config.groups.get_mut(id.0 as usize) else {
            return Err(EngineError::InvalidConfig(format!(
                "group index {} out of range",
                id.0
            )));
        };
        if grp.collapsed == collapsed {
            return Ok(());
        }
        grp.collapsed = collapsed;
        self.mark_dirty();
        Ok(())
    }

    /// Returns whether there are unsaved configuration changes queued in `pending_save`.
    #[must_use]
    pub const fn has_pending_save(&self) -> bool {
        self.pending_save
    }

    /// Updates a graph node's `enabled` state with a lightweight audio command.
    pub fn set_graph_node_enabled(
        &mut self,
        node_id: &str,
        enabled: bool,
    ) -> Result<(), EngineError> {
        let next = edit::set_graph_node_enabled(&self.config, node_id, enabled)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config = next;
        self.mark_dirty();

        let target_endpoint = self
            .config
            .graph
            .as_ref()
            .and_then(|g| g.nodes.iter().find(|n| n.id == node_id))
            .and_then(|n| match (n.kind, n.device_id.as_ref()) {
                (
                    voxid::config::GraphNodeKind::Input | voxid::config::GraphNodeKind::Output,
                    Some(dev_id),
                ) => Some((n.kind, dev_id.clone())),
                _ => None,
            });

        let updated_node_ids = match (&self.config.graph, &target_endpoint) {
            (Some(graph), Some((kind, dev_id))) => graph
                .nodes
                .iter()
                .filter(|n| n.kind == *kind && n.device_id.as_deref() == Some(dev_id.as_str()))
                .map(|n| n.id.clone())
                .collect(),
            _ => vec![node_id.to_string()],
        };
        self.dispatch_graph_nodes_enabled(&updated_node_ids, enabled)?;

        if let Some((kind, dev_id)) = target_endpoint {
            match kind {
                voxid::config::GraphNodeKind::Input => {
                    if let Some(idx) = self.config.inputs.iter().position(|d| d.id == dev_id)
                        && let Ok(input_idx) = u32::try_from(idx)
                    {
                        #[cfg(all(unix, not(target_family = "wasm")))]
                        if let Some(driver) = &mut self.io_driver {
                            let _ = driver.set_input_enabled(idx, enabled);
                        }
                        self.dispatch_command(EngineCommand::SetInputEnabled {
                            id: InputId(input_idx),
                            enabled,
                        })?;
                    }
                }
                voxid::config::GraphNodeKind::Output => {
                    if let Some(idx) = self.config.outputs.iter().position(|d| d.id == dev_id)
                        && let Ok(bus_idx) = u32::try_from(idx)
                    {
                        #[cfg(all(unix, not(target_family = "wasm")))]
                        if let Some(driver) = &mut self.io_driver {
                            let _ = driver.set_output_enabled(idx, enabled);
                        }
                        let muted = !enabled || self.config.outputs[idx].mute;
                        self.dispatch_command(EngineCommand::SetBusMute {
                            id: EngineBusId(bus_idx),
                            muted,
                        })?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Updates a graph node's `bypass` state with a lightweight audio command.
    pub fn set_graph_node_bypass(
        &mut self,
        node_id: &str,
        bypass: bool,
    ) -> Result<(), EngineError> {
        let next = edit::set_graph_node_bypass(&self.config, node_id, bypass)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config = next;
        self.mark_dirty();
        if let Some(node_index) = self.resolve_graph_node_index(node_id) {
            self.dispatch_command(EngineCommand::SetGraphNodeBypass { node_index, bypass })?;
        }
        Ok(())
    }

    /// Updates a graph node parameter with a lightweight audio command when possible.
    pub fn set_graph_node_param(
        &mut self,
        node_id: &str,
        key: &str,
        value: toml::Value,
    ) -> Result<(), EngineError> {
        let param_key = voxid::engine::GraphNodeParamKey::parse(key);
        let param_val = toml_f32(&value).or_else(|| match (param_key, &value) {
            (
                Some(voxid::engine::GraphNodeParamKey::VoiceTuningMode),
                toml::Value::String(mode_str),
            ) => VoiceTuningMode::parse(mode_str).map(VoiceTuningMode::to_param_f32),
            (
                Some(voxid::engine::GraphNodeParamKey::LatencyMode),
                toml::Value::String(mode_str),
            ) => voxid::config::VoiceConversionLatencyMode::parse(mode_str)
                .map(voxid::config::VoiceConversionLatencyMode::to_param_f32),
            (
                Some(voxid::engine::GraphNodeParamKey::BinauralMode),
                toml::Value::String(mode_str),
            ) => BinauralMode::parse(mode_str).map(BinauralMode::to_param_f32),
            (
                Some(voxid::engine::GraphNodeParamKey::VoiceIsolationPreset),
                toml::Value::String(preset_str),
            ) => voxid::config::VoiceIsolationPreset::parse(preset_str)
                .map(voxid::config::VoiceIsolationPreset::to_param_f32),
            (
                Some(
                    voxid::engine::GraphNodeParamKey::NsEnabled
                    | voxid::engine::GraphNodeParamKey::AecEnabled,
                ),
                toml::Value::Boolean(b),
            ) => Some(if *b { 1.0 } else { 0.0 }),
            _ => None,
        });
        let next = edit::set_graph_node_param(&self.config, node_id, key, value)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let node = next
            .graph
            .as_ref()
            .and_then(|g| g.nodes.iter().find(|n| n.id == node_id))
            .cloned();
        self.config = next;
        self.mark_dirty();

        if let Some(node) = node
            && let Some(node_index) = self.resolve_graph_node_index(node_id)
        {
            match node.kind {
                GraphNodeKind::GainPan => {
                    let gain_db = node.params.get("gain_db").and_then(toml_f32).unwrap_or(0.0);
                    let pan = node.params.get("pan").and_then(toml_f32).unwrap_or(0.0);
                    self.dispatch_command(EngineCommand::SetGraphNodeGainPan {
                        node_index,
                        gain_db,
                        pan,
                    })?;
                }
                GraphNodeKind::Delay => {
                    let delay_ms = node
                        .params
                        .get("delay_ms")
                        .and_then(toml_f32)
                        .unwrap_or(0.0);
                    self.dispatch_command(EngineCommand::SetGraphNodeDelayMs {
                        node_index,
                        delay_ms,
                    })?;
                }
                GraphNodeKind::Compressor
                | GraphNodeKind::Limiter
                | GraphNodeKind::NoiseGate
                | GraphNodeKind::Equalizer
                | GraphNodeKind::NoiseSuppressor
                | GraphNodeKind::VoiceConversion
                | GraphNodeKind::VoiceProfile
                | GraphNodeKind::BinauralPanner
                | GraphNodeKind::Reverb
                | GraphNodeKind::VoiceIsolation => {
                    if let (Some(key), Some(value)) = (param_key, param_val) {
                        self.dispatch_command(EngineCommand::SetGraphNodeParam {
                            node_index,
                            key,
                            value,
                        })?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn apply_structural_config(&mut self, next: VoxidConfig) -> Result<(), EngineError> {
        self.apply_structural_config_impl(next, true)
    }

    fn can_swap_compiled_graph_in_place(current: &VoxidConfig, next: &VoxidConfig) -> bool {
        current.schema_version == next.schema_version
            && current.audio == next.audio
            && current.active_snapshot == next.active_snapshot
            && current.active_profile == next.active_profile
            && current.monitor_device == next.monitor_device
            && current.inputs == next.inputs
            && current.input_order == next.input_order
            && current.outputs == next.outputs
            && current.output_order == next.output_order
            && current.groups == next.groups
            && current.sends == next.sends
            && current.assets == next.assets
            && current.howling_guard == next.howling_guard
            && current.recording == next.recording
            && current.master_eq == next.master_eq
            && current.bgm_deck == next.bgm_deck
            && current.se_queues == next.se_queues
            && current.se_buttons == next.se_buttons
            && current.local_bridge == next.local_bridge
    }

    fn apply_structural_config_impl(
        &mut self,
        next: VoxidConfig,
        _persist_to_disk: bool,
    ) -> Result<(), EngineError> {
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let norm = next.normalized();
        let stream_preserving_swap = Self::can_swap_compiled_graph_in_place(&self.config, &norm);
        #[cfg(test)]
        if !stream_preserving_swap {
            self.structural_rebuilds = self.structural_rebuilds.saturating_add(1);
        }

        #[cfg(not(target_family = "wasm"))]
        if _persist_to_disk {
            self.save_config_and_record(&norm)?;
        }

        if stream_preserving_swap {
            if let Some(rt) = &mut self.runtime {
                rt.reload_config(norm.clone())?;
                self.backend_warnings.extend(rt.take_backend_warnings());
            } else {
                #[cfg(all(unix, not(target_family = "wasm")))]
                if self.mode == RuntimeMode::AttachedClient {
                    match self.send_attached_request(&IpcRequest::ReloadConfig)? {
                        IpcResponse::Ok => {}
                        IpcResponse::Error { message, .. } => {
                            return Err(EngineError::Ipc(message));
                        }
                        _ => {}
                    }
                }
            }
            self.config = norm;
            self.pending_save = false;
            return Ok(());
        }

        #[cfg(all(unix, not(target_family = "wasm")))]
        self.wait_for_monitor_device_switch();

        if let Some(rt) = &mut self.runtime {
            #[cfg(all(unix, not(target_family = "wasm")))]
            if let Some(driver) = &mut self.io_driver
                && let Ok(Some(graph)) = voxid::io::AudioIoDriver::stop(driver)
            {
                rt.restore_graph(graph);
            }
            rt.reload_config(norm.clone())?;
            self.backend_warnings.extend(rt.take_backend_warnings());
            #[cfg(all(unix, not(target_family = "wasm")))]
            {
                let _ = rt.load_file_sources(&SymphoniaAudioDecoder);
                if let Some(driver) = &mut self.io_driver
                    && let Some(graph) = rt.take_graph()
                {
                    if let Some(ref arena) = self.virtual_shm_arena {
                        driver.set_virtual_shm_arena(Arc::clone(arena));
                    }
                    #[cfg(target_os = "linux")]
                    {
                        if let Some(ref arena) = self.virtual_ring_arena {
                            driver.set_virtual_ring_arena(Arc::clone(arena));
                        }
                        driver.set_virtual_device_ids(rt.virtual_backend_device_ids().clone());
                    }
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
            #[cfg(all(unix, not(target_family = "wasm")))]
            if self.mode == RuntimeMode::AttachedClient {
                match self.send_attached_request(&IpcRequest::ReloadConfig)? {
                    IpcResponse::Ok => {}
                    IpcResponse::Error { message, .. } => {
                        return Err(EngineError::Ipc(message));
                    }
                    _ => {}
                }
            }
        }

        self.config = norm;
        self.sync_runtime_config();
        self.pending_save = false;
        #[cfg(not(target_family = "wasm"))]
        {
            self.last_dirty_at = None;
        }
        Ok(())
    }

    fn persist_metadata_only(&mut self, next: VoxidConfig) -> Result<(), EngineError> {
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let norm = next.normalized();
        #[cfg(not(target_family = "wasm"))]
        {
            self.save_config_and_record(&norm)?;
        }
        self.config = norm;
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
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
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

    fn mark_dirty(&mut self) {
        self.sync_runtime_config();
        self.pending_save = true;
        #[cfg(not(target_family = "wasm"))]
        {
            self.last_dirty_at = Some(Instant::now());
        }
    }

    /// Returns the effective recording output directory (ADR 0026).
    #[must_use]
    pub fn effective_recording_dir(&self) -> PathBuf {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            vfs::resolve_recording_dir(
                &self.config_path,
                self.config.recording.output_dir.as_deref(),
            )
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            PathBuf::from("recordings")
        }
    }

    /// Returns a copy of `config.assets` whose `asset_dirs.recorded` includes
    /// the current effective recording directory so `Recorded` scans find new WAVs.
    #[must_use]
    pub fn asset_library_with_recording_dir(&self) -> AudioAssetLibraryConfig {
        let mut library = self.config.assets.clone();
        let rec_dir = self.effective_recording_dir().display().to_string();
        if !rec_dir.is_empty() && !library.asset_dirs.recorded.iter().any(|d| d == &rec_dir) {
            library.asset_dirs.recorded.push(rec_dir);
        }
        library
    }

    /// Returns whether the embedded runtime is currently recording (ADR 0070).
    #[must_use]
    pub fn is_runtime_recording_active(&self) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(|rt| rt.status().recording_active)
    }

    /// Returns the latest status once when recording state or output dir changed via IPC (ADR 0070).
    pub fn take_ipc_recording_update(&mut self) -> Option<AudioEngineStatus> {
        if std::mem::take(&mut self.ipc_recording_dirty) {
            Some(self.status())
        } else {
            None
        }
    }

    /// Starts audio recording using `config.recording.target` and `config.recording.output_dir`.
    pub fn start_recording(&mut self) -> Result<AudioEngineStatus, EngineError> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            let target = Some(self.config.recording.target.clone());
            if let Some(rt) = self.runtime.as_mut() {
                let _ = rt.start_recording(&self.config_path, target)?;
                return Ok(self.status());
            }
            if self.mode == RuntimeMode::AttachedClient {
                match self.send_attached_request(&IpcRequest::StartRecording { target })? {
                    IpcResponse::Status(status) => return Ok(status),
                    IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                    _ => return Ok(self.status()),
                }
            }
            Err(EngineError::NotRunning)
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            Err(EngineError::UnsupportedTarget(
                "local WAV recording is unavailable in browser trial mode".to_string(),
            ))
        }
    }

    /// Stops the active audio recording and finalizes the WAV header.
    pub fn stop_recording(&mut self) -> Result<AudioEngineStatus, EngineError> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if let Some(rt) = self.runtime.as_mut() {
                let _ = rt.stop_recording()?;
                return Ok(self.status());
            }
            if self.mode == RuntimeMode::AttachedClient {
                match self.send_attached_request(&IpcRequest::StopRecording)? {
                    IpcResponse::Status(status) => return Ok(status),
                    IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                    _ => return Ok(self.status()),
                }
            }
            Err(EngineError::NotRunning)
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            Err(EngineError::UnsupportedTarget(
                "local WAV recording is unavailable in browser trial mode".to_string(),
            ))
        }
    }

    /// Validates and persists `assets.asset_dirs` to `config.toml` without interrupting audio (ADR 0128).
    pub fn save_asset_dirs(&mut self, asset_dirs: AudioAssetDirsConfig) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        next.assets.asset_dirs = asset_dirs;
        self.persist_metadata_only(next)
    }

    /// Validates and persists `recording.output_dir` and `recording.target` to `config.toml`.
    pub fn save_recording_settings(
        &mut self,
        output_dir: Option<String>,
        target: RecordingTarget,
    ) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        next.recording.output_dir = output_dir.clone();
        next.recording.target = target;
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.save_config_and_record(&next)?;
            if let Some(rt) = self.runtime.as_mut() {
                rt.set_recording_output_dir(output_dir)?;
                rt.reload_config(next.clone())?;
            } else if self.mode == RuntimeMode::AttachedClient {
                match self
                    .send_attached_request(&IpcRequest::SetRecordingOutputDir { output_dir })?
                {
                    IpcResponse::Ok => {}
                    IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                    _ => {}
                }
                let _ = self.send_attached_request(&IpcRequest::ReloadConfig)?;
            }
        }
        self.config = next;
        self.pending_save = false;
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.last_dirty_at = None;
        }
        Ok(())
    }

    /// Decodes an audio file into a 48 kHz stereo clip for the foley waveform editor (ADR 0063, ADR 0126).
    pub fn decode_audio_file_for_editor(
        &self,
        path: &Path,
    ) -> Result<DecodedAudioClip, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            SymphoniaAudioDecoder.decode_stereo_48khz(path)
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = path;
            Err(EngineError::InvalidConfig(
                "ローカルファイル読み込みはブラウザ試用モードでは利用できません（バイト列デコードを使用してください）".to_string(),
            ))
        }
    }

    /// Decodes in-memory audio bytes into a 48 kHz stereo clip for the foley waveform editor
    /// on all targets including `wasm32` (ADR 0126).
    pub fn decode_audio_bytes_for_editor(
        &self,
        bytes: &[u8],
        format_hint: Option<AudioFormat>,
    ) -> Result<DecodedAudioClip, EngineError> {
        SymphoniaAudioDecoder.decode_bytes(bytes, format_hint)
    }

    /// Loads a temporary edited clip into the audio graph's non-persistent preview slot (ADR 0063).
    pub fn load_foley_preview_clip(
        &mut self,
        clip: DecodedAudioClip,
        auto_play: bool,
    ) -> Result<(), EngineError> {
        if let Some(rt) = &mut self.runtime {
            return rt.send_command(EngineCommand::LoadPreviewClip { clip, auto_play });
        }
        Ok(())
    }

    /// Stops playback on the audio graph's non-persistent preview slot (ADR 0063).
    pub fn stop_foley_preview(&mut self) -> Result<(), EngineError> {
        if let Some(rt) = &mut self.runtime {
            return rt.send_command(EngineCommand::StopPreview);
        }
        Ok(())
    }

    /// Returns the lock-free foley preview cursor in frames (ADR 0063).
    #[must_use]
    pub fn foley_preview_cursor_frames(&self) -> u64 {
        self.runtime
            .as_ref()
            .map_or(0, AudioEngineRuntime::preview_cursor_frames)
    }

    /// Returns `true` while the foley preview slot is actively playing (ADR 0063).
    #[must_use]
    pub fn is_foley_preview_playing(&self) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(AudioEngineRuntime::is_preview_playing)
    }

    /// Persists edited audio bytes in `export_format` (`SaveAsNew` or `OverwriteWithBackup`)
    /// and reloads any matching `LoopAudio` / `OneShotAudio` / `SeButton` file sources on
    /// overwrite (ADR 0063, ADR 0126).
    pub fn save_edited_foley_audio(
        &mut self,
        source_path: &Path,
        audio_bytes: &[u8],
        export_format: AudioExportFormat,
        overwrite_with_backup: bool,
    ) -> Result<(PathBuf, Option<PathBuf>), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            let mode = if overwrite_with_backup {
                vfs::SaveEditedWavMode::OverwriteWithBackup
            } else {
                vfs::SaveEditedWavMode::SaveAsNew
            };
            let report = vfs::save_edited_audio(source_path, audio_bytes, export_format, mode)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            if report.backup_path.is_some() {
                let references_source = self.config.inputs.iter().any(|inp| {
                    matches!(
                        inp.source_kind,
                        InputSourceKind::LoopAudio | InputSourceKind::OneShotAudio
                    ) && inp
                        .audio_file
                        .as_ref()
                        .is_some_and(|f| Path::new(&f.path) == source_path)
                }) || self
                    .config
                    .se_buttons
                    .iter()
                    .any(|btn| Path::new(&btn.asset_path) == source_path);
                if references_source && let Some(rt) = &mut self.runtime {
                    let _ = rt.load_file_sources(&SymphoniaAudioDecoder);
                }
            }
            Ok((report.output_path, report.backup_path))
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = (
                source_path,
                audio_bytes,
                export_format,
                overwrite_with_backup,
            );
            Err(EngineError::InvalidConfig(
                "ローカルファイル保存はブラウザ試用モードでは利用できません".to_string(),
            ))
        }
    }

    /// Backward-compatible WAV-only wrapper for [`Self::save_edited_foley_audio`] (ADR 0063).
    pub fn save_edited_foley_wav(
        &mut self,
        source_path: &Path,
        wav_bytes: &[u8],
        overwrite_with_backup: bool,
    ) -> Result<(PathBuf, Option<PathBuf>), EngineError> {
        self.save_edited_foley_audio(
            source_path,
            wav_bytes,
            AudioExportFormat::WavF32,
            overwrite_with_backup,
        )
    }
}

#[cfg(all(unix, not(target_family = "wasm")))]
fn socket_file_path_from_self(socket_path: &Path) -> PathBuf {
    socket_path.to_path_buf()
}

#[cfg(all(unix, not(target_family = "wasm")))]
fn fs_remove_if_exists(path: &Path) -> std::io::Result<()> {
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

fn toml_f32(val: &toml::Value) -> Option<f32> {
    match val {
        toml::Value::Float(f) if f.is_finite() => Some(*f as f32),
        toml::Value::Integer(i) => Some(*i as f32),
        _ => None,
    }
}

fn approx_eq_f32(actual: Option<f32>, expected: f32) -> bool {
    actual.is_some_and(|v| (v - expected).abs() <= 1e-5)
}

fn node_voice_tuning_mode(node: &GraphNodeConfig) -> Option<VoiceTuningMode> {
    match node.params.get("voice_tuning_mode")? {
        toml::Value::String(s) => VoiceTuningMode::parse(s),
        val => toml_f32(val).map(VoiceTuningMode::from_param_f32),
    }
}

fn voice_conversion_node_matches_profile(
    node: &GraphNodeConfig,
    profile: &VoiceProfileConfig,
) -> bool {
    node_voice_tuning_mode(node) == Some(profile.mode)
        && approx_eq_f32(
            node.params.get("pitch_semitones").and_then(toml_f32),
            profile.params.pitch_semitones,
        )
        && approx_eq_f32(
            node.params.get("formant_shift_st").and_then(toml_f32),
            profile.params.formant_shift_st,
        )
        && approx_eq_f32(
            node.params.get("stereo_width_pct").and_then(toml_f32),
            profile.params.stereo_width_pct,
        )
        && approx_eq_f32(
            node.params.get("mix_pct").and_then(toml_f32),
            profile.params.mix_pct,
        )
        && approx_eq_f32(
            Some(
                node.params
                    .get("breathiness_pct")
                    .and_then(toml_f32)
                    .unwrap_or(0.0),
            ),
            profile.params.breathiness_pct,
        )
        && approx_eq_f32(
            Some(
                node.params
                    .get("spectral_tilt_db")
                    .and_then(toml_f32)
                    .unwrap_or(0.0),
            ),
            profile.params.spectral_tilt_db,
        )
        && profile
            .target_f0_hz
            .is_none_or(|t| approx_eq_f32(node.params.get("target_f0_hz").and_then(toml_f32), t))
        && profile.baseline.is_none_or(|b| {
            approx_eq_f32(
                node.params.get("baseline_f0_hz").and_then(toml_f32),
                b.f0_median_hz,
            )
        })
}

// Keep unused imports silenced when building wasm32
#[allow(dead_code)]
fn _unused_markers() -> (Option<InputDevice>, Option<OutputDevice>) {
    (None, None)
}

impl Drop for GuiEngineBridge {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(not(target_family = "wasm"))]
fn save_config_and_record_parts(
    config_path: &Path,
    cfg: &VoxidConfig,
    config_profiles: &mut Vec<ConfigProfile>,
    last_written_toml: &mut Option<String>,
    config_save_count: &mut u64,
) -> Result<(), EngineError> {
    vfs::save_config(config_path, cfg).map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
    if let Some(ref active_cp_id) = cfg.active_config_profile {
        let existing = vfs::load_config_profile(config_path, active_cp_id).ok();
        let (name, description, include_audio) = match existing {
            Some(ref cp) => (cp.name.clone(), cp.description.clone(), cp.audio.is_some()),
            None => (active_cp_id.clone(), None, false),
        };
        let updated =
            ConfigProfile::from_config(active_cp_id, name, description, include_audio, cfg);
        vfs::save_config_profile(config_path, &updated)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if let Some(slot) = config_profiles.iter_mut().find(|p| p.id == *active_cp_id) {
            *slot = updated;
        } else {
            config_profiles.push(updated);
            config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
    }
    if let Ok(toml_str) = cfg.to_toml_string() {
        *last_written_toml = Some(toml_str);
    }
    *config_save_count = config_save_count.saturating_add(1);
    Ok(())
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

#[cfg(all(test, unix, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use voxid::config::{
        ChannelGroup, GroupKind, InputDevice, InputSoloMode, InputSourceKind, OutputDevice,
        OutputTargetKind,
    };

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    #[cfg(target_os = "macos")]
    fn temp_dir(label: &str) -> PathBuf {
        let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("voxid-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn adr0129_a4_embedded_ipc_mute_and_group_enabled_use_live_commands() {
        let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("voxid-adr0129-bridge-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("run");

        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice {
            id: "mic-1".to_string(),
            name: "Mic 1".to_string(),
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
            channel_mode: Default::default(),
            eq: Default::default(),
            mute_system_output: false,
        });
        cfg.outputs.push(OutputDevice {
            id: "bus-1".to_string(),
            name: "Bus 1".to_string(),
            enabled: true,
            target_kind: OutputTargetKind::Virtual,
            driver_device: None,
            gain_db: 0.0,
            mute: false,
            monitor: false,
            eq: Default::default(),
        });
        cfg.groups.push(ChannelGroup {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            kind: GroupKind::Dca,
            member_ids: vec!["mic-1".to_string()],
            enabled: true,
            gain_db: 0.0,
            mute: false,
            solo: false,
            monitor: false,
            collapsed: false,
        });
        vfs::save_config(&cfg_path, &cfg).unwrap();

        let mut bridge = GuiEngineBridge::startup(cfg_path, rt_dir).unwrap();
        assert_eq!(bridge.structural_rebuilds, 0);

        // Live IPC commands must NOT trigger apply_structural_config
        assert!(matches!(
            bridge.handle_embedded_ipc(IpcRequest::DevicesMute {
                id: "mic-1".to_string(),
                kind: Some("input".to_string()),
                muted: true,
            }),
            IpcResponse::Ok
        ));
        assert!(bridge.config().inputs[0].mute);

        assert!(matches!(
            bridge.handle_embedded_ipc(IpcRequest::BusMute {
                id: "bus-1".to_string(),
                muted: true,
            }),
            IpcResponse::Ok
        ));
        assert!(bridge.config().outputs[0].mute);

        assert!(matches!(
            bridge.handle_embedded_ipc(IpcRequest::GroupEnabled {
                id: "grp-1".to_string(),
                enabled: false,
            }),
            IpcResponse::Ok
        ));
        assert!(!bridge.config().groups[0].enabled);

        assert_eq!(
            bridge.structural_rebuilds, 0,
            "DevicesMute, BusMute, and GroupEnabled must not trigger structural rebuilds"
        );

        // ReloadConfig MUST still trigger apply_structural_config
        assert!(matches!(
            bridge.handle_embedded_ipc(IpcRequest::ReloadConfig),
            IpcResponse::Ok
        ));
        assert_eq!(bridge.structural_rebuilds, 1);

        bridge.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0133_a5_update_ducking_rule_live_without_structural_rebuild() {
        let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("voxid-adr0133-a5-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("rt");
        std::fs::create_dir_all(&rt_dir).unwrap();

        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("bgm", "BGM"));
        cfg.inputs.push(InputDevice::new("mic", "Mic"));
        cfg.outputs.push(OutputDevice::new("stream", "Stream"));
        cfg.ducking.push(SidechainDuckingConfig::new(
            "duck-live",
            "mic",
            DuckingTarget::Input("bgm".to_string()),
        ));
        vfs::save_config(&cfg_path, &cfg).unwrap();

        let mut bridge = GuiEngineBridge::startup(cfg_path, rt_dir).unwrap();
        assert_eq!(bridge.structural_rebuilds, 0);

        bridge
            .update_ducking_rule(
                "duck-live",
                DuckingRuleUpdate {
                    threshold_db: Some(-42.0),
                    range_db: Some(-24.0),
                    ratio: Some(10.0),
                    ..Default::default()
                },
            )
            .expect("live update_ducking_rule");

        assert_eq!(
            bridge.structural_rebuilds, 0,
            "update_ducking_rule must not trigger apply_structural_config"
        );
        let updated = &bridge.ducking_rules()[0];
        assert!((updated.threshold_db - (-42.0)).abs() < 1e-6);
        assert!((updated.range_db - (-24.0)).abs() < 1e-6);
        assert!((updated.ratio - 10.0).abs() < 1e-6);

        bridge.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0134_a6_switch_snapshot_noop_and_set_graph_stream_preserving_swap() {
        let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("voxid-adr0134-a6-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("rt");
        std::fs::create_dir_all(&rt_dir).unwrap();

        let mut cfg = VoxidConfig {
            active_snapshot: Some("snap-1".to_string()),
            ..VoxidConfig::default()
        };
        cfg.inputs.push(InputDevice::new("mic", "Mic"));
        cfg.outputs.push(OutputDevice::new("stream", "Stream"));
        vfs::save_config(&cfg_path, &cfg).unwrap();

        let mut bridge = GuiEngineBridge::startup(cfg_path, rt_dir).unwrap();
        assert_eq!(bridge.structural_rebuilds, 0);

        // Same snapshot -> no-op.
        bridge
            .switch_snapshot("snap-1")
            .expect("same snapshot noop");
        assert_eq!(
            bridge.structural_rebuilds, 0,
            "switching to active snapshot must be a no-op"
        );

        // Graph-only edit via set_graph -> stream-preserving swap (no structural rebuild).
        let mut graph = AudioGraphConfig::default();
        graph.nodes.push(GraphNodeConfig {
            id: "n-in".to_string(),
            kind: GraphNodeKind::Input,
            label: Some("Mic".to_string()),
            position: NodePosition { x: 0.0, y: 0.0 },
            enabled: true,
            bypass: false,
            device_id: Some("mic".to_string()),
            params: Default::default(),
        });
        graph.nodes.push(GraphNodeConfig {
            id: "n-gain".to_string(),
            kind: GraphNodeKind::GainPan,
            label: Some("Gain".to_string()),
            position: NodePosition { x: 150.0, y: 0.0 },
            enabled: true,
            bypass: false,
            device_id: None,
            params: Default::default(),
        });
        graph.nodes.push(GraphNodeConfig {
            id: "n-out".to_string(),
            kind: GraphNodeKind::Output,
            label: Some("Stream".to_string()),
            position: NodePosition { x: 300.0, y: 0.0 },
            enabled: true,
            bypass: false,
            device_id: Some("stream".to_string()),
            params: Default::default(),
        });
        graph.edges.push(GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-in".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-gain".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        });
        graph.edges.push(GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-gain".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-out".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        });

        bridge
            .set_graph(graph)
            .expect("set_graph stream-preserving swap");
        assert_eq!(
            bridge.structural_rebuilds, 0,
            "graph-only set_graph must not trigger structural rebuild"
        );

        bridge.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0145_i1_non_test_temp_runtime_dir_uses_default_shm() {
        let tmpdir = std::env::temp_dir().join("voxid-501");
        assert_eq!(
            resolve_shm_open_target(&tmpdir, false, false, None),
            ShmOpenTarget::Default,
            "production build with $TMPDIR runtime_dir must use open_default"
        );
        let slash_tmp = PathBuf::from("/tmp/voxid-test");
        assert_eq!(
            resolve_shm_open_target(&slash_tmp, false, false, None),
            ShmOpenTarget::Default,
            "production build with /tmp runtime_dir must use open_default"
        );
        assert_eq!(
            resolve_shm_open_target(&tmpdir, false, false, Some(std::ffi::OsStr::new(""))),
            ShmOpenTarget::Default,
            "empty VOXID_TEST_SHM_FILE must behave as unset"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0148_i1_runtime_dir_under_tmpdir_does_not_force_isolated_shm() {
        let tmpdir = std::env::temp_dir().join("voxid-501");
        let isolated_candidate = tmpdir.join("voxid-shm-v1");
        let target = resolve_shm_open_target(&tmpdir, false, false, None);
        assert_ne!(
            target,
            ShmOpenTarget::IsolatedFile(isolated_candidate),
            "production build with $TMPDIR/voxid-501 must not force isolated SHM under runtime_dir"
        );
        assert_eq!(
            target,
            ShmOpenTarget::Default,
            "production build with $TMPDIR/voxid-501 must route to canonical SHM"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0145_i2_explicit_env_or_test_mode_uses_isolated_shm() {
        let rt_dir = PathBuf::from("/var/folders/xx/voxid-501");
        assert_eq!(
            resolve_shm_open_target(
                &rt_dir,
                false,
                false,
                Some(std::ffi::OsStr::new("/tmp/custom-shm")),
            ),
            ShmOpenTarget::IsolatedFile(PathBuf::from("/tmp/custom-shm"))
        );
        assert_eq!(
            resolve_shm_open_target(&rt_dir, false, false, Some(std::ffi::OsStr::new("1"))),
            ShmOpenTarget::IsolatedFile(rt_dir.join("voxid-shm-v1"))
        );
        assert_eq!(
            resolve_shm_open_target(&rt_dir, false, false, Some(std::ffi::OsStr::new("true"))),
            ShmOpenTarget::IsolatedFile(rt_dir.join("voxid-shm-v1"))
        );
        assert_eq!(
            resolve_shm_open_target(&rt_dir, true, false, None),
            ShmOpenTarget::IsolatedFile(rt_dir.join("voxid-shm-v1"))
        );
        assert_eq!(
            resolve_shm_open_target(&rt_dir, false, true, None),
            ShmOpenTarget::IsolatedFile(rt_dir.join("voxid-shm-v1"))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0145_i3_shared_arena_matches_backend_and_io_driver() {
        let dir = temp_dir("adr0145_i3");
        let shm_path = dir.join("voxid-shm-v1");
        let backend = voxid::backend::MacOsShmAudioBackend::open_file(&shm_path).unwrap();
        let arena = backend.shared_arena();
        let mut driver = voxid::io::PlatformAudioIoDriver::new(256);
        driver.set_virtual_shm_arena(Arc::clone(&arena));
        let driver_arena = driver
            .virtual_shm_arena()
            .expect("io_driver must retain virtual_shm_arena");
        assert!(
            Arc::ptr_eq(&arena, driver_arena),
            "backend shared_arena and io_driver virtual_shm_arena must point to the same ShmArena"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0145_i4_bridge_restart_paths_preserve_virtual_shm_arena() {
        let dir = temp_dir("adr0145_i4");
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("runtime");
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic", "Mic"));
        cfg.outputs.push(OutputDevice::new("stream", "Stream"));
        vfs::save_config(&cfg_path, &cfg).unwrap();

        let mut bridge = GuiEngineBridge::startup(cfg_path.clone(), rt_dir).unwrap();
        let bridge_arena = bridge
            .virtual_shm_arena
            .as_ref()
            .expect("bridge must hold virtual_shm_arena after startup")
            .clone();
        let initial_driver_arena = bridge
            .io_driver
            .as_ref()
            .and_then(|d| d.virtual_shm_arena())
            .expect("initial io_driver must have virtual_shm_arena");
        assert!(Arc::ptr_eq(&bridge_arena, initial_driver_arena));

        // 1. Synchronous buffer frames update
        bridge.set_buffer_frames(512).unwrap();
        let sync_driver_arena = bridge
            .io_driver
            .as_ref()
            .and_then(|d| d.virtual_shm_arena())
            .expect("sync buffer update io_driver must retain virtual_shm_arena");
        assert!(Arc::ptr_eq(&bridge_arena, sync_driver_arena));

        // 2. Asynchronous buffer frames switch
        assert!(bridge.begin_buffer_frames_switch(256).unwrap());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match bridge.poll_buffer_frames_switch() {
                Some(BufferSwitchPoll::Completed(_))
                | Some(BufferSwitchPoll::FailedRecovered { .. }) => {
                    break;
                }
                _ if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                _ => panic!("timed out waiting for async buffer switch"),
            }
        }
        let async_driver_arena = bridge
            .io_driver
            .as_ref()
            .and_then(|d| d.virtual_shm_arena())
            .expect("async buffer switch io_driver must retain virtual_shm_arena");
        assert!(Arc::ptr_eq(&bridge_arena, async_driver_arena));

        // 3. Config reload (structural change so driver is stopped and restarted)
        cfg.inputs.push(InputDevice::new("mic2", "Mic 2"));
        bridge.apply_structural_config_impl(cfg, false).unwrap();
        let reload_driver_arena = bridge
            .io_driver
            .as_ref()
            .and_then(|d| d.virtual_shm_arena())
            .expect("config reload io_driver must retain virtual_shm_arena");
        assert!(Arc::ptr_eq(&bridge_arena, reload_driver_arena));

        // 4. Monitor driver restart
        bridge.restart_io_driver_async();
        bridge.wait_for_monitor_device_switch();
        let monitor_driver_arena = bridge
            .io_driver
            .as_ref()
            .and_then(|d| d.virtual_shm_arena())
            .expect("monitor restart io_driver must retain virtual_shm_arena");
        assert!(Arc::ptr_eq(&bridge_arena, monitor_driver_arena));

        bridge.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0155_i3_a3_set_bus_enabled_notifies_io_driver() {
        let dir = temp_dir("adr0155_i3");
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("runtime");
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic", "Mic"));
        let mut out = OutputDevice::new("stream", "Stream");
        out.enabled = false;
        cfg.outputs.push(out);
        vfs::save_config(&cfg_path, &cfg).unwrap();

        let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
        let bus_id = ChannelId(OUTPUT_CHANNEL_ID_OFFSET);
        assert_eq!(
            bridge
                .io_driver
                .as_ref()
                .and_then(|d| d.last_output_enabled_call()),
            None
        );

        bridge.set_bus_enabled(bus_id, true).unwrap();
        assert_eq!(
            bridge
                .io_driver
                .as_ref()
                .and_then(|d| d.last_output_enabled_call()),
            Some((0, true)),
            "set_bus_enabled(true) must notify io_driver.set_output_enabled(0, true)"
        );

        bridge.set_bus_enabled(bus_id, false).unwrap();
        assert_eq!(
            bridge
                .io_driver
                .as_ref()
                .and_then(|d| d.last_output_enabled_call()),
            Some((0, false)),
            "set_bus_enabled(false) must notify io_driver.set_output_enabled(0, false)"
        );

        bridge.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0145_a1_a2_bridge_shm_selection_and_wiring() {
        adr0145_i1_non_test_temp_runtime_dir_uses_default_shm();
        adr0145_i2_explicit_env_or_test_mode_uses_isolated_shm();
        adr0145_i3_shared_arena_matches_backend_and_io_driver();
        adr0145_i4_bridge_restart_paths_preserve_virtual_shm_arena();
    }
}
