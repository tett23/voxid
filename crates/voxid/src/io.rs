//! Real-time audio I/O driver abstraction, deterministic `MemoryIoDriver`,
//! and platform audio thread runner (ADR 0015).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::backend::DeviceLifecycleState;
use crate::backend::ring::OwnedSharedRing;
use crate::capture::{
    CaptureBridgePool, CaptureProducer, CaptureSlotConfig, DEFAULT_MAX_CAPTURE_BURST,
};
use crate::config::{CaptureBlockPolicy, InputSourceKind, OutputTargetKind, VoxidConfig};
use crate::engine::smoothing::{
    SmoothedParam, smoothing_samples_for_rate, startup_fade_samples_for_rate,
};
use crate::engine::{AudioGraph, EngineError};
use crate::mixer::StereoFrame;
pub use crate::telemetry::{DeviceLatencyMetrics, IoClockMode};

#[cfg(not(target_arch = "wasm32"))]
mod input_swap;
#[cfg(not(target_arch = "wasm32"))]
// Used by the engine host, and beyond that only on macOS.
#[cfg_attr(not(all(feature = "ipc", target_os = "macos")), allow(dead_code))]
mod lost_devices;
#[cfg(not(target_arch = "wasm32"))]
pub mod old_sound;
#[cfg(not(target_arch = "wasm32"))]
pub use input_swap::{IoInputHandles, IoInputs};
#[cfg(not(target_arch = "wasm32"))]
mod reconfigure;
#[cfg(not(target_arch = "wasm32"))]
pub use reconfigure::ReconfigurableIo;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use reconfigure::tests::Driven;

#[cfg(target_os = "macos")]
pub(crate) use lost_devices::LossDetection;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub(crate) use lost_devices::{AbsentDevice, DefaultDevices, OpenDevice};
#[cfg(any(target_os = "macos", all(feature = "ipc", not(target_arch = "wasm32"))))]
pub(crate) use lost_devices::{DeviceKey, UsableDevices};

/// CoreAudio `kAudioDevicePropertyMute` (`'mute'`) のスコープ解決と読み書きを抽象化するトレイト。
pub trait OsOutputMuteBackend {
    fn default_output_uid(&self) -> Option<String>;
    fn is_mute_settable(&self, device_uid: &str) -> bool;
    fn get_mute(&self, device_uid: &str) -> Result<bool, String>;
    fn set_mute(&self, device_uid: &str, muted: bool) -> Result<(), String>;
}

/// アプリが OS 既定出力をミュートした場合のみクリーン終了時に元の状態へ戻すガード。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OsOutputMuteGuard {
    pub device_uid: Option<String>,
    pub previous_muted: bool,
    pub voxid_applied_mute: bool,
}

impl OsOutputMuteGuard {
    /// Records an OS output mute applied by `voxid` so clean exit can restore `previous_muted`.
    pub fn record_applied_mute(&mut self, device_uid: String, previous_muted: bool) {
        self.device_uid = Some(device_uid);
        self.previous_muted = previous_muted;
        self.voxid_applied_mute = true;
    }

    /// Clears the guard state (for example when the user manually unmutes via the toggle).
    pub fn clear(&mut self) {
        self.device_uid = None;
        self.previous_muted = false;
        self.voxid_applied_mute = false;
    }

    /// Restores the previous OS output mute state if `voxid` applied the mute.
    ///
    /// Runs at most once per applied mute and logs without panicking if restoration fails.
    pub fn restore(&mut self, backend: &dyn OsOutputMuteBackend) {
        if !self.voxid_applied_mute {
            return;
        }
        let previous_muted = self.previous_muted;
        let device_uid = self.device_uid.take();
        self.voxid_applied_mute = false;
        self.previous_muted = false;
        if let Some(uid) = device_uid
            && let Err(err) = backend.set_mute(&uid, previous_muted)
        {
            eprintln!("voxid: failed to restore OS output mute state for `{uid}`: {err}");
        }
    }
}

/// Fallback [`OsOutputMuteBackend`] for non-macOS platforms.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedOsOutputMuteBackend;

impl OsOutputMuteBackend for UnsupportedOsOutputMuteBackend {
    fn default_output_uid(&self) -> Option<String> {
        None
    }

    fn is_mute_settable(&self, _device_uid: &str) -> bool {
        false
    }

    fn get_mute(&self, _device_uid: &str) -> Result<bool, String> {
        Err("OS output mute is only supported on macOS".to_string())
    }

    fn set_mute(&self, _device_uid: &str, _muted: bool) -> Result<(), String> {
        Err("OS output mute is only supported on macOS".to_string())
    }
}

/// Returns the platform [`OsOutputMuteBackend`].
#[must_use]
pub fn default_os_output_mute_backend() -> Box<dyn OsOutputMuteBackend> {
    #[cfg(all(target_os = "macos", not(target_family = "wasm")))]
    {
        Box::new(crate::io_macos::MacOsOsOutputMuteBackend)
    }
    #[cfg(not(all(target_os = "macos", not(target_family = "wasm"))))]
    {
        Box::new(UnsupportedOsOutputMuteBackend)
    }
}

/// Maximum input or output buses handled without dynamic slice-table allocation.
const MAX_IO_SLOTS: usize = 32;

/// Default upper bound on non-direct capture callback block size in frames (ADR 0123).
pub const DEFAULT_CAPTURE_BLOCK_FRAMES: usize = 128;

/// Returns the requested non-direct capture callback block size for `policy` (ADR 0123 / ADR 0188).
#[inline]
#[must_use]
pub fn capture_block_frames_for_policy(block_frames: usize, policy: CaptureBlockPolicy) -> usize {
    match policy {
        CaptureBlockPolicy::Decoupled128 => block_frames.clamp(1, DEFAULT_CAPTURE_BLOCK_FRAMES),
        CaptureBlockPolicy::MatchOutput => block_frames.clamp(
            crate::config::MIN_BUFFER_FRAMES as usize,
            crate::config::MAX_BUFFER_FRAMES as usize,
        ),
    }
}

/// Keeps the configured period unless hardware reports a shorter output period.
#[cfg(any(target_os = "macos", test))]
fn matched_output_period_frames(
    configured_frames: usize,
    physical_timing: Option<(u32, u32)>,
) -> usize {
    let Some((physical_frames, physical_rate)) = physical_timing else {
        return configured_frames;
    };
    if physical_rate <= crate::backend::SAMPLE_RATE_HZ || physical_frames == 0 {
        return configured_frames;
    }
    let engine_frames = (u64::from(physical_frames) * u64::from(crate::backend::SAMPLE_RATE_HZ))
        .div_ceil(u64::from(physical_rate));
    let engine_frames = engine_frames.min(configured_frames as u64) as usize;
    capture_block_frames_for_policy(engine_frames, CaptureBlockPolicy::MatchOutput)
}

/// Legacy compatibility wrapper returning the decoupled `<= 128` capture block size (ADR 0123 / ADR 0188).
#[inline]
#[must_use]
pub fn capture_block_frames(block_frames: usize) -> usize {
    capture_block_frames_for_policy(block_frames, CaptureBlockPolicy::Decoupled128)
}

/// Builds per-input ASRC slot configs for the specified [`CaptureBlockPolicy`] (ADR 0188).
#[must_use]
pub fn build_asrc_slot_configs_for_policy(
    config: &VoxidConfig,
    block_frames: usize,
    enable_fades: bool,
    policy: CaptureBlockPolicy,
) -> Vec<CaptureSlotConfig> {
    build_asrc_slot_configs_with_period(
        config,
        block_frames,
        block_frames,
        enable_fades,
        policy,
        MacOsCaptureProfile::Legacy,
    )
}

fn build_asrc_slot_configs_with_period(
    config: &VoxidConfig,
    block_frames: usize,
    capture_period_frames: usize,
    enable_fades: bool,
    policy: CaptureBlockPolicy,
    profile: MacOsCaptureProfile,
) -> Vec<CaptureSlotConfig> {
    let input_block_frames = capture_block_frames_for_policy(capture_period_frames, policy);
    let actual_in_block = input_block_frames.max(DEFAULT_MAX_CAPTURE_BURST);
    let ring_capacity = (block_frames * 16).max(actual_in_block * 8).max(4096);
    #[cfg(not(target_os = "macos"))]
    let _ = profile;
    let slots: Vec<_> = config
        .inputs
        .iter()
        .map(|inp| {
            let uses_capture_ring = !matches!(
                inp.source_kind,
                InputSourceKind::LoopAudio
                    | InputSourceKind::OneShotAudio
                    | InputSourceKind::SeQueue
                    | InputSourceKind::BgmDeck
                    | InputSourceKind::FoleyLoops
            );
            let slot_fades = enable_fades && uses_capture_ring;
            let asrc = match policy {
                CaptureBlockPolicy::Decoupled128 => {
                    crate::capture::AsrcConfig::for_io_block_frames(
                        input_block_frames,
                        block_frames,
                        ring_capacity,
                    )
                }
                CaptureBlockPolicy::MatchOutput => {
                    crate::capture::AsrcConfig::for_matched_io_block_frames(
                        input_block_frames,
                        capture_period_frames,
                        ring_capacity,
                    )
                }
            };
            CaptureSlotConfig::with_asrc(
                inp.id.clone(),
                crate::backend::SAMPLE_RATE_HZ,
                ring_capacity,
                asrc,
            )
            .with_enabled(inp.enabled)
            .with_startup_fade(slot_fades)
            .with_prime_wait(slot_fades)
            .with_uses_capture_ring(uses_capture_ring)
        })
        .collect();
    #[cfg(target_os = "macos")]
    let slots = if let MacOsCaptureProfile::ValidatedSystemTap {
        slot,
        reserve,
        capacity,
        high_watermark,
        sawtooth,
        ..
    } = profile
    {
        let mut slots = slots;
        let config = &mut slots[slot];
        config.set_output_request_priming(
            capacity,
            crate::capture::AsrcConfig {
                target_fill_frames: reserve,
                high_watermark_frames: high_watermark,
                sawtooth_offset_frames: sawtooth,
                ..config.asrc
            },
        );
        slots
    } else {
        slots
    };
    slots
}

fn build_asrc_slot_configs(
    config: &VoxidConfig,
    block_frames: usize,
    enable_fades: bool,
) -> Vec<CaptureSlotConfig> {
    build_asrc_slot_configs_for_policy(
        config,
        block_frames,
        enable_fades,
        config.audio.capture_block_policy,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MacOsCaptureProfile {
    Legacy,
    #[cfg(target_os = "macos")]
    ValidatedSystemTap {
        slot: usize,
        tap_frames: u32,
        reserve: usize,
        capacity: usize,
        high_watermark: usize,
        sawtooth: usize,
    },
}

impl MacOsCaptureProfile {
    #[cfg(target_os = "macos")]
    fn validated(slot: usize) -> Self {
        Self::ValidatedSystemTap {
            slot,
            tap_frames: 32,
            reserve: 64,
            capacity: 8192,
            high_watermark: 2048,
            sawtooth: 263,
        }
    }

    #[cfg(target_os = "macos")]
    fn select(
        config: &VoxidConfig,
        mode: IoClockMode,
        frames: usize,
        taps: bool,
        supported: bool,
        timing: Option<(u32, u32)>,
    ) -> Self {
        if mode != IoClockMode::OutputCallbackDirect
            || frames != 512
            || config.audio.buffer_frames != 512
            || config.audio.capture_block_policy != CaptureBlockPolicy::MatchOutput
            || !taps
            || !supported
            || timing != Some((512, 44_100))
        {
            return Self::Legacy;
        }
        let mut slots = config.inputs.iter().enumerate().filter(|(_, input)| {
            input.enabled && input.source_kind == InputSourceKind::SystemAudio
        });
        match (slots.next(), slots.next()) {
            (Some((slot, _)), None) => Self::validated(slot),
            _ => Self::Legacy,
        }
    }

    #[cfg(target_os = "macos")]
    fn slot(self) -> Option<usize> {
        match self {
            Self::Legacy => None,
            Self::ValidatedSystemTap { slot, .. } => Some(slot),
        }
    }
}

#[cfg(target_os = "macos")]
fn start_macos_transaction<G, C, T>(
    graph: G,
    candidate: MacOsCaptureProfile,
    prepare: impl FnOnce() -> Result<C, EngineError>,
    activate: impl FnOnce(&mut C) -> Result<(), EngineError>,
    mut start: impl FnMut(G, MacOsCaptureProfile, Option<&C>) -> Result<T, (G, EngineError)>,
    restore: impl FnOnce(C) -> Result<(), EngineError>,
    fallback: impl FnOnce(EngineError),
) -> Result<(T, Option<C>), (G, EngineError)> {
    if candidate == MacOsCaptureProfile::Legacy {
        return start(graph, candidate, None).map(|stream| (stream, None));
    }
    let (graph, failure) = match prepare() {
        Ok(mut guard) => {
            let attempt = match activate(&mut guard) {
                Ok(()) => start(graph, candidate, Some(&guard)),
                Err(err) => Err((graph, err)),
            };
            match attempt {
                Ok(stream) => return Ok((stream, Some(guard))),
                Err((graph, failure)) => {
                    if let Err(restoration) = restore(guard) {
                        return Err((
                            graph,
                            EngineError::Ipc(format!(
                                "validated System Audio: {failure}; restore failed: {restoration}"
                            )),
                        ));
                    }
                    (graph, failure)
                }
            }
        }
        Err(failure) => (graph, failure),
    };
    fallback(failure);
    start(graph, MacOsCaptureProfile::Legacy, None).map(|stream| (stream, None))
}

/// Observed hardware buffer and latency metrics for an open OS capture stream (ADR 0188).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CaptureStreamLatencyReport {
    pub input_id: String,
    pub source_kind: InputSourceKind,
    pub requested_buffer_frames: u32,
    pub latency_metrics: DeviceLatencyMetrics,
}

/// Evaluates non-fatal capture buffer mismatch and short-cycle diagnostics (ADR 0188).
#[must_use]
pub fn capture_latency_warnings(
    report: &CaptureStreamLatencyReport,
    output_block_frames: usize,
    policy: CaptureBlockPolicy,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let actual = report.latency_metrics.actual_buffer_frames;
    let requested = report.requested_buffer_frames;
    if actual != requested {
        warnings.push(format!(
            "capture buffer size mismatch for input `{}`: requested_buffer_frames={requested}, actual_buffer_frames={actual}",
            report.input_id
        ));
    }
    if policy == CaptureBlockPolicy::Decoupled128
        && actual > 0
        && actual < output_block_frames as u32
    {
        warnings.push(format!(
            "capture input `{}` {}: actual_buffer_frames={actual}, block_frames={output_block_frames}; consider capture_block_policy = \"match_output\"",
            report.input_id,
            crate::diagnostics::CAPTURE_POLICY_HINT_MARKER
        ));
    }
    warnings
}

/// Runtime statistics reported by an [`AudioIoDriver`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoDriverStats {
    pub callbacks_processed: u64,
    pub input_xruns: u64,
    pub output_xruns: u64,
    pub capture_xruns: u64,
    pub capture_discard_events: u64,
    pub capture_discard_frames: u64,
    pub startup_capture_discard_events: u64,
    pub startup_capture_discard_frames: u64,
    pub inactive_capture_skips: u64,
    pub faulted_slots: u32,
    pub last_render_status: i32,
    pub clock_mode: IoClockMode,
    pub latency_metrics: DeviceLatencyMetrics,
}

/// Resolved clock mode and master physical output selection for a [`VoxidConfig`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IoClockPlan {
    pub mode: IoClockMode,
    /// Device UID of the master physical output (`None` means OS default output device).
    pub master_output_uid: Option<String>,
    /// Output bus index when the master output comes from `config.outputs` instead of `monitor_device`.
    pub master_output_bus: Option<usize>,
    /// Per-input-slot flag indicating direct synchronous delivery (no input SPSC ring).
    pub direct_input_slots: [bool; MAX_IO_SLOTS],
    /// Per-output-slot flag indicating the physical output matches the master output device
    /// and must not open a duplicate extra output stream.
    pub duplicate_master_outputs: [bool; MAX_IO_SLOTS],
}

/// Resolves the [`IoClockPlan`] from `config`, optionally resolving OS default device UIDs
/// via `resolve_default_uid(is_input)` when `driver_device` / `monitor_device` is `"System Default"`
/// or `None`.
#[must_use]
pub fn select_clock_plan_with_resolver<F>(
    config: &VoxidConfig,
    mut resolve_default_uid: F,
) -> IoClockPlan
where
    F: FnMut(bool) -> Option<String>,
{
    let mut direct_input_slots = [false; MAX_IO_SLOTS];
    let mut duplicate_master_outputs = [false; MAX_IO_SLOTS];

    let (master_output_uid, master_output_bus) =
        if let Some(mon) = config.monitor_device.as_deref().filter(|s| !s.is_empty()) {
            let uid = if mon == "System Default" {
                None
            } else {
                Some(mon.to_string())
            };
            (uid, None)
        } else if let Some((idx, out)) = config
            .outputs
            .iter()
            .enumerate()
            .find(|(_, o)| o.target_kind == OutputTargetKind::PhysicalDevice)
        {
            let uid = out
                .driver_device
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            (uid, Some(idx))
        } else {
            return IoClockPlan {
                mode: IoClockMode::TimerFallback,
                master_output_uid: None,
                master_output_bus: None,
                direct_input_slots,
                duplicate_master_outputs,
            };
        };

    let resolved_master_uid = master_output_uid
        .clone()
        .or_else(|| resolve_default_uid(false));
    let mut resolved_default_in_uid: Option<Option<String>> = None;

    for (idx, out) in config.outputs.iter().enumerate().take(MAX_IO_SLOTS) {
        if out.target_kind != OutputTargetKind::PhysicalDevice {
            continue;
        }
        if master_output_bus == Some(idx) {
            duplicate_master_outputs[idx] = true;
            continue;
        }
        if let Some(ref master_uid) = resolved_master_uid {
            let out_uid_opt = out
                .driver_device
                .as_deref()
                .filter(|s| !s.is_empty() && *s != "System Default")
                .map(str::to_string);
            let resolved_out_uid = out_uid_opt.or_else(|| resolved_master_uid.clone());
            if resolved_out_uid.as_deref() == Some(master_uid.as_str()) {
                duplicate_master_outputs[idx] = true;
            }
        }
    }

    let mut has_same_device_input = false;
    if let Some(ref master_uid) = resolved_master_uid {
        for (idx, inp) in config.inputs.iter().enumerate().take(MAX_IO_SLOTS) {
            if !inp.enabled || inp.source_kind != InputSourceKind::PhysicalDevice {
                continue;
            }
            let in_uid_opt = inp
                .driver_device
                .as_deref()
                .filter(|s| !s.is_empty() && *s != "System Default")
                .map(str::to_string);
            let resolved_in_uid = match in_uid_opt {
                Some(u) => Some(u),
                None => resolved_default_in_uid
                    .get_or_insert_with(|| resolve_default_uid(true))
                    .clone(),
            };
            if resolved_in_uid.as_deref() == Some(master_uid.as_str()) {
                direct_input_slots[idx] = true;
                has_same_device_input = true;
            }
        }
    }

    let mode = if has_same_device_input {
        IoClockMode::FullDuplexCallback
    } else {
        IoClockMode::OutputCallbackDirect
    };

    IoClockPlan {
        mode,
        master_output_uid,
        master_output_bus,
        direct_input_slots,
        duplicate_master_outputs,
    }
}

/// Id and name under which a master output that could not be opened is reported.
#[cfg(any(target_os = "macos", test))]
fn master_output_identity(config: &VoxidConfig, plan: &IoClockPlan) -> (String, String) {
    if let Some(out) = plan
        .master_output_bus
        .and_then(|idx| config.outputs.get(idx))
    {
        return (out.id.clone(), out.name.clone());
    }
    ("master-output".to_string(), monitor_display_name(config))
}

/// Name of the monitor device, as last seen while it was connected (root ADR 0254).
#[cfg(any(target_os = "macos", test))]
fn monitor_display_name(config: &VoxidConfig) -> String {
    config
        .monitor_device
        .as_deref()
        .filter(|uid| !uid.is_empty() && *uid != "System Default")
        .map_or("Master Output", |uid| {
            config.saved_monitor_name(uid).unwrap_or(uid)
        })
        .to_string()
}

/// Computes the next [`IoClockPlan`] using `select_clock_plan_with_resolver` and
/// applying the full-duplex sample-rate fallback predicate.
#[must_use]
pub fn compute_updated_clock_plan<F, G>(
    config: &VoxidConfig,
    resolve_default_uid: F,
    should_fallback_sample_rate: G,
) -> IoClockPlan
where
    F: FnMut(bool) -> Option<String>,
    G: FnOnce(Option<&str>) -> bool,
{
    let mut plan = select_clock_plan_with_resolver(config, resolve_default_uid);
    if plan.mode == IoClockMode::FullDuplexCallback
        && should_fallback_sample_rate(plan.master_output_uid.as_deref())
    {
        plan.mode = IoClockMode::OutputCallbackDirect;
        plan.direct_input_slots = [false; MAX_IO_SLOTS];
    }
    plan
}

/// Returns `true` when changing `old` to `new` requires rebuilding the audio stream
/// between `FullDuplexCallback` and `OutputCallbackDirect` or changing direct input slots.
#[must_use]
pub fn should_reconfigure_clock_plan(old: &IoClockPlan, new: &IoClockPlan) -> bool {
    old.mode != new.mode || old.direct_input_slots != new.direct_input_slots
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_io_device_counts(config: &VoxidConfig) -> Result<(), EngineError> {
    if config.inputs.len() > MAX_IO_SLOTS {
        return Err(EngineError::InvalidConfig(format!(
            "inputs has {} entries, exceeding MAX_IO_SLOTS ({MAX_IO_SLOTS})",
            config.inputs.len()
        )));
    }
    if config.outputs.len() > MAX_IO_SLOTS {
        return Err(EngineError::InvalidConfig(format!(
            "outputs has {} entries, exceeding MAX_IO_SLOTS ({MAX_IO_SLOTS})",
            config.outputs.len()
        )));
    }
    Ok(())
}

#[cfg(all(any(unix, target_os = "windows"), not(target_arch = "wasm32")))]
fn record_virtual_shm_truncation(warnings: &mut Vec<String>, truncated: usize) {
    if truncated > 0 {
        warnings.push(format!(
            "virtual SHM I/O left out {truncated} device(s) without a slot"
        ));
    }
}

#[cfg(any(unix, target_os = "windows"))]
fn build_virtual_input_enabled_flags(config: &VoxidConfig) -> Vec<Option<Arc<AtomicBool>>> {
    config
        .inputs
        .iter()
        .map(|inp| {
            if inp.source_kind == InputSourceKind::Virtual {
                Some(Arc::new(AtomicBool::new(inp.enabled)))
            } else {
                None
            }
        })
        .collect()
}

/// Pure configuration-only clock mode selection (ADR 0022).
#[must_use]
pub fn select_clock_mode(config: &VoxidConfig) -> IoClockMode {
    select_clock_plan_with_resolver(config, |_| None).mode
}

#[cfg(any(unix, target_os = "windows"))]
struct VirtualShmInput {
    shm_slot_idx: usize,
    producer: Option<CaptureProducer>,
    switch: VirtualInputSwitch,
    reset_generation: Arc<AtomicU64>,
    observed_generation: u64,
    /// `write_pos` of the ring when the route was made. A daemon start keeps it (root ADR 0292),
    /// so it tells whether anyone has written since.
    first_write_pos: u64,
}

#[cfg(any(unix, target_os = "windows"))]
struct VirtualShmOutput {
    bus_idx: usize,
    shm_slot_idx: usize,
    idle: old_sound::VirtualOutputIdle,
}

/// ON and OFF of a virtual input, as the audio thread sees it. What was written before the route
/// was made, or before the last switch to ON, is old (root ADR 0290).
#[cfg(any(unix, target_os = "windows"))]
struct VirtualInputSwitch {
    enabled: Arc<AtomicBool>,
    was_enabled: bool,
    stale: old_sound::VirtualInputStale,
}

#[cfg(any(unix, target_os = "windows"))]
impl VirtualInputSwitch {
    fn new(enabled: Arc<AtomicBool>, header: &crate::backend::SharedRingHeader) -> Self {
        Self {
            was_enabled: enabled.load(Ordering::Acquire),
            enabled,
            stale: old_sound::VirtualInputStale::new(header),
        }
    }

    fn is_on(&mut self, header: &crate::backend::SharedRingHeader) -> bool {
        let is_on = self.enabled.load(Ordering::Acquire);
        if is_on && !self.was_enabled {
            self.stale = old_sound::VirtualInputStale::new(header);
        }
        self.was_enabled = is_on;
        is_on
    }
}

#[cfg(any(unix, target_os = "windows"))]
struct VirtualShmIo {
    arena: crate::backend::SharedShmArena,
    inputs: Vec<VirtualShmInput>,
    outputs: Vec<VirtualShmOutput>,
    scratch: Vec<f32>,
    enable_fades: bool,
}

#[cfg(any(unix, target_os = "windows"))]
impl VirtualShmIo {
    /// A device gets a route only through its slot in `slots`. Also returns the number of virtual
    /// devices without a route (root ADR 0288).
    fn new(
        arena: crate::backend::SharedShmArena,
        slots: &crate::engine::VirtualSlotMap,
        config: &VoxidConfig,
        max_frames: usize,
        pool: &CaptureBridgePool,
        input_enabled_flags: &[Option<Arc<AtomicBool>>],
        enable_fades: bool,
    ) -> (Self, usize) {
        let slot_of = |direction, bus_idx: usize, id: &str| {
            let slot = slots.get(&(direction, id.to_string())).copied()?;
            (bus_idx < MAX_IO_SLOTS).then_some(slot)
        };
        let mut skipped = 0usize;
        let mut inputs = Vec::new();
        for (bus_idx, inp) in config.inputs.iter().enumerate() {
            if inp.source_kind != InputSourceKind::Virtual {
                continue;
            }
            let Some(shm_slot_idx) =
                slot_of(crate::backend::DeviceDirection::Input, bus_idx, &inp.id)
            else {
                skipped += 1;
                continue;
            };
            let Some(slot) = arena.slot(shm_slot_idx) else {
                continue;
            };
            let enabled = input_enabled_flags
                .get(bus_idx)
                .and_then(Clone::clone)
                .unwrap_or_else(|| Arc::new(AtomicBool::new(inp.enabled)));
            let reset_generation = pool
                .slot_reset_handle(bus_idx)
                .unwrap_or_else(|| Arc::new(AtomicU64::new(0)));
            let observed_generation = reset_generation.load(Ordering::Acquire);
            inputs.push(VirtualShmInput {
                shm_slot_idx,
                producer: pool.producer(bus_idx),
                switch: VirtualInputSwitch::new(enabled, &slot.header),
                reset_generation,
                observed_generation,
                first_write_pos: slot.header.write_pos.load(Ordering::Acquire),
            });
        }

        let mut outputs = Vec::new();
        for (bus_idx, out) in config.outputs.iter().enumerate() {
            if out.target_kind != OutputTargetKind::Virtual {
                continue;
            }
            let Some(shm_slot_idx) =
                slot_of(crate::backend::DeviceDirection::Output, bus_idx, &out.id)
            else {
                skipped += 1;
                continue;
            };
            let Some(slot) = arena.slot(shm_slot_idx) else {
                continue;
            };
            outputs.push(VirtualShmOutput {
                bus_idx,
                shm_slot_idx,
                idle: old_sound::VirtualOutputIdle::new(&slot.header),
            });
        }

        (
            Self {
                arena,
                inputs,
                outputs,
                scratch: vec![0.0_f32; max_frames.max(64) * 2],
                enable_fades,
            },
            skipped,
        )
    }

    fn pump_inputs(&mut self, frames: usize) {
        let chunk_frames = frames.min(self.scratch.len() / 2);
        if chunk_frames == 0 {
            return;
        }
        let sample_len = chunk_frames * 2;
        for route in &mut self.inputs {
            let Some(slot) = self.arena.slot(route.shm_slot_idx) else {
                continue;
            };
            if !route.switch.is_on(&slot.header) {
                continue;
            }
            if let Some(ref producer) = route.producer {
                let generation = route.reset_generation.load(Ordering::Acquire);
                if generation != route.observed_generation {
                    route.observed_generation = generation;
                    producer.reset_for_reconnect(self.enable_fades);
                }
                let write_pos = slot.header.write_pos.load(Ordering::Acquire);
                let read_pos = slot.header.read_pos.load(Ordering::Relaxed);
                let is_unfed = write_pos == route.first_write_pos && write_pos == read_pos;
                if !slot.header.peer_alive.load(Ordering::Acquire) || is_unfed {
                    continue;
                }
                let samples = &mut self.scratch[..sample_len];
                let _ = slot.read_frames_or_silence(samples);
                route.switch.stale.mute(read_pos, samples);
                let _ = producer.push_interleaved_frames(samples, 2);
            }
        }
    }

    fn write_outputs_from_slices(&mut self, out_bufs: &[Vec<StereoFrame>], frames: usize) {
        let chunk_frames = frames.min(self.scratch.len() / 2);
        if chunk_frames == 0 {
            return;
        }
        let sample_len = chunk_frames * 2;
        for route in &mut self.outputs {
            // The driver does not read then, and a full ring would delay the sound after the
            // switch to ON.
            if !self.arena.is_device_enabled(route.shm_slot_idx) {
                continue;
            }
            if let Some(buf) = out_bufs.get(route.bus_idx)
                && let Some(slot) = self.arena.slot(route.shm_slot_idx)
            {
                for (f, &[l, r]) in buf[..chunk_frames].iter().enumerate() {
                    self.scratch[f * 2] = if l.is_finite() { l } else { 0.0 };
                    self.scratch[f * 2 + 1] = if r.is_finite() { r } else { 0.0 };
                }
                let _ = slot.write_frames(&self.scratch[..sample_len]);
                route
                    .idle
                    .after_write(&slot.header, &slot.samples_bits, chunk_frames);
            }
        }
    }
}

#[cfg(target_os = "linux")]
struct VirtualRingInput {
    slot_idx: usize,
    producer: Option<CaptureProducer>,
    switch: VirtualInputSwitch,
    reset_generation: Arc<AtomicU64>,
    observed_generation: u64,
}

/// The state of the slot says whether the output is ON (root ADR 0290).
#[cfg(target_os = "linux")]
struct VirtualRingOutput {
    bus_idx: usize,
    slot_idx: usize,
}

#[cfg(target_os = "linux")]
struct VirtualRingIo {
    arena: Arc<crate::backend::VirtualRingArena>,
    inputs: Vec<VirtualRingInput>,
    outputs: Vec<VirtualRingOutput>,
    scratch: Vec<f32>,
    enable_fades: bool,
}

#[cfg(target_os = "linux")]
impl VirtualRingIo {
    fn new(
        arena: Arc<crate::backend::VirtualRingArena>,
        config: &VoxidConfig,
        max_frames: usize,
        pool: &CaptureBridgePool,
        device_ids: &std::collections::BTreeMap<
            (crate::backend::DeviceDirection, String),
            crate::backend::DeviceId,
        >,
        input_enabled_flags: &[Option<Arc<AtomicBool>>],
        enable_fades: bool,
    ) -> (Self, usize) {
        let mut inputs = Vec::new();
        let mut truncated = 0usize;
        for (bus_idx, inp) in config.inputs.iter().enumerate() {
            if inp.source_kind != InputSourceKind::Virtual {
                continue;
            }
            if bus_idx >= MAX_IO_SLOTS {
                truncated = truncated.saturating_add(1);
                continue;
            }
            let Some(&dev_id) =
                device_ids.get(&(crate::backend::DeviceDirection::Input, inp.id.clone()))
            else {
                continue;
            };
            let Some(slot_idx) =
                arena.slot_index_for(crate::backend::DeviceDirection::Input, dev_id)
            else {
                continue;
            };
            let Some(slot) = arena.slot(crate::backend::DeviceDirection::Input, slot_idx) else {
                continue;
            };
            let enabled = input_enabled_flags
                .get(bus_idx)
                .and_then(Clone::clone)
                .unwrap_or_else(|| Arc::new(AtomicBool::new(inp.enabled)));
            let reset_generation = pool
                .slot_reset_handle(bus_idx)
                .unwrap_or_else(|| Arc::new(AtomicU64::new(0)));
            let observed_generation = reset_generation.load(Ordering::Acquire);
            inputs.push(VirtualRingInput {
                slot_idx,
                producer: pool.producer(bus_idx),
                switch: VirtualInputSwitch::new(enabled, slot.ring.as_view().header()),
                reset_generation,
                observed_generation,
            });
        }

        let mut outputs = Vec::new();
        for (bus_idx, out) in config.outputs.iter().enumerate() {
            if out.target_kind != OutputTargetKind::Virtual {
                continue;
            }
            if bus_idx >= MAX_IO_SLOTS {
                truncated = truncated.saturating_add(1);
                continue;
            }
            let Some(&dev_id) =
                device_ids.get(&(crate::backend::DeviceDirection::Output, out.id.clone()))
            else {
                continue;
            };
            let Some(slot_idx) =
                arena.slot_index_for(crate::backend::DeviceDirection::Output, dev_id)
            else {
                continue;
            };
            outputs.push(VirtualRingOutput { bus_idx, slot_idx });
        }

        (
            Self {
                arena,
                inputs,
                outputs,
                scratch: vec![0.0_f32; max_frames.max(64) * 2],
                enable_fades,
            },
            truncated,
        )
    }

    fn pump_inputs(&mut self, frames: usize) {
        let chunk_frames = frames.min(self.scratch.len() / 2);
        if chunk_frames == 0 {
            return;
        }
        let sample_len = chunk_frames * 2;
        for route in &mut self.inputs {
            let Some(slot) = self
                .arena
                .slot(crate::backend::DeviceDirection::Input, route.slot_idx)
            else {
                continue;
            };
            let ring = slot.ring.as_view();
            if !route.switch.is_on(ring.header()) {
                continue;
            }
            let Some(ref producer) = route.producer else {
                continue;
            };
            let generation = route.reset_generation.load(Ordering::Acquire);
            if generation != route.observed_generation {
                route.observed_generation = generation;
                producer.reset_for_reconnect(self.enable_fades);
            }
            if !slot.is_streaming_ready() {
                continue;
            }
            let samples = &mut self.scratch[..sample_len];
            let read_pos = ring.header().read_pos.load(Ordering::Relaxed);
            let _ = ring.read_frames(samples);
            route.switch.stale.mute(read_pos, samples);
            let _ = producer.push_interleaved_frames(samples, 2);
        }
    }

    fn write_outputs_from_slices(&mut self, out_bufs: &[Vec<StereoFrame>], frames: usize) {
        let chunk_frames = frames.min(self.scratch.len() / 2);
        if chunk_frames == 0 {
            return;
        }
        let sample_len = chunk_frames * 2;
        for route in &self.outputs {
            let Some(buf) = out_bufs.get(route.bus_idx) else {
                continue;
            };
            let Some(slot) = self
                .arena
                .slot(crate::backend::DeviceDirection::Output, route.slot_idx)
            else {
                continue;
            };
            if !slot.is_streaming_ready() {
                continue;
            }
            for (f, &[l, r]) in buf[..chunk_frames].iter().enumerate() {
                self.scratch[f * 2] = if l.is_finite() { l } else { 0.0 };
                self.scratch[f * 2 + 1] = if r.is_finite() { r } else { 0.0 };
            }
            let _ = slot
                .ring
                .as_view()
                .write_frames(&self.scratch[..sample_len]);
        }
    }
}

/// Zero-allocation, lock-free audio callback processor driven directly from an OS
/// output or full-duplex hardware callback (ADR 0022).
pub struct DirectCallbackProcessor {
    graph: AudioGraph,
    pool: CaptureBridgePool,
    direct_input_slots: [bool; MAX_IO_SLOTS],
    out_bufs: Vec<Vec<StereoFrame>>,
    out_count: usize,
    monitor_buf: Vec<StereoFrame>,
    out_interleaved: Vec<f32>,
    extra_output_rings: Vec<Option<Arc<OwnedSharedRing>>>,
    extra_output_enabled: Vec<Arc<AtomicBool>>,
    master_output_bus: Option<usize>,
    max_block_frames: usize,
    clock_mode: IoClockMode,
    callbacks_processed: Arc<AtomicU64>,
    startup_fade: SmoothedParam,
    stop_fade: SmoothedParam,
    stop_fade_started: bool,
    #[cfg(unix)]
    virtual_shm: Option<VirtualShmIo>,
    #[cfg(unix)]
    virtual_input_enabled: Vec<Option<Arc<AtomicBool>>>,
    #[cfg(unix)]
    virtual_shm_truncated: usize,
    #[cfg(unix)]
    enable_fades: bool,
}

impl DirectCallbackProcessor {
    /// Preallocates all scratch buffers, capture SPSC slots, and extra output rings.
    #[must_use]
    pub fn from_config(
        graph: AudioGraph,
        config: &VoxidConfig,
        block_frames: usize,
        clock_mode: IoClockMode,
    ) -> Self {
        let plan = select_clock_plan_with_resolver(config, |_| None);
        Self::from_plan_with_fade(
            graph,
            config,
            block_frames,
            clock_mode,
            &plan,
            Arc::new(AtomicU64::new(0)),
            Arc::new(crate::diagnostics::CaptureDiagnosticCounters::default()),
            false,
        )
    }

    /// Preallocates all buffers from a resolved [`IoClockPlan`] and shared callback counter.
    #[must_use]
    pub fn from_plan(
        graph: AudioGraph,
        config: &VoxidConfig,
        block_frames: usize,
        clock_mode: IoClockMode,
        plan: &IoClockPlan,
        callbacks_processed: Arc<AtomicU64>,
    ) -> Self {
        Self::from_plan_with_fade(
            graph,
            config,
            block_frames,
            clock_mode,
            plan,
            callbacks_processed,
            Arc::new(crate::diagnostics::CaptureDiagnosticCounters::default()),
            true,
        )
    }

    /// Preallocates all buffers from a resolved [`IoClockPlan`], sharing both callback and
    /// capture diagnostic counters with [`PlatformAudioIoDriver`] (ADR 0182).
    #[must_use]
    pub fn from_plan_with_counters(
        graph: AudioGraph,
        config: &VoxidConfig,
        block_frames: usize,
        clock_mode: IoClockMode,
        plan: &IoClockPlan,
        callbacks_processed: Arc<AtomicU64>,
        capture_counters: Arc<crate::diagnostics::CaptureDiagnosticCounters>,
    ) -> Self {
        Self::from_plan_with_fade(
            graph,
            config,
            block_frames,
            clock_mode,
            plan,
            callbacks_processed,
            capture_counters,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn from_plan_with_fade(
        graph: AudioGraph,
        config: &VoxidConfig,
        block_frames: usize,
        clock_mode: IoClockMode,
        plan: &IoClockPlan,
        callbacks_processed: Arc<AtomicU64>,
        capture_counters: Arc<crate::diagnostics::CaptureDiagnosticCounters>,
        apply_startup_fade: bool,
    ) -> Self {
        Self::from_plan_with_capture_period(
            graph,
            config,
            block_frames,
            block_frames,
            clock_mode,
            plan,
            callbacks_processed,
            capture_counters,
            apply_startup_fade,
            MacOsCaptureProfile::Legacy,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn from_plan_with_capture_period(
        graph: AudioGraph,
        config: &VoxidConfig,
        block_frames: usize,
        capture_period_frames: usize,
        clock_mode: IoClockMode,
        plan: &IoClockPlan,
        callbacks_processed: Arc<AtomicU64>,
        capture_counters: Arc<crate::diagnostics::CaptureDiagnosticCounters>,
        apply_startup_fade: bool,
        profile: MacOsCaptureProfile,
    ) -> Self {
        let n = block_frames.max(64);
        let slot_configs = build_asrc_slot_configs_with_period(
            config,
            n,
            capture_period_frames.max(64),
            apply_startup_fade,
            config.audio.capture_block_policy,
            profile,
        );
        let pool = CaptureBridgePool::new_with_counters(&slot_configs, n, capture_counters);
        let out_count = config.outputs.len().clamp(1, MAX_IO_SLOTS);
        let mut extra_output_rings = Vec::with_capacity(out_count);
        let mut extra_output_enabled = Vec::with_capacity(out_count);
        for (idx, out) in config.outputs.iter().enumerate().take(out_count) {
            if out.target_kind == OutputTargetKind::PhysicalDevice
                && plan.master_output_bus != Some(idx)
                && !plan.duplicate_master_outputs[idx]
            {
                let ring = Arc::new(OwnedSharedRing::new((n * 16).max(4096)));
                ring.reset(true);
                extra_output_rings.push(Some(ring));
                extra_output_enabled.push(Arc::new(AtomicBool::new(out.enabled)));
            } else {
                extra_output_rings.push(None);
                extra_output_enabled.push(Arc::new(AtomicBool::new(false)));
            }
        }

        let startup_fade = if apply_startup_fade {
            let mut fade = SmoothedParam::new(0.0);
            fade.set_target(
                1.0,
                startup_fade_samples_for_rate(crate::backend::SAMPLE_RATE_HZ),
            );
            fade
        } else {
            SmoothedParam::new(1.0)
        };

        #[cfg(unix)]
        let virtual_input_enabled = build_virtual_input_enabled_flags(config);

        Self {
            graph,
            pool,
            direct_input_slots: plan.direct_input_slots,
            out_bufs: vec![vec![[0.0, 0.0]; n]; out_count],
            out_count,
            monitor_buf: vec![[0.0, 0.0]; n],
            out_interleaved: vec![0.0_f32; n * 2],
            extra_output_rings,
            extra_output_enabled,
            master_output_bus: plan.master_output_bus,
            max_block_frames: n,
            clock_mode,
            callbacks_processed,
            startup_fade,
            stop_fade: SmoothedParam::new(1.0),
            stop_fade_started: false,
            #[cfg(unix)]
            virtual_shm: None,
            #[cfg(unix)]
            virtual_input_enabled,
            #[cfg(unix)]
            virtual_shm_truncated: 0,
            #[cfg(unix)]
            enable_fades: apply_startup_fade,
        }
    }

    /// Sets the shared-memory arena for virtual audio I/O (ADR 0125), and the slot of each virtual
    /// device in there (root ADR 0288). Without it, virtual devices stay silent.
    #[cfg(unix)]
    pub fn set_virtual_shm_arena(
        &mut self,
        arena: Arc<crate::backend::ShmArena>,
        slots: &crate::engine::VirtualSlotMap,
        config: &VoxidConfig,
    ) {
        self.virtual_input_enabled = build_virtual_input_enabled_flags(config);
        let (vshm, truncated) = VirtualShmIo::new(
            crate::backend::SharedShmArena::Unix(arena),
            slots,
            config,
            self.max_block_frames,
            &self.pool,
            &self.virtual_input_enabled,
            self.enable_fades,
        );
        self.virtual_shm = Some(vshm);
        self.virtual_shm_truncated = truncated;
    }

    #[cfg(target_os = "macos")]
    fn take_virtual_shm_truncated(&mut self) -> usize {
        std::mem::take(&mut self.virtual_shm_truncated)
    }

    #[cfg(target_os = "macos")]
    fn virtual_input_enabled_handles(&self) -> Vec<Option<Arc<AtomicBool>>> {
        self.virtual_input_enabled.clone()
    }

    /// Returns the counter that makes input slot `slot` start anew when it grows.
    #[must_use]
    pub fn slot_reset_handle(&self, slot: usize) -> Option<Arc<AtomicU64>> {
        self.pool.slot_reset_handle(slot)
    }

    /// Returns the switch of input slot `slot`.
    #[must_use]
    pub fn slot_enabled_handle(&self, slot: usize) -> Option<Arc<AtomicBool>> {
        self.pool.slot_enabled_handle(slot)
    }

    #[cfg(target_os = "macos")]
    fn enable_startup_gate(&self) {
        self.pool.enable_startup_gate();
    }

    /// Returns the shared enable flag for extra physical output bus `bus_idx`.
    #[must_use]
    pub fn extra_output_enabled_flag(&self, bus_idx: usize) -> Option<Arc<AtomicBool>> {
        self.extra_output_enabled.get(bus_idx).cloned()
    }

    /// Returns a producer handle for SPSC input slot `slot`.
    #[must_use]
    pub fn input_producer(&self, slot: usize) -> Option<CaptureProducer> {
        self.pool.producer(slot)
    }

    /// Returns the preallocated SPSC ring for extra physical output bus `bus_idx`.
    #[must_use]
    pub fn extra_output_ring(&self, bus_idx: usize) -> Option<Arc<OwnedSharedRing>> {
        self.extra_output_rings.get(bus_idx).and_then(Clone::clone)
    }

    /// Returns whether input slot `slot` bypasses the SPSC ring for direct synchronous delivery.
    #[must_use]
    pub fn is_direct_input_slot(&self, slot: usize) -> bool {
        self.direct_input_slots.get(slot).copied().unwrap_or(false)
    }

    /// Returns the active [`IoClockMode`].
    #[must_use]
    pub const fn clock_mode(&self) -> IoClockMode {
        self.clock_mode
    }

    /// Returns `true` only when running in [`IoClockMode::TimerFallback`].
    #[must_use]
    pub const fn uses_timer_thread(&self) -> bool {
        matches!(self.clock_mode, IoClockMode::TimerFallback)
    }

    /// Returns the total number of callbacks processed so far.
    #[must_use]
    pub fn callbacks_processed(&self) -> u64 {
        self.callbacks_processed.load(Ordering::Relaxed)
    }

    /// Returns the configured maximum block size in frames.
    #[must_use]
    pub const fn max_block_frames(&self) -> usize {
        self.max_block_frames
    }

    /// Consumes the processor and returns the inner [`AudioGraph`].
    #[must_use]
    pub fn into_graph(self) -> AudioGraph {
        self.graph
    }

    /// Returns the active graph's algorithmic latency in frames (ADR 0108).
    #[must_use]
    pub fn graph_latency_frames(&self) -> u32 {
        self.graph.latency_frames()
    }

    /// Returns the maximum target ASRC buffer fill frames across active non-direct inputs (ADR 0108).
    #[must_use]
    pub fn asrc_buffer_frames(&self) -> u32 {
        self.pool.asrc_buffer_frames(&self.direct_input_slots)
    }

    /// Begins a 10 ms fade-out on the callback processor before stopping the hardware stream.
    pub fn begin_fade_out(&mut self) {
        if !self.stop_fade_started {
            self.stop_fade_started = true;
            self.stop_fade.set_target(
                0.0,
                smoothing_samples_for_rate(crate::backend::SAMPLE_RATE_HZ),
            );
        }
    }

    /// Returns `true` once the stop fade-out has settled at `0.0`.
    #[must_use]
    pub fn is_fade_out_settled(&self) -> bool {
        self.stop_fade_started
            && self.stop_fade.is_settled()
            && self.stop_fade.current <= f32::EPSILON
    }

    /// Processes a single block of `frames` (up to `max_block_frames`) without allocating or locking.
    pub fn process_single_chunk(
        &mut self,
        direct_input: Option<&[StereoFrame]>,
        frames: usize,
    ) -> usize {
        crate::profile_scope!(crate::profiler::span::SPAN_ENGINE_PROCESS_BLOCK);
        let mut out_slices: [&mut [StereoFrame]; MAX_IO_SLOTS] =
            [(); MAX_IO_SLOTS].map(|()| &mut [][..]);
        for (dst, buf) in out_slices[..self.out_count]
            .iter_mut()
            .zip(self.out_bufs.iter_mut())
        {
            *dst = &mut buf[..frames];
        }

        // The slots, the graph, and the routes of the virtual inputs change between two blocks.
        #[cfg(not(target_arch = "wasm32"))]
        self.graph.begin_block(|io| {
            io.swap_slots_of(&mut self.pool);
            io.renumber_direct_slots(&mut self.direct_input_slots);
            #[cfg(unix)]
            io.swap_virtual_switches(&mut self.virtual_input_enabled);
        });
        #[cfg(target_arch = "wasm32")]
        self.graph.begin_block();

        #[cfg(unix)]
        {
            self.pool.sync_reset_generations();
            if let Some(ref mut vshm) = self.virtual_shm {
                vshm.pump_inputs(frames);
            }
        }

        let processed = self.pool.process_begun_graph_block(
            &mut self.graph,
            &self.direct_input_slots,
            direct_input,
            &mut out_slices[..self.out_count],
            &mut self.monitor_buf[..frames],
            frames,
        );

        #[cfg(unix)]
        for (bus_idx, flag_opt) in self.virtual_input_enabled.iter().enumerate() {
            if let Some(flag) = flag_opt
                && let Some(enabled) = self.graph.is_input_enabled_at(bus_idx)
            {
                let prev = flag.swap(enabled, Ordering::AcqRel);
                self.pool.set_slot_enabled(bus_idx, enabled);
                if !prev
                    && enabled
                    && let Some(handle) = self.pool.slot_reset_handle(bus_idx)
                {
                    handle.fetch_add(1, Ordering::Release);
                }
            }
        }

        if processed < frames {
            for bus in &mut self.out_bufs[..self.out_count] {
                bus[processed..frames].fill([0.0, 0.0]);
            }
            self.monitor_buf[processed..frames].fill([0.0, 0.0]);
        }

        if !self.startup_fade.is_settled() || !self.stop_fade.is_settled() || self.stop_fade_started
        {
            for f in 0..frames {
                let start_gain = if self.startup_fade.is_settled() {
                    1.0
                } else {
                    let g = self.startup_fade.current;
                    let _ = self.startup_fade.next_sample();
                    g
                };
                let stop_gain = if !self.stop_fade_started {
                    1.0
                } else if self.stop_fade.is_settled() {
                    self.stop_fade.current
                } else {
                    let _ = self.stop_fade.next_sample();
                    self.stop_fade.current
                };
                let gain = start_gain * stop_gain;
                for bus in &mut self.out_bufs[..self.out_count] {
                    bus[f][0] *= gain;
                    bus[f][1] *= gain;
                }
                self.monitor_buf[f][0] *= gain;
                self.monitor_buf[f][1] *= gain;
            }
        }

        #[cfg(unix)]
        if let Some(ref mut vshm) = self.virtual_shm {
            vshm.write_outputs_from_slices(&self.out_bufs, frames);
        }

        for (idx, ring_opt) in self.extra_output_rings.iter().enumerate() {
            if let Some(ring) = ring_opt
                && self
                    .extra_output_enabled
                    .get(idx)
                    .is_some_and(|e| e.load(Ordering::Acquire))
            {
                for (f, &[l, r]) in self.out_bufs[idx][..frames].iter().enumerate() {
                    self.out_interleaved[f * 2] = if l.is_finite() { l } else { 0.0 };
                    self.out_interleaved[f * 2 + 1] = if r.is_finite() { r } else { 0.0 };
                }
                let _ = ring
                    .as_view()
                    .write_frames(&self.out_interleaved[..frames * 2]);
            }
        }

        self.callbacks_processed.fetch_add(1, Ordering::Relaxed);
        processed
    }

    /// Processes a single hardware callback into stereo `master_output` frames
    /// without heap allocation or blocking locks.
    pub fn process_callback(
        &mut self,
        direct_input: Option<&[StereoFrame]>,
        master_output: &mut [StereoFrame],
    ) -> usize {
        let total = master_output.len();
        let chunk_limit = self.max_block_frames.min(self.graph.max_block_frames());
        let mut offset = 0;
        let mut total_processed = 0;
        if chunk_limit == 0 {
            master_output[offset..total].fill([0.0, 0.0]);
            return total_processed;
        }
        while offset < total {
            let chunk = (total - offset).min(chunk_limit);
            let direct_chunk = direct_input.and_then(|d| d.get(offset..offset + chunk));
            self.pool.set_output_request(Some((total, offset == 0)));
            total_processed += self.process_single_chunk(direct_chunk, chunk);
            self.pool.set_output_request(None);
            let src = match self.master_output_bus {
                Some(idx) if idx < self.out_bufs.len() => &self.out_bufs[idx][..chunk],
                _ => &self.monitor_buf[..chunk],
            };
            for (dst, &[l, r]) in master_output[offset..offset + chunk].iter_mut().zip(src) {
                *dst = [
                    if l.is_finite() { l } else { 0.0 },
                    if r.is_finite() { r } else { 0.0 },
                ];
            }
            offset += chunk;
        }
        total_processed
    }

    /// Processes a single hardware callback into interleaved stereo `f32` samples
    /// without heap allocation or blocking locks.
    pub fn process_callback_interleaved(
        &mut self,
        direct_input: Option<&[StereoFrame]>,
        master_output_interleaved: &mut [f32],
    ) -> usize {
        let total_frames = master_output_interleaved.len() / 2;
        let chunk_limit = self.max_block_frames.min(self.graph.max_block_frames());
        let mut offset = 0;
        let mut total_processed = 0;
        if chunk_limit == 0 {
            master_output_interleaved[offset * 2..total_frames * 2].fill(0.0);
            return total_processed;
        }
        while offset < total_frames {
            let chunk = (total_frames - offset).min(chunk_limit);
            let direct_chunk = direct_input.and_then(|d| d.get(offset..offset + chunk));
            self.pool
                .set_output_request(Some((total_frames, offset == 0)));
            total_processed += self.process_single_chunk(direct_chunk, chunk);
            self.pool.set_output_request(None);
            let src = match self.master_output_bus {
                Some(idx) if idx < self.out_bufs.len() => &self.out_bufs[idx][..chunk],
                _ => &self.monitor_buf[..chunk],
            };
            let out_slice = &mut master_output_interleaved[offset * 2..(offset + chunk) * 2];
            for (f, &[l, r]) in src.iter().enumerate() {
                out_slice[f * 2] = if l.is_finite() { l } else { 0.0 };
                out_slice[f * 2 + 1] = if r.is_finite() { r } else { 0.0 };
            }
            offset += chunk;
        }
        total_processed
    }
}

/// Control-plane trait driving an [`AudioGraph`] from OS audio callbacks or synthetic I/O.
pub trait AudioIoDriver: Send {
    fn start(&mut self, graph: AudioGraph) -> Result<(), EngineError>;
    fn stop(&mut self) -> Result<Option<AudioGraph>, EngineError>;
    fn stats(&self) -> IoDriverStats;
}

struct MemoryInputSlot {
    ring: Arc<OwnedSharedRing>,
    read_scratch: Vec<f32>,
    stereo_scratch: Vec<StereoFrame>,
    state: DeviceLifecycleState,
    faulted: bool,
}

/// Deterministic, zero-allocation synthetic I/O driver for automated tests (ADR 0015).
pub struct MemoryIoDriver {
    block_frames: usize,
    input_slots: Vec<MemoryInputSlot>,
    output_buffers: Vec<Vec<StereoFrame>>,
    monitor_buffer: Vec<StereoFrame>,
    graph: Option<AudioGraph>,
    stats: IoDriverStats,
}

impl MemoryIoDriver {
    /// Preallocates all input SPSC rings, scratch buffers, and output/monitor buffers.
    #[must_use]
    pub fn new(block_frames: usize, input_count: usize, output_count: usize) -> Self {
        let block_frames = block_frames.max(1);
        let ring_cap = (block_frames * 8).max(1024);
        let in_count = input_count.min(MAX_IO_SLOTS);
        let out_count = output_count.min(MAX_IO_SLOTS);

        let mut input_slots = Vec::with_capacity(in_count);
        for _ in 0..in_count {
            let ring = Arc::new(OwnedSharedRing::new(ring_cap));
            ring.reset(true);
            input_slots.push(MemoryInputSlot {
                ring,
                read_scratch: vec![0.0_f32; block_frames * 2],
                stereo_scratch: vec![[0.0, 0.0]; block_frames],
                state: DeviceLifecycleState::Enabled,
                faulted: false,
            });
        }

        let mut output_buffers = Vec::with_capacity(out_count);
        for _ in 0..out_count {
            output_buffers.push(vec![[0.0, 0.0]; block_frames]);
        }

        Self {
            block_frames,
            input_slots,
            output_buffers,
            monitor_buffer: vec![[0.0, 0.0]; block_frames],
            graph: None,
            stats: IoDriverStats {
                latency_metrics: DeviceLatencyMetrics {
                    actual_buffer_frames: block_frames as u32,
                    ..Default::default()
                },
                ..Default::default()
            },
        }
    }

    /// Injects stereo frames into input slot `slot` (non-finite values sanitized).
    pub fn push_input_frames(&self, slot: usize, frames: &[StereoFrame]) -> usize {
        let Some(s) = self.input_slots.get(slot) else {
            return 0;
        };
        if s.faulted {
            return 0;
        }
        let view = s.ring.as_view();
        if !view.header().peer_alive.load(Ordering::Acquire) {
            return 0;
        }
        let mut buf = [0.0_f32; 512];
        let mut total = 0;
        for chunk in frames.chunks(256) {
            for (i, &[l, r]) in chunk.iter().enumerate() {
                buf[i * 2] = if l.is_finite() { l } else { 0.0 };
                buf[i * 2 + 1] = if r.is_finite() { r } else { 0.0 };
            }
            total += view.write_frames(&buf[..chunk.len() * 2]);
        }
        total
    }

    /// Marks input slot `slot` as faulted (e.g. device disconnected) or recovers it.
    pub fn set_input_faulted(&mut self, slot: usize, faulted: bool) {
        if let Some(s) = self.input_slots.get_mut(slot) {
            s.faulted = faulted;
            let view = s.ring.as_view();
            view.header().peer_alive.store(!faulted, Ordering::Release);
            s.state = if faulted {
                DeviceLifecycleState::Faulted
            } else {
                DeviceLifecycleState::Enabled
            };
        }
    }

    /// Returns the observed lifecycle state of input slot `slot`.
    #[must_use]
    pub fn input_slot_state(&self, slot: usize) -> Option<DeviceLifecycleState> {
        self.input_slots.get(slot).map(|s| s.state)
    }

    /// Returns the output frames captured from the most recent [`Self::process_once`] call.
    #[must_use]
    pub fn last_output_frames(&self, bus_idx: usize) -> &[StereoFrame] {
        self.output_buffers.get(bus_idx).map_or(&[], Vec::as_slice)
    }

    /// Returns the monitor output frames captured from the most recent [`Self::process_once`] call.
    #[must_use]
    pub fn last_monitor_frames(&self) -> &[StereoFrame] {
        &self.monitor_buffer
    }

    /// Processes a single audio block without heap allocation or locking.
    pub fn process_once(&mut self) -> Result<usize, EngineError> {
        let Some(ref mut graph) = self.graph else {
            return Err(EngineError::NotRunning);
        };

        let n = self.block_frames;
        let sample_len = n * 2;
        let mut xruns = 0_u64;
        let mut faulted_count = 0_u32;

        for slot in &mut self.input_slots {
            let view = slot.ring.as_view();
            if slot.faulted || !view.header().peer_alive.load(Ordering::Acquire) {
                slot.state = DeviceLifecycleState::Faulted;
                slot.stereo_scratch[..n].fill([0.0, 0.0]);
                faulted_count += 1;
                continue;
            }
            let before_xrun = view.header().xrun_count.load(Ordering::Relaxed);
            let _read = view.read_frames(&mut slot.read_scratch[..sample_len]);
            let after_xrun = view.header().xrun_count.load(Ordering::Relaxed);
            xruns += after_xrun.saturating_sub(before_xrun);
            for f in 0..n {
                slot.stereo_scratch[f] = [slot.read_scratch[f * 2], slot.read_scratch[f * 2 + 1]];
            }
            slot.state = DeviceLifecycleState::Enabled;
        }

        let mut in_slices: [&[StereoFrame]; MAX_IO_SLOTS] = [&[]; MAX_IO_SLOTS];
        let in_count = self.input_slots.len().min(MAX_IO_SLOTS);
        for (dst, slot) in in_slices.iter_mut().zip(self.input_slots.iter()) {
            *dst = &slot.stereo_scratch[..n];
        }

        let mut out_slices: [&mut [StereoFrame]; MAX_IO_SLOTS] = Default::default();
        let out_count = self.output_buffers.len().min(MAX_IO_SLOTS);
        for (dst, buf) in out_slices.iter_mut().zip(self.output_buffers.iter_mut()) {
            *dst = &mut buf[..n];
        }

        let processed = graph.process_block(
            &in_slices[..in_count],
            &mut out_slices[..out_count],
            &mut self.monitor_buffer[..n],
            n,
        );

        self.stats.callbacks_processed = self.stats.callbacks_processed.wrapping_add(1);
        self.stats.input_xruns += xruns;
        self.stats.faulted_slots = faulted_count;
        Ok(processed)
    }
}

impl AudioIoDriver for MemoryIoDriver {
    fn start(&mut self, graph: AudioGraph) -> Result<(), EngineError> {
        if self.graph.is_some() {
            return Err(EngineError::AlreadyRunning);
        }
        self.graph = Some(graph);
        Ok(())
    }

    fn stop(&mut self) -> Result<Option<AudioGraph>, EngineError> {
        Ok(self.graph.take())
    }

    fn stats(&self) -> IoDriverStats {
        self.stats
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum IoDriverBackend {
    Idle,
    TimerThread {
        handle: std::thread::JoinHandle<AudioGraph>,
        #[cfg(target_os = "macos")]
        keep_inputs: Vec<Option<crate::io_macos::MacOsCaptureStream>>,
    },
    #[cfg(target_os = "macos")]
    MacOsDirect {
        stream: crate::io_macos::MacOsDirectOutputDriver,
        keep_inputs: Vec<Option<crate::io_macos::MacOsCaptureStream>>,
        keep_extra_outputs: Vec<Option<crate::io_macos::MacOsOutputStream>>,
    },
    #[cfg(target_os = "macos")]
    MacOsFullDuplex {
        stream: crate::io_macos::MacOsFullDuplexStream,
        keep_inputs: Vec<Option<crate::io_macos::MacOsCaptureStream>>,
        keep_extra_outputs: Vec<Option<crate::io_macos::MacOsOutputStream>>,
    },
}

#[cfg(target_os = "macos")]
fn open_macos_capture_stream(
    inp: &crate::config::InputDevice,
    producer: CaptureProducer,
    requested_frames: u32,
    process_taps_enabled: bool,
) -> Result<Option<crate::io_macos::MacOsCaptureStream>, EngineError> {
    #[cfg(test)]
    if tests::OPENS_MADE_UP_DEVICES.get() {
        let uid = inp.driver_device.as_deref().unwrap_or_default();
        let stream = crate::io_macos::MacOsInputStream::without_unit(uid, producer);
        return Ok(Some(crate::io_macos::MacOsCaptureStream::AuHal(stream)));
    }
    match inp.source_kind {
        InputSourceKind::SystemAudio | InputSourceKind::Application if !process_taps_enabled => {
            Ok(None)
        }
        InputSourceKind::PhysicalDevice => {
            let uid_opt = inp.driver_device.as_deref().filter(|s| !s.is_empty());
            crate::io_macos::MacOsInputStream::open(uid_opt, producer, Some(requested_frames))
                .map(|s| Some(crate::io_macos::MacOsCaptureStream::AuHal(s)))
        }
        InputSourceKind::SystemAudio => crate::io_macos::MacOsProcessTapStream::open_system_audio(
            producer,
            Some(requested_frames),
            inp.mute_system_output,
        )
        .map(|s| Some(crate::io_macos::MacOsCaptureStream::ProcessTap(s))),
        InputSourceKind::Application => {
            let Some(selector) = inp.app_selector.as_ref() else {
                return Err(EngineError::InvalidConfig(format!(
                    "application input `{}` is missing app_selector",
                    inp.id
                )));
            };
            crate::io_macos::MacOsProcessTapStream::open_application(
                selector,
                producer,
                Some(requested_frames),
            )
            .map(|s| Some(crate::io_macos::MacOsCaptureStream::ProcessTap(s)))
        }
        InputSourceKind::Virtual
        | InputSourceKind::LoopAudio
        | InputSourceKind::OneShotAudio
        | InputSourceKind::SeQueue
        | InputSourceKind::BgmDeck
        | InputSourceKind::FoleyLoops => Ok(None),
    }
}

/// Test-only wrapper exposing `open_macos_capture_stream` `Result` without leaking internal types (ADR 0111).
#[cfg(target_os = "macos")]
#[doc(hidden)]
pub fn open_macos_capture_stream_for_test(
    inp: &crate::config::InputDevice,
    requested_frames: u32,
) -> Result<bool, EngineError> {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(inp.clone());
    let n = requested_frames as usize;
    let slot_configs = build_asrc_slot_configs(&cfg, n, false);
    let pool = CaptureBridgePool::new(&slot_configs, n);
    let producer = pool.producer(0).ok_or_else(|| {
        EngineError::InvalidConfig("missing capture producer for slot 0".to_string())
    })?;
    open_macos_capture_stream(inp, producer, requested_frames, true).map(|opt| opt.is_some())
}

/// Result of starting a [`PlatformAudioIoDriver`] with config-driven selection
/// and automatic `TimerFallback` recovery (ADR 0173).
#[cfg(not(target_arch = "wasm32"))]
pub struct IoStartupOutcome {
    /// Returned only when both config-driven startup and timer fallback failed.
    pub unrecovered_graph: Option<AudioGraph>,
    /// Non-fatal warnings collected during startup, fallback, and capture open.
    pub warnings: Vec<String>,
}

/// Native audio I/O driver selecting direct hardware callbacks (`OutputCallbackDirect`,
/// `FullDuplexCallback`) when physical output is present, or `TimerFallback` otherwise.
#[cfg(not(target_arch = "wasm32"))]
pub struct PlatformAudioIoDriver {
    block_frames: usize,
    stop_flag: Arc<std::sync::atomic::AtomicBool>,
    callbacks_processed: Arc<AtomicU64>,
    capture_counters: Arc<crate::diagnostics::CaptureDiagnosticCounters>,
    faulted_devices: Vec<crate::engine::FaultedDeviceEntry>,
    clock_mode: IoClockMode,
    latency_metrics: DeviceLatencyMetrics,
    capture_block_policy: CaptureBlockPolicy,
    #[cfg(target_os = "macos")]
    capture_period_frames: usize,
    #[cfg(target_os = "macos")]
    capture_profile: MacOsCaptureProfile,
    #[cfg(target_os = "macos")]
    output_timing_checked: std::cell::Cell<Option<Instant>>,
    capture_stream_metrics: Vec<CaptureStreamLatencyReport>,
    backend: IoDriverBackend,
    #[cfg(target_os = "macos")]
    cycle_usage: Option<crate::io_macos::MacOsCycleUsage>,
    #[cfg(target_os = "macos")]
    io_info: std::collections::VecDeque<String>,
    warnings: Vec<String>,
    input_configs: Vec<crate::config::InputDevice>,
    active_config: Option<VoxidConfig>,
    active_clock_plan: Option<IoClockPlan>,
    slot_reset_handles: Vec<Option<Arc<AtomicU64>>>,
    slot_enabled_handles: Vec<Option<Arc<AtomicBool>>>,
    #[cfg(any(unix, target_os = "windows"))]
    virtual_input_enabled: Vec<Option<Arc<AtomicBool>>>,
    #[cfg(target_os = "macos")]
    process_taps_enabled: bool,
    #[cfg(target_os = "macos")]
    direct_input_slots: [bool; MAX_IO_SLOTS],
    #[cfg(target_os = "macos")]
    input_producers: Vec<Option<CaptureProducer>>,
    /// Streams of inputs that a swap has ended and that are not closed yet (root ADR 0279).
    #[cfg(target_os = "macos")]
    ending_inputs: Vec<crate::io_macos::MacOsCaptureStream>,
    #[cfg(target_os = "macos")]
    output_configs: Vec<crate::config::OutputDevice>,
    last_output_enabled_call: Option<(usize, bool)>,
    default_devices: lost_devices::DefaultDevices,
    stream_epoch: u64,
    #[cfg(target_os = "macos")]
    extra_output_rings: Vec<Option<Arc<OwnedSharedRing>>>,
    #[cfg(target_os = "macos")]
    extra_output_enabled: Vec<Arc<AtomicBool>>,
    #[cfg(any(unix, target_os = "windows"))]
    virtual_shm_arena: Option<crate::backend::SharedShmArena>,
    #[cfg(any(unix, target_os = "windows"))]
    virtual_slots: crate::engine::VirtualSlotMap,
    #[cfg(target_os = "linux")]
    virtual_ring_arena: Option<Arc<crate::backend::VirtualRingArena>>,
    #[cfg(target_os = "linux")]
    virtual_device_ids: std::collections::BTreeMap<
        (crate::backend::DeviceDirection, String),
        crate::backend::DeviceId,
    >,
}

#[cfg(not(target_arch = "wasm32"))]
impl PlatformAudioIoDriver {
    /// Creates a new platform audio I/O driver with the requested block size (clamped to `64..=4096`).
    #[must_use]
    pub fn new(block_frames: usize) -> Self {
        let clamped = block_frames.clamp(
            crate::config::MIN_BUFFER_FRAMES as usize,
            crate::config::MAX_BUFFER_FRAMES as usize,
        );
        Self {
            block_frames: clamped,
            stop_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            callbacks_processed: Arc::new(AtomicU64::new(0)),
            capture_counters: Arc::new(crate::diagnostics::CaptureDiagnosticCounters::default()),
            faulted_devices: Vec::new(),
            clock_mode: IoClockMode::TimerFallback,
            latency_metrics: DeviceLatencyMetrics {
                actual_buffer_frames: clamped as u32,
                ..Default::default()
            },
            capture_block_policy: CaptureBlockPolicy::default(),
            #[cfg(target_os = "macos")]
            capture_period_frames: clamped,
            #[cfg(target_os = "macos")]
            capture_profile: MacOsCaptureProfile::Legacy,
            #[cfg(target_os = "macos")]
            output_timing_checked: std::cell::Cell::new(None),
            capture_stream_metrics: Vec::new(),
            backend: IoDriverBackend::Idle,
            #[cfg(target_os = "macos")]
            cycle_usage: None,
            #[cfg(target_os = "macos")]
            io_info: std::collections::VecDeque::new(),
            warnings: Vec::new(),
            input_configs: Vec::new(),
            active_config: None,
            active_clock_plan: None,
            slot_reset_handles: Vec::new(),
            slot_enabled_handles: Vec::new(),
            #[cfg(any(unix, target_os = "windows"))]
            virtual_input_enabled: Vec::new(),
            #[cfg(target_os = "macos")]
            process_taps_enabled: true,
            #[cfg(target_os = "macos")]
            direct_input_slots: [false; MAX_IO_SLOTS],
            #[cfg(target_os = "macos")]
            input_producers: Vec::new(),
            #[cfg(target_os = "macos")]
            ending_inputs: Vec::new(),
            #[cfg(target_os = "macos")]
            output_configs: Vec::new(),
            last_output_enabled_call: None,
            default_devices: lost_devices::DefaultDevices::default(),
            stream_epoch: 0,
            #[cfg(target_os = "macos")]
            extra_output_rings: Vec::new(),
            #[cfg(target_os = "macos")]
            extra_output_enabled: Vec::new(),
            #[cfg(any(unix, target_os = "windows"))]
            virtual_shm_arena: None,
            #[cfg(any(unix, target_os = "windows"))]
            virtual_slots: crate::engine::VirtualSlotMap::new(),
            #[cfg(target_os = "linux")]
            virtual_ring_arena: None,
            #[cfg(target_os = "linux")]
            virtual_device_ids: std::collections::BTreeMap::new(),
        }
    }

    /// Attaches an in-process virtual ring arena for Linux virtual audio I/O (ADR 0190).
    #[cfg(target_os = "linux")]
    pub fn set_virtual_ring_arena(&mut self, arena: Arc<crate::backend::VirtualRingArena>) {
        self.virtual_ring_arena = Some(arena);
    }

    /// Returns the attached in-process virtual ring arena, if any (ADR 0190).
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn virtual_ring_arena(&self) -> Option<&Arc<crate::backend::VirtualRingArena>> {
        self.virtual_ring_arena.as_ref()
    }

    /// Updates the deterministic `(direction, config_id) -> DeviceId` map used by
    /// `VirtualRingIo` to resolve arena slots (ADR 0190).
    #[cfg(target_os = "linux")]
    pub fn set_virtual_device_ids(
        &mut self,
        device_ids: std::collections::BTreeMap<
            (crate::backend::DeviceDirection, String),
            crate::backend::DeviceId,
        >,
    ) {
        self.virtual_device_ids = device_ids;
    }

    /// Turns process taps on or off, from the next start on. Without them, system audio and
    /// application inputs stay silent (root ADR 0258).
    #[cfg(target_os = "macos")]
    pub fn set_process_taps_enabled(&mut self, enabled: bool) {
        self.process_taps_enabled = enabled;
    }

    /// Attaches a unified shared-memory arena for virtual audio I/O (ADR 0125, ADR 0191).
    #[cfg(any(unix, target_os = "windows"))]
    pub fn set_shared_shm_arena(&mut self, arena: crate::backend::SharedShmArena) {
        self.virtual_shm_arena = Some(arena);
    }

    /// Sets the slots of the published virtual devices, for the next start of the streams. A
    /// virtual device that is not in there is neither read nor written (root ADR 0288).
    #[cfg(any(unix, target_os = "windows"))]
    pub fn set_virtual_slots(&mut self, slots: crate::engine::VirtualSlotMap) {
        self.virtual_slots = slots;
    }

    /// Returns the attached unified virtual audio shared-memory arena, if any (ADR 0191).
    #[cfg(any(unix, target_os = "windows"))]
    #[must_use]
    pub fn shared_shm_arena(&self) -> Option<&crate::backend::SharedShmArena> {
        self.virtual_shm_arena.as_ref()
    }

    /// Attaches a shared-memory arena for virtual audio I/O (ADR 0125).
    #[cfg(unix)]
    pub fn set_virtual_shm_arena(&mut self, arena: Arc<crate::backend::ShmArena>) {
        self.virtual_shm_arena = Some(crate::backend::SharedShmArena::Unix(arena));
    }

    /// Returns the attached virtual audio shared-memory arena, if any (ADR 0145).
    #[cfg(unix)]
    #[must_use]
    pub fn virtual_shm_arena(&self) -> Option<&Arc<crate::backend::ShmArena>> {
        self.virtual_shm_arena
            .as_ref()
            .and_then(crate::backend::SharedShmArena::as_unix)
    }

    /// Attaches a Windows shared-memory arena for virtual audio I/O (ADR 0191).
    #[cfg(target_os = "windows")]
    pub fn set_windows_shm_arena(&mut self, arena: Arc<crate::backend::WindowsShmArena>) {
        self.virtual_shm_arena = Some(crate::backend::SharedShmArena::Windows(arena));
    }

    /// Returns the attached Windows virtual audio shared-memory arena, if any (ADR 0191).
    #[cfg(target_os = "windows")]
    #[must_use]
    pub fn windows_shm_arena(&self) -> Option<&Arc<crate::backend::WindowsShmArena>> {
        self.virtual_shm_arena
            .as_ref()
            .and_then(crate::backend::SharedShmArena::as_windows)
    }

    /// Drains non-fatal driver/capture warnings accumulated since the last call (ADR 0111).
    pub fn take_warnings(&mut self) -> Vec<String> {
        core::mem::take(&mut self.warnings)
    }

    #[cfg(target_os = "macos")]
    fn record_io_info(&mut self, message: String) {
        crate::diagnostics::push_recent_io_warning(&mut self.io_info, message);
    }

    #[cfg(all(target_os = "macos", feature = "ipc"))]
    pub(crate) fn take_io_info(&mut self) -> impl Iterator<Item = String> + '_ {
        self.io_info.drain(..)
    }

    /// Returns observed hardware buffer and latency metrics for open OS capture streams (ADR 0188).
    #[must_use]
    pub fn capture_stream_metrics(&self) -> &[CaptureStreamLatencyReport] {
        &self.capture_stream_metrics
    }

    /// Returns the maximum observed `actual_buffer_frames` across open OS capture streams, or `0` (ADR 0188).
    #[must_use]
    pub fn capture_actual_buffer_frames(&self) -> u32 {
        self.capture_stream_metrics
            .iter()
            .map(|r| r.latency_metrics.actual_buffer_frames)
            .max()
            .unwrap_or(0)
    }

    /// Records an observed capture stream latency report and appends any diagnostic warnings (ADR 0188).
    pub fn record_capture_stream_metrics(&mut self, report: CaptureStreamLatencyReport) {
        self.warnings.extend(capture_latency_warnings(
            &report,
            self.block_frames,
            self.capture_block_policy,
        ));
        if let Some(existing) = self
            .capture_stream_metrics
            .iter_mut()
            .find(|r| r.input_id == report.input_id)
        {
            *existing = report;
        } else {
            self.capture_stream_metrics.push(report);
        }
    }

    /// Returns `true` when the driver backend is active (not `Idle`). A timer thread that has ended,
    /// as after a panic, does not count (root ADR 0289).
    #[must_use]
    pub fn is_running(&self) -> bool {
        match &self.backend {
            IoDriverBackend::Idle => false,
            IoDriverBackend::TimerThread { handle, .. } => !handle.is_finished(),
            #[cfg(target_os = "macos")]
            IoDriverBackend::MacOsDirect { .. } | IoDriverBackend::MacOsFullDuplex { .. } => true,
        }
    }

    /// Returns the number of faulted capture slots detected during the last start.
    #[must_use]
    pub fn faulted_slots(&self) -> u32 {
        self.faulted_devices
            .iter()
            .filter(|e| e.source_kind == crate::engine::FaultedSourceKind::Input)
            .count() as u32
    }

    /// Returns the structured list of currently faulted audio devices (ADR 0197).
    #[must_use]
    pub fn faulted_devices(&self) -> &[crate::engine::FaultedDeviceEntry] {
        &self.faulted_devices
    }

    fn record_faulted_device(&mut self, entry: crate::engine::FaultedDeviceEntry) {
        self.faulted_devices
            .retain(|e| !(e.device_id == entry.device_id && e.source_kind == entry.source_kind));
        self.faulted_devices.push(entry);
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn clear_faulted_device(
        &mut self,
        device_id: &str,
        source_kind: crate::engine::FaultedSourceKind,
    ) {
        self.faulted_devices
            .retain(|e| !(e.device_id == device_id && e.source_kind == source_kind));
    }

    /// Re-inserts previously captured faulted device entries (e.g. preserving master/output
    /// failures across `start_timer_fallback` recovery) (ADR 0197).
    pub(crate) fn restore_faulted_devices(
        &mut self,
        entries: &[crate::engine::FaultedDeviceEntry],
    ) {
        for entry in entries {
            self.record_faulted_device(entry.clone());
        }
    }

    /// Returns the configured block size in frames.
    #[must_use]
    pub const fn block_frames(&self) -> usize {
        self.block_frames
    }

    /// Updates `block_frames` while the driver is `Idle`, clamping to
    /// `MIN_BUFFER_FRAMES..=MAX_BUFFER_FRAMES` and syncing `latency_metrics.actual_buffer_frames`.
    pub fn set_block_frames(&mut self, block_frames: usize) -> Result<(), EngineError> {
        if !matches!(self.backend, IoDriverBackend::Idle) {
            return Err(EngineError::AlreadyRunning);
        }
        let clamped = block_frames.clamp(
            crate::config::MIN_BUFFER_FRAMES as usize,
            crate::config::MAX_BUFFER_FRAMES as usize,
        );
        self.block_frames = clamped;
        self.latency_metrics.actual_buffer_frames = clamped as u32;
        Ok(())
    }

    /// Returns `true` when the driver is currently running with a `std::thread::sleep` timer loop.
    #[must_use]
    pub const fn uses_timer_thread(&self) -> bool {
        matches!(self.backend, IoDriverBackend::TimerThread { .. })
    }

    /// Returns whether an OS capture stream is currently open for input slot `input_idx`.
    #[must_use]
    pub fn is_input_stream_open(&self, input_idx: usize) -> bool {
        #[cfg(target_os = "macos")]
        {
            let slots = match &self.backend {
                IoDriverBackend::Idle => return false,
                IoDriverBackend::TimerThread { keep_inputs, .. }
                | IoDriverBackend::MacOsDirect { keep_inputs, .. }
                | IoDriverBackend::MacOsFullDuplex { keep_inputs, .. } => keep_inputs,
            };
            slots.get(input_idx).is_some_and(Option::is_some)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = input_idx;
            false
        }
    }

    /// Dynamically opens or closes the OS capture stream for `input_idx` on `SetInputEnabled` (ADR 0140).
    pub fn set_input_enabled(
        &mut self,
        input_idx: usize,
        enabled: bool,
    ) -> Result<(), EngineError> {
        let Some(inp) = self.input_configs.get_mut(input_idx) else {
            return Ok(());
        };
        let was_enabled = inp.enabled;
        inp.enabled = enabled;
        #[cfg(any(unix, target_os = "windows"))]
        let inp = inp.clone();
        self.stream_epoch += 1;
        #[cfg(target_os = "macos")]
        if was_enabled != enabled {
            self.forget_device(crate::engine::FaultedSourceKind::Input, &inp.id);
        }
        if let Some(ref mut cfg) = self.active_config
            && let Some(cfg_inp) = cfg.inputs.get_mut(input_idx)
        {
            cfg_inp.enabled = enabled;
        }

        #[cfg(target_os = "macos")]
        let needs_reconfig = self.active_config.as_ref().is_some_and(|next_cfg| {
            let switches_system_audio =
                was_enabled != enabled && inp.source_kind == InputSourceKind::SystemAudio;
            self.needs_restart_for(next_cfg, switches_system_audio)
        });

        #[cfg(target_os = "macos")]
        if needs_reconfig {
            let next_cfg = self.active_config.clone().expect("active_config checked");
            match self.stop() {
                Ok(Some(graph)) => {
                    if let Err((graph, err)) = self.start_with_config_recoverable(graph, &next_cfg)
                    {
                        self.warnings.push(format!(
                            "stream reconfigure after set_input_enabled({input_idx}, {enabled}) failed ({err}); falling back to timer mode"
                        ));
                        if let Err((_graph, fb_err)) = self.start_timer_fallback(graph, &next_cfg) {
                            self.active_config = None;
                            self.active_clock_plan = None;
                            self.warnings.push(format!(
                                "timer fallback after set_input_enabled({input_idx}, {enabled}) failed ({fb_err})"
                            ));
                            return Err(fb_err);
                        }
                        return Err(err);
                    }
                    return Ok(());
                }
                Ok(None) => return Ok(()),
                Err(err) => return Err(err),
            }
        }

        if let Some(flag) = self
            .slot_enabled_handles
            .get(input_idx)
            .and_then(Option::as_ref)
        {
            flag.store(enabled, Ordering::Release);
        }
        #[cfg(any(unix, target_os = "windows"))]
        if inp.source_kind == InputSourceKind::Virtual {
            if enabled
                && !was_enabled
                && let Some(handle) = self
                    .slot_reset_handles
                    .get(input_idx)
                    .and_then(Option::as_ref)
            {
                handle.fetch_add(1, Ordering::Release);
            }
            if let Some(flag) = self
                .virtual_input_enabled
                .get(input_idx)
                .and_then(Option::as_ref)
            {
                flag.store(enabled, Ordering::Release);
            }
        }

        #[cfg(target_os = "macos")]
        {
            let is_direct = self
                .direct_input_slots
                .get(input_idx)
                .copied()
                .unwrap_or(false);
            let process_taps_enabled = self.process_taps_enabled;
            let Some(slots) = self.input_streams_mut() else {
                return Ok(());
            };
            let Some(slot) = slots.get_mut(input_idx) else {
                return Ok(());
            };
            if !enabled {
                drop(slot.take());
                self.capture_stream_metrics.retain(|r| r.input_id != inp.id);
                self.clear_faulted_device(&inp.id, crate::engine::FaultedSourceKind::Input);
            } else if matches!(
                inp.source_kind,
                InputSourceKind::PhysicalDevice
                    | InputSourceKind::SystemAudio
                    | InputSourceKind::Application
            ) && !is_direct
                && slot.is_none()
                && let Err(err) = self.open_input_slot(input_idx, |inp, producer, frames| {
                    open_macos_capture_stream(inp, producer, frames, process_taps_enabled)
                })
            {
                if let Some(flag) = self
                    .slot_enabled_handles
                    .get(input_idx)
                    .and_then(Option::as_ref)
                {
                    flag.store(false, Ordering::Release);
                }
                self.set_driver_input_enabled(input_idx, false);
                let dev_label = inp
                    .driver_device
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(inp.name.as_str());
                self.warnings.push(format!(
                    "capture stream open failed for input `{}` ({dev_label}): {err}",
                    inp.id
                ));
                return Err(err);
            }
            self.refresh_input_latency();
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = was_enabled;
            Ok(())
        }
    }

    /// Whether switching devices to the ON and OFF of `next` takes a restart of all streams.
    #[cfg(target_os = "macos")]
    pub(crate) fn needs_restart_for(
        &self,
        next: &VoxidConfig,
        switches_system_audio: bool,
    ) -> bool {
        let is_direct = matches!(
            self.backend,
            IoDriverBackend::MacOsDirect { .. } | IoDriverBackend::MacOsFullDuplex { .. }
        );
        let Some(plan) = self.active_clock_plan.as_ref().filter(|_| is_direct) else {
            return false;
        };
        let next_plan = compute_updated_clock_plan(
            &self.with_remembered_devices(next),
            crate::io_macos::default_device_uid,
            |uid| {
                crate::io_macos::full_duplex_device_sample_rate_hz(uid)
                    .is_some_and(crate::io_macos::should_fallback_full_duplex_for_sample_rate)
            },
        );
        should_reconfigure_clock_plan(plan, &next_plan)
            || (switches_system_audio && self.capture_profile_changed(next, &next_plan))
    }

    #[cfg(target_os = "macos")]
    const fn input_streams_mut(
        &mut self,
    ) -> Option<&mut Vec<Option<crate::io_macos::MacOsCaptureStream>>> {
        match &mut self.backend {
            IoDriverBackend::Idle => None,
            IoDriverBackend::TimerThread { keep_inputs, .. }
            | IoDriverBackend::MacOsDirect { keep_inputs, .. }
            | IoDriverBackend::MacOsFullDuplex { keep_inputs, .. } => Some(keep_inputs),
        }
    }

    #[cfg(target_os = "macos")]
    const fn extra_outputs_mut(
        &mut self,
    ) -> Option<&mut Vec<Option<crate::io_macos::MacOsOutputStream>>> {
        match &mut self.backend {
            IoDriverBackend::MacOsDirect {
                keep_extra_outputs, ..
            }
            | IoDriverBackend::MacOsFullDuplex {
                keep_extra_outputs, ..
            } => Some(keep_extra_outputs),
            IoDriverBackend::Idle | IoDriverBackend::TimerThread { .. } => None,
        }
    }

    /// Changes `enabled` in the copies the driver keeps; the user's configuration stays.
    #[cfg(target_os = "macos")]
    fn set_driver_input_enabled(&mut self, input_idx: usize, enabled: bool) {
        if let Some(inp) = self.input_configs.get_mut(input_idx) {
            inp.enabled = enabled;
        }
        if let Some(inp) = self
            .active_config
            .as_mut()
            .and_then(|cfg| cfg.inputs.get_mut(input_idx))
        {
            inp.enabled = enabled;
        }
    }

    fn set_driver_output_enabled(&mut self, bus_idx: usize, enabled: bool) {
        #[cfg(target_os = "macos")]
        if let Some(out) = self.output_configs.get_mut(bus_idx) {
            out.enabled = enabled;
        }
        if let Some(out) = self
            .active_config
            .as_mut()
            .and_then(|cfg| cfg.outputs.get_mut(bus_idx))
        {
            out.enabled = enabled;
        }
    }

    #[cfg(target_os = "macos")]
    fn refresh_input_latency(&mut self) {
        let is_full_duplex = matches!(self.backend, IoDriverBackend::MacOsFullDuplex { .. });
        if let Some(slots) = self.input_streams_mut()
            && !is_full_duplex
        {
            self.latency_metrics.input_device_latency_frames = slots
                .iter()
                .flatten()
                .map(crate::io_macos::MacOsCaptureStream::device_latency_frames)
                .max()
                .unwrap_or(0);
        }
        if self.capture_profile.slot().is_some()
            && let Some(config) = &self.active_config
        {
            let slots = build_asrc_slot_configs_with_period(
                config,
                self.block_frames,
                self.capture_period_frames,
                true,
                self.capture_block_policy,
                self.capture_profile,
            );
            self.latency_metrics.asrc_buffer_frames = slots
                .iter()
                .zip(self.direct_input_slots)
                .filter(|(slot, direct)| {
                    !direct && slot.enabled && slot.uses_capture_ring && slot.asrc.enabled
                })
                .map(|(slot, _)| slot.asrc.target_fill_frames as u32)
                .max()
                .unwrap_or(0);
        }
    }

    /// Opens the capture stream of an empty input slot while the driver runs. A failure leaves
    /// the slot silent and in `faulted_devices`.
    #[cfg(target_os = "macos")]
    fn open_input_slot(
        &mut self,
        input_idx: usize,
        open: impl FnOnce(
            &crate::config::InputDevice,
            CaptureProducer,
            u32,
        ) -> Result<Option<crate::io_macos::MacOsCaptureStream>, EngineError>,
    ) -> Result<(), EngineError> {
        let (Some(inp), Some(producer)) = (
            self.input_configs.get(input_idx).cloned(),
            self.input_producers.get(input_idx).and_then(Clone::clone),
        ) else {
            return Ok(());
        };
        let capture_frames =
            capture_block_frames_for_policy(self.capture_period_frames, self.capture_block_policy)
                as u32;
        if let Some(handle) = self
            .slot_reset_handles
            .get(input_idx)
            .and_then(Option::as_ref)
        {
            handle.fetch_add(1, Ordering::Release);
        }
        producer.reset_for_reconnect(true);
        match open(&self.input_to_open(&inp), producer.clone(), capture_frames) {
            Ok(stream) => {
                if let Some(ref s) = stream {
                    self.record_capture_stream_metrics(CaptureStreamLatencyReport {
                        input_id: inp.id.clone(),
                        source_kind: inp.source_kind,
                        requested_buffer_frames: capture_frames,
                        latency_metrics: s.latency_metrics(),
                    });
                    self.remember_input_device(&inp, s);
                }
                if let Some(slot) = self
                    .input_streams_mut()
                    .and_then(|slots| slots.get_mut(input_idx))
                {
                    *slot = stream;
                }
                if let Some(flag) = self
                    .slot_enabled_handles
                    .get(input_idx)
                    .and_then(Option::as_ref)
                {
                    flag.store(true, Ordering::Release);
                }
                self.set_driver_input_enabled(input_idx, true);
                self.clear_faulted_device(&inp.id, crate::engine::FaultedSourceKind::Input);
                self.refresh_input_latency();
                Ok(())
            }
            Err(err) => {
                producer.mark_faulted();
                let raw_err = err.to_string();
                self.record_faulted_device(crate::engine::FaultedDeviceEntry {
                    device_id: inp.id.clone(),
                    display_name: inp.name.clone(),
                    source_kind: crate::engine::FaultedSourceKind::Input,
                    direction: Some(crate::engine::FaultedDeviceDirection::Input),
                    driver_device: inp.driver_device.clone(),
                    reason_kind: crate::engine::classify_fault_reason(&raw_err, false),
                    raw_error: raw_err,
                });
                Err(err)
            }
        }
    }

    /// Returns the last `(bus_idx, enabled)` passed to [`Self::set_output_enabled`] (ADR 0155).
    #[must_use]
    pub const fn last_output_enabled_call(&self) -> Option<(usize, bool)> {
        self.last_output_enabled_call
    }

    /// Dynamically opens or closes the extra OS output stream for `bus_idx` (ADR 0140).
    pub fn set_output_enabled(&mut self, bus_idx: usize, enabled: bool) -> Result<(), EngineError> {
        self.last_output_enabled_call = Some((bus_idx, enabled));
        #[cfg(target_os = "macos")]
        {
            self.stream_epoch += 1;
            let Some(out) = self.output_configs.get(bus_idx).cloned() else {
                // Without a master output the driver keeps no extra outputs, but one that was
                // missing before is still reported.
                let id = self
                    .active_config
                    .as_ref()
                    .and_then(|cfg| cfg.outputs.get(bus_idx))
                    .map(|out| out.id.clone());
                if let Some(id) = id
                    && !enabled
                {
                    self.forget_device(crate::engine::FaultedSourceKind::OutputBus, &id);
                    self.clear_faulted_device(&id, crate::engine::FaultedSourceKind::OutputBus);
                }
                self.set_driver_output_enabled(bus_idx, enabled);
                return Ok(());
            };
            if out.enabled != enabled {
                self.forget_device(crate::engine::FaultedSourceKind::OutputBus, &out.id);
            }

            if !enabled {
                self.close_extra_output(bus_idx);
                self.set_driver_output_enabled(bus_idx, false);
                self.clear_faulted_device(&out.id, crate::engine::FaultedSourceKind::OutputBus);
                return Ok(());
            }

            let Some(outputs) = self.extra_outputs_mut() else {
                self.set_driver_output_enabled(bus_idx, true);
                return Ok(());
            };
            let Some(slot) = outputs.get(bus_idx) else {
                return Ok(());
            };
            let is_open = slot.is_some();
            let has_ring = self
                .extra_output_rings
                .get(bus_idx)
                .is_some_and(Option::is_some);
            if !is_open && has_ring {
                if let Err(err) =
                    self.open_extra_output(bus_idx, crate::io_macos::MacOsOutputStream::open)
                {
                    self.set_driver_output_enabled(bus_idx, false);
                    let dev_label = out
                        .driver_device
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(out.name.as_str());
                    self.warnings.push(format!(
                        "extra output stream open failed for output `{}` ({dev_label}): {err}",
                        out.id
                    ));
                    return Err(err);
                }
            } else {
                self.set_driver_output_enabled(bus_idx, true);
                if is_open && let Some(flag) = self.extra_output_enabled.get(bus_idx) {
                    flag.store(true, Ordering::Release);
                }
            }
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.set_driver_output_enabled(bus_idx, enabled);
            Ok(())
        }
    }

    /// Stops writing to the ring of an extra output and closes its stream.
    #[cfg(target_os = "macos")]
    fn close_extra_output(&mut self, bus_idx: usize) {
        if let Some(flag) = self.extra_output_enabled.get(bus_idx) {
            flag.store(false, Ordering::Release);
        }
        if let Some(slot) = self
            .extra_outputs_mut()
            .and_then(|outputs| outputs.get_mut(bus_idx))
        {
            drop(slot.take());
        }
    }

    /// Opens the stream of a closed extra output while the driver runs. A failure leaves it in
    /// `faulted_devices`.
    #[cfg(target_os = "macos")]
    fn open_extra_output(
        &mut self,
        bus_idx: usize,
        open: impl FnOnce(
            Option<&str>,
            Arc<OwnedSharedRing>,
            Option<u32>,
        ) -> Result<crate::io_macos::MacOsOutputStream, EngineError>,
    ) -> Result<(), EngineError> {
        use crate::engine::FaultedSourceKind::OutputBus;

        let (Some(out), Some(ring)) = (
            self.output_configs.get(bus_idx).cloned(),
            self.extra_output_rings.get(bus_idx).and_then(Clone::clone),
        ) else {
            return Ok(());
        };
        let flag = self.extra_output_enabled.get(bus_idx).cloned();
        if let Some(ref flag) = flag {
            flag.store(false, Ordering::Release);
        }
        ring.reset(true);
        let uid = self
            .remembered_uid(OutputBus, &out.id)
            .or_else(|| out.driver_device.clone())
            .filter(|s| !s.is_empty());
        match open(uid.as_deref(), ring, Some(self.block_frames as u32)) {
            Ok(stream) => {
                self.remember_device(
                    DeviceKey::new(OutputBus, &out.id),
                    out.driver_device.as_deref(),
                    stream.watch().opened_uid(),
                );
                if let Some(slot) = self
                    .extra_outputs_mut()
                    .and_then(|outputs| outputs.get_mut(bus_idx))
                {
                    *slot = Some(stream);
                }
                self.set_driver_output_enabled(bus_idx, true);
                if let Some(flag) = flag {
                    flag.store(true, Ordering::Release);
                }
                self.clear_faulted_device(&out.id, OutputBus);
                Ok(())
            }
            Err(err) => {
                let raw_err = err.to_string();
                self.record_faulted_device(crate::engine::FaultedDeviceEntry {
                    device_id: out.id.clone(),
                    display_name: out.name.clone(),
                    source_kind: OutputBus,
                    direction: Some(crate::engine::FaultedDeviceDirection::Output),
                    driver_device: out.driver_device.clone(),
                    reason_kind: crate::engine::classify_fault_reason(&raw_err, false),
                    raw_error: raw_err,
                });
                Err(err)
            }
        }
    }

    fn spawn_timer_loop(
        &mut self,
        graph: AudioGraph,
        pool_opt: Option<CaptureBridgePool>,
        out_count: usize,
        #[cfg(target_os = "macos")] keep_inputs: Vec<Option<crate::io_macos::MacOsCaptureStream>>,
    ) -> Result<(), EngineError> {
        self.spawn_timer_loop_recoverable(
            graph,
            pool_opt,
            out_count,
            #[cfg(target_os = "macos")]
            keep_inputs,
            #[cfg(any(unix, target_os = "windows"))]
            None,
            #[cfg(target_os = "linux")]
            None,
        )
        .map_err(|(_, err)| err)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_timer_loop(
        mut graph: AudioGraph,
        mut pool_opt: Option<CaptureBridgePool>,
        out_count: usize,
        n: usize,
        stop: Arc<std::sync::atomic::AtomicBool>,
        callbacks: Arc<AtomicU64>,
        #[cfg(any(unix, target_os = "windows"))] mut virtual_shm: Option<VirtualShmIo>,
        #[cfg(target_os = "linux")] mut virtual_ring: Option<VirtualRingIo>,
    ) -> AudioGraph {
        let period = std::time::Duration::from_nanos(
            ((n as u64) * 1_000_000_000) / u64::from(crate::backend::SAMPLE_RATE_HZ),
        );
        let rt_cfg = crate::rt_workgroup::RtScheduleConfig {
            sample_rate_hz: crate::backend::SAMPLE_RATE_HZ,
            block_frames: n as u32,
            rt_priority: 70,
        };
        #[cfg(not(target_os = "linux"))]
        let mut _rt_guard = None;

        let mut monitor = vec![[0.0_f32, 0.0_f32]; n];
        let mut out_bufs = vec![vec![[0.0_f32, 0.0_f32]; n]; out_count];
        #[cfg(target_os = "linux")]
        let _rt_guard = crate::rt_workgroup::enter_linux_timer(&rt_cfg);
        let mut next_tick = std::time::Instant::now();
        while !stop.load(Ordering::Acquire) {
            let mut out_slices: [&mut [StereoFrame]; MAX_IO_SLOTS] =
                [(); MAX_IO_SLOTS].map(|()| &mut [][..]);
            for (dst, buf) in out_slices[..out_count].iter_mut().zip(out_bufs.iter_mut()) {
                *dst = &mut buf[..n];
            }
            if let Some(ref mut pool) = pool_opt {
                graph.begin_block(|io| io.swap_slots_of(pool));
                #[cfg(any(unix, target_os = "windows"))]
                {
                    pool.sync_reset_generations();
                    if let Some(ref mut vshm) = virtual_shm {
                        vshm.pump_inputs(n);
                    }
                    #[cfg(target_os = "linux")]
                    if let Some(ref mut vring) = virtual_ring {
                        vring.pump_inputs(n);
                    }
                }
                let _ = pool.process_begun_graph_block(
                    &mut graph,
                    &[],
                    None,
                    &mut out_slices[..out_count],
                    &mut monitor[..n],
                    n,
                );
            } else {
                let _ =
                    graph.process_block(&[], &mut out_slices[..out_count], &mut monitor[..n], n);
            }
            #[cfg(any(unix, target_os = "windows"))]
            if let Some(ref mut vshm) = virtual_shm {
                vshm.write_outputs_from_slices(&out_bufs, n);
            }
            #[cfg(target_os = "linux")]
            if let Some(ref mut vring) = virtual_ring {
                vring.write_outputs_from_slices(&out_bufs, n);
            }
            callbacks.fetch_add(1, Ordering::Relaxed);
            #[cfg(not(target_os = "linux"))]
            if _rt_guard.is_none() {
                #[cfg(target_os = "macos")]
                {
                    _rt_guard = Some(crate::rt_workgroup::RtWorkgroupGuard::enter(
                        crate::rt_workgroup::MacOsAudioWorkgroup::new(None),
                        &rt_cfg,
                    ));
                }
                #[cfg(target_os = "windows")]
                {
                    _rt_guard = Some(crate::rt_workgroup::RtWorkgroupGuard::enter(
                        crate::rt_workgroup::WindowsAudioWorkgroup::new(),
                        &rt_cfg,
                    ));
                }
                #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
                {
                    _rt_guard = Some(crate::rt_workgroup::RtWorkgroupGuard::enter(
                        crate::rt_workgroup::NoopAudioWorkgroup::new(),
                        &rt_cfg,
                    ));
                }
            }
            next_tick += period;
            let now = std::time::Instant::now();
            if next_tick > now {
                std::thread::sleep(next_tick - now);
            } else {
                next_tick = now;
            }
        }
        graph
    }

    /// Starts real-time audio I/O configured from `config`.
    ///
    /// Selects `FullDuplexCallback` when enabled physical input and master output share
    /// the same physical device UID, `OutputCallbackDirect` when physical output is present,
    /// and `TimerFallback` only for virtual-only / headless configurations.
    pub fn start_with_config(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
    ) -> Result<(), EngineError> {
        self.start_with_config_recoverable(graph, config)
            .map_err(|(_, err)| err)
    }

    /// Starts real-time audio I/O configured from `config`, returning the owned
    /// `AudioGraph` on failure so callers can roll back or fall back (ADR 0087).
    #[allow(clippy::result_large_err)]
    pub fn start_with_config_recoverable(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
    ) -> Result<(), (AudioGraph, EngineError)> {
        if !matches!(self.backend, IoDriverBackend::Idle) {
            return Err((graph, EngineError::AlreadyRunning));
        }
        if let Err(err) = validate_io_device_counts(config) {
            return Err((graph, err));
        }

        #[cfg(target_os = "macos")]
        if let Err(err) = self.restore_cycle_usage() {
            return Err((graph, err));
        }
        self.stream_epoch += 1;
        #[cfg(target_os = "macos")]
        let plan = {
            self.forget_changed_devices(config);
            compute_updated_clock_plan(
                &self.with_remembered_devices(config),
                crate::io_macos::default_device_uid,
                |uid| {
                    crate::io_macos::full_duplex_device_sample_rate_hz(uid)
                        .is_some_and(crate::io_macos::should_fallback_full_duplex_for_sample_rate)
                },
            )
        };
        #[cfg(not(target_os = "macos"))]
        let plan = compute_updated_clock_plan(config, |_| None, |_| false);

        self.clock_mode = plan.mode;
        self.faulted_devices.clear();
        self.capture_block_policy = config.audio.capture_block_policy;
        self.capture_stream_metrics.clear();

        match plan.mode {
            IoClockMode::TimerFallback => self.start_timer_fallback_inner(graph, config),
            IoClockMode::OutputCallbackDirect | IoClockMode::FullDuplexCallback => {
                #[cfg(target_os = "macos")]
                return self.start_macos_profile(graph, config, &plan);
                #[cfg(not(target_os = "macos"))]
                {
                    self.start_timer_fallback_inner(graph, config)
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(clippy::result_large_err)]
    fn start_macos_profile(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
        plan: &IoClockPlan,
    ) -> Result<(), (AudioGraph, EngineError)> {
        use crate::io_macos::{MacOsCycleUsage, MacOsDirectOutputDevice};
        let n = self.block_frames;
        let mut probed = (plan.mode == IoClockMode::OutputCallbackDirect
            && n == 512
            && config.audio.capture_block_policy == CaptureBlockPolicy::MatchOutput)
            .then(|| MacOsDirectOutputDevice::probe(plan.master_output_uid.as_deref()));
        let device = probed.as_ref().and_then(|d| d.as_ref().ok());
        let timing = device.and_then(MacOsDirectOutputDevice::timing);
        let identity = device.and_then(MacOsDirectOutputDevice::validated_identity);
        let profile = MacOsCaptureProfile::select(
            config,
            plan.mode,
            n,
            self.process_taps_enabled,
            identity.is_some(),
            timing,
        );
        let mut fallback = None;
        let mut pending = None;
        let mut restored = None;
        let result = start_macos_transaction(
            graph,
            profile,
            || {
                let (id, uid) = identity.expect("selected profile has output identity");
                MacOsCycleUsage::prepare(id, uid)
            },
            MacOsCycleUsage::activate,
            |graph, profile, usage| {
                let direct_device = if profile == MacOsCaptureProfile::Legacy {
                    (plan.mode == IoClockMode::OutputCallbackDirect).then(|| {
                        MacOsDirectOutputDevice::prepare(
                            plan.master_output_uid.as_deref(),
                            n as u32,
                        )
                    })
                } else {
                    probed.take()
                };
                self.start_macos_attempt(graph, config, plan, direct_device, profile, usage)
            },
            |mut usage| match usage.restore() {
                Ok(()) => {
                    restored = Some(usage.restored_diagnostic());
                    Ok(())
                }
                Err(err) => {
                    pending = Some(usage);
                    Err(err)
                }
            },
            |error| fallback = Some(error),
        );
        if let Some(msg) = restored {
            self.record_io_info(msg);
        }
        match result {
            Ok(((), guard)) => {
                if let Some(err) = fallback {
                    self.warnings
                        .push(format!("validated System Audio fell back to Legacy: {err}"));
                }
                if let Some(usage) = &guard {
                    self.record_io_info(format!(
                        "{}; input tap requested/read back 32 frames, ASRC reserve 64 frames",
                        usage.diagnostic()
                    ));
                }
                self.cycle_usage = guard;
                self.remember_master_device(config);
                Ok(())
            }
            Err((graph, err)) => {
                self.cycle_usage = pending;
                if let Some(candidate_err) = fallback {
                    self.warnings.push(format!(
                        "validated System Audio was unavailable: {candidate_err}"
                    ));
                }
                self.active_config = None;
                self.active_clock_plan = None;
                self.capture_stream_metrics.clear();
                self.record_master_output_fault(
                    master_output_identity(config, plan),
                    plan.master_output_uid.clone(),
                    err.to_string(),
                );
                self.warnings
                    .push(format!("macOS audio start failed: {err}"));
                Err((graph, err))
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(clippy::result_large_err)]
    fn start_macos_attempt(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
        plan: &IoClockPlan,
        direct_device: Option<Result<crate::io_macos::MacOsDirectOutputDevice, EngineError>>,
        profile: MacOsCaptureProfile,
        usage: Option<&crate::io_macos::MacOsCycleUsage>,
    ) -> Result<(), (AudioGraph, EngineError)> {
        self.start_macos_attempt_with(
            graph,
            config,
            plan,
            direct_device,
            profile,
            usage,
            |input, producer, frames, strict, taps| {
                if strict {
                    crate::io_macos::MacOsProcessTapStream::open_validated_system_audio(
                        producer,
                        frames,
                        input.mute_system_output,
                    )
                    .map(|tap| Some(crate::io_macos::MacOsCaptureStream::ProcessTap(tap)))
                } else {
                    open_macos_capture_stream(input, producer, frames, taps)
                }
            },
            |device, processor, usage, validated_tap| {
                crate::io_macos::MacOsDirectOutputDriver::open_prepared(
                    device,
                    processor,
                    usage,
                    || {
                        validated_tap.map_or(Ok(()), |(stream, frames)| {
                            stream
                                .ok_or_else(|| {
                                    EngineError::Ipc("validated System Audio tap is missing".into())
                                })?
                                .verify_validated_tap(frames)
                        })
                    },
                )
            },
        )
    }

    #[cfg(target_os = "macos")]
    #[allow(clippy::result_large_err, clippy::too_many_arguments)]
    fn start_macos_attempt_with(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
        plan: &IoClockPlan,
        direct_device: Option<Result<crate::io_macos::MacOsDirectOutputDevice, EngineError>>,
        profile: MacOsCaptureProfile,
        usage: Option<&crate::io_macos::MacOsCycleUsage>,
        mut open_capture: impl FnMut(
            &crate::config::InputDevice,
            CaptureProducer,
            u32,
            bool,
            bool,
        )
            -> Result<Option<crate::io_macos::MacOsCaptureStream>, EngineError>,
        open_direct: impl FnOnce(
            Result<crate::io_macos::MacOsDirectOutputDevice, EngineError>,
            DirectCallbackProcessor,
            Option<&crate::io_macos::MacOsCycleUsage>,
            Option<(Option<&crate::io_macos::MacOsCaptureStream>, u32)>,
        ) -> Result<
            crate::io_macos::MacOsDirectOutputDriver,
            (DirectCallbackProcessor, EngineError),
        >,
    ) -> Result<(), (AudioGraph, EngineError)> {
        let n = self.block_frames;
        self.capture_stream_metrics.clear();
        self.faulted_devices.clear();
        self.capture_period_frames = if self.capture_block_policy == CaptureBlockPolicy::MatchOutput
        {
            matched_output_period_frames(
                n,
                direct_device
                    .as_ref()
                    .and_then(|device| device.as_ref().ok())
                    .and_then(crate::io_macos::MacOsDirectOutputDevice::timing),
            )
        } else {
            n
        };
        self.output_timing_checked.set(None);
        let mut processor = DirectCallbackProcessor::from_plan_with_capture_period(
            graph,
            config,
            n,
            self.capture_period_frames,
            plan.mode,
            plan,
            Arc::clone(&self.callbacks_processed),
            Arc::clone(&self.capture_counters),
            true,
            profile,
        );
        processor.enable_startup_gate();
        if let Some(ref arena) = self.virtual_shm_arena
            && let Some(unix_arena) = arena.as_unix()
        {
            processor.set_virtual_shm_arena(Arc::clone(unix_arena), &self.virtual_slots, config);
        }
        let truncated = processor.take_virtual_shm_truncated();
        record_virtual_shm_truncation(&mut self.warnings, truncated);
        self.adopt_processor(&processor, config, plan);

        let mut keep_inputs: Vec<Option<crate::io_macos::MacOsCaptureStream>> =
            Vec::with_capacity(config.inputs.len());
        for (idx, inp) in config.inputs.iter().enumerate() {
            if !inp.enabled {
                keep_inputs.push(None);
                continue;
            }
            if matches!(
                inp.source_kind,
                InputSourceKind::PhysicalDevice
                    | InputSourceKind::SystemAudio
                    | InputSourceKind::Application
            ) && !processor.is_direct_input_slot(idx)
                && let Some(producer) = processor.input_producer(idx)
            {
                let input = self.input_to_open(inp);
                let validated = match profile {
                    MacOsCaptureProfile::ValidatedSystemTap {
                        slot, tap_frames, ..
                    } if idx == slot => Some(tap_frames),
                    _ => None,
                };
                let capture_frames = validated.unwrap_or_else(|| {
                    capture_block_frames_for_policy(
                        self.capture_period_frames,
                        self.capture_block_policy,
                    ) as u32
                });
                let opening = open_capture(
                    &input,
                    producer,
                    capture_frames,
                    validated.is_some(),
                    self.process_taps_enabled,
                );
                match opening {
                    Ok(stream) => {
                        if let Some(ref s) = stream {
                            self.record_capture_stream_metrics(CaptureStreamLatencyReport {
                                input_id: inp.id.clone(),
                                source_kind: inp.source_kind,
                                requested_buffer_frames: capture_frames,
                                latency_metrics: s.latency_metrics(),
                            });
                            self.remember_input_device(inp, s);
                        }
                        keep_inputs.push(stream);
                    }
                    Err(err) if validated.is_some() => {
                        return Err((processor.into_graph(), err));
                    }
                    Err(err) => {
                        keep_inputs.push(None);
                        if let Some(p) = processor.input_producer(idx) {
                            p.mark_faulted();
                        }
                        let raw_err = err.to_string();
                        self.record_faulted_device(crate::engine::FaultedDeviceEntry {
                            device_id: inp.id.clone(),
                            display_name: inp.name.clone(),
                            source_kind: crate::engine::FaultedSourceKind::Input,
                            direction: Some(crate::engine::FaultedDeviceDirection::Input),
                            driver_device: inp.driver_device.clone(),
                            reason_kind: crate::engine::classify_fault_reason(&raw_err, false),
                            raw_error: raw_err,
                        });
                        let dev_label = inp
                            .driver_device
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(inp.name.as_str());
                        self.warnings.push(format!(
                            "capture stream open failed for input `{}` ({dev_label}): {err}",
                            inp.id
                        ));
                    }
                }
            } else {
                keep_inputs.push(None);
            }
        }
        let mut keep_extra_outputs: Vec<Option<crate::io_macos::MacOsOutputStream>> =
            Vec::with_capacity(self.output_configs.len());
        for (idx, out) in config.outputs.iter().enumerate().take(MAX_IO_SLOTS) {
            if !out.enabled {
                if let Some(flag) = self.extra_output_enabled.get(idx) {
                    flag.store(false, Ordering::Release);
                }
                keep_extra_outputs.push(None);
                continue;
            }
            if let Some(ring) = processor.extra_output_ring(idx) {
                let uid_opt = out.driver_device.as_deref().filter(|s| !s.is_empty());
                let key = DeviceKey::new(crate::engine::FaultedSourceKind::OutputBus, &out.id);
                let remembered = self.remembered_uid(key.kind, &key.id);
                match crate::io_macos::MacOsOutputStream::open(
                    remembered.as_deref().or(uid_opt),
                    ring,
                    Some(n as u32),
                ) {
                    Ok(stream) => {
                        self.remember_device(key, uid_opt, stream.watch().opened_uid());
                        keep_extra_outputs.push(Some(stream));
                    }
                    Err(err) => {
                        if let Some(flag) = self.extra_output_enabled.get(idx) {
                            flag.store(false, Ordering::Release);
                        }
                        let raw_err = err.to_string();
                        self.record_faulted_device(crate::engine::FaultedDeviceEntry {
                            device_id: out.id.clone(),
                            display_name: out.name.clone(),
                            source_kind: crate::engine::FaultedSourceKind::OutputBus,
                            direction: Some(crate::engine::FaultedDeviceDirection::Output),
                            driver_device: out.driver_device.clone(),
                            reason_kind: crate::engine::classify_fault_reason(&raw_err, false),
                            raw_error: raw_err,
                        });
                        let dev_label = uid_opt.unwrap_or(out.name.as_str());
                        self.warnings.push(format!(
                            "extra output stream open failed for output `{}` ({dev_label}): {err}",
                            out.id
                        ));
                        keep_extra_outputs.push(None);
                    }
                }
            } else {
                if let Some(flag) = self.extra_output_enabled.get(idx) {
                    flag.store(false, Ordering::Release);
                }
                keep_extra_outputs.push(None);
            }
        }
        let graph_latency_frames = processor.graph_latency_frames();
        let asrc_buffer_frames = processor.asrc_buffer_frames();
        let extra_in_latency_frames = keep_inputs
            .iter()
            .flatten()
            .map(crate::io_macos::MacOsCaptureStream::device_latency_frames)
            .max()
            .unwrap_or(0);
        let master_uid = plan.master_output_uid.as_deref();
        if plan.mode == IoClockMode::FullDuplexCallback {
            let stream = match crate::io_macos::MacOsFullDuplexStream::open_recoverable(
                master_uid, processor, n as u32,
            ) {
                Ok(s) => s,
                Err((proc_back, err)) => {
                    return Err((proc_back.into_graph(), err));
                }
            };
            let mut lm = stream.latency_metrics();
            lm.graph_latency_frames = graph_latency_frames;
            lm.asrc_buffer_frames = asrc_buffer_frames;
            lm.input_device_latency_frames =
                lm.input_device_latency_frames.max(extra_in_latency_frames);
            self.latency_metrics = lm;
            self.backend = IoDriverBackend::MacOsFullDuplex {
                stream,
                keep_inputs,
                keep_extra_outputs,
            };
        } else {
            let validated_tap = match profile {
                MacOsCaptureProfile::ValidatedSystemTap {
                    slot, tap_frames, ..
                } => Some((keep_inputs.get(slot).and_then(Option::as_ref), tap_frames)),
                MacOsCaptureProfile::Legacy => None,
            };
            let stream = match open_direct(
                direct_device.expect("direct output branch"),
                processor,
                usage,
                validated_tap,
            ) {
                Ok(s) => s,
                Err((proc_back, err)) => {
                    return Err((proc_back.into_graph(), err));
                }
            };
            let mut lm = stream.latency_metrics();
            lm.graph_latency_frames = graph_latency_frames;
            lm.asrc_buffer_frames = asrc_buffer_frames;
            lm.input_device_latency_frames = extra_in_latency_frames;
            self.latency_metrics = lm;
            self.backend = IoDriverBackend::MacOsDirect {
                stream,
                keep_inputs,
                keep_extra_outputs,
            };
        }
        self.capture_profile = profile;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn restore_cycle_usage(&mut self) -> Result<(), EngineError> {
        let Some(mut usage) = self.cycle_usage.take() else {
            return Ok(());
        };
        match usage.restore() {
            Ok(()) => {
                self.record_io_info(usage.restored_diagnostic());
                Ok(())
            }
            Err(err) => {
                self.cycle_usage = Some(usage);
                let error = format!("validated System Audio I/O cycle usage restore failed: {err}");
                self.warnings.push(error.clone());
                if let Some((config, plan)) = self
                    .active_config
                    .as_ref()
                    .zip(self.active_clock_plan.as_ref())
                {
                    let output = master_output_identity(config, plan);
                    let uid = plan.master_output_uid.clone();
                    self.record_master_output_fault(output, uid, error.clone());
                }
                Err(EngineError::Ipc(error))
            }
        }
    }

    /// Keeps the handles that change `processor` while its callback runs.
    #[cfg(target_os = "macos")]
    fn adopt_processor(
        &mut self,
        processor: &DirectCallbackProcessor,
        config: &VoxidConfig,
        plan: &IoClockPlan,
    ) {
        self.input_configs = config.inputs.clone();
        self.active_config = Some(config.clone());
        self.active_clock_plan = Some(plan.clone());
        self.slot_reset_handles = (0..config.inputs.len())
            .map(|idx| processor.slot_reset_handle(idx))
            .collect();
        self.slot_enabled_handles = (0..config.inputs.len())
            .map(|idx| processor.slot_enabled_handle(idx))
            .collect();
        self.virtual_input_enabled = processor.virtual_input_enabled_handles();
        self.direct_input_slots = plan.direct_input_slots;
        self.input_producers = (0..config.inputs.len())
            .map(|idx| processor.input_producer(idx))
            .collect();
        self.output_configs = config.outputs.iter().take(MAX_IO_SLOTS).cloned().collect();
        self.extra_output_rings = (0..self.output_configs.len())
            .map(|idx| processor.extra_output_ring(idx))
            .collect();
        self.extra_output_enabled = (0..self.output_configs.len())
            .map(|idx| {
                processor
                    .extra_output_enabled_flag(idx)
                    .unwrap_or_else(|| Arc::new(AtomicBool::new(false)))
            })
            .collect();
    }

    #[cfg(target_os = "macos")]
    fn capture_profile_changed(&self, config: &VoxidConfig, plan: &IoClockPlan) -> bool {
        self.capture_profile_changed_with(self.capture_profile, config, plan, |stream| {
            stream.validated_output()
        })
    }

    /// For a running profile `now` with the numbers of `config`.
    #[cfg(target_os = "macos")]
    fn capture_profile_changed_with(
        &self,
        now: MacOsCaptureProfile,
        config: &VoxidConfig,
        plan: &IoClockPlan,
        probe: impl FnOnce(&crate::io_macos::MacOsDirectOutputDriver) -> (bool, Option<(u32, u32)>),
    ) -> bool {
        let IoDriverBackend::MacOsDirect { stream, .. } = &self.backend else {
            return false;
        };
        let (model_matches, timing) = probe(stream);
        MacOsCaptureProfile::select(
            config,
            plan.mode,
            self.block_frames,
            self.process_taps_enabled,
            model_matches,
            timing,
        ) != now
    }

    /// Checks whether the physical output's negotiated timing changed while running.
    #[must_use]
    pub fn output_timing_changed(&self, now: Instant) -> bool {
        #[cfg(target_os = "macos")]
        return self.output_timing_changed_with(now, |stream| {
            stream.output_timing_changed(self.capture_profile.slot().is_some())
        });
        #[cfg(not(target_os = "macos"))]
        {
            let _ = now;
            false
        }
    }

    /// A lost output is not asked: its restart waits for the grouped loss (root ADR 0259).
    #[cfg(target_os = "macos")]
    fn output_timing_changed_with(
        &self,
        now: Instant,
        changed: impl FnOnce(&crate::io_macos::MacOsDirectOutputDriver) -> bool,
    ) -> bool {
        if self.capture_block_policy == CaptureBlockPolicy::MatchOutput
            && let IoDriverBackend::MacOsDirect { stream, .. } = &self.backend
            && stream.watch().loss().is_none()
            && self.output_timing_checked.get().is_none_or(|checked| {
                now.saturating_duration_since(checked) >= Duration::from_millis(500)
            })
        {
            self.output_timing_checked.set(Some(now));
            return changed(stream);
        }
        false
    }

    /// Starts `TimerFallback` only so `AudioGraph` metering and internal processing
    /// continue when opening a physical output device fails (ADR 0087).
    #[allow(clippy::result_large_err)]
    pub fn start_timer_fallback(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
    ) -> Result<(), (AudioGraph, EngineError)> {
        if !matches!(self.backend, IoDriverBackend::Idle) {
            return Err((graph, EngineError::AlreadyRunning));
        }
        if let Err(err) = validate_io_device_counts(config) {
            return Err((graph, err));
        }
        self.stream_epoch += 1;
        self.clock_mode = IoClockMode::TimerFallback;
        self.faulted_devices.clear();
        #[cfg(target_os = "macos")]
        self.forget_changed_devices(config);
        self.start_timer_fallback_inner(graph, config)
    }

    /// Starts the driver using `config` (`start_with_config_recoverable`), falling
    /// back to `start_timer_fallback` with warning capture if hardware output open fails (ADR 0173).
    pub fn start_with_config_and_fallback(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
        context_label: &str,
    ) -> IoStartupOutcome {
        let mut warnings = Vec::new();
        let mut unrecovered_graph = None;
        if let Err((graph, err)) = self.start_with_config_recoverable(graph, config) {
            let preserved_faults: Vec<_> = self
                .faulted_devices
                .iter()
                .filter(|f| {
                    matches!(
                        f.source_kind,
                        crate::engine::FaultedSourceKind::MasterOutput
                            | crate::engine::FaultedSourceKind::OutputBus
                    )
                })
                .cloned()
                .collect();
            warnings.push(format!(
                "{context_label} failed ({err}); falling back to timer mode"
            ));
            if let Err((graph, fb_err)) = self.start_timer_fallback(graph, config) {
                warnings.push(format!("{context_label} timer fallback failed ({fb_err})"));
                unrecovered_graph = Some(graph);
            }
            for entry in preserved_faults {
                self.record_faulted_device(entry);
            }
        }
        warnings.extend(self.take_warnings());
        IoStartupOutcome {
            unrecovered_graph,
            warnings,
        }
    }

    #[allow(clippy::result_large_err)]
    fn start_timer_fallback_inner(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
    ) -> Result<(), (AudioGraph, EngineError)> {
        self.capture_block_policy = config.audio.capture_block_policy;
        self.capture_stream_metrics.clear();
        let n = self.block_frames;
        #[cfg(target_os = "macos")]
        {
            self.capture_period_frames = n;
            self.output_timing_checked.set(None);
        }
        let slot_configs = build_asrc_slot_configs(config, n, true);
        let pool = CaptureBridgePool::new_with_counters(
            &slot_configs,
            n,
            Arc::clone(&self.capture_counters),
        );
        pool.enable_startup_gate();
        let graph_latency_frames = graph.latency_frames();
        let asrc_buffer_frames = pool.asrc_buffer_frames(&[]);
        self.input_configs = config.inputs.clone();
        self.active_config = Some(config.clone());
        self.active_clock_plan = Some(IoClockPlan {
            mode: IoClockMode::TimerFallback,
            master_output_uid: None,
            master_output_bus: None,
            direct_input_slots: [false; MAX_IO_SLOTS],
            duplicate_master_outputs: [false; MAX_IO_SLOTS],
        });
        self.slot_reset_handles = (0..config.inputs.len())
            .map(|idx| pool.slot_reset_handle(idx))
            .collect();
        self.slot_enabled_handles = (0..config.inputs.len())
            .map(|idx| pool.slot_enabled_handle(idx))
            .collect();
        #[cfg(any(unix, target_os = "windows"))]
        let virtual_input_enabled = build_virtual_input_enabled_flags(config);
        #[cfg(any(unix, target_os = "windows"))]
        {
            self.virtual_input_enabled = virtual_input_enabled.clone();
        }
        #[cfg(target_os = "macos")]
        {
            self.direct_input_slots = [false; MAX_IO_SLOTS];
            self.input_producers = (0..config.inputs.len())
                .map(|idx| pool.producer(idx))
                .collect();
            self.output_configs.clear();
            self.extra_output_rings.clear();
            self.extra_output_enabled.clear();
        }
        #[cfg(target_os = "macos")]
        let mut input_streams: Vec<Option<crate::io_macos::MacOsCaptureStream>> =
            Vec::with_capacity(config.inputs.len());
        #[cfg(target_os = "macos")]
        for (idx, inp) in config.inputs.iter().enumerate() {
            if !inp.enabled {
                input_streams.push(None);
                continue;
            }
            if matches!(
                inp.source_kind,
                InputSourceKind::PhysicalDevice
                    | InputSourceKind::SystemAudio
                    | InputSourceKind::Application
            ) && let Some(producer) = pool.producer(idx)
            {
                let capture_frames =
                    capture_block_frames_for_policy(n, self.capture_block_policy) as u32;
                match open_macos_capture_stream(
                    &self.input_to_open(inp),
                    producer,
                    capture_frames,
                    self.process_taps_enabled,
                ) {
                    Ok(stream) => {
                        if let Some(ref s) = stream {
                            self.record_capture_stream_metrics(CaptureStreamLatencyReport {
                                input_id: inp.id.clone(),
                                source_kind: inp.source_kind,
                                requested_buffer_frames: capture_frames,
                                latency_metrics: s.latency_metrics(),
                            });
                            self.remember_input_device(inp, s);
                        }
                        input_streams.push(stream);
                    }
                    Err(err) => {
                        input_streams.push(None);
                        if let Some(p) = pool.producer(idx) {
                            p.mark_faulted();
                        }
                        let raw_err = err.to_string();
                        self.record_faulted_device(crate::engine::FaultedDeviceEntry {
                            device_id: inp.id.clone(),
                            display_name: inp.name.clone(),
                            source_kind: crate::engine::FaultedSourceKind::Input,
                            direction: Some(crate::engine::FaultedDeviceDirection::Input),
                            driver_device: inp.driver_device.clone(),
                            reason_kind: crate::engine::classify_fault_reason(&raw_err, false),
                            raw_error: raw_err,
                        });
                        let dev_label = inp
                            .driver_device
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(inp.name.as_str());
                        self.warnings.push(format!(
                            "capture stream open failed for input `{}` ({dev_label}): {err}",
                            inp.id
                        ));
                    }
                }
            } else {
                input_streams.push(None);
            }
        }
        #[cfg(target_os = "macos")]
        let input_device_latency_frames = input_streams
            .iter()
            .flatten()
            .map(crate::io_macos::MacOsCaptureStream::device_latency_frames)
            .max()
            .unwrap_or(0);
        #[cfg(not(target_os = "macos"))]
        let input_device_latency_frames = 0;
        self.latency_metrics = DeviceLatencyMetrics {
            actual_buffer_frames: n as u32,
            graph_latency_frames,
            input_device_latency_frames,
            asrc_buffer_frames,
            ..Default::default()
        };
        let out_count = config.outputs.len().clamp(1, MAX_IO_SLOTS);
        #[cfg(any(unix, target_os = "windows"))]
        let virtual_shm = self.virtual_shm_arena.clone().map(|arena| {
            let (vshm, truncated) = VirtualShmIo::new(
                arena,
                &self.virtual_slots,
                config,
                n,
                &pool,
                &virtual_input_enabled,
                true,
            );
            record_virtual_shm_truncation(&mut self.warnings, truncated);
            vshm
        });
        #[cfg(target_os = "linux")]
        let virtual_ring = self.virtual_ring_arena.clone().map(|arena| {
            let (vring, truncated) = VirtualRingIo::new(
                arena,
                config,
                n,
                &pool,
                &self.virtual_device_ids,
                &virtual_input_enabled,
                true,
            );
            record_virtual_shm_truncation(&mut self.warnings, truncated);
            vring
        });
        let res = self.spawn_timer_loop_recoverable(
            graph,
            Some(pool),
            out_count,
            #[cfg(target_os = "macos")]
            input_streams,
            #[cfg(any(unix, target_os = "windows"))]
            virtual_shm,
            #[cfg(target_os = "linux")]
            virtual_ring,
        );
        if res.is_err() {
            self.active_config = None;
            self.active_clock_plan = None;
        }
        res
    }

    #[allow(clippy::result_large_err)]
    fn spawn_timer_loop_recoverable(
        &mut self,
        graph: AudioGraph,
        pool: Option<CaptureBridgePool>,
        out_count: usize,
        #[cfg(target_os = "macos")] input_streams: Vec<Option<crate::io_macos::MacOsCaptureStream>>,
        #[cfg(any(unix, target_os = "windows"))] virtual_shm: Option<VirtualShmIo>,
        #[cfg(target_os = "linux")] virtual_ring: Option<VirtualRingIo>,
    ) -> Result<(), (AudioGraph, EngineError)> {
        let slot = Arc::new(std::sync::Mutex::new(Some(graph)));
        let slot_for_thread = Arc::clone(&slot);
        let block_frames = self.block_frames;
        let stop_flag = Arc::clone(&self.stop_flag);
        let callbacks_processed = Arc::clone(&self.callbacks_processed);
        stop_flag.store(false, Ordering::Release);

        let handle = std::thread::Builder::new()
            .name("voxid-audio-io".to_string())
            .spawn(move || {
                let graph = slot_for_thread
                    .lock()
                    .expect("graph handoff mutex")
                    .take()
                    .expect("graph present");
                Self::run_timer_loop(
                    graph,
                    pool,
                    out_count,
                    block_frames,
                    stop_flag,
                    callbacks_processed,
                    #[cfg(any(unix, target_os = "windows"))]
                    virtual_shm,
                    #[cfg(target_os = "linux")]
                    virtual_ring,
                )
            });
        match handle {
            Ok(h) => {
                self.backend = IoDriverBackend::TimerThread {
                    handle: h,
                    #[cfg(target_os = "macos")]
                    keep_inputs: input_streams,
                };
                Ok(())
            }
            Err(e) => {
                let recovered = slot
                    .lock()
                    .expect("graph handoff mutex")
                    .take()
                    .expect("graph still present");
                Err((
                    recovered,
                    EngineError::Ipc(format!("spawn audio thread: {e}")),
                ))
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for PlatformAudioIoDriver {
    fn default() -> Self {
        Self::new(128)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl AudioIoDriver for PlatformAudioIoDriver {
    /// Starts a config-less `TimerFallback` loop only (no physical capture/output streams
    /// and no virtual SHM wiring). Production callers should use
    /// [`PlatformAudioIoDriver::start_with_config_recoverable`] or
    /// [`PlatformAudioIoDriver::start_with_config_and_fallback`] instead (ADR 0173).
    fn start(&mut self, graph: AudioGraph) -> Result<(), EngineError> {
        if !matches!(self.backend, IoDriverBackend::Idle) {
            return Err(EngineError::AlreadyRunning);
        }
        self.stream_epoch += 1;
        self.clock_mode = IoClockMode::TimerFallback;
        self.faulted_devices.clear();
        self.latency_metrics = DeviceLatencyMetrics {
            actual_buffer_frames: self.block_frames as u32,
            ..Default::default()
        };
        self.spawn_timer_loop(
            graph,
            None,
            4,
            #[cfg(target_os = "macos")]
            Vec::new(),
        )
    }

    fn stop(&mut self) -> Result<Option<AudioGraph>, EngineError> {
        let backend = std::mem::replace(&mut self.backend, IoDriverBackend::Idle);
        self.capture_stream_metrics.clear();
        match backend {
            IoDriverBackend::Idle => Ok(None),
            IoDriverBackend::TimerThread { handle, .. } => {
                self.stop_flag.store(true, Ordering::Release);
                match handle.join() {
                    Ok(graph) => Ok(Some(graph)),
                    Err(payload) => {
                        let message = crate::diagnostics::panic_message(payload.as_ref());
                        let message = format!("audio I/O thread panicked: {message}");
                        self.warnings.push(message.clone());
                        Err(EngineError::Ipc(message))
                    }
                }
            }
            #[cfg(target_os = "macos")]
            IoDriverBackend::MacOsDirect {
                mut stream,
                keep_inputs,
                keep_extra_outputs,
            } => {
                let graph = stream.stop();
                self.capture_profile = MacOsCaptureProfile::Legacy;
                drop(keep_extra_outputs);
                drop(keep_inputs);
                let _ = self.restore_cycle_usage();
                graph
            }
            #[cfg(target_os = "macos")]
            IoDriverBackend::MacOsFullDuplex { mut stream, .. } => stream.stop(),
        }
    }

    fn stats(&self) -> IoDriverStats {
        #[cfg(target_os = "macos")]
        let (input_xruns, last_render_status) = match &self.backend {
            IoDriverBackend::MacOsFullDuplex { stream, .. } => {
                (stream.render_error_count(), stream.last_render_status())
            }
            _ => (0, 0),
        };
        #[cfg(not(target_os = "macos"))]
        let (input_xruns, last_render_status) = (0, 0);
        let (
            capture_xruns,
            capture_discard_events,
            capture_discard_frames,
            startup_capture_discard_events,
            startup_capture_discard_frames,
            inactive_capture_skips,
        ) = self.capture_counters.snapshot_detailed();
        IoDriverStats {
            callbacks_processed: self.callbacks_processed.load(Ordering::Relaxed),
            input_xruns,
            output_xruns: 0,
            capture_xruns,
            capture_discard_events,
            capture_discard_frames,
            startup_capture_discard_events,
            startup_capture_discard_frames,
            inactive_capture_skips,
            faulted_slots: self.faulted_slots(),
            last_render_status,
            clock_mode: self.clock_mode,
            latency_metrics: self.latency_metrics,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for PlatformAudioIoDriver {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Returns the `coreaudiod` service restart generation that [`IoStallMonitor`]
/// compares against; always `0` on platforms without `coreaudiod` (ADR 0124).
#[cfg(target_os = "macos")]
#[must_use]
pub fn coreaudio_restart_generation() -> u64 {
    crate::io_macos::coreaudio_service_restart_generation()
}

/// Returns the `coreaudiod` service restart generation that [`IoStallMonitor`]
/// compares against; always `0` on platforms without `coreaudiod` (ADR 0124).
#[cfg(not(target_os = "macos"))]
#[must_use]
pub const fn coreaudio_restart_generation() -> u64 {
    0
}

/// Default callback stall threshold before triggering async I/O recovery (ADR 0124).
pub const DEFAULT_IO_STALL_THRESHOLD: Duration = Duration::from_millis(500);

/// Tracks `coreaudiod` service restart generation and callback progress to detect
/// silent I/O stalls without blocking the caller (ADR 0124).
#[derive(Debug, Clone)]
pub struct IoStallMonitor {
    pub last_generation: u64,
    pub last_callbacks_processed: u64,
    pub last_progress_at: Instant,
    pub stall_threshold: Duration,
}

impl IoStallMonitor {
    /// Creates a new monitor anchored at `now`.
    #[must_use]
    pub const fn new(initial_generation: u64, initial_callbacks: u64, now: Instant) -> Self {
        Self {
            last_generation: initial_generation,
            last_callbacks_processed: initial_callbacks,
            last_progress_at: now,
            stall_threshold: DEFAULT_IO_STALL_THRESHOLD,
        }
    }

    /// Resets observed generation, callback count, and progress timestamp after startup or recovery.
    pub fn reset(&mut self, generation: u64, callbacks_processed: u64, now: Instant) {
        self.last_generation = generation;
        self.last_callbacks_processed = callbacks_processed;
        self.last_progress_at = now;
    }

    /// Evaluates whether an asynchronous I/O recovery should be triggered (ADR 0124 I2, I3),
    /// returning the trigger reason for diagnostic logging (ADR 0182).
    ///
    /// Returns `Some(...)` at most once per stall or generation bump, and never when
    /// `restart_in_progress` is `true`.
    pub fn evaluate_with_reason(
        &mut self,
        clock_mode: IoClockMode,
        callbacks_processed: u64,
        current_generation: u64,
        now: Instant,
        restart_in_progress: bool,
    ) -> Option<crate::diagnostics::IoRecoveryTrigger> {
        if restart_in_progress {
            return None;
        }
        if current_generation > self.last_generation {
            let from = self.last_generation;
            self.reset(current_generation, callbacks_processed, now);
            return Some(
                crate::diagnostics::IoRecoveryTrigger::CoreAudioGenerationBump {
                    from,
                    to: current_generation,
                },
            );
        }
        if !matches!(
            clock_mode,
            IoClockMode::FullDuplexCallback | IoClockMode::OutputCallbackDirect
        ) {
            self.last_callbacks_processed = callbacks_processed;
            self.last_progress_at = now;
            return None;
        }
        if callbacks_processed > self.last_callbacks_processed {
            self.last_callbacks_processed = callbacks_processed;
            self.last_progress_at = now;
            return None;
        }
        let elapsed = now.saturating_duration_since(self.last_progress_at);
        if elapsed >= self.stall_threshold {
            self.reset(current_generation, callbacks_processed, now);
            return Some(crate::diagnostics::IoRecoveryTrigger::CallbackStall {
                stalled_ms: elapsed.as_millis() as u64,
                callbacks_processed,
            });
        }
        None
    }

    /// Evaluates whether an asynchronous I/O recovery should be triggered (ADR 0124 I2, I3).
    ///
    /// Returns `true` at most once per stall or generation bump, and never when
    /// `restart_in_progress` is `true`.
    pub fn evaluate(
        &mut self,
        clock_mode: IoClockMode,
        callbacks_processed: u64,
        current_generation: u64,
        now: Instant,
        restart_in_progress: bool,
    ) -> bool {
        self.evaluate_with_reason(
            clock_mode,
            callbacks_processed,
            current_generation,
            now,
            restart_in_progress,
        )
        .is_some()
    }
}

/// A driver whose audio thread has ended with a panic.
#[cfg(all(test, feature = "ipc"))]
pub(crate) fn driver_with_panicked_thread() -> PlatformAudioIoDriver {
    let mut driver = PlatformAudioIoDriver::new(128);
    let handle = std::thread::spawn(|| -> AudioGraph { panic!("the test breaks the graph") });
    while !handle.is_finished() {
        std::thread::yield_now();
    }
    driver.backend = IoDriverBackend::TimerThread {
        handle,
        #[cfg(target_os = "macos")]
        keep_inputs: Vec::new(),
    };
    driver
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use crate::backend::{
        AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend,
        SHM_ARENA_INPUT_SLOTS, ShmArena, VirtualDeviceSpec,
    };
    use crate::config::{InputDevice, MixerSend, OutputDevice, SendTap};
    use crate::engine::{AudioEngineRuntime, RuntimeMode};

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0258_inputs_stay_silent_without_process_taps() {
        let mut cfg = VoxidConfig::default();
        let mut system = InputDevice::new("system", "System Audio");
        system.source_kind = InputSourceKind::SystemAudio;
        let mut app = InputDevice::new("app", "App");
        app.source_kind = InputSourceKind::Application;
        app.app_selector = Some(crate::config::AppAudioSelector {
            bundle_id: Some("com.example.missing".to_string()),
            process_name: None,
            pid: None,
        });
        cfg.inputs = vec![system, app];
        let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
            .expect("runtime")
            .into_graph();

        let mut driver = PlatformAudioIoDriver::new(128);
        driver.set_process_taps_enabled(false);
        let outcome = driver.start_with_config_and_fallback(graph, &cfg, "test");
        assert!(outcome.unrecovered_graph.is_none());
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert!(driver.faulted_devices().is_empty());
    }

    #[test]
    fn adr0125_i9_a4_virtual_input_and_output_transfer_pcm_via_shm_slot_region() {
        let dir = std::env::temp_dir().join(format!("voxid-t125-i9-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("voxid-shm-io-test");
        let _ = std::fs::remove_file(&path);

        let mut backend = MacOsShmAudioBackend::open_file(&path).expect("open_file");
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(0),
                name: "Virtual In".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .expect("add virtual in");
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(1),
                name: "Virtual Out".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .expect("add virtual out");

        let mut cfg = VoxidConfig::default();
        let mut inp = InputDevice::new("in-virt", "Virtual In");
        inp.source_kind = InputSourceKind::Virtual;
        inp.enabled = true;
        cfg.inputs.push(inp);

        let mut out = OutputDevice::new("out-virt", "Virtual Out");
        out.target_kind = OutputTargetKind::Virtual;
        out.enabled = true;
        cfg.outputs.push(out);

        cfg.sends.push(MixerSend {
            input_id: "in-virt".to_string(),
            output_id: "out-virt".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });

        // 1. Verify DirectCallbackProcessor path (Virtual Input -> Graph -> Virtual Output).
        let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
            .expect("runtime")
            .into_graph();
        let arena_for_proc = Arc::new(ShmArena::open_existing_file(&path).expect("open existing"));
        let mut processor = DirectCallbackProcessor::from_config(
            graph,
            &cfg,
            128,
            IoClockMode::OutputCallbackDirect,
        );
        processor.set_virtual_shm_arena(
            Arc::clone(&arena_for_proc),
            &crate::engine::VirtualSlotTable::default().assign(&cfg),
            &cfg,
        );

        // Write non-zero PCM into virtual input slot 0 (enough blocks to prime ASRC bridge).
        let in_slot = arena_for_proc.slot(0).expect("input slot 0");
        let out_slot = arena_for_proc
            .slot(SHM_ARENA_INPUT_SLOTS)
            .expect("output slot 0");
        let in_samples = vec![0.5_f32; 128 * 2];
        let mut master_out = vec![[0.0_f32, 0.0_f32]; 128];
        let mut got_nonzero_out = false;
        let mut out_samples = vec![0.0_f32; 128 * 2];
        for _ in 0..8 {
            assert_eq!(in_slot.write_frames(&in_samples), 128);
            let _ = processor.process_callback(None, &mut master_out);
            let _ = out_slot.read_frames_or_silence(&mut out_samples);
            if out_samples.iter().any(|&s| s.abs() > 1e-4) {
                got_nonzero_out = true;
            }
        }
        assert!(
            got_nonzero_out,
            "DirectCallbackProcessor must transfer non-zero PCM from virtual input to virtual output"
        );

        // 2. Verify PlatformAudioIoDriver TimerFallback path.
        let graph2 = processor.into_graph();
        let mut driver = PlatformAudioIoDriver::new(128);
        driver.set_virtual_shm_arena(Arc::clone(&arena_for_proc));
        driver.set_virtual_slots(crate::engine::VirtualSlotTable::default().assign(&cfg));
        driver
            .start_with_config_recoverable(graph2, &cfg)
            .map_err(|(_, e)| e)
            .expect("start_with_config_recoverable");

        let mut timer_nonzero = false;
        // The first use of CoreAudio in a process stops the timer thread after its first block, for
        // 0.1 to over 0.7 s on a busy machine. The limit is far above that and only ends a test that
        // would fail anyway.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !timer_nonzero && std::time::Instant::now() < deadline {
            let _ = in_slot.write_frames(&in_samples);
            std::thread::sleep(std::time::Duration::from_millis(5));
            let _ = out_slot.read_frames_or_silence(&mut out_samples);
            timer_nonzero = out_samples.iter().any(|&s| s.abs() > 1e-4);
        }
        let _ = driver.stop();
        assert!(
            timer_nonzero,
            "PlatformAudioIoDriver TimerFallback must transfer non-zero PCM via ShmSlotRegion"
        );

        drop(arena_for_proc);
        drop(backend);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    /// A driver with two microphones, a master output and an extra output, all open on made-up
    /// devices.
    #[cfg(target_os = "macos")]
    pub(crate) fn driver_with_open_devices(cfg: &VoxidConfig) -> PlatformAudioIoDriver {
        let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
            .unwrap()
            .into_graph();
        driver_on_open_devices(graph, cfg)
    }

    #[cfg(target_os = "macos")]
    thread_local! {
        /// Whether this thread opens streams that no device feeds.
        pub(super) static OPENS_MADE_UP_DEVICES: std::cell::Cell<bool> =
            const { std::cell::Cell::new(false) };
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn open_made_up_devices() {
        OPENS_MADE_UP_DEVICES.set(true);
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn driver_on_open_devices(
        graph: AudioGraph,
        cfg: &VoxidConfig,
    ) -> PlatformAudioIoDriver {
        use crate::io_macos::{
            MacOsCaptureStream, MacOsDirectOutputDriver, MacOsInputStream, MacOsOutputStream,
        };

        let mut driver = PlatformAudioIoDriver::new(128);
        let plan = select_clock_plan_with_resolver(cfg, |_| None);
        let processor = DirectCallbackProcessor::from_plan_with_counters(
            graph,
            cfg,
            128,
            plan.mode,
            &plan,
            Arc::clone(&driver.callbacks_processed),
            Arc::clone(&driver.capture_counters),
        );
        driver.adopt_processor(&processor, cfg, &plan);
        let keep_inputs = (0..cfg.inputs.len())
            .map(|idx| {
                let producer = processor.input_producer(idx).unwrap();
                let stream = MacOsInputStream::without_unit(&format!("opened-in-{idx}"), producer);
                Some(MacOsCaptureStream::AuHal(stream))
            })
            .collect();
        let keep_extra_outputs = (0..cfg.outputs.len())
            .map(|idx| {
                processor
                    .extra_output_ring(idx)
                    .map(|ring| MacOsOutputStream::without_unit(&format!("opened-out-{idx}"), ring))
            })
            .collect();
        driver.backend = IoDriverBackend::MacOsDirect {
            stream: MacOsDirectOutputDriver::without_unit("opened-master", processor),
            keep_inputs,
            keep_extra_outputs,
        };
        driver
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn driver_with_remembered_devices(cfg: &VoxidConfig) -> PlatformAudioIoDriver {
        let mut driver = driver_with_open_devices(cfg);
        driver.remember_default_devices();
        driver.remember_master_device(cfg);
        driver
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn physical_devices_config() -> VoxidConfig {
        let mut cfg = VoxidConfig::default();
        for id in ["mic", "guitar"] {
            let mut inp = InputDevice::new(id, id);
            inp.source_kind = InputSourceKind::PhysicalDevice;
            inp.driver_device = Some(format!("uid-{id}"));
            cfg.inputs.push(inp);
        }
        for id in ["speakers", "headphones"] {
            let mut out = OutputDevice::new(id, id);
            out.target_kind = OutputTargetKind::PhysicalDevice;
            out.driver_device = Some(format!("uid-{id}"));
            cfg.outputs.push(out);
        }
        cfg
    }

    #[cfg(target_os = "macos")]
    impl PlatformAudioIoDriver {
        /// Device of the open stream of each input.
        pub(crate) fn opened_inputs(&self) -> Vec<Option<String>> {
            let (IoDriverBackend::MacOsDirect { keep_inputs, .. }
            | IoDriverBackend::MacOsFullDuplex { keep_inputs, .. }
            | IoDriverBackend::TimerThread { keep_inputs, .. }) = &self.backend
            else {
                return Vec::new();
            };
            let uid = |stream: &Option<crate::io_macos::MacOsCaptureStream>| {
                let watch = stream.as_ref()?.watch()?;
                watch.opened_uid().map(str::to_string)
            };
            keep_inputs.iter().map(uid).collect()
        }

        pub(crate) fn run_master_callback(&mut self) {
            let IoDriverBackend::MacOsDirect { stream, .. } = &mut self.backend else {
                panic!("the master output must keep running");
            };
            stream.run_callback();
        }

        pub(crate) fn lose(&self, id: &str) {
            let IoDriverBackend::MacOsDirect {
                keep_inputs,
                keep_extra_outputs,
                ..
            } = &self.backend
            else {
                panic!("no streams");
            };
            let input = self.input_configs.iter().position(|inp| inp.id == id);
            let watch = match input {
                Some(idx) => keep_inputs[idx].as_ref().and_then(|s| s.watch()),
                None => self
                    .output_configs
                    .iter()
                    .position(|out| out.id == id)
                    .and_then(|idx| keep_extra_outputs[idx].as_ref())
                    .map(crate::io_macos::MacOsOutputStream::watch),
            };
            watch.expect("open stream").lose();
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0287_i10_no_device_is_touched_while_losses_wait() {
        use crate::engine::{FaultedSourceKind, LiveCommitPayload};

        // The runtime sorts by `id`: `guitar`, `mic`, and `headphones`, `speakers`.
        let cfg = physical_devices_config().normalized();
        let mut wanted = cfg.clone();
        wanted.inputs[1].enabled = false;
        wanted.outputs[1].enabled = false;
        for is_live_commit in [false, true] {
            let mut runtime =
                AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
                    .unwrap();
            let mut driver = driver_with_open_devices(&cfg);
            assert!(!driver.has_lost_stream());
            // The mark is there before the main loop has seen it.
            driver.lose("mic");
            assert!(driver.has_lost_stream());
            let epoch = driver.stream_epoch();
            if is_live_commit {
                let payload = LiveCommitPayload {
                    expected_revision: 0,
                    commands: vec![crate::engine::EngineCommand::SetInputEnabled {
                        id: crate::mixer::InputId(1),
                        enabled: false,
                    }],
                    input_driver_toggles: vec![(1, false)],
                    output_driver_toggles: vec![(1, false)],
                };
                crate::engine::apply_live_commit_on_runtime(
                    &mut runtime,
                    &payload,
                    Some(&mut driver),
                )
                .unwrap()
                .unwrap();
            } else {
                crate::engine::commit_config_on_runtime(
                    &mut runtime,
                    wanted.clone(),
                    Some(&mut driver),
                )
                .unwrap();
            }
            assert!(!runtime.config().inputs[1].enabled);
            assert_eq!(driver.stream_epoch(), epoch);
            assert!(driver.is_input_stream_open(1));
            assert_eq!(driver.active_config, Some(cfg.clone()));

            driver.take_new_losses();
            driver.close_lost_stream(&DeviceKey::new(FaultedSourceKind::Input, "mic"));
            assert!(!driver.has_lost_stream());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0287_i9_refused_change_touches_no_device() {
        let cfg = physical_devices_config().normalized();
        let mut runtime =
            AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
        let mut driver = driver_with_open_devices(&cfg);
        while runtime
            .send_command(crate::engine::EngineCommand::SetMasterBypass(false))
            .is_ok()
        {}
        let epoch = driver.stream_epoch();
        let mut wanted = cfg.clone();
        wanted.inputs[0].gain_db = -6.0;
        wanted.inputs[1].enabled = false;
        // A whole file is not split, so its OFF is refused as well.
        crate::engine::commit_whole_config_on_runtime(&mut runtime, &wanted, Some(&mut driver))
            .unwrap_err();
        assert_eq!(driver.stream_epoch(), epoch);
        assert_eq!(driver.active_config, Some(cfg));

        crate::engine::commit_config_on_runtime(&mut runtime, wanted, Some(&mut driver))
            .unwrap_err();
        assert!(!driver.is_input_stream_open(1));
        assert!(!runtime.config().inputs[1].enabled);
        assert_eq!(runtime.config().inputs[0].gain_db, 0.0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0259_i8_i11_i12_lost_input_is_closed_alone() {
        use crate::engine::{FaultReasonKind, FaultedSourceKind};
        use crate::io_macos::{MacOsCaptureStream, MacOsInputStream, MacOsOutputStream};

        let cfg = physical_devices_config();
        let mut driver = driver_with_open_devices(&cfg);
        assert!(driver.take_new_losses().is_empty());
        assert_eq!(driver.open_devices().len(), 4);

        for (kind, id) in [
            (FaultedSourceKind::Input, "mic"),
            (FaultedSourceKind::OutputBus, "headphones"),
        ] {
            let key = DeviceKey::new(kind, id);
            driver.lose(id);
            let lost = driver.take_new_losses();
            assert_eq!(lost.len(), 1);
            assert_eq!(lost[0].key, key);
            assert!(driver.take_new_losses().is_empty(), "reported once");

            // The card appears while the stream is still open.
            let absent = driver.absent_devices();
            assert_eq!(absent.len(), 1);
            assert!(absent[0].still_open);
            assert_eq!(absent[0].uid, Some(format!("uid-{id}")));
            assert_eq!(driver.faulted_devices().len(), 1);
            let entry = &driver.faulted_devices()[0];
            assert_eq!(entry.reason_kind, FaultReasonKind::DeviceNotFound);
            assert_eq!((entry.device_id.as_str(), entry.source_kind), (id, kind));

            driver.close_lost_stream(&key);
            assert_eq!(driver.open_devices().len(), 3);
            assert!(!driver.absent_devices()[0].still_open);
            let callbacks = driver.stats().callbacks_processed;
            driver.run_master_callback();
            assert_eq!(driver.stats().callbacks_processed, callbacks + 1);

            // The made-up device is not there; the card stays, once.
            assert!(driver.reopen_stream(&key).is_err());
            assert_eq!(driver.faulted_devices().len(), 1);
            assert_eq!(driver.open_devices().len(), 3);
            assert_eq!(driver.active_config, Some(cfg.clone()));
            assert_eq!(driver.input_configs, cfg.inputs);
            assert_eq!(driver.output_configs, cfg.outputs);

            if kind == FaultedSourceKind::Input {
                assert!(!driver.is_input_stream_open(0));
                assert!(driver.is_input_stream_open(1));
                driver
                    .open_input_slot(0, |inp, producer, _| {
                        assert_eq!(inp.driver_device.as_deref(), Some("uid-mic"));
                        Ok(Some(MacOsCaptureStream::AuHal(
                            MacOsInputStream::without_unit("uid-mic", producer),
                        )))
                    })
                    .unwrap();
                assert!(driver.is_input_stream_open(0));
            } else {
                assert!(!driver.extra_output_enabled[1].load(Ordering::Acquire));
                driver
                    .open_extra_output(1, |uid, ring, _| {
                        assert_eq!(uid, Some("uid-headphones"));
                        Ok(MacOsOutputStream::without_unit("uid-headphones", ring))
                    })
                    .unwrap();
                assert!(driver.extra_output_enabled[1].load(Ordering::Acquire));
            }
            assert_eq!(driver.faulted_devices(), []);
            assert_eq!(driver.open_devices().len(), 4);
            assert_eq!(driver.active_config, Some(cfg.clone()));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0259_i8_reopened_input_keeps_the_output_period_of_adr0285() {
        use crate::engine::FaultedSourceKind;
        use crate::io_macos::{MacOsCaptureStream, MacOsInputStream};

        let mut driver = driver_with_open_devices(&physical_devices_config());
        driver.block_frames = 512;
        driver.capture_period_frames = matched_output_period_frames(512, Some((512, 192_000)));
        for (policy, expected) in [
            (CaptureBlockPolicy::MatchOutput, 128),
            (CaptureBlockPolicy::Decoupled128, 128),
        ] {
            driver.capture_block_policy = policy;
            driver.latency_metrics.asrc_buffer_frames = 128;
            driver.lose("mic");
            assert_eq!(driver.take_new_losses().len(), 1);
            driver.close_lost_stream(&DeviceKey::new(FaultedSourceKind::Input, "mic"));
            driver
                .open_input_slot(0, |_, producer, frames| {
                    assert_eq!(frames, expected, "{policy:?}");
                    Ok(Some(MacOsCaptureStream::AuHal(
                        MacOsInputStream::without_unit("uid-mic", producer),
                    )))
                })
                .unwrap();
            let report = driver
                .capture_stream_metrics
                .iter()
                .find(|report| report.input_id == "mic")
                .unwrap();
            assert_eq!(report.requested_buffer_frames, expected);
            assert_eq!(driver.latency_metrics.asrc_buffer_frames, 128);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0259_i9_lost_output_is_not_restarted_for_its_timing() {
        let mut driver = driver_with_open_devices(&physical_devices_config());
        driver.capture_block_policy = CaptureBlockPolicy::MatchOutput;
        let start = Instant::now();
        assert!(driver.output_timing_changed_with(start, |_| true));
        let soon = start + Duration::from_millis(499);
        assert!(!driver.output_timing_changed_with(soon, |_| panic!("asked too often")));

        let IoDriverBackend::MacOsDirect { stream, .. } = &driver.backend else {
            panic!("no master stream");
        };
        stream.watch().lose();
        let later = start + Duration::from_secs(1);
        assert!(!driver.output_timing_changed_with(later, |_| panic!("asked a lost device")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0259_i11_lost_monitor_is_reported_by_its_saved_name() {
        let mut cfg = physical_devices_config();
        cfg.monitor_device = Some("dac".to_string());
        cfg.last_monitor_device = Some(crate::config::MonitorDeviceMemo {
            uid: "dac".to_string(),
            name: "FOSTEX HP-A4".to_string(),
        });
        let mut driver = driver_with_open_devices(&cfg);
        let IoDriverBackend::MacOsDirect { stream, .. } = &driver.backend else {
            panic!("no master stream");
        };
        stream.watch().lose();
        assert_eq!(driver.take_new_losses().len(), 1);
        assert_eq!(driver.faulted_devices()[0].display_name, "FOSTEX HP-A4");

        // The same card stays while the driver runs on the timer.
        driver.faulted_devices.clear();
        driver.record_master_output_missing(&cfg);
        let card = &driver.faulted_devices()[0];
        assert_eq!(card.device_id, "master-output");
        assert_eq!(card.display_name, "FOSTEX HP-A4");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0259_i4_lost_input_stops_counting_xruns_before_it_is_closed() {
        let mut driver = driver_with_open_devices(&physical_devices_config());
        let mic = driver.input_producers[0].clone().unwrap();
        for _ in 0..64 {
            mic.push_stereo_frames(&[[0.5, 0.5]; 128]);
            driver.run_master_callback();
        }
        // The device is gone and nothing fills the ring any more.
        let starve = |driver: &mut PlatformAudioIoDriver| {
            let before = driver.stats().capture_xruns;
            for _ in 0..256 {
                driver.run_master_callback();
            }
            driver.stats().capture_xruns - before
        };
        assert!(starve(&mut driver) > 0, "an empty ring counts xruns");

        driver.lose("mic");
        assert_eq!(driver.take_new_losses().len(), 1);
        assert!(driver.is_input_stream_open(0));
        assert_eq!(starve(&mut driver), 0);
        assert_eq!(mic.push_stereo_frames(&[[0.5, 0.5]; 128]), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0259_i7_system_default_is_opened_on_the_device_it_had() {
        use crate::engine::FaultedSourceKind;

        let mut cfg = physical_devices_config();
        cfg.inputs[0].driver_device = Some("System Default".to_string());
        cfg.monitor_device = Some("System Default".to_string());
        let mic = DeviceKey::new(FaultedSourceKind::Input, "mic");
        let master = DeviceKey::new(FaultedSourceKind::MasterOutput, "master-output");
        let remember = |driver: &mut PlatformAudioIoDriver| {
            driver.remember_device(mic.clone(), Some("System Default"), Some("opened-mic"));
            driver.remember_master_device(&cfg);
        };

        // Only the daemon opts in; elsewhere a restart follows the OS default as before.
        let mut driver = driver_with_open_devices(&cfg);
        remember(&mut driver);
        assert_eq!(driver.with_remembered_devices(&cfg), cfg);

        driver.remember_default_devices();
        remember(&mut driver);
        let opened = driver.with_remembered_devices(&cfg);
        assert_eq!(opened.monitor_device.as_deref(), Some("opened-master"));
        assert_eq!(
            opened.inputs[0].driver_device.as_deref(),
            Some("opened-mic")
        );
        assert_eq!(opened.inputs[1], cfg.inputs[1]);

        // An unrelated change keeps the devices, also for the missing list.
        let mut renamed = cfg.clone();
        renamed.inputs[1].name = "Guitar 2".to_string();
        driver.forget_changed_devices(&renamed);
        assert_eq!(driver.with_remembered_devices(&cfg), opened);
        driver.record_master_output_missing(&cfg);
        driver.lose("mic");
        let _ = driver.take_new_losses();
        let absent = driver.absent_devices();
        let waited = |key: &DeviceKey| {
            let device = absent.iter().find(|a| a.key == *key).unwrap();
            device.uid.clone()
        };
        assert_eq!(waited(&master).as_deref(), Some("opened-master"));
        assert_eq!(waited(&mic).as_deref(), Some("opened-mic"));

        // Changing the setting of a device asks the OS again for that device only.
        let mut muted = cfg.clone();
        muted.inputs[0].enabled = false;
        driver.forget_changed_devices(&muted);
        let opened = driver.with_remembered_devices(&cfg);
        assert_eq!(opened.inputs[0], cfg.inputs[0]);
        assert_eq!(opened.monitor_device.as_deref(), Some("opened-master"));
        let mut other_monitor = cfg.clone();
        other_monitor.monitor_device = Some("uid-other".to_string());
        driver.forget_changed_devices(&other_monitor);
        assert_eq!(driver.with_remembered_devices(&cfg), cfg);
    }

    #[test]
    fn adr0160_duplicate_master_output_skips_extra_output_ring() {
        let mut cfg = VoxidConfig {
            monitor_device: Some("System Default".to_string()),
            ..Default::default()
        };

        let mut fostex = OutputDevice::new("out-2", "FOSTEX");
        fostex.target_kind = OutputTargetKind::PhysicalDevice;
        fostex.driver_device = Some("FOSTEX-UID".to_string());
        cfg.outputs.push(fostex);

        let mut airpods = OutputDevice::new("out-5", "AirPods");
        airpods.target_kind = OutputTargetKind::PhysicalDevice;
        airpods.driver_device = Some("AIRPODS-UID".to_string());
        cfg.outputs.push(airpods);

        let plan = select_clock_plan_with_resolver(&cfg, |is_input| {
            if is_input {
                None
            } else {
                Some("FOSTEX-UID".to_string())
            }
        });
        assert!(plan.duplicate_master_outputs[0]);
        assert!(!plan.duplicate_master_outputs[1]);

        let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
            .expect("runtime")
            .take_graph()
            .expect("graph");
        let proc = DirectCallbackProcessor::from_plan_with_fade(
            graph,
            &cfg,
            128,
            plan.mode,
            &plan,
            Arc::new(AtomicU64::new(0)),
            Arc::new(crate::diagnostics::CaptureDiagnosticCounters::default()),
            false,
        );
        assert!(
            proc.extra_output_ring(0).is_none(),
            "master-matching physical output must not allocate duplicate extra_output_ring"
        );
        assert!(
            proc.extra_output_ring(1).is_some(),
            "distinct physical output must still allocate extra_output_ring"
        );
    }

    #[test]
    fn adr0180_i3_zero_processed_and_zero_chunk_limit_zero_fills_without_loop() {
        let mut cfg = VoxidConfig {
            monitor_device: Some("System Default".to_string()),
            ..Default::default()
        };
        cfg.audio.buffer_frames = 64;
        cfg.outputs.push(OutputDevice::new("out-1", "Main"));

        let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
            .expect("runtime")
            .take_graph()
            .expect("graph");
        let mut proc = DirectCallbackProcessor::from_config(
            graph,
            &cfg,
            64,
            IoClockMode::OutputCallbackDirect,
        );

        // Keep the virtual output away from the default shared memory.
        let path =
            std::env::temp_dir().join(format!("voxid-adr0180-i3-{}.shm", std::process::id()));
        let backend = MacOsShmAudioBackend::open_file(&path).expect("open_file");
        let _ = std::fs::remove_file(&path);
        proc.set_virtual_shm_arena(
            backend.shared_arena(),
            &crate::engine::VirtualSlotTable::default().assign(&cfg),
            &cfg,
        );

        // Simulate `processed == 0` in `process_single_chunk`.
        proc.pool.set_max_block_frames_for_test(0);
        proc.out_bufs[0].fill([0.75, -0.75]);
        proc.monitor_buf.fill([0.75, -0.75]);
        let processed = proc.process_single_chunk(None, 64);
        assert_eq!(processed, 0);
        assert!(
            proc.out_bufs[0].iter().all(|&f| f == [0.0, 0.0]),
            "out_bufs must be zero-filled when processed == 0"
        );
        assert!(
            proc.monitor_buf.iter().all(|&f| f == [0.0, 0.0]),
            "monitor_buf must be zero-filled when processed == 0"
        );

        // Simulate `chunk_limit == 0` in both `process_callback` and `process_callback_interleaved`.
        proc.max_block_frames = 0;
        let mut master_out = vec![[0.5_f32, -0.5_f32]; 64];
        assert_eq!(proc.process_callback(None, &mut master_out), 0);
        assert!(
            master_out.iter().all(|&f| f == [0.0, 0.0]),
            "process_callback must zero-fill without looping when chunk_limit == 0"
        );

        let mut interleaved = vec![0.5_f32; 64 * 2];
        assert_eq!(proc.process_callback_interleaved(None, &mut interleaved), 0);
        assert!(
            interleaved.iter().all(|&s| s == 0.0),
            "process_callback_interleaved must zero-fill without looping when chunk_limit == 0"
        );
    }

    #[test]
    fn adr0187_i1_a1_virtual_shm_records_truncation_warnings() {
        let dir = std::env::temp_dir().join(format!("voxid-t187-i1-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("voxid-shm-trunc");
        let _ = std::fs::remove_file(&path);
        let backend = MacOsShmAudioBackend::open_file(&path).expect("open_file");
        let arena = backend.shared_arena();

        let mut cfg = VoxidConfig::default();
        for i in 0..(crate::backend::SHM_ARENA_INPUT_SLOTS + 2) {
            let mut inp = InputDevice::new(format!("in-{i:02}"), format!("In {i}"));
            inp.source_kind = InputSourceKind::Virtual;
            cfg.inputs.push(inp);
        }
        for i in 0..(crate::backend::SHM_ARENA_OUTPUT_SLOTS + 1) {
            let mut out = OutputDevice::new(format!("out-{i:02}"), format!("Out {i}"));
            out.target_kind = OutputTargetKind::Virtual;
            cfg.outputs.push(out);
        }

        let pool = CaptureBridgePool::new(&build_asrc_slot_configs(&cfg, 128, false), 128);
        let flags = build_virtual_input_enabled_flags(&cfg);
        let (vshm, truncated) = VirtualShmIo::new(
            crate::backend::SharedShmArena::Unix(Arc::clone(&arena)),
            &crate::engine::VirtualSlotTable::default().assign(&cfg),
            &cfg,
            128,
            &pool,
            &flags,
            false,
        );
        assert_eq!(truncated, 3);
        assert_eq!(vshm.inputs.len(), crate::backend::SHM_ARENA_INPUT_SLOTS);
        assert_eq!(vshm.outputs.len(), crate::backend::SHM_ARENA_OUTPUT_SLOTS);

        let mut warnings = Vec::new();
        record_virtual_shm_truncation(&mut warnings, truncated);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("3"));

        drop(vshm);
        drop(arena);
        drop(backend);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn adr0187_i3_a3_virtual_shm_skips_disabled_input_and_resolves_producer_at_init() {
        let dir = std::env::temp_dir().join(format!("voxid-t187-i3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("voxid-shm-disable");
        let _ = std::fs::remove_file(&path);
        let mut backend = MacOsShmAudioBackend::open_file(&path).expect("open_file");
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(0),
                name: "Virtual Out".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .expect("add virtual out");
        let arena = backend.shared_arena();

        let mut cfg = VoxidConfig::default();
        let mut inp = InputDevice::new("in-virt", "Virtual In");
        inp.source_kind = InputSourceKind::Virtual;
        inp.enabled = false;
        cfg.inputs.push(inp);
        let mut out = OutputDevice::new("out-virt", "Virtual Out");
        out.target_kind = OutputTargetKind::Virtual;
        cfg.outputs.push(out);
        cfg.sends.push(MixerSend {
            input_id: "in-virt".to_string(),
            output_id: "out-virt".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });

        let (mut cmd_tx, cmd_rx) =
            crate::engine::EngineCommandQueue::new(crate::engine::DEFAULT_COMMAND_QUEUE_CAPACITY);
        let (wf_tx, _wf_rx) = crate::telemetry::WaveformRing::new(64);
        let graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("graph");
        let mut proc = DirectCallbackProcessor::from_plan_with_fade(
            graph,
            &cfg,
            128,
            IoClockMode::OutputCallbackDirect,
            &select_clock_plan_with_resolver(&cfg, |_| None),
            Arc::new(AtomicU64::new(0)),
            Arc::new(crate::diagnostics::CaptureDiagnosticCounters::default()),
            false,
        );
        proc.set_virtual_shm_arena(
            Arc::clone(&arena),
            &crate::engine::VirtualSlotTable::default().assign(&cfg),
            &cfg,
        );

        // Producer must already be resolved during initialization (not lazily in pump_inputs).
        {
            let vshm = proc.virtual_shm.as_ref().expect("virtual_shm initialized");
            assert!(vshm.inputs[0].producer.is_some());
            assert!(!vshm.inputs[0].switch.enabled.load(Ordering::Acquire));
        }

        let in_slot = arena.slot(0).expect("input slot 0");
        let out_slot = arena.slot(SHM_ARENA_INPUT_SLOTS).expect("output slot 0");
        let stale_samples = vec![0.9_f32; 128 * 2];
        assert_eq!(in_slot.write_frames(&stale_samples), 128);

        // While disabled, pump_inputs must not read SHM or advance the capture ring.
        let mut master_out = vec![[0.0_f32, 0.0_f32]; 128];
        let _ = proc.process_callback(None, &mut master_out);
        assert_eq!(proc.pool.slot_available_frames(0), Some(0));
        let mut out_samples = vec![0.0_f32; 128 * 2];
        let _ = out_slot.read_frames_or_silence(&mut out_samples);
        assert!(out_samples.iter().all(|&s| s == 0.0));

        // Simulate stale frames inside the capture ring and a faulted producer before re-enabling.
        if let Some(p) = proc.input_producer(0) {
            let _ = p.push_interleaved_frames(&stale_samples, 2);
            p.mark_faulted();
        }
        // Drain the old SHM chunk from the producer test side before writing fresh waveform.
        let mut drain = vec![0.0_f32; 128 * 2];
        let _ = in_slot.read_frames_or_silence(&mut drain);

        // Re-enable via reset_generation + shared enabled flag + graph input enable.
        cmd_tx
            .push(crate::engine::EngineCommand::SetInputEnabled {
                id: crate::mixer::InputId(0),
                enabled: true,
            })
            .expect("push SetInputEnabled");
        let reset_handle = proc.pool.slot_reset_handle(0).expect("reset handle");
        reset_handle.fetch_add(1, Ordering::Release);
        proc.virtual_input_enabled[0]
            .as_ref()
            .expect("enabled flag")
            .store(true, Ordering::Release);

        let fresh_samples = vec![0.25_f32; 128 * 2];
        let mut saw_fresh = false;
        let mut saw_stale = false;
        for _ in 0..16 {
            assert_eq!(in_slot.write_frames(&fresh_samples), 128);
            let _ = proc.process_callback(None, &mut master_out);
            let _ = out_slot.read_frames_or_silence(&mut out_samples);
            if out_samples.iter().any(|&s| (s - 0.25).abs() < 1e-2) {
                saw_fresh = true;
            }
            if out_samples.iter().any(|&s| s.abs() > 0.5) {
                saw_stale = true;
            }
        }
        assert!(saw_fresh, "fresh waveform must pass after re-enable");
        assert!(
            !saw_stale,
            "stale capture ring frames must be discarded on re-enable"
        );

        drop(proc);
        drop(arena);
        drop(backend);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn adr0187_i4_a4_output_enabled_gates_ring_writes_resets_ring_and_reports_errors() {
        let mut cfg = VoxidConfig {
            monitor_device: Some("MASTER-UID".to_string()),
            ..Default::default()
        };
        let mut extra = OutputDevice::new("out-extra", "Extra Out");
        extra.target_kind = OutputTargetKind::PhysicalDevice;
        extra.driver_device = Some("NONEXISTENT-V0X1D-UID-ADR0187".to_string());
        extra.enabled = false;
        cfg.outputs.push(extra);

        let plan = select_clock_plan_with_resolver(&cfg, |_| None);
        let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
            .expect("runtime")
            .take_graph()
            .expect("graph");
        let mut proc = DirectCallbackProcessor::from_plan_with_fade(
            graph,
            &cfg,
            128,
            plan.mode,
            &plan,
            Arc::new(AtomicU64::new(0)),
            Arc::new(crate::diagnostics::CaptureDiagnosticCounters::default()),
            false,
        );
        let ring = proc.extra_output_ring(0).expect("extra ring allocated");
        let flag = proc
            .extra_output_enabled_flag(0)
            .expect("extra enabled flag allocated");
        assert!(!flag.load(Ordering::Acquire));

        // While disabled, repeated chunks must not write to the ring or bump xrun_count.
        for _ in 0..64 {
            let _ = proc.process_single_chunk(None, 128);
        }
        assert_eq!(ring.as_view().header().write_pos.load(Ordering::Acquire), 0);
        assert_eq!(
            ring.as_view().header().xrun_count.load(Ordering::Acquire),
            0
        );

        // Simulate stale ring state and verify ring.reset(true) clears it cleanly.
        flag.store(true, Ordering::Release);
        let _ = proc.process_single_chunk(None, 128);
        assert!(ring.as_view().header().write_pos.load(Ordering::Acquire) > 0);
        flag.store(false, Ordering::Release);
        ring.reset(true);
        assert_eq!(ring.as_view().header().write_pos.load(Ordering::Acquire), 0);
        assert_eq!(ring.as_view().header().read_pos.load(Ordering::Acquire), 0);
        assert_eq!(
            ring.as_view().header().xrun_count.load(Ordering::Acquire),
            0
        );

        #[cfg(target_os = "macos")]
        {
            let mut open_cfg = VoxidConfig {
                monitor_device: Some("System Default".to_string()),
                ..Default::default()
            };
            let mut bad_extra = OutputDevice::new("out-bad", "Bad Extra");
            bad_extra.target_kind = OutputTargetKind::PhysicalDevice;
            bad_extra.driver_device = Some("NONEXISTENT-V0X1D-UID-ADR0187".to_string());
            bad_extra.enabled = true;
            open_cfg.outputs.push(bad_extra);

            let graph2 =
                AudioEngineRuntime::new_in_process(open_cfg.clone(), RuntimeMode::HeadlessDaemon)
                    .expect("runtime2")
                    .take_graph()
                    .expect("graph2");
            let mut driver = PlatformAudioIoDriver::new(128);
            let started = driver.start_with_config_recoverable(graph2, &open_cfg);
            let init_warnings = driver.take_warnings();
            assert!(
                init_warnings
                    .iter()
                    .any(|w| w.contains("out-bad") && w.contains("extra output stream open failed")),
                "start_with_config_recoverable must record extra output open failure warning: {init_warnings:?}"
            );
            assert!(
                !driver.extra_output_enabled[0].load(Ordering::Acquire),
                "extra_output_enabled must be false after startup open failure"
            );

            if started.is_ok() {
                let err = driver
                    .set_output_enabled(0, true)
                    .expect_err("re-enabling nonexistent UID must return Err");
                assert!(!err.to_string().is_empty());
                assert!(!driver.extra_output_enabled[0].load(Ordering::Acquire));
                assert!(!driver.output_configs[0].enabled);
                let retry_warnings = driver.take_warnings();
                assert!(
                    retry_warnings
                        .iter()
                        .any(|w| w.contains("out-bad")
                            && w.contains("extra output stream open failed")),
                    "set_output_enabled failure must record warning: {retry_warnings:?}"
                );
                let _ = driver.stop();
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn adr0190_i2_a2_slot_mapping_survives_deletion_and_config_re_sorting() {
        use crate::backend::{DeviceDirection, DeviceId, VirtualRingArena};
        use crate::config::{InputDevice, OutputDevice, OutputTargetKind};
        use std::collections::BTreeMap;

        let arena = Arc::new(VirtualRingArena::new());
        let dev_b_in = DeviceId(10);
        let dev_a_in = DeviceId(11);
        let dev_b_out = DeviceId(20);
        let slot_b_in = arena
            .allocate_slot(DeviceDirection::Input, dev_b_in, true)
            .expect("alloc b in");
        let slot_a_in = arena
            .allocate_slot(DeviceDirection::Input, dev_a_in, true)
            .expect("alloc a in");
        let slot_b_out = arena
            .allocate_slot(DeviceDirection::Output, dev_b_out, true)
            .expect("alloc b out");

        let mut device_ids = BTreeMap::new();
        device_ids.insert((DeviceDirection::Input, "in-b".to_string()), dev_b_in);
        device_ids.insert((DeviceDirection::Input, "in-a".to_string()), dev_a_in);
        device_ids.insert((DeviceDirection::Output, "out-b".to_string()), dev_b_out);

        let mut cfg = VoxidConfig::default();
        let mut in_b = InputDevice::new("in-b", "B");
        in_b.source_kind = InputSourceKind::Virtual;
        in_b.enabled = true;
        let mut in_a = InputDevice::new("in-a", "A");
        in_a.source_kind = InputSourceKind::Virtual;
        in_a.enabled = true;
        let mut out_b = OutputDevice::new("out-b", "Out B");
        out_b.target_kind = OutputTargetKind::Virtual;
        out_b.enabled = true;
        cfg.inputs.push(in_b);
        cfg.inputs.push(in_a);
        cfg.outputs.push(out_b);
        let cfg = cfg.normalized();

        let pool = CaptureBridgePool::new(&build_asrc_slot_configs(&cfg, 64, false), 64);
        let flags = build_virtual_input_enabled_flags(&cfg);
        let (vring, truncated) = VirtualRingIo::new(
            Arc::clone(&arena),
            &cfg,
            64,
            &pool,
            &device_ids,
            &flags,
            false,
        );
        assert_eq!(truncated, 0);
        let route_b_in = vring
            .inputs
            .get(cfg.inputs.iter().position(|i| i.id == "in-b").unwrap())
            .expect("route b in");
        assert_eq!(route_b_in.slot_idx, slot_b_in);
        assert_ne!(route_b_in.slot_idx, slot_a_in);
        assert_eq!(vring.outputs[0].slot_idx, slot_b_out);

        // Delete `in-a` and re-normalize; `in-b` must remain bound to `slot_b_in`.
        let _ = arena.release_slot(DeviceDirection::Input, dev_a_in);
        device_ids.remove(&(DeviceDirection::Input, "in-a".to_string()));
        let mut cfg_after = cfg.clone();
        cfg_after.inputs.retain(|i| i.id != "in-a");
        let cfg_after = cfg_after.normalized();
        let pool_after =
            CaptureBridgePool::new(&build_asrc_slot_configs(&cfg_after, 64, false), 64);
        let flags_after = build_virtual_input_enabled_flags(&cfg_after);
        let (vring_after, _) = VirtualRingIo::new(
            Arc::clone(&arena),
            &cfg_after,
            64,
            &pool_after,
            &device_ids,
            &flags_after,
            false,
        );
        assert_eq!(vring_after.inputs.len(), 1);
        assert_eq!(vring_after.inputs[0].slot_idx, slot_b_in);
        assert_eq!(
            arena.slot_index_for(DeviceDirection::Input, dev_b_in),
            Some(slot_b_in)
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[global_allocator]
    static TEST_ALLOC: crate::profiler::alloc::CountingAllocator =
        crate::profiler::alloc::CountingAllocator;

    #[cfg(target_os = "linux")]
    #[test]
    fn adr0190_i3_a2_virtual_ring_bridge_roundtrip_and_zero_alloc() {
        use crate::backend::{DeviceDirection, DeviceId, DeviceLifecycleState, VirtualRingArena};
        use crate::config::{InputDevice, OutputDevice, OutputTargetKind};
        use crate::profiler::alloc::{
            reset_thread_counters, set_thread_counting, thread_alloc_count, thread_dealloc_count,
        };
        use std::collections::BTreeMap;

        let arena = Arc::new(VirtualRingArena::new());
        let dev_in = DeviceId(1);
        let dev_out = DeviceId(2);
        let in_slot_idx = arena
            .allocate_slot(DeviceDirection::Input, dev_in, true)
            .expect("alloc in");
        let out_slot_idx = arena
            .allocate_slot(DeviceDirection::Output, dev_out, true)
            .expect("alloc out");

        let mut device_ids = BTreeMap::new();
        device_ids.insert((DeviceDirection::Input, "vin".to_string()), dev_in);
        device_ids.insert((DeviceDirection::Output, "vout".to_string()), dev_out);

        let mut cfg = VoxidConfig::default();
        let mut vin = InputDevice::new("vin", "Virtual In");
        vin.source_kind = InputSourceKind::Virtual;
        vin.enabled = true;
        let mut vout = OutputDevice::new("vout", "Virtual Out");
        vout.target_kind = OutputTargetKind::Virtual;
        vout.enabled = true;
        cfg.inputs.push(vin);
        cfg.outputs.push(vout);

        let pool = CaptureBridgePool::new(&build_asrc_slot_configs(&cfg, 64, false), 64);
        let flags = build_virtual_input_enabled_flags(&cfg);
        let (mut vring, _) = VirtualRingIo::new(
            Arc::clone(&arena),
            &cfg,
            64,
            &pool,
            &device_ids,
            &flags,
            false,
        );

        // Input roundtrip through VirtualRingIo::pump_inputs (zero-alloc).
        let in_slot = arena.slot(DeviceDirection::Input, in_slot_idx).unwrap();
        let samples = vec![0.25_f32; 64 * 2];
        assert_eq!(in_slot.ring.as_view().write_frames(&samples), 64);
        reset_thread_counters();
        set_thread_counting(true);
        vring.pump_inputs(64);
        let in_allocs = thread_alloc_count();
        let in_deallocs = thread_dealloc_count();
        set_thread_counting(false);
        assert_eq!((in_allocs, in_deallocs), (0, 0));

        // Disabled input must skip ring reads and leave xrun_count unchanged.
        flags[0].as_ref().unwrap().store(false, Ordering::Release);
        let xruns_before = in_slot
            .ring
            .as_view()
            .header()
            .xrun_count
            .load(Ordering::Acquire);
        vring.pump_inputs(64);
        assert_eq!(
            in_slot
                .ring
                .as_view()
                .header()
                .xrun_count
                .load(Ordering::Acquire),
            xruns_before
        );

        // Re-enable and bump reset_generation -> reconnect reset path executes cleanly.
        flags[0].as_ref().unwrap().store(true, Ordering::Release);
        pool.slot_reset_handle(0)
            .unwrap()
            .fetch_add(1, Ordering::Release);
        reset_thread_counters();
        set_thread_counting(true);
        vring.pump_inputs(64);
        let reset_allocs = thread_alloc_count();
        let reset_deallocs = thread_dealloc_count();
        set_thread_counting(false);
        assert_eq!((reset_allocs, reset_deallocs), (0, 0));

        // Output roundtrip + NaN sanitization + disabled/faulted skip (zero-alloc).
        let mut out_bufs = vec![vec![[0.5_f32, -0.5_f32]; 64]];
        out_bufs[0][0] = [f32::NAN, f32::INFINITY];
        reset_thread_counters();
        set_thread_counting(true);
        vring.write_outputs_from_slices(&out_bufs, 64);
        let out_allocs = thread_alloc_count();
        let out_deallocs = thread_dealloc_count();
        set_thread_counting(false);
        assert_eq!((out_allocs, out_deallocs), (0, 0));
        let out_slot = arena.slot(DeviceDirection::Output, out_slot_idx).unwrap();
        let mut read_back = vec![0.0_f32; 64 * 2];
        assert_eq!(out_slot.ring.as_view().read_frames(&mut read_back), 64);
        assert_eq!(read_back[0], 0.0);
        assert_eq!(read_back[1], 0.0);
        assert_eq!(read_back[2], 0.5);
        assert_eq!(read_back[3], -0.5);

        out_slot.store_state(DeviceLifecycleState::Disabled);
        out_slot.set_active(false);
        let out_xruns = out_slot
            .ring
            .as_view()
            .header()
            .xrun_count
            .load(Ordering::Acquire);
        vring.write_outputs_from_slices(&out_bufs, 64);
        assert_eq!(
            out_slot
                .ring
                .as_view()
                .header()
                .xrun_count
                .load(Ordering::Acquire),
            out_xruns
        );
        assert_eq!(out_slot.ring.as_view().available_frames(), 0);

        out_slot.store_state(DeviceLifecycleState::Faulted);
        out_slot.set_peer_alive(false);
        vring.write_outputs_from_slices(&out_bufs, 64);
        assert_eq!(out_slot.ring.as_view().available_frames(), 0);
    }
    #[test]
    fn adr0197_i6_faulted_slots_follow_the_faulted_inputs() {
        use crate::engine::{FaultReasonKind, FaultedDeviceEntry, FaultedSourceKind};

        let fault = |id: &str, source_kind| FaultedDeviceEntry {
            device_id: id.to_string(),
            display_name: id.to_string(),
            source_kind,
            direction: None,
            driver_device: None,
            reason_kind: FaultReasonKind::StreamOpenFailed,
            raw_error: String::new(),
        };
        let mut driver = PlatformAudioIoDriver::new(64);
        driver.record_faulted_device(fault("in-1", FaultedSourceKind::Input));
        driver.record_faulted_device(fault("in-1", FaultedSourceKind::Input));
        driver.record_faulted_device(fault("in-2", FaultedSourceKind::Input));
        driver.record_faulted_device(fault("out-1", FaultedSourceKind::OutputBus));
        assert_eq!(driver.stats().faulted_slots, 2);

        driver.clear_faulted_device("in-1", FaultedSourceKind::Input);
        driver.clear_faulted_device("in-2", FaultedSourceKind::Input);
        assert_eq!(driver.stats().faulted_slots, 0);
    }

    #[test]
    fn adr0254_master_output_is_reported_by_its_saved_name() {
        let named = |config: &VoxidConfig| {
            let plan = select_clock_plan_with_resolver(config, |_| None);
            master_output_identity(config, &plan)
        };
        let master = |name: &str| ("master-output".to_string(), name.to_string());
        let mut config = VoxidConfig {
            monitor_device: Some("dac".to_string()),
            ..Default::default()
        };
        assert_eq!(named(&config), master("dac"));

        let memo = |uid: &str| {
            Some(crate::config::MonitorDeviceMemo {
                uid: uid.to_string(),
                name: "FOSTEX HP-A4".to_string(),
            })
        };
        config.last_monitor_device = memo("dac");
        assert_eq!(named(&config), master("FOSTEX HP-A4"));
        config.last_monitor_device = memo("other");
        assert_eq!(named(&config), master("dac"));

        config.monitor_device = None;
        assert_eq!(named(&config), master("Master Output"));
        let mut out = OutputDevice::new("out-1", "Speakers");
        out.target_kind = OutputTargetKind::PhysicalDevice;
        out.driver_device = Some("other".to_string());
        config.outputs.push(out);
        assert_eq!(
            named(&config),
            ("out-1".to_string(), "Speakers".to_string())
        );
    }
}

#[cfg(test)]
mod match_output_period_tests {
    use super::*;

    #[test]
    fn match_output_uses_negotiated_period_without_expanding_the_configured_block() {
        assert_eq!(matched_output_period_frames(512, Some((512, 192_000))), 128);
        assert_eq!(matched_output_period_frames(512, Some((512, 96_000))), 256);
        assert_eq!(matched_output_period_frames(512, Some((257, 96_000))), 129);
        assert_eq!(matched_output_period_frames(512, Some((256, 48_000))), 512);
        assert_eq!(matched_output_period_frames(512, Some((512, 48_000))), 512);
        assert_eq!(matched_output_period_frames(512, Some((2048, 96_000))), 512);
        assert_eq!(matched_output_period_frames(512, Some((512, 44_100))), 512);
        assert_eq!(matched_output_period_frames(512, Some((512, 0))), 512);
        assert_eq!(matched_output_period_frames(512, None), 512);
    }

    #[test]
    fn matched_period_configures_asrc_without_shrinking_the_ring() {
        let config = crate::config::VoxidConfig {
            inputs: vec![crate::config::InputDevice::new("source", "Source")],
            ..Default::default()
        };
        let period = matched_output_period_frames(512, Some((512, 192_000)));
        let slots = build_asrc_slot_configs_with_period(
            &config,
            512,
            period,
            true,
            CaptureBlockPolicy::MatchOutput,
            MacOsCaptureProfile::Legacy,
        );
        assert_eq!(
            capture_block_frames_for_policy(period, CaptureBlockPolicy::MatchOutput),
            128
        );
        assert_eq!(slots[0].asrc.target_fill_frames, 128);
        assert_eq!(slots[0].asrc.sawtooth_offset_frames, 0);
        assert!(slots[0].ring_capacity_frames >= 512 * 16);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod validated_system_tap_tests {
    use super::*;

    #[test]
    fn validated_system_tap_uses_only_one_enabled_system_input() {
        let mut config = VoxidConfig::default();
        config.audio.buffer_frames = 512;
        config.audio.capture_block_policy = CaptureBlockPolicy::MatchOutput;
        let mut system = crate::config::InputDevice::new("system", "System Audio");
        system.source_kind = InputSourceKind::SystemAudio;
        system.enabled = true;
        config.inputs.push(system);
        let select = |cfg: &VoxidConfig, mode, supported, timing| {
            MacOsCaptureProfile::select(cfg, mode, 512, true, supported, timing)
        };
        let direct = IoClockMode::OutputCallbackDirect;
        assert_eq!(
            select(&config, direct, true, Some((512, 44_100))).slot(),
            Some(0)
        );
        for (mode, supported, timing) in [
            (direct, false, Some((512, 44_100))),
            (direct, true, None),
            (direct, true, Some((512, 48_000))),
            (direct, true, Some((512, 192_000))),
            (direct, true, Some((256, 44_100))),
            (IoClockMode::FullDuplexCallback, true, Some((512, 44_100))),
            (IoClockMode::TimerFallback, true, Some((512, 44_100))),
        ] {
            assert_eq!(
                select(&config, mode, supported, timing),
                MacOsCaptureProfile::Legacy
            );
        }
        assert_eq!(
            MacOsCaptureProfile::select(&config, direct, 512, false, true, Some((512, 44_100))),
            MacOsCaptureProfile::Legacy
        );
        assert_eq!(
            MacOsCaptureProfile::select(&config, direct, 256, true, true, Some((512, 44_100))),
            MacOsCaptureProfile::Legacy
        );
        config.audio.capture_block_policy = CaptureBlockPolicy::Decoupled128;
        assert_eq!(
            select(&config, direct, true, Some((512, 44_100))),
            MacOsCaptureProfile::Legacy
        );
        config.audio.capture_block_policy = CaptureBlockPolicy::MatchOutput;
        config.inputs[0].enabled = false;
        assert_eq!(
            select(&config, direct, true, Some((512, 44_100))),
            MacOsCaptureProfile::Legacy
        );
        config.inputs[0].enabled = true;
        let mut second = config.inputs[0].clone();
        second.id = "second-system-tap".into();
        config.inputs.push(second);
        assert_eq!(
            select(&config, direct, true, Some((512, 44_100))),
            MacOsCaptureProfile::Legacy
        );
    }

    #[test]
    fn validated_transaction_restores_before_one_legacy_attempt() {
        use std::cell::RefCell;
        let events = RefCell::new(Vec::new());
        let result = start_macos_transaction(
            42,
            MacOsCaptureProfile::validated(0),
            || {
                events.borrow_mut().push("prepare");
                Ok(())
            },
            |_| {
                events.borrow_mut().push("activate");
                Ok(())
            },
            |graph, profile, _| {
                events.borrow_mut().push(if profile.slot().is_some() {
                    "candidate"
                } else {
                    "legacy"
                });
                Err::<(), _>((graph, EngineError::Ipc("open failed".into())))
            },
            |_| {
                events.borrow_mut().push("restore");
                Ok(())
            },
            |_| {
                events.borrow_mut().push("diagnostic");
            },
        );
        assert!(matches!(result, Err((42, _))));
        assert_eq!(
            *events.borrow(),
            [
                "prepare",
                "activate",
                "candidate",
                "restore",
                "diagnostic",
                "legacy"
            ]
        );
    }

    #[test]
    fn validated_transaction_blocks_legacy_on_failed_restore() {
        let result = start_macos_transaction(
            42,
            MacOsCaptureProfile::validated(0),
            || Ok(()),
            |_| Ok(()),
            |graph, profile, _| {
                assert!(profile.slot().is_some());
                Err::<(), _>((graph, EngineError::Ipc("tap failed".into())))
            },
            |_| Err(EngineError::Ipc("restore failed".into())),
            |_| panic!("must not announce fallback"),
        );
        assert!(
            matches!(result, Err((42, EngineError::Ipc(error))) if error.contains("restore failed"))
        );
    }

    #[test]
    #[allow(clippy::result_large_err)]
    fn validated_profile_builds_and_stops_through_macos_attempt_with_mock_devices() {
        for failed_stage in [None, Some("tap"), Some("output")] {
            let mut config = VoxidConfig::default();
            config.audio.buffer_frames = 512;
            config.audio.capture_block_policy = CaptureBlockPolicy::MatchOutput;
            let mut system = crate::config::InputDevice::new("system", "System Audio");
            system.source_kind = InputSourceKind::SystemAudio;
            system.enabled = true;
            config.inputs.push(system);
            let mut microphone = crate::config::InputDevice::new("mic", "Microphone");
            microphone.source_kind = InputSourceKind::PhysicalDevice;
            microphone.driver_device = Some("mock-mic".into());
            microphone.enabled = true;
            config.inputs.push(microphone);
            let mut output = crate::config::OutputDevice::new("out", "Output");
            output.target_kind = OutputTargetKind::PhysicalDevice;
            output.driver_device = Some("mock-output".into());
            config.outputs.push(output);
            let plan = compute_updated_clock_plan(&config, |_| None, |_| false);
            let profile = MacOsCaptureProfile::select(
                &config,
                plan.mode,
                512,
                true,
                true,
                Some((512, 44_100)),
            );
            assert!(profile.slot().is_some());
            let legacy = build_asrc_slot_configs_with_period(
                &config,
                512,
                512,
                true,
                CaptureBlockPolicy::MatchOutput,
                MacOsCaptureProfile::Legacy,
            );
            let validated = build_asrc_slot_configs_with_period(
                &config,
                512,
                512,
                true,
                CaptureBlockPolicy::MatchOutput,
                profile,
            );
            assert_eq!(validated[1], legacy[1]);
            assert_eq!(validated[0].ring_capacity_frames, 8192);
            assert_eq!(
                validated[0].asrc,
                crate::capture::AsrcConfig {
                    target_fill_frames: 64,
                    high_watermark_frames: 2048,
                    sawtooth_offset_frames: 263,
                    ..legacy[0].asrc
                }
            );
            let graph = crate::engine::AudioEngineRuntime::new_in_process(
                config.clone(),
                crate::engine::RuntimeMode::HeadlessDaemon,
            )
            .unwrap()
            .into_graph();
            let mut driver = PlatformAudioIoDriver::new(512);
            driver.capture_block_policy = CaptureBlockPolicy::MatchOutput;
            let events = std::cell::RefCell::new(Vec::new());
            let result = start_macos_transaction(
                graph,
                profile,
                || Ok(0.125_f32),
                |usage| {
                    assert_eq!(*usage, 0.125);
                    events.borrow_mut().push("activate");
                    Ok(())
                },
                |graph, choice, _| {
                    let candidate = choice.slot().is_some();
                    events
                        .borrow_mut()
                        .push(if candidate { "candidate" } else { "legacy" });
                    driver.start_macos_attempt_with(
                        graph,
                        &config,
                        &plan,
                        Some(Err(EngineError::Ipc("mock output".into()))),
                        choice,
                        None,
                        |input, producer, frames, strict, _| {
                            if input.source_kind == InputSourceKind::SystemAudio {
                                assert_eq!(strict, candidate);
                                assert_eq!(frames, if candidate { 32 } else { 512 });
                                if candidate && failed_stage == Some("tap") {
                                    return Err(EngineError::Ipc(
                                        "mock tap readback failure".into(),
                                    ));
                                }
                            } else {
                                assert!(!strict);
                                assert_eq!(frames, 512);
                            }
                            Ok(Some(crate::io_macos::simulated_process_tap(
                                producer,
                                DeviceLatencyMetrics {
                                    actual_buffer_frames: frames,
                                    ..Default::default()
                                },
                                Some(frames),
                            )))
                        },
                        |_, processor, _, tap| {
                            if let Some((tap, request)) = tap {
                                assert_eq!(request, 32);
                                assert_eq!(tap.unwrap().actual_buffer_frames(), 32);
                            }
                            assert_eq!(processor.asrc_buffer_frames(), 512);
                            processor
                                .slot_enabled_handle(1)
                                .unwrap()
                                .store(false, Ordering::Release);
                            assert_eq!(
                                processor.asrc_buffer_frames(),
                                if candidate { 64 } else { 512 }
                            );
                            processor
                                .slot_enabled_handle(1)
                                .unwrap()
                                .store(true, Ordering::Release);
                            if candidate && failed_stage == Some("output") {
                                return Err((
                                    processor,
                                    EngineError::Ipc("mock output start failure".into()),
                                ));
                            }
                            Ok(crate::io_macos::MacOsDirectOutputDriver::without_unit(
                                "mock-output",
                                processor,
                            ))
                        },
                    )
                },
                |_| {
                    events.borrow_mut().push("restore");
                    Ok(())
                },
                |_| {},
            );
            let (_, guard) = result.map_err(|(_, err)| err).unwrap();
            assert_eq!(driver.stats().latency_metrics.asrc_buffer_frames, 512);
            assert_eq!(
                driver.capture_stream_metrics()[0].requested_buffer_frames,
                if failed_stage.is_none() { 32 } else { 512 }
            );
            assert_eq!(
                driver.capture_stream_metrics()[1].requested_buffer_frames,
                512
            );
            let probe = |_: &crate::io_macos::MacOsDirectOutputDriver| (true, Some((512, 44_100)));
            if failed_stage.is_none() {
                assert!(!driver.capture_profile_changed_with(
                    driver.capture_profile,
                    &config,
                    &plan,
                    probe
                ));
                let mut without_tap = config.clone();
                without_tap.inputs[0].enabled = false;
                assert!(driver.capture_profile_changed_with(
                    driver.capture_profile,
                    &without_tap,
                    &plan,
                    probe
                ));
                let mut second_tap = config.clone();
                let mut another = second_tap.inputs[0].clone();
                another.id = "second-tap".into();
                second_tap.inputs.push(another);
                assert!(driver.capture_profile_changed_with(
                    driver.capture_profile,
                    &second_tap,
                    &plan,
                    probe
                ));
                assert!(driver.capture_profile_changed_with(
                    driver.capture_profile,
                    &config,
                    &plan,
                    |_| (true, Some((512, 48_000)))
                ));
                driver.set_driver_input_enabled(1, false);
                driver.refresh_input_latency();
                assert_eq!(driver.stats().latency_metrics.asrc_buffer_frames, 64);
            }
            assert!(driver.stop().unwrap().is_some());
            assert_eq!(driver.capture_profile, MacOsCaptureProfile::Legacy);
            if failed_stage.is_none() {
                assert_eq!(guard, Some(0.125));
                assert_eq!(*events.borrow(), ["activate", "candidate"]);
            } else {
                assert_eq!(guard, None);
                assert_eq!(
                    *events.borrow(),
                    ["activate", "candidate", "restore", "legacy"]
                );
            }
        }
    }
}
