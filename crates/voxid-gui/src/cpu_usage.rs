//! OBS-style process CPU usage sampling and status bar formatting (ADR 0141).

use voxid::ui_state::AudioEngineStatus;

/// Default sampling interval in milliseconds (~1 Hz).
pub const CPU_SAMPLE_INTERVAL_MS: u64 = 1_000;

/// Point-in-time sample of process CPU time and monotonic wall-clock time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessCpuSample {
    /// Cumulative process CPU time (user + kernel/system) in microseconds.
    pub cpu_time_us: u128,
    /// Monotonic wall-clock timestamp in milliseconds.
    pub wall_time_ms: u64,
}

/// Non-RT process CPU usage sampler (~1 Hz) normalized by logical CPU cores.
#[derive(Debug, Clone)]
pub struct ProcessCpuSampler {
    last_sample: Option<ProcessCpuSample>,
    last_pct: Option<f32>,
    sample_interval_ms: u64,
    logical_cores: usize,
}

impl Default for ProcessCpuSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessCpuSampler {
    /// Creates a sampler with the default 1000 ms interval and detected logical core count.
    #[must_use]
    pub fn new() -> Self {
        let logical_cores =
            std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        Self::with_config(CPU_SAMPLE_INTERVAL_MS, logical_cores)
    }

    /// Creates a sampler with an explicit sampling interval and logical core count.
    #[must_use]
    pub fn with_config(sample_interval_ms: u64, logical_cores: usize) -> Self {
        Self {
            last_sample: None,
            last_pct: None,
            sample_interval_ms,
            logical_cores: logical_cores.max(1),
        }
    }

    /// Returns the most recently computed CPU usage percentage, if any.
    #[must_use]
    pub fn last_pct(&self) -> Option<f32> {
        self.last_pct
    }

    /// Samples process CPU usage if `sample_interval_ms` has elapsed since the previous sample.
    ///
    /// Returns `Some(pct)` only when a new percentage was computed; returns `None` when skipped
    /// due to the sampling interval, on the initial baseline sample, or when OS measurement fails.
    pub fn sample(&mut self, now_ms: u64) -> Option<f32> {
        self.sample_with(now_ms, read_process_cpu_time_us)
    }

    /// Samples process CPU usage using a caller-supplied CPU time reader (for testing).
    pub fn sample_with<F>(&mut self, now_ms: u64, read_cpu_time_us: F) -> Option<f32>
    where
        F: FnOnce() -> Option<u128>,
    {
        if let Some(prev) = self.last_sample
            && now_ms.saturating_sub(prev.wall_time_ms) < self.sample_interval_ms
        {
            return None;
        }
        let cpu_time_us = read_cpu_time_us()?;
        let curr = ProcessCpuSample {
            cpu_time_us,
            wall_time_ms: now_ms,
        };
        let pct = self
            .last_sample
            .as_ref()
            .and_then(|prev| compute_cpu_usage_pct(prev, &curr, self.logical_cores));
        self.last_sample = Some(curr);
        self.last_pct = pct;
        pct
    }
}

/// Computes OBS-style normalized process CPU usage percentage in `0.0..=100.0`.
#[must_use]
pub fn compute_cpu_usage_pct(
    prev: &ProcessCpuSample,
    curr: &ProcessCpuSample,
    logical_cores: usize,
) -> Option<f32> {
    if curr.wall_time_ms <= prev.wall_time_ms {
        return None;
    }
    let delta_wall_ms = curr.wall_time_ms - prev.wall_time_ms;
    let delta_cpu_us = curr.cpu_time_us.saturating_sub(prev.cpu_time_us);
    let delta_cpu_sec = delta_cpu_us as f64 / 1_000_000.0;
    let delta_wall_sec = delta_wall_ms as f64 / 1_000.0;
    let cores = logical_cores.max(1) as f64;
    let pct = (delta_cpu_sec / (delta_wall_sec * cores)) * 100.0;
    if !pct.is_finite() {
        return None;
    }
    Some((pct.clamp(0.0, 100.0) as f32).clamp(0.0, 100.0))
}

/// Texts of the compact top-bar audio status, with the numbers that change while audio runs apart
/// from the rest, so that they can have a fixed width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactAudioStatus {
    /// State and sample rate.
    pub lead: String,
    pub latency_ms: Option<String>,
    /// `None` while no finite value is known.
    pub cpu_pct: Option<String>,
}

impl CompactAudioStatus {
    #[must_use]
    pub fn new(state_label: &str, status: &AudioEngineStatus, cpu_usage_pct: Option<f32>) -> Self {
        let latency_status = (!matches!(
            state_label,
            "STOPPED" | "NOT RESPONDING" | "STARTING" | "DISCONNECTED" | "RESTARTING"
        ))
        .then_some(status);
        Self::with_latency_status(state_label, status, latency_status, cpu_usage_pct)
    }

    pub(crate) fn with_latency_status(
        state_label: &str,
        status: &AudioEngineStatus,
        latency_status: Option<&AudioEngineStatus>,
        cpu_usage_pct: Option<f32>,
    ) -> Self {
        let sr_khz = if status.sample_rate_hz.is_multiple_of(1000) {
            format!("{} kHz", status.sample_rate_hz / 1000)
        } else {
            format!("{:.1} kHz", f64::from(status.sample_rate_hz) / 1000.0)
        };
        Self {
            lead: format!("{state_label} | {sr_khz}"),
            latency_ms: format_estimated_latency_ms(latency_status),
            cpu_pct: cpu_usage_pct
                .filter(|pct| pct.is_finite())
                .map(|pct| format!("{pct:.1}")),
        }
    }

    #[must_use]
    pub fn label(&self) -> String {
        let cpu = self
            .cpu_pct
            .as_ref()
            .map_or_else(String::new, |pct| format!(" | CPU: {pct}%"));
        let latency = format_estimated_latency_label(self.latency_ms.as_deref());
        format!("{} | {latency}{cpu}", self.lead)
    }
}

pub(crate) const ESTIMATED_LATENCY_LABEL: &str = "Est. latency";

fn valid_latency_status(status: Option<&AudioEngineStatus>) -> Option<&AudioEngineStatus> {
    status.filter(|status| {
        status.running
            && status.sample_rate_hz > 0
            && status.block_size_frames > 0
            && status.estimated_latency_ms.is_finite()
            && status.estimated_latency_ms >= 0.0
    })
}

pub(crate) fn format_estimated_latency_ms(status: Option<&AudioEngineStatus>) -> Option<String> {
    valid_latency_status(status)
        .map(|status| format!("{:.1}", status.estimated_latency_ms.max(0.0)))
}

fn format_estimated_latency_label(value: Option<&str>) -> String {
    match value {
        Some(value) => format!("{ESTIMATED_LATENCY_LABEL} {value} ms"),
        None => format!("{ESTIMATED_LATENCY_LABEL} —"),
    }
}

pub(crate) fn format_estimated_latency(status: Option<&AudioEngineStatus>) -> String {
    format_estimated_latency_label(format_estimated_latency_ms(status).as_deref())
}

/// Formats the compact top-bar audio status string without internal latency abbreviations
/// (root ADR 0201), appending ` | CPU: X.X%` when `cpu_usage_pct` is finite.
#[must_use]
pub fn format_compact_audio_status_label(
    state_label: &str,
    status: &AudioEngineStatus,
    cpu_usage_pct: Option<f32>,
) -> String {
    CompactAudioStatus::new(state_label, status, cpu_usage_pct).label()
}

pub(crate) fn audio_latency_detail_rows(status: Option<&AudioEngineStatus>) -> Option<[String; 8]> {
    let status = valid_latency_status(status)?;
    let metrics = status.latency_metrics;
    let row = |label, frames| {
        let ms = f64::from(frames) * 1000.0 / f64::from(status.sample_rate_hz);
        format!("{label}: {frames} frames ({ms:.1} ms)")
    };
    Some([
        row("Output buffer", metrics.actual_buffer_frames),
        row("Output device", metrics.device_latency_frames),
        row("Safety offset", metrics.safety_offset_frames),
        row("Graph", metrics.graph_latency_frames),
        row("Input device", metrics.input_device_latency_frames),
        row("ASRC buffer target", metrics.asrc_buffer_frames),
        "Estimated sum of the daemon-reported components.".into(),
        "Input device and ASRC target use the maximum across applicable inputs.".into(),
    ])
}

/// Formats the latency breakdown for hover tooltips and the Details / Advanced panel.
#[must_use]
pub fn format_audio_status_details(status: &AudioEngineStatus) -> String {
    format_live_audio_status_details(Some(status))
}

pub(crate) fn format_live_audio_status_details(status: Option<&AudioEngineStatus>) -> String {
    audio_latency_detail_rows(status)
        .map_or_else(|| format_estimated_latency(None), |rows| rows.join("\n"))
}

/// Formats the top-bar audio status string using [`format_compact_audio_status_label`] (ADR 0201).
#[must_use]
pub fn format_audio_status_label(
    state_label: &str,
    status: &AudioEngineStatus,
    cpu_usage_pct: Option<f32>,
) -> String {
    format_compact_audio_status_label(state_label, status, cpu_usage_pct)
}

/// Reads cumulative user+system CPU time for the current process in microseconds.
#[cfg(all(unix, not(target_family = "wasm")))]
#[must_use]
pub fn read_process_cpu_time_us() -> Option<u128> {
    // SAFETY: `MaybeUninit::zeroed()` is valid for `libc::rusage`, and `getrusage`
    // populates it when given `RUSAGE_SELF`.
    unsafe {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
            return None;
        }
        let usage = usage.assume_init();
        let user_us = i128::from(usage.ru_utime.tv_sec)
            .saturating_mul(1_000_000)
            .saturating_add(i128::from(usage.ru_utime.tv_usec));
        let sys_us = i128::from(usage.ru_stime.tv_sec)
            .saturating_mul(1_000_000)
            .saturating_add(i128::from(usage.ru_stime.tv_usec));
        u128::try_from(user_us.saturating_add(sys_us)).ok()
    }
}

/// Reads cumulative kernel+user CPU time for the current process in microseconds.
#[cfg(windows)]
#[must_use]
pub fn read_process_cpu_time_us() -> Option<u128> {
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn GetProcessTimes(
            h_process: *mut std::ffi::c_void,
            lp_creation_time: *mut FileTime,
            lp_exit_time: *mut FileTime,
            lp_kernel_time: *mut FileTime,
            lp_user_time: *mut FileTime,
        ) -> i32;
    }

    let mut creation = FileTime::default();
    let mut exit = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    // SAFETY: All pointers refer to stack-allocated `FileTime` values and
    // `GetCurrentProcess` returns the current process pseudo-handle.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return None;
    }
    let to_ticks = |ft: FileTime| -> u128 {
        u128::from((u64::from(ft.dw_high_date_time) << 32) | u64::from(ft.dw_low_date_time))
    };
    Some((to_ticks(kernel) + to_ticks(user)) / 10)
}

/// Stub process CPU time reader for `wasm32` and non-Unix/Windows targets.
#[cfg(not(any(all(unix, not(target_family = "wasm")), windows)))]
#[must_use]
pub fn read_process_cpu_time_us() -> Option<u128> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn sample_status() -> AudioEngineStatus {
        AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 512,
            estimated_latency_ms: 10.7,
            latency_metrics: voxid::ui_state::DeviceLatencyMetrics::default(),
            clock_mode: voxid::ui_state::IoClockMode::default(),
            howling_mode: voxid::config::HowlingProtectionMode::default(),
            howling_tripped: false,
            current_attenuation_db: 0.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            recording_start_path: None,
            recording_error: None,
            config_revision: 0,
        }
    }

    #[test]
    fn adr0141_i1_zero_or_negative_wall_delta_returns_none() {
        let prev = ProcessCpuSample {
            cpu_time_us: 100_000,
            wall_time_ms: 1_000,
        };
        let same_wall = ProcessCpuSample {
            cpu_time_us: 100_000,
            wall_time_ms: 1_000,
        };
        let earlier_wall = ProcessCpuSample {
            cpu_time_us: 200_000,
            wall_time_ms: 900,
        };
        assert_eq!(compute_cpu_usage_pct(&prev, &same_wall, 4), None);
        assert_eq!(compute_cpu_usage_pct(&prev, &earlier_wall, 4), None);
    }

    #[test]
    fn adr0141_i2_normalizes_by_logical_cores_and_clamps_to_0_100() {
        let prev = ProcessCpuSample {
            cpu_time_us: 100_000,
            wall_time_ms: 1_000,
        };
        let idle = ProcessCpuSample {
            cpu_time_us: 100_000,
            wall_time_ms: 2_000,
        };
        assert_eq!(compute_cpu_usage_pct(&prev, &idle, 4), Some(0.0));

        let full = ProcessCpuSample {
            cpu_time_us: 4_000_000,
            wall_time_ms: 2_000,
        };
        let zero = ProcessCpuSample {
            cpu_time_us: 0,
            wall_time_ms: 1_000,
        };
        assert_eq!(compute_cpu_usage_pct(&zero, &full, 4), Some(100.0));

        let over = ProcessCpuSample {
            cpu_time_us: 8_000_000,
            wall_time_ms: 2_000,
        };
        assert_eq!(compute_cpu_usage_pct(&zero, &over, 4), Some(100.0));
    }

    #[test]
    fn adr0141_i3_zero_logical_cores_falls_back_to_one() {
        let prev = ProcessCpuSample {
            cpu_time_us: 0,
            wall_time_ms: 1_000,
        };
        let curr = ProcessCpuSample {
            cpu_time_us: 500_000,
            wall_time_ms: 2_000,
        };
        assert_eq!(compute_cpu_usage_pct(&prev, &curr, 0), Some(50.0));
    }

    /// The values of the last answer do not describe a daemon that is starting.
    #[test]
    fn adr0260_starting_daemon_has_no_estimated_latency() {
        for state in ["STARTING", "NOT RESPONDING"] {
            assert_eq!(
                format_compact_audio_status_label(state, &sample_status(), None),
                format!("{state} | 48 kHz | Est. latency —")
            );
        }
    }

    #[test]
    fn adr0141_i4_format_audio_status_label_formats_and_omits_cpu() {
        let status = sample_status();

        let without_cpu = format_compact_audio_status_label("ACTIVE", &status, None);
        assert!(!without_cpu.contains("CPU:"));
        assert_eq!(without_cpu, "ACTIVE | 48 kHz | Est. latency 10.7 ms");
        for abbr in ["buf:", "dev:", "safe:", "graph:", "in_dev:", "asrc:"] {
            assert!(
                !without_cpu.contains(abbr),
                "compact label must omit {abbr}"
            );
        }

        let details = format_audio_status_details(&status);
        assert!(details.contains("Output buffer: 0 frames (0.0 ms)"));
        assert!(details.contains("ASRC buffer target: 0 frames (0.0 ms)"));

        let with_nan = format_audio_status_label("ACTIVE", &status, Some(f32::NAN));
        assert!(!with_nan.contains("CPU:"));

        let with_inf = format_audio_status_label("ACTIVE", &status, Some(f32::INFINITY));
        assert!(!with_inf.contains("CPU:"));

        let with_cpu = format_audio_status_label("ACTIVE", &status, Some(3.24));
        assert!(with_cpu.ends_with(" | CPU: 3.2%"));
    }

    #[test]
    fn adr0275_rejects_unavailable_estimates_in_both_surfaces() {
        use crate::tray::{TrayIconState, format_tray_header};

        let status = AudioEngineStatus {
            estimated_latency_ms: 23.291_666,
            ..sample_status()
        };
        let top =
            |status: &AudioEngineStatus| format_compact_audio_status_label("ACTIVE", status, None);
        let tray = |status: &AudioEngineStatus| {
            format_tray_header(TrayIconState::Active, Some(status), None)
        };
        assert!(top(&status).contains("Est. latency 23.3 ms"));
        assert!(tray(&status).contains("Est. latency 23.3 ms"));
        for (estimate, expected) in [(23.249, "23.2"), (23.251, "23.3"), (0.0, "0.0")] {
            let boundary = AudioEngineStatus {
                estimated_latency_ms: estimate,
                ..status.clone()
            };
            let expected = format!("Est. latency {expected} ms");
            assert!(top(&boundary).contains(&expected));
            assert!(tray(&boundary).contains(&expected));
        }
        for unavailable in [
            AudioEngineStatus {
                running: false,
                ..status.clone()
            },
            AudioEngineStatus {
                sample_rate_hz: 0,
                ..status.clone()
            },
            AudioEngineStatus {
                block_size_frames: 0,
                ..status.clone()
            },
            AudioEngineStatus {
                estimated_latency_ms: f32::NAN,
                ..status.clone()
            },
            AudioEngineStatus {
                estimated_latency_ms: f32::INFINITY,
                ..status.clone()
            },
            AudioEngineStatus {
                estimated_latency_ms: -1.0,
                ..status.clone()
            },
        ] {
            assert!(top(&unavailable).contains("Est. latency —"));
            assert!(tray(&unavailable).contains("Est. latency —"));
        }
    }

    #[test]
    fn adr0141_i5_sampler_skips_os_read_before_interval() {
        let mut sampler = ProcessCpuSampler::with_config(1_000, 4);
        let calls = Cell::new(0usize);

        // Initial baseline at t=0: reads once, returns None.
        let first = sampler.sample_with(0, || {
            calls.set(calls.get() + 1);
            Some(100_000)
        });
        assert_eq!(first, None);
        assert_eq!(calls.get(), 1);
        assert_eq!(sampler.last_pct(), None);

        // At t=500 (< 1000 ms): must skip OS read.
        let skipped = sampler.sample_with(500, || {
            calls.set(calls.get() + 1);
            Some(200_000)
        });
        assert_eq!(skipped, None);
        assert_eq!(calls.get(), 1);

        // At t=1000 (>= 1000 ms): reads and computes 2.5% (100ms CPU / (1s * 4 cores)).
        let sampled = sampler.sample_with(1_000, || {
            calls.set(calls.get() + 1);
            Some(200_000)
        });
        assert_eq!(sampled, Some(2.5));
        assert_eq!(calls.get(), 2);
        assert_eq!(sampler.last_pct(), Some(2.5));
    }
}
