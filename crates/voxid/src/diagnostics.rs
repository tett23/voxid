//! Resident daemon diagnostic log output, rotation, secret redaction,
//! lock-free capture counters, and OS log opener planning (ADR 0182).

#[cfg(not(target_family = "wasm"))]
use std::fs::{self, File, OpenOptions};
#[cfg(not(target_family = "wasm"))]
use std::io::{self, Write};
#[cfg(not(target_family = "wasm"))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(target_family = "wasm"))]
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::{LoggingConfig, VoxidConfig};
use crate::driver::Platform;
use crate::io::IoClockMode;

/// Default filename for the primary structured daemon diagnostic log.
pub const DAEMON_LOG_FILENAME: &str = "daemon.log";

/// Default filename for pre-logger stdout/stderr bootstrap capture.
pub const DAEMON_BOOTSTRAP_LOG_FILENAME: &str = "daemon-bootstrap.log";

/// Maximum number of recent I/O warnings a host keeps for
/// `IoDiagnosticsSnapshot::recent_warnings` (ADR 0192).
pub const MAX_RECENT_IO_WARNINGS: usize = 32;

/// Appends an I/O warning to `buf`, evicting the oldest entry past
/// [`MAX_RECENT_IO_WARNINGS`] (ADR 0192). Every reload reports a file that still fails again, so
/// such a warning replaces its earlier copy instead of evicting other warnings.
pub fn push_recent_io_warning(buf: &mut std::collections::VecDeque<String>, warning: String) {
    if is_file_source_warning(&warning) {
        buf.retain(|kept| *kept != warning);
    }
    if buf.len() >= MAX_RECENT_IO_WARNINGS {
        buf.pop_front();
    }
    buf.push_back(warning);
}

/// Prefix of the warning for an audio file source that failed to load. Such warnings stay
/// in `IoDiagnosticsSnapshot::recent_warnings`; the GUI does not show them as errors, as it
/// did not before root ADR 0226.
pub const FILE_SOURCE_WARNING_PREFIX: &str = "failed to load audio file for ";

/// Returns `true` when `warning` reports an audio file source that failed to load.
#[must_use]
pub fn is_file_source_warning(warning: &str) -> bool {
    warning.starts_with(FILE_SOURCE_WARNING_PREFIX)
}

/// Returns `recent` without the warnings about audio files that load now. `file_faults` are the
/// failures of the last load (`AudioEngineRuntime::file_source_faults`).
#[must_use]
pub fn current_io_warnings(
    recent: &std::collections::VecDeque<String>,
    file_faults: &[crate::engine::FaultedDeviceEntry],
) -> Vec<String> {
    recent
        .iter()
        .filter(|warning| {
            !is_file_source_warning(warning)
                || file_faults
                    .iter()
                    .any(|fault| is_warning_of_file_fault(warning, fault))
        })
        .cloned()
        .collect()
}

/// Returns `true` when `warning` reports the same failure to load a file as `fault`.
#[must_use]
pub fn is_warning_of_file_fault(warning: &str, fault: &crate::engine::FaultedDeviceEntry) -> bool {
    let (id, error) = (&fault.device_id, &fault.raw_error);
    warning == format!("{FILE_SOURCE_WARNING_PREFIX}`{id}`: {error}")
}

/// Part of the advice to change `capture_block_policy`. Audio works without following it, so
/// the GUI shows it in the diagnostics details and not as an error (root ADR 0203).
pub const CAPTURE_POLICY_HINT_MARKER: &str = "runs shorter cycle than output";

/// Returns `true` when `warning` only advises to change `capture_block_policy`.
#[must_use]
pub fn is_capture_policy_hint(warning: &str) -> bool {
    warning.contains(CAPTURE_POLICY_HINT_MARKER)
}

/// Minimum raw secret length eligible for exact substring redaction.
pub const MIN_SECRET_REDACTION_LEN: usize = 4;

/// Placeholder replacing redacted secret values.
pub const REDACTED_PLACEHOLDER: &str = "[REDACTED]";

/// Severity level for daemon diagnostic log records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagLogLevel {
    Info,
    Warn,
    Error,
}

impl DiagLogLevel {
    /// Returns the uppercase fixed log tag (`"INFO"`, `"WARN"`, or `"ERROR"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

/// Resolved log directory and file paths for the resident daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonLogPaths {
    pub dir: PathBuf,
    pub main_log: PathBuf,
    pub bootstrap_log: PathBuf,
}

impl DaemonLogPaths {
    /// Constructs [`DaemonLogPaths`] from a resolved log directory.
    #[must_use]
    pub fn from_dir(dir: PathBuf) -> Self {
        let main_log = dir.join(DAEMON_LOG_FILENAME);
        let bootstrap_log = dir.join(DAEMON_BOOTSTRAP_LOG_FILENAME);
        Self {
            dir,
            main_log,
            bootstrap_log,
        }
    }
}

/// Rotation settings derived from [`LoggingConfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogRotationPolicy {
    pub max_file_bytes: u64,
    pub max_files: usize,
}

impl From<&LoggingConfig> for LogRotationPolicy {
    fn from(cfg: &LoggingConfig) -> Self {
        Self {
            max_file_bytes: cfg.max_file_bytes,
            max_files: cfg.max_files,
        }
    }
}

/// Reason returned when [`crate::io::IoStallMonitor`] triggers asynchronous I/O recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoRecoveryTrigger {
    OutputTimingChanged,
    CoreAudioGenerationBump {
        from: u64,
        to: u64,
    },
    CallbackStall {
        stalled_ms: u64,
        callbacks_processed: u64,
    },
    /// The device of the master output went away (root ADR 0259).
    DeviceLost,
    /// The device of the master output can be used again (root ADR 0259).
    DeviceReturned,
    /// The audio graph or the driver was lost, and both are new (root ADR 0289).
    Rebuild,
}

impl IoRecoveryTrigger {
    /// Returns the stable identifier string used in diagnostic log records.
    #[must_use]
    pub const fn kind_str(self) -> &'static str {
        match self {
            Self::OutputTimingChanged => "output_timing_changed",
            Self::CoreAudioGenerationBump { .. } => "coreaudiod_generation_bump",
            Self::CallbackStall { .. } => "callback_stall",
            Self::DeviceLost => "device_lost",
            Self::DeviceReturned => "device_returned",
            Self::Rebuild => "rebuild",
        }
    }
}

/// Returns the text of a panic that a joined thread left.
#[must_use]
pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown")
}

/// Process-local atomic counters for lock-free capture diagnostics shared between
/// `CaptureBridgePool` and `PlatformAudioIoDriver`.
#[derive(Debug, Default)]
pub struct CaptureDiagnosticCounters {
    pub discard_events: AtomicU64,
    pub discard_frames: AtomicU64,
    pub startup_discard_events: AtomicU64,
    pub startup_discard_frames: AtomicU64,
    pub xruns: AtomicU64,
    pub inactive_skips: AtomicU64,
}

impl CaptureDiagnosticCounters {
    /// Records a single steady-state ASRC high-watermark discard event without allocating or locking.
    #[inline]
    pub fn record_steady_discard(&self, discarded_frames: usize) {
        if discarded_frames > 0 {
            self.discard_events.fetch_add(1, Ordering::Relaxed);
            self.discard_frames
                .fetch_add(discarded_frames as u64, Ordering::Relaxed);
        }
    }

    /// Records a single startup priming ASRC discard event in both total and startup counters.
    #[inline]
    pub fn record_startup_discard(&self, discarded_frames: usize) {
        if discarded_frames > 0 {
            self.discard_events.fetch_add(1, Ordering::Relaxed);
            self.discard_frames
                .fetch_add(discarded_frames as u64, Ordering::Relaxed);
            self.startup_discard_events.fetch_add(1, Ordering::Relaxed);
            self.startup_discard_frames
                .fetch_add(discarded_frames as u64, Ordering::Relaxed);
        }
    }

    /// Records a single ASRC high-watermark discard event without allocating or locking.
    #[inline]
    pub fn record_discard(&self, discarded_frames: usize) {
        self.record_steady_discard(discarded_frames);
    }

    /// Records a single skip of an active-configured but unfed idle capture slot (ADR 0203).
    #[inline]
    pub fn record_inactive_skip(&self) {
        self.inactive_skips.fetch_add(1, Ordering::Relaxed);
    }

    /// Updates the latest summed capture xrun count without allocating or locking.
    #[inline]
    pub fn store_xruns(&self, total_xruns: u64) {
        self.xruns.store(total_xruns, Ordering::Relaxed);
    }

    /// Loads `(xruns, discard_events, discard_frames)` with relaxed ordering.
    #[must_use]
    pub fn snapshot(&self) -> (u64, u64, u64) {
        (
            self.xruns.load(Ordering::Relaxed),
            self.discard_events.load(Ordering::Relaxed),
            self.discard_frames.load(Ordering::Relaxed),
        )
    }

    /// Loads `(xruns, discard_events, discard_frames, startup_discard_events, startup_discard_frames, inactive_skips)`.
    #[must_use]
    pub fn snapshot_detailed(&self) -> (u64, u64, u64, u64, u64, u64) {
        (
            self.xruns.load(Ordering::Relaxed),
            self.discard_events.load(Ordering::Relaxed),
            self.discard_frames.load(Ordering::Relaxed),
            self.startup_discard_events.load(Ordering::Relaxed),
            self.startup_discard_frames.load(Ordering::Relaxed),
            self.inactive_skips.load(Ordering::Relaxed),
        )
    }
}

/// Snapshot evaluated periodically by the non-RT daemon control loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoDiagnosticSnapshot {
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
}

impl IoDiagnosticSnapshot {
    /// Builds a diagnostic snapshot from [`crate::io::IoDriverStats`].
    #[must_use]
    pub const fn from_driver_stats(stats: crate::io::IoDriverStats) -> Self {
        Self {
            callbacks_processed: stats.callbacks_processed,
            input_xruns: stats.input_xruns,
            output_xruns: stats.output_xruns,
            capture_xruns: stats.capture_xruns,
            capture_discard_events: stats.capture_discard_events,
            capture_discard_frames: stats.capture_discard_frames,
            startup_capture_discard_events: stats.startup_capture_discard_events,
            startup_capture_discard_frames: stats.startup_capture_discard_frames,
            inactive_capture_skips: stats.inactive_capture_skips,
            faulted_slots: stats.faulted_slots,
            last_render_status: stats.last_render_status,
            clock_mode: stats.clock_mode,
        }
    }
}

/// Tracks previous [`IoDiagnosticSnapshot`] so unchanged steady-state cycles emit no rows (`I7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiagnosticMetricsTracker {
    previous: Option<IoDiagnosticSnapshot>,
}

impl DiagnosticMetricsTracker {
    /// Creates a new tracker anchored at `initial`.
    #[must_use]
    pub const fn new(initial: IoDiagnosticSnapshot) -> Self {
        Self {
            previous: Some(initial),
        }
    }

    /// Evaluates `current` against the previous snapshot.
    ///
    /// Returns `Some((level, message))` only when a diagnostic counter delta is non-zero
    /// or `clock_mode` / `faulted_slots` / `last_render_status` changed.
    /// Startup-only priming discards log at `INFO`; `inactive_capture_skips`-only cycles emit `None`.
    pub fn evaluate(&mut self, current: IoDiagnosticSnapshot) -> Option<(DiagLogLevel, String)> {
        let Some(prev) = self.previous else {
            self.previous = Some(current);
            return None;
        };
        let d_input_xruns = current.input_xruns.saturating_sub(prev.input_xruns);
        let d_output_xruns = current.output_xruns.saturating_sub(prev.output_xruns);
        let d_capture_xruns = current.capture_xruns.saturating_sub(prev.capture_xruns);
        let d_discard_events = current
            .capture_discard_events
            .saturating_sub(prev.capture_discard_events);
        let d_discard_frames = current
            .capture_discard_frames
            .saturating_sub(prev.capture_discard_frames);
        let d_startup_discard_events = current
            .startup_capture_discard_events
            .saturating_sub(prev.startup_capture_discard_events);
        let d_startup_discard_frames = current
            .startup_capture_discard_frames
            .saturating_sub(prev.startup_capture_discard_frames);
        let d_steady_discard_events = d_discard_events.saturating_sub(d_startup_discard_events);
        let d_steady_discard_frames = d_discard_frames.saturating_sub(d_startup_discard_frames);
        let d_callbacks = current
            .callbacks_processed
            .saturating_sub(prev.callbacks_processed);

        let clock_changed = current.clock_mode != prev.clock_mode;
        let faulted_changed = current.faulted_slots != prev.faulted_slots;
        let status_changed = current.last_render_status != prev.last_render_status;

        let any_steady_error_delta = d_input_xruns > 0
            || d_output_xruns > 0
            || d_capture_xruns > 0
            || d_steady_discard_events > 0
            || d_steady_discard_frames > 0;
        let has_startup_discard = d_startup_discard_events > 0 || d_startup_discard_frames > 0;

        self.previous = Some(current);

        if !any_steady_error_delta
            && !has_startup_discard
            && !clock_changed
            && !faulted_changed
            && !status_changed
        {
            return None;
        }

        let level = if any_steady_error_delta || current.faulted_slots > prev.faulted_slots {
            DiagLogLevel::Warn
        } else {
            DiagLogLevel::Info
        };
        let msg = if has_startup_discard {
            format!(
                "clock_mode={:?} delta_callbacks={d_callbacks} delta_input_xruns={d_input_xruns} delta_output_xruns={d_output_xruns} delta_capture_xruns={d_capture_xruns} delta_discard_events={d_steady_discard_events} delta_discard_frames={d_steady_discard_frames} startup_discard_events={d_startup_discard_events} startup_discard_frames={d_startup_discard_frames} faulted_slots={} last_render_status={}",
                current.clock_mode, current.faulted_slots, current.last_render_status
            )
        } else {
            format!(
                "clock_mode={:?} delta_callbacks={d_callbacks} delta_input_xruns={d_input_xruns} delta_output_xruns={d_output_xruns} delta_capture_xruns={d_capture_xruns} delta_discard_events={d_steady_discard_events} delta_discard_frames={d_steady_discard_frames} faulted_slots={} last_render_status={}",
                current.clock_mode, current.faulted_slots, current.last_render_status
            )
        };
        Some((level, msg))
    }
}

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

/// Resolves daemon log paths for a specific [`Platform`] from explicit overrides and OS env vars.
#[must_use]
pub fn resolve_daemon_log_paths_for_platform(
    platform: Platform,
    env_dir: Option<&str>,
    config_dir: Option<&str>,
    home: Option<&str>,
    xdg_state_home: Option<&str>,
    local_app_data: Option<&str>,
    user_profile: Option<&str>,
) -> Option<DaemonLogPaths> {
    if let Some(dir) = non_blank(env_dir) {
        return Some(DaemonLogPaths::from_dir(PathBuf::from(dir)));
    }
    if let Some(dir) = non_blank(config_dir) {
        return Some(DaemonLogPaths::from_dir(PathBuf::from(dir)));
    }
    let dir = match platform {
        Platform::MacOs => {
            let h = non_blank(home)?;
            PathBuf::from(h).join("Library").join("Logs").join("voxid")
        }
        Platform::Linux | Platform::Other => {
            if let Some(xdg) = non_blank(xdg_state_home) {
                PathBuf::from(xdg).join("voxid")
            } else {
                let h = non_blank(home)?;
                PathBuf::from(h).join(".local").join("state").join("voxid")
            }
        }
        Platform::Windows => {
            if let Some(local) = non_blank(local_app_data) {
                PathBuf::from(local).join("voxid").join("logs")
            } else {
                let profile = non_blank(user_profile)?;
                PathBuf::from(profile)
                    .join("AppData")
                    .join("Local")
                    .join("voxid")
                    .join("logs")
            }
        }
    };
    Some(DaemonLogPaths::from_dir(dir))
}

/// Resolves daemon log paths from explicit overrides and OS env vars for the current platform.
#[must_use]
pub fn resolve_daemon_log_paths(
    env_dir: Option<&str>,
    config_dir: Option<&str>,
    home: Option<&str>,
    xdg_state_home: Option<&str>,
    local_app_data: Option<&str>,
    user_profile: Option<&str>,
) -> Option<DaemonLogPaths> {
    resolve_daemon_log_paths_for_platform(
        Platform::current(),
        env_dir,
        config_dir,
        home,
        xdg_state_home,
        local_app_data,
        user_profile,
    )
}

/// Convenience wrapper reading process env vars and optional `[logging].dir`.
#[must_use]
pub fn default_daemon_log_paths(config: Option<&LoggingConfig>) -> Option<DaemonLogPaths> {
    let env_dir = std::env::var("VOXID_LOG_DIR").ok();
    let home = std::env::var("HOME").ok();
    let xdg_state_home = std::env::var("XDG_STATE_HOME").ok();
    let local_app_data = std::env::var("LOCALAPPDATA").ok();
    let user_profile = std::env::var("USERPROFILE").ok();
    resolve_daemon_log_paths(
        env_dir.as_deref(),
        config.and_then(|c| c.dir.as_deref()),
        home.as_deref(),
        xdg_state_home.as_deref(),
        local_app_data.as_deref(),
        user_profile.as_deref(),
    )
}

/// Collects known runtime secret values from `config` and an optional generated bridge token.
#[must_use]
pub fn collect_config_secrets(
    config: &VoxidConfig,
    generated_bridge_token: Option<&str>,
) -> Vec<String> {
    let mut secrets = Vec::new();
    if let Some(ref pwd) = config.obs_websocket.password
        && !pwd.is_empty()
        && !pwd.starts_with("keychain:")
    {
        secrets.push(pwd.clone());
    }
    if let Some(ref var_name) = config.obs_websocket.password_env {
        let trimmed = var_name.trim();
        if !trimmed.is_empty()
            && let Ok(val) = std::env::var(trimmed)
            && !val.is_empty()
        {
            secrets.push(val);
        }
    }
    if let Some(ref token) = config.local_bridge.auth_token
        && !token.is_empty()
    {
        secrets.push(token.clone());
    }
    if let Some(token) = generated_bridge_token
        && !token.is_empty()
    {
        secrets.push(token.to_string());
    }
    normalize_secrets(secrets)
}

fn normalize_secrets(mut secrets: Vec<String>) -> Vec<String> {
    secrets.retain(|s| s.len() >= MIN_SECRET_REDACTION_LEN);
    secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    secrets.dedup();
    secrets
}

/// Redacts registered secrets (`len >= MIN_SECRET_REDACTION_LEN`, longest first)
/// and structured auth/password/token values (replacing only `<value>` with `[REDACTED]`).
#[must_use]
pub fn redact_log_message(message: &str, secrets: &[String]) -> String {
    let mut result = message.to_string();
    let ordered = normalize_secrets(secrets.to_vec());
    for secret in &ordered {
        if result.contains(secret.as_str()) {
            result = result.replace(secret.as_str(), REDACTED_PLACEHOLDER);
        }
    }
    redact_structured_values(&result)
}

fn is_value_delimiter(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b',' | b';' | b'"' | b'\'')
}

fn is_key_boundary_before(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes[idx - 1];
    !(prev.is_ascii_alphanumeric() || prev == b'_')
}

fn matches_ascii_ignore_case(haystack: &[u8], idx: usize, needle: &[u8]) -> bool {
    haystack
        .get(idx..idx + needle.len())
        .is_some_and(|slice| slice.eq_ignore_ascii_case(needle))
}

fn redact_structured_values(input: &str) -> String {
    const BEARER_PREFIX: &[u8] = b"authorization:";
    const BEARER_WORD: &[u8] = b"bearer";
    const KV_KEYS: [&[u8]; 3] = [b"auth_token=", b"password=", b"token="];

    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < bytes.len() {
        // Case 1: `Authorization: Bearer <value>` (case-insensitive)
        if is_key_boundary_before(bytes, i) && matches_ascii_ignore_case(bytes, i, BEARER_PREFIX) {
            let mut j = i + BEARER_PREFIX.len();
            while j < bytes.len()
                && bytes[j].is_ascii_whitespace()
                && bytes[j] != b'\n'
                && bytes[j] != b'\r'
            {
                j += 1;
            }
            if matches_ascii_ignore_case(bytes, j, BEARER_WORD) {
                let mut k = j + BEARER_WORD.len();
                let mut has_ws = false;
                while k < bytes.len()
                    && bytes[k].is_ascii_whitespace()
                    && bytes[k] != b'\n'
                    && bytes[k] != b'\r'
                {
                    has_ws = true;
                    k += 1;
                }
                if has_ws && k < bytes.len() && !is_value_delimiter(bytes[k]) {
                    let val_start = k;
                    while k < bytes.len() && !is_value_delimiter(bytes[k]) {
                        k += 1;
                    }
                    out.push_str(&input[i..val_start]);
                    out.push_str(REDACTED_PLACEHOLDER);
                    i = k;
                    continue;
                }
            }
        }

        // Case 2: `auth_token=<value>`, `password=<value>`, `token=<value>` (case-insensitive)
        let mut matched_kv = false;
        if is_key_boundary_before(bytes, i) {
            for key in KV_KEYS {
                if matches_ascii_ignore_case(bytes, i, key) {
                    let mut val_start = i + key.len();
                    if val_start < bytes.len() {
                        let quote = if matches!(bytes[val_start], b'"' | b'\'') {
                            let q = bytes[val_start];
                            val_start += 1;
                            Some(q)
                        } else {
                            None
                        };
                        if val_start < bytes.len()
                            && quote.map_or(!is_value_delimiter(bytes[val_start]), |q| {
                                bytes[val_start] != q
                            })
                        {
                            let mut k = val_start;
                            while k < bytes.len()
                                && quote.map_or(!is_value_delimiter(bytes[k]), |q| bytes[k] != q)
                            {
                                k += 1;
                            }
                            out.push_str(&input[i..val_start]);
                            out.push_str(REDACTED_PLACEHOLDER);
                            i = k;
                            matched_kv = true;
                            break;
                        }
                    }
                }
            }
        }
        if matched_kv {
            continue;
        }

        // Advance one UTF-8 character.
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

/// Formats a Unix epoch timestamp in milliseconds as UTC `YYYY-MM-DDTHH:MM:SS.mmmZ`.
#[must_use]
pub fn format_utc_iso8601_ms(epoch_ms: u128) -> String {
    let total_secs = (epoch_ms / 1000) as i64;
    let millis = (epoch_ms % 1000) as u32;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's `civil_from_days` algorithm (UTC proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Formats a single UTF-8 diagnostic log line with UTC timestamp, redaction, and newline escaping.
#[must_use]
pub fn format_log_record(
    epoch_ms: u128,
    level: DiagLogLevel,
    component: &str,
    message: &str,
    secrets: &[String],
) -> String {
    let ts = format_utc_iso8601_ms(epoch_ms);
    let redacted = redact_log_message(message, secrets);
    let escaped = escape_log_newlines(&redacted);
    format!("{ts} {} {component}: {escaped}\n", level.as_str())
}

fn escape_log_newlines(input: &str) -> String {
    if !input.contains(['\n', '\r']) {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len() + 4);
    for ch in input.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

/// Summary of a startup `daemon-bootstrap.log` rotation and Unix fd rebinding.
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrapRotation {
    pub backup_path: PathBuf,
    pub redirected_stdout: bool,
    pub redirected_stderr: bool,
}

/// Creates `dir` (and parents) and enforces mode `0o700` on Unix.
#[cfg(not(target_family = "wasm"))]
pub fn ensure_private_log_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Opens `path` in create + append mode and enforces mode `0o600` on Unix.
#[cfg(not(target_family = "wasm"))]
pub fn open_private_append_file(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Rotates `bootstrap_log` to `<bootstrap_log>.1` if its size exceeds `max_file_bytes`,
/// reopens a fresh `0o600` append file, and rebinds any `candidate_fds` referencing the old inode.
#[cfg(not(target_family = "wasm"))]
pub fn rotate_bootstrap_file_and_redirect_fds(
    bootstrap_log: &Path,
    max_file_bytes: u64,
    #[cfg(unix)] candidate_fds: &[std::os::unix::io::RawFd],
) -> io::Result<Option<BootstrapRotation>> {
    let meta = match fs::metadata(bootstrap_log) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    if meta.len() <= max_file_bytes {
        return Ok(None);
    }

    let backup_path = backup_log_path(bootstrap_log, 1);
    let _ = fs::remove_file(&backup_path);
    fs::rename(bootstrap_log, &backup_path)?;

    #[cfg(unix)]
    let old_id = {
        use std::os::unix::fs::MetadataExt;
        let old_meta = fs::metadata(&backup_path)?;
        (old_meta.dev(), old_meta.ino())
    };

    let new_file = open_private_append_file(bootstrap_log)?;

    #[cfg(unix)]
    let (redirected_stdout, redirected_stderr) = {
        use std::os::unix::io::AsRawFd;
        let new_fd = new_file.as_raw_fd();
        let mut out_redir = false;
        let mut err_redir = false;
        for &target_fd in candidate_fds {
            if fd_matches_dev_ino(target_fd, old_id.0, old_id.1) {
                // SAFETY: `new_fd` and `target_fd` are open file descriptors in this process.
                let rc = unsafe { libc::dup2(new_fd, target_fd) };
                if rc < 0 {
                    return Err(io::Error::last_os_error());
                }
                if target_fd == libc::STDOUT_FILENO {
                    out_redir = true;
                } else if target_fd == libc::STDERR_FILENO {
                    err_redir = true;
                }
            }
        }
        (out_redir, err_redir)
    };
    #[cfg(not(unix))]
    let (redirected_stdout, redirected_stderr) = {
        let _ = new_file;
        (false, false)
    };

    Ok(Some(BootstrapRotation {
        backup_path,
        redirected_stdout,
        redirected_stderr,
    }))
}

#[cfg(all(unix, not(target_family = "wasm")))]
fn fd_matches_dev_ino(fd: std::os::unix::io::RawFd, dev: u64, ino: u64) -> bool {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `fstat` writes to `stat` if it returns 0.
    let rc = unsafe { libc::fstat(fd, stat.as_mut_ptr()) };
    if rc != 0 {
        return false;
    }
    // SAFETY: `fstat` succeeded, so `stat` is initialized.
    let st = unsafe { stat.assume_init() };
    #[allow(clippy::unnecessary_cast)]
    let matches = (st.st_dev as u64) == dev && (st.st_ino as u64) == ino;
    matches
}

#[cfg(not(target_family = "wasm"))]
fn backup_log_path(base: &Path, generation: usize) -> PathBuf {
    let mut name = base.as_os_str().to_os_string();
    name.push(format!(".{generation}"));
    PathBuf::from(name)
}

#[cfg(not(target_family = "wasm"))]
fn current_epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

/// Single-owner writer managing `daemon.log` permissions, redaction, and rotation.
#[cfg(not(target_family = "wasm"))]
pub struct DiagnosticLogWriter {
    paths: DaemonLogPaths,
    policy: LogRotationPolicy,
    secrets: Vec<String>,
    file: File,
    current_size: u64,
    mirror_stderr: bool,
}

#[cfg(not(target_family = "wasm"))]
impl DiagnosticLogWriter {
    /// Ensures `paths.dir` (`0o700`) and opens `paths.main_log` (`0o600`, append).
    pub fn open(
        paths: DaemonLogPaths,
        policy: LogRotationPolicy,
        secrets: Vec<String>,
        mirror_stderr: bool,
    ) -> io::Result<Self> {
        ensure_private_log_dir(&paths.dir)?;
        let file = open_private_append_file(&paths.main_log)?;
        let current_size = file.metadata()?.len();
        Ok(Self {
            paths,
            policy,
            secrets: normalize_secrets(secrets),
            file,
            current_size,
            mirror_stderr,
        })
    }

    /// Rotates `daemon-bootstrap.log` on daemon startup if it exceeds `max_file_bytes`,
    /// rebinding `stdout`/`stderr` if they still point at the rotated inode.
    pub fn rotate_bootstrap_if_needed(&self) -> io::Result<Option<BootstrapRotation>> {
        rotate_bootstrap_file_and_redirect_fds(
            &self.paths.bootstrap_log,
            self.policy.max_file_bytes,
            #[cfg(unix)]
            &[libc::STDOUT_FILENO, libc::STDERR_FILENO],
        )
    }

    /// Replaces the registered runtime secret values used for log redaction.
    pub fn set_secrets(&mut self, secrets: Vec<String>) {
        self.secrets = normalize_secrets(secrets);
    }

    /// Updates the rotation policy (for example after config hot-reload).
    pub fn set_policy(&mut self, policy: LogRotationPolicy) {
        self.policy = policy;
    }

    /// Formats, redacts, rotates if necessary, and writes a single diagnostic log record.
    pub fn write_record(
        &mut self,
        level: DiagLogLevel,
        component: &str,
        message: &str,
    ) -> io::Result<()> {
        let line = format_log_record(current_epoch_ms(), level, component, message, &self.secrets);
        let line_len = line.len() as u64;
        if self.current_size > 0
            && self.current_size.saturating_add(line_len) > self.policy.max_file_bytes
        {
            self.rotate_main_log()?;
        }
        self.file.write_all(line.as_bytes())?;
        self.file.flush()?;
        self.current_size = self.current_size.saturating_add(line_len);
        if self.mirror_stderr {
            let mut stderr = io::stderr().lock();
            let _ = stderr.write_all(line.as_bytes());
            let _ = stderr.flush();
        }
        Ok(())
    }

    fn rotate_main_log(&mut self) -> io::Result<()> {
        if self.policy.max_files <= 1 {
            // Reopen with write+truncate: Windows denies `set_len(0)` on `append(true)`-only handles.
            let mut opts = OpenOptions::new();
            opts.create(true).write(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let truncated = opts.open(&self.paths.main_log)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                truncated.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            drop(truncated);
            self.file = open_private_append_file(&self.paths.main_log)?;
            self.current_size = 0;
            return Ok(());
        }
        let max_backup = self.policy.max_files - 1;
        let oldest = backup_log_path(&self.paths.main_log, max_backup);
        if oldest.exists() {
            let _ = fs::remove_file(&oldest);
        }
        for i in (1..max_backup).rev() {
            let src = backup_log_path(&self.paths.main_log, i);
            let dst = backup_log_path(&self.paths.main_log, i + 1);
            if src.exists() {
                fs::rename(&src, &dst)?;
            }
        }
        let first_backup = backup_log_path(&self.paths.main_log, 1);
        if self.paths.main_log.exists() {
            fs::rename(&self.paths.main_log, &first_backup)?;
        }
        self.file = open_private_append_file(&self.paths.main_log)?;
        self.current_size = 0;
        Ok(())
    }

    /// Returns the resolved [`DaemonLogPaths`].
    #[must_use]
    pub const fn paths(&self) -> &DaemonLogPaths {
        &self.paths
    }

    /// Returns the active [`LogRotationPolicy`].
    #[must_use]
    pub const fn policy(&self) -> LogRotationPolicy {
        self.policy
    }
}

/// Target OS family for planning external log opener commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogOpenOs {
    MacOs,
    Windows,
    Linux,
}

impl LogOpenOs {
    /// Returns the compile-time OS family for command planning.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// Resolved filesystem target under [`DaemonLogPaths`] for opening logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogOpenTarget {
    File(PathBuf),
    Dir(PathBuf),
}

/// Shell-free external command plan for opening `daemon.log` or its parent directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogOpenCommandPlan {
    pub program: &'static str,
    pub args: Vec<std::ffi::OsString>,
}

/// Selects `<dir>/daemon.log` when it exists as a file, or falls back to `<dir>`
/// when the directory exists without creating an empty log file (`I10`).
#[cfg(not(target_family = "wasm"))]
pub fn select_log_open_target(paths: &DaemonLogPaths) -> Result<LogOpenTarget, String> {
    if paths.main_log.is_file() {
        let abs = fs::canonicalize(&paths.main_log).map_err(|err| {
            format!(
                "failed to resolve log file `{}`: {err}",
                paths.main_log.display()
            )
        })?;
        return Ok(LogOpenTarget::File(abs));
    }
    if paths.dir.is_dir() {
        let abs = fs::canonicalize(&paths.dir).map_err(|err| {
            format!(
                "failed to resolve log directory `{}`: {err}",
                paths.dir.display()
            )
        })?;
        return Ok(LogOpenTarget::Dir(abs));
    }
    Err(format!(
        "daemon log directory does not exist: {}",
        paths.dir.display()
    ))
}

/// Pure command planner from `(os, target)` to `(program, args)` without shell invocation (`I10`).
#[must_use]
pub fn plan_open_logs_command(os: LogOpenOs, target: &LogOpenTarget) -> LogOpenCommandPlan {
    match (os, target) {
        (LogOpenOs::MacOs, LogOpenTarget::File(path)) => LogOpenCommandPlan {
            program: "/usr/bin/open",
            args: vec![
                std::ffi::OsString::from("-t"),
                path.as_os_str().to_os_string(),
            ],
        },
        (LogOpenOs::MacOs, LogOpenTarget::Dir(path)) => LogOpenCommandPlan {
            program: "/usr/bin/open",
            args: vec![path.as_os_str().to_os_string()],
        },
        (LogOpenOs::Linux, LogOpenTarget::File(path) | LogOpenTarget::Dir(path)) => {
            LogOpenCommandPlan {
                program: "xdg-open",
                args: vec![path.as_os_str().to_os_string()],
            }
        }
        (LogOpenOs::Windows, LogOpenTarget::File(path) | LogOpenTarget::Dir(path)) => {
            LogOpenCommandPlan {
                program: "explorer.exe",
                args: vec![path.as_os_str().to_os_string()],
            }
        }
    }
}

/// Opens `daemon.log` (or its parent directory) using the OS default application without a shell.
#[cfg(not(target_family = "wasm"))]
pub fn open_daemon_logs_with_os(paths: &DaemonLogPaths) -> Result<(), String> {
    let target = select_log_open_target(paths)?;
    let os = LogOpenOs::current();
    let plan = plan_open_logs_command(os, &target);
    let mut cmd = std::process::Command::new(plan.program);
    cmd.args(&plan.args);
    match os {
        LogOpenOs::MacOs => {
            let status = cmd
                .status()
                .map_err(|err| format!("failed to launch `{}`: {err}", plan.program))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("`{}` exited with {status}", plan.program))
            }
        }
        LogOpenOs::Linux | LogOpenOs::Windows => {
            cmd.spawn()
                .map_err(|err| format!("failed to launch `{}`: {err}", plan.program))?;
            Ok(())
        }
    }
}
