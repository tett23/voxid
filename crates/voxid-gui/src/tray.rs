//! Pure model, menu header formatting, SVG rasterization, and snapshot helpers
//! for the cross-platform OS menu bar / system tray (ADR 0164).

use crate::ui::tokens::{ACCENT_AMBER, ACCENT_GREEN, ACCENT_RED, TEXT_MUTED};
use voxid::daemon::ProcessIdentity;
use voxid::engine::RuntimeMode;
use voxid::ui_state::AudioEngineStatus;

pub const TRAY_MENU_ID_STATUS_HEADER: &str = "status_header";
pub const TRAY_MENU_ID_DAEMON_STATUS_ROW: &str = "daemon_status_row";
pub const TRAY_MENU_ID_TOGGLE_MASTER_BYPASS: &str = "toggle_master_bypass";
pub const TRAY_MENU_ID_TOGGLE_WINDOW: &str = "toggle_window";
pub const TRAY_MENU_ID_TOGGLE_OS_MUTE: &str = "toggle_os_mute";
pub const TRAY_MENU_ID_RESTART_DAEMON: &str = "restart_daemon";
pub const TRAY_MENU_ID_OPEN_LOGS: &str = "open_logs";
pub const TRAY_MENU_ID_RESTART_GUI: &str = "restart_gui";
pub const TRAY_MENU_ID_QUIT_GUI: &str = "quit_gui";
pub const TRAY_MENU_ID_STOP_ENGINE_AND_QUIT: &str = "stop_engine_and_quit";

pub const TRAY_LABEL_MASTER_BYPASS: &str = "Master Bypass";
pub const TRAY_LABEL_SHOW_WINDOW: &str = "Show Window";
pub const TRAY_LABEL_HIDE_WINDOW: &str = "Hide Window";
pub const TRAY_LABEL_OS_MUTE: &str = "OS Mute";
pub const TRAY_LABEL_RESTART_DAEMON: &str = "Restart Daemon";
pub const TRAY_LABEL_RESTARTING_DAEMON: &str = "Restarting Daemon...";
pub const TRAY_LABEL_OPEN_LOGS: &str = "Open Logs";
pub const TRAY_LABEL_RESTART_GUI: &str = "Restart GUI";
pub const TRAY_LABEL_QUIT_GUI: &str = "Quit GUI";
pub const TRAY_LABEL_STOP_ENGINE_AND_QUIT: &str = "Stop Engine & Quit";

/// Escapes text for a muda menu item, which reads a single `&` as a mnemonic marker and `&&` as
/// a literal `&` (root ADR 0234). Use it only where text is handed to muda.
#[must_use]
pub fn escape_menu_text(text: &str) -> String {
    text.replace('&', "&&")
}

const DAEMON_ERROR_SUFFIX_MAX_CHARS: usize = 64;

/// Lifecycle status of the resident audio daemon, displayed separately from
/// the audio engine's [`TrayIconState`] (ADR 0174).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonLifecycleState {
    Running {
        pid: Option<u32>,
    },
    Stopped,
    Restarting,
    Embedded,
    Disconnected,
    Error {
        message: String,
    },
    /// Holds the lock but does not answer yet (root ADR 0260).
    Starting {
        pid: Option<u32>,
    },
    /// Connected, but without an answer for 3 seconds (root ADR 0243).
    NotResponding {
        pid: Option<u32>,
    },
}

impl DaemonLifecycleState {
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        matches!(
            self,
            Self::Running { .. }
                | Self::Embedded
                | Self::NotResponding { .. }
                | Self::Starting { .. }
        )
    }

    #[must_use]
    pub const fn can_restart(&self, runtime_mode: RuntimeMode) -> bool {
        matches!(runtime_mode, RuntimeMode::AttachedClient) && !matches!(self, Self::Restarting)
    }
}

/// Formats the single-line read-only daemon status row (max 64 chars for error suffix).
#[must_use]
pub fn format_daemon_status_row(state: &DaemonLifecycleState) -> String {
    match state {
        DaemonLifecycleState::Running { pid: Some(p) } => format!("Daemon: Running (PID {p})"),
        DaemonLifecycleState::Running { pid: None } => "Daemon: Running".to_string(),
        DaemonLifecycleState::Stopped => "Daemon: Stopped".to_string(),
        DaemonLifecycleState::Restarting => "Daemon: Restarting...".to_string(),
        DaemonLifecycleState::Embedded => "Daemon: Embedded".to_string(),
        DaemonLifecycleState::Disconnected => "Daemon: Disconnected".to_string(),
        DaemonLifecycleState::NotResponding { .. } => "Daemon: Not responding".to_string(),
        DaemonLifecycleState::Starting { .. } => "Daemon: Starting...".to_string(),
        DaemonLifecycleState::Error { message } => {
            let single_line = sanitize_single_line(message);
            if single_line.is_empty() {
                "Daemon: Error".to_string()
            } else {
                let truncated =
                    truncate_chars_with_ellipsis(&single_line, DAEMON_ERROR_SUFFIX_MAX_CHARS);
                format!("Daemon: Error: {truncated}")
            }
        }
    }
}

fn sanitize_single_line(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_was_newline = false;
    for ch in input.chars() {
        if ch == '\r' || ch == '\n' {
            if !last_was_newline {
                out.push(' ');
                last_was_newline = true;
            }
        } else {
            out.push(ch);
            last_was_newline = false;
        }
    }
    out.trim().to_string()
}

fn truncate_chars_with_ellipsis(input: &str, max_chars: usize) -> String {
    let count = input.chars().count();
    if count <= max_chars {
        return input.to_string();
    }
    if max_chars <= 3 {
        return ".".repeat(max_chars);
    }
    let mut out: String = input.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

/// Logical icon state for the OS menu bar / system tray (ADR 0164).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayIconState {
    Active,
    MasterBypassed,
    Recording,
    Degraded,
    Disconnected,
}

impl TrayIconState {
    pub const ALL: [Self; 5] = [
        Self::Active,
        Self::MasterBypassed,
        Self::Recording,
        Self::Degraded,
        Self::Disconnected,
    ];

    /// Resolves icon state with strict precedence:
    /// Disconnected > Degraded > Recording > MasterBypassed > Active.
    #[must_use]
    pub const fn from_inputs(inputs: TrayStatusInputs<'_>) -> Self {
        if !inputs.daemon_connected
            || matches!(
                inputs.daemon_lifecycle,
                DaemonLifecycleState::NotResponding { .. } | DaemonLifecycleState::Starting { .. }
            )
        {
            return Self::Disconnected;
        }
        let Some(status) = inputs.status else {
            return Self::Disconnected;
        };
        if !status.running {
            return Self::Disconnected;
        }
        if inputs.degraded {
            return Self::Degraded;
        }
        if status.recording_active {
            return Self::Recording;
        }
        if inputs.master_bypass {
            return Self::MasterBypassed;
        }
        Self::Active
    }

    #[must_use]
    pub const fn asset_rel_path(self) -> &'static str {
        match self {
            Self::Active => "assets/icons/tray-active.svg",
            Self::MasterBypassed => "assets/icons/tray-bypassed.svg",
            Self::Recording => "assets/icons/tray-recording.svg",
            Self::Degraded => "assets/icons/tray-degraded.svg",
            Self::Disconnected => "assets/icons/tray-disconnected.svg",
        }
    }

    #[must_use]
    pub const fn svg_bytes(self) -> &'static [u8] {
        match self {
            Self::Active => include_bytes!("../../../assets/icons/tray-active.svg"),
            Self::MasterBypassed => include_bytes!("../../../assets/icons/tray-bypassed.svg"),
            Self::Recording => include_bytes!("../../../assets/icons/tray-recording.svg"),
            Self::Degraded => include_bytes!("../../../assets/icons/tray-degraded.svg"),
            Self::Disconnected => include_bytes!("../../../assets/icons/tray-disconnected.svg"),
        }
    }

    /// Short lowercase identifier suitable for snapshot filenames.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::MasterBypassed => "bypassed",
            Self::Recording => "recording",
            Self::Degraded => "degraded",
            Self::Disconnected => "disconnected",
        }
    }

    /// Uppercase leading word rendered in the status header row.
    #[must_use]
    pub const fn status_word(self) -> &'static str {
        match self {
            Self::Active => "ACTIVE",
            Self::MasterBypassed => "BYPASSED",
            Self::Recording => "RECORDING",
            Self::Degraded => "DEGRADED",
            Self::Disconnected => "DISCONNECTED",
        }
    }

    /// Palette color token used on Windows and Linux RGBA rasterization.
    #[must_use]
    pub const fn tint_color_rgb(self) -> u32 {
        match self {
            Self::Active => ACCENT_GREEN,
            Self::MasterBypassed => ACCENT_AMBER,
            Self::Recording => ACCENT_RED,
            Self::Degraded => ACCENT_AMBER,
            Self::Disconnected => TEXT_MUTED,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TrayStatusInputs<'a> {
    pub daemon_connected: bool,
    pub daemon_lifecycle: &'a DaemonLifecycleState,
    pub degraded: bool,
    pub master_bypass: bool,
    pub os_muted: bool,
    pub window_visible: bool,
    pub tray_resident: bool,
    pub runtime_mode: RuntimeMode,
    pub status: Option<&'a AudioEngineStatus>,
    pub cpu_usage_pct: Option<f32>,
}

impl<'a> TrayStatusInputs<'a> {
    pub(crate) fn live_audio_status(self) -> Option<&'a AudioEngineStatus> {
        if self.daemon_connected
            && matches!(
                self.daemon_lifecycle,
                DaemonLifecycleState::Running { .. } | DaemonLifecycleState::Embedded
            )
        {
            self.status
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleMasterBypass,
    ToggleWindowVisibility,
    ToggleOsMute,
    RestartDaemon,
    OpenLogs,
    /// Replaces the GUI process while keeping the resident daemon (root ADR 0227).
    RestartGui,
    QuitGuiKeepDaemon,
    StopEngineAndQuit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayDispatchOutcome {
    None,
    SetWindowVisible(bool),
    EnterTrayResident,
    ShowWindowFromTray,
    ConfirmRestartWhileRecording,
    RestartDaemonStarted,
    ShowQuitConfirmation,
    QuitGuiKeepDaemon,
    StopEngineAndQuit,
    /// Launch the replacement GUI process and quit this one (root ADR 0227).
    RestartGui,
    /// Show the window holding the restart-GUI-while-recording confirmation (root ADR 0227).
    ShowGuiRestartConfirmation,
}

/// Restart-specific confirmation prompt state, decoupled from ADR 0175's quit dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartConfirmationState {
    pub recording_elapsed_ms: u64,
}

/// Recording of a daemon that does not answer any more, as far as the GUI knows (root ADR 0255).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastSeenRecording {
    Active {
        elapsed_ms: u64,
    },
    Inactive,
    /// The GUI has never received a `Status`.
    Unknown,
}

/// A daemon that did not exit, or does not answer (root ADR 0255).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemainingDaemon {
    pub pid: Option<u32>,
    /// `None` when `engine.state` does not describe it.
    pub identity: Option<ProcessIdentity>,
}

/// Prompt to end a daemon that did not exit when it was asked to (root ADR 0255).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForceRestartConfirmationState {
    pub daemon: RemainingDaemon,
    pub recording: LastSeenRecording,
}

impl ForceRestartConfirmationState {
    pub const TITLE: &'static str = "Force Restart Daemon?";
    pub const CANCEL_LABEL: &'static str = "Cancel";
    pub const PROCEED_LABEL: &'static str = "Force Restart";

    #[must_use]
    pub fn message(&self) -> String {
        let daemon = self.daemon.pid.map_or_else(
            || "The daemon".to_string(),
            |pid| format!("The daemon (PID {pid})"),
        );
        match self.recording {
            LastSeenRecording::Active { elapsed_ms } => {
                let seconds = elapsed_ms / 1000;
                format!(
                    "{daemon} did not stop. It was recording ({:02}:{:02}) when it last answered. Force Restart ends the daemon and the recording now. The file is kept, but up to about 5 seconds at its end can be missing. voxid record repair can recover part of them.",
                    seconds / 60,
                    seconds % 60
                )
            }
            LastSeenRecording::Inactive => format!(
                "{daemon} did not stop. Force Restart ends it now, and audio stops until the new daemon starts. If a recording started after the last answer, up to about 5 seconds at its end can be missing."
            ),
            LastSeenRecording::Unknown => format!(
                "{daemon} is running but does not answer. Force Restart ends it now. If it is recording, up to about 5 seconds at the end of the file can be missing."
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuSnapshot {
    pub icon_state: TrayIconState,
    pub header_label: String,
    pub latency_details: Option<[String; 8]>,
    pub daemon_status_label: String,
    pub master_bypass_checked: bool,
    pub os_mute_checked: bool,
    pub window_toggle_label: &'static str,
    pub restart_daemon_label: &'static str,
    pub restart_daemon_enabled: bool,
    pub open_logs_enabled: bool,
    pub quit_gui_enabled: bool,
    /// Whether `Restart GUI` is selectable (root ADR 0227, `I1`).
    pub restart_gui_enabled: bool,
}

/// Abstract OS tray backend so bidirectional sync can be tested without an OS tray (ADR 0164).
pub trait TrayBackend {
    fn apply_snapshot(&mut self, snapshot: &TrayMenuSnapshot);
    fn try_recv_action(&mut self) -> Option<TrayAction>;
}

/// Pure projection from engine/UI state to the tray menu snapshot.
#[must_use]
pub fn build_tray_menu_snapshot(inputs: TrayStatusInputs<'_>) -> TrayMenuSnapshot {
    build_tray_menu_snapshot_with_latency(inputs, inputs.live_audio_status())
}

pub(crate) fn build_tray_menu_snapshot_with_latency(
    inputs: TrayStatusInputs<'_>,
    latency_status: Option<&AudioEngineStatus>,
) -> TrayMenuSnapshot {
    let icon_state = TrayIconState::from_inputs(inputs);
    let header_label = format_tray_header_with_latency(
        icon_state,
        inputs.status,
        latency_status,
        inputs.cpu_usage_pct,
    );
    let latency_details = crate::cpu_usage::audio_latency_detail_rows(latency_status);
    let daemon_status_label = format_daemon_status_row(inputs.daemon_lifecycle);
    let window_toggle_label = if inputs.window_visible {
        TRAY_LABEL_HIDE_WINDOW
    } else {
        TRAY_LABEL_SHOW_WINDOW
    };
    let is_restarting = matches!(inputs.daemon_lifecycle, DaemonLifecycleState::Restarting);
    let restart_daemon_label = if is_restarting {
        TRAY_LABEL_RESTARTING_DAEMON
    } else {
        TRAY_LABEL_RESTART_DAEMON
    };
    let restart_daemon_enabled = inputs.daemon_lifecycle.can_restart(inputs.runtime_mode);
    let open_logs_enabled = inputs.runtime_mode != RuntimeMode::WasmInProcess;
    let quit_gui_enabled = inputs.daemon_connected
        && inputs.runtime_mode == RuntimeMode::AttachedClient
        && !is_restarting
        && !inputs.tray_resident;
    let restart_gui_enabled = inputs.runtime_mode == RuntimeMode::AttachedClient && !is_restarting;

    TrayMenuSnapshot {
        icon_state,
        header_label,
        latency_details,
        daemon_status_label,
        master_bypass_checked: inputs.master_bypass,
        os_mute_checked: inputs.os_muted,
        window_toggle_label,
        restart_daemon_label,
        restart_daemon_enabled,
        open_logs_enabled,
        quit_gui_enabled,
        restart_gui_enabled,
    }
}

/// Formats the single-line menu header with the daemon-estimated latency.
#[must_use]
pub fn format_tray_header(
    icon_state: TrayIconState,
    status: Option<&AudioEngineStatus>,
    cpu_usage_pct: Option<f32>,
) -> String {
    let latency_status = if icon_state == TrayIconState::Disconnected {
        None
    } else {
        status
    };
    format_tray_header_with_latency(icon_state, status, latency_status, cpu_usage_pct)
}

fn format_tray_header_with_latency(
    icon_state: TrayIconState,
    status: Option<&AudioEngineStatus>,
    latency_status: Option<&AudioEngineStatus>,
    cpu_usage_pct: Option<f32>,
) -> String {
    let word = icon_state.status_word();
    let latency = crate::cpu_usage::format_estimated_latency(latency_status);
    let base = match status {
        None => format!("{word} | -- kHz | --f | {latency}"),
        Some(st) => {
            let sr = format_sample_rate_khz(st.sample_rate_hz);
            format!("{word} | {sr} | {}f | {latency}", st.block_size_frames)
        }
    };
    match cpu_usage_pct.filter(|pct| pct.is_finite()) {
        Some(pct) => format!("{base} | CPU {pct:.1}%"),
        None => base,
    }
}

fn format_sample_rate_khz(sample_rate_hz: u32) -> String {
    if sample_rate_hz == 0 {
        "-- kHz".to_string()
    } else if sample_rate_hz.is_multiple_of(1_000) {
        format!("{} kHz", sample_rate_hz / 1_000)
    } else {
        format!("{:.1} kHz", f64::from(sample_rate_hz) / 1_000.0)
    }
}

/// Rasterizes a tray icon SVG to straight RGBA8 bytes.
/// When `template_alpha_only` is true (macOS), RGB channels are zeroed (black)
/// and state distinction relies solely on the alpha silhouette.
#[cfg(not(target_family = "wasm"))]
pub fn rasterize_tray_icon_rgba(
    state: TrayIconState,
    size_px: u32,
    template_alpha_only: bool,
) -> Result<Vec<u8>, String> {
    use resvg::tiny_skia::{Pixmap, Transform};
    use resvg::usvg::{Options, Tree};

    if size_px == 0 {
        return Err("tray icon size_px must be > 0".to_string());
    }
    let options = Options::default();
    let tree = Tree::from_data(state.svg_bytes(), &options)
        .map_err(|err| format!("failed to parse {}: {err}", state.asset_rel_path()))?;
    let svg_size = tree.size();
    let w = svg_size.width();
    let h = svg_size.height();
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return Err(format!("invalid SVG size in {}", state.asset_rel_path()));
    }
    let mut pixmap = Pixmap::new(size_px, size_px)
        .ok_or_else(|| format!("failed to allocate {size_px}x{size_px} pixmap"))?;
    let sx = size_px as f32 / w;
    let sy = size_px as f32 / h;
    let scale = sx.min(sy);
    let tx = (size_px as f32 - w * scale) * 0.5;
    let ty = (size_px as f32 - h * scale) * 0.5;
    let transform = Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let rgb = state.tint_color_rgb();
    let tr = ((rgb >> 16) & 0xff) as u8;
    let tg = ((rgb >> 8) & 0xff) as u8;
    let tb = (rgb & 0xff) as u8;

    let src = pixmap.data();
    let mut out = vec![0_u8; src.len()];
    for (dst_px, src_px) in out
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.as_chunks::<4>().0)
    {
        let a = src_px[3];
        if a == 0 {
            continue;
        }
        if template_alpha_only {
            dst_px[0] = 0;
            dst_px[1] = 0;
            dst_px[2] = 0;
            dst_px[3] = a;
        } else {
            dst_px[0] = tr;
            dst_px[1] = tg;
            dst_px[2] = tb;
            dst_px[3] = a;
        }
    }
    Ok(out)
}

#[cfg(target_family = "wasm")]
pub fn rasterize_tray_icon_rgba(
    _state: TrayIconState,
    _size_px: u32,
    _template_alpha_only: bool,
) -> Result<Vec<u8>, String> {
    Err("SVG tray rasterization is not supported on wasm32".to_string())
}

/// Maps a native menu item ID string to a [`TrayAction`].
#[must_use]
pub fn map_menu_id_to_action(id: &str) -> Option<TrayAction> {
    match id {
        TRAY_MENU_ID_TOGGLE_MASTER_BYPASS => Some(TrayAction::ToggleMasterBypass),
        TRAY_MENU_ID_TOGGLE_WINDOW => Some(TrayAction::ToggleWindowVisibility),
        TRAY_MENU_ID_TOGGLE_OS_MUTE => Some(TrayAction::ToggleOsMute),
        TRAY_MENU_ID_RESTART_DAEMON => Some(TrayAction::RestartDaemon),
        TRAY_MENU_ID_OPEN_LOGS => Some(TrayAction::OpenLogs),
        TRAY_MENU_ID_RESTART_GUI => Some(TrayAction::RestartGui),
        TRAY_MENU_ID_QUIT_GUI => Some(TrayAction::QuitGuiKeepDaemon),
        TRAY_MENU_ID_STOP_ENGINE_AND_QUIT => Some(TrayAction::StopEngineAndQuit),
        _ => None,
    }
}

/// Composites a straight RGBA8 icon over a solid RGB background color,
/// rendering template icons as black on light backgrounds and white on dark backgrounds.
#[cfg(not(target_family = "wasm"))]
#[must_use]
pub fn composite_rgba_on_bg(
    icon_rgba: &[u8],
    bg_rgb: u32,
    template_override_rgb: Option<u32>,
) -> Vec<u8> {
    let bg_r = f32::from(((bg_rgb >> 16) & 0xff) as u8);
    let bg_g = f32::from(((bg_rgb >> 8) & 0xff) as u8);
    let bg_b = f32::from((bg_rgb & 0xff) as u8);
    let mut out = vec![0_u8; icon_rgba.len()];
    for (dst, src) in out
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(icon_rgba.as_chunks::<4>().0)
    {
        let a = f32::from(src[3]) / 255.0;
        let (sr, sg, sb) = match template_override_rgb {
            Some(rgb) => (
                f32::from(((rgb >> 16) & 0xff) as u8),
                f32::from(((rgb >> 8) & 0xff) as u8),
                f32::from((rgb & 0xff) as u8),
            ),
            None => (f32::from(src[0]), f32::from(src[1]), f32::from(src[2])),
        };
        dst[0] = (sr * a + bg_r * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
        dst[1] = (sg * a + bg_g * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
        dst[2] = (sb * a + bg_b * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
        dst[3] = 255;
    }
    out
}

/// Encodes straight RGBA8 pixels to PNG bytes.
#[cfg(not(target_family = "wasm"))]
pub fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = width as usize * height as usize * 4;
    if rgba.len() != expected {
        return Err(format!(
            "RGBA buffer length mismatch: got {}, expected {expected}",
            rgba.len()
        ));
    }
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|err| format!("PNG header encode error: {err}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|err| format!("PNG data encode error: {err}"))?;
    }
    Ok(buf)
}

/// Renders a deterministic PNG contact sheet containing all 5 tray states in:
/// - Row 0: macOS template mode on light background (`#f5f7fa`, black silhouette)
/// - Row 1: macOS template mode on dark background (`#181c24`, white silhouette)
/// - Row 2: Windows/Linux tinted RGBA mode 32x32 on dark background (`#181c24`)
/// - Row 3: Windows/Linux tinted RGBA mode 24x24 on light background (`#f5f7fa`)
/// - Row 4: Windows/Linux tinted RGBA mode 16x16 on dark background (`#181c24`)
#[cfg(not(target_family = "wasm"))]
pub fn render_tray_contact_sheet_png() -> Result<(u32, u32, Vec<u8>), String> {
    const CELL: u32 = 64;
    const PAD: u32 = 8;
    const COLS: u32 = 5;
    const ROWS: u32 = 5;
    const LIGHT_BG: u32 = 0xf5f7fa;
    const DARK_BG: u32 = 0x181c24;
    const SHEET_BG: u32 = 0x0f172a;
    const BORDER_LIGHT: u32 = 0xcbd5e1;
    const BORDER_DARK: u32 = 0x334155;

    let width = PAD + COLS * (CELL + PAD);
    let height = PAD + ROWS * (CELL + PAD);
    let mut canvas = vec![0_u8; width as usize * height as usize * 4];
    fill_rect(&mut canvas, width, 0, 0, width, height, SHEET_BG);

    let row_specs: [(u32, u32, bool, Option<u32>, u32); 5] = [
        (32, LIGHT_BG, true, Some(0x111827), BORDER_LIGHT),
        (32, DARK_BG, true, Some(0xf8fafc), BORDER_DARK),
        (32, DARK_BG, false, None, BORDER_DARK),
        (24, LIGHT_BG, false, None, BORDER_LIGHT),
        (16, DARK_BG, false, None, BORDER_DARK),
    ];

    for (row_idx, (size_px, bg, template_only, fg_override, border)) in
        row_specs.into_iter().enumerate()
    {
        let cy = PAD + row_idx as u32 * (CELL + PAD);
        for (col_idx, state) in TrayIconState::ALL.into_iter().enumerate() {
            let cx = PAD + col_idx as u32 * (CELL + PAD);
            fill_rect(&mut canvas, width, cx, cy, CELL, CELL, border);
            fill_rect(&mut canvas, width, cx + 1, cy + 1, CELL - 2, CELL - 2, bg);
            let raw = rasterize_tray_icon_rgba(state, size_px, template_only)?;
            let comp = composite_rgba_on_bg(&raw, bg, fg_override);
            let ox = cx + (CELL - size_px) / 2;
            let oy = cy + (CELL - size_px) / 2;
            blit_rgba(&mut canvas, width, ox, oy, size_px, size_px, &comp);
        }
    }

    let png_bytes = encode_rgba_png(width, height, &canvas)?;
    Ok((width, height, png_bytes))
}

/// Writes deterministic tray snapshot artifacts (contact sheet PNG, per-state PNGs,
/// and menu layout text table) to `out_dir`.
#[cfg(not(target_family = "wasm"))]
pub fn write_tray_snapshot_bundle(
    out_dir: &std::path::Path,
) -> Result<Vec<std::path::PathBuf>, String> {
    std::fs::create_dir_all(out_dir)
        .map_err(|err| format!("failed to create {}: {err}", out_dir.display()))?;
    let mut written = Vec::new();

    let (_, _, sheet_png) = render_tray_contact_sheet_png()?;
    let sheet_path = out_dir.join("tray-contact-sheet.png");
    std::fs::write(&sheet_path, sheet_png)
        .map_err(|err| format!("failed to write {}: {err}", sheet_path.display()))?;
    written.push(sheet_path);

    for state in TrayIconState::ALL {
        for size_px in [16_u32, 24_u32, 32_u32] {
            let rgba = rasterize_tray_icon_rgba(state, size_px, false)?;
            let png_bytes = encode_rgba_png(size_px, size_px, &rgba)?;
            let path = out_dir.join(format!("tray-{}-{size_px}px.png", state.slug()));
            std::fs::write(&path, png_bytes)
                .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
            written.push(path);
        }
        let tpl = rasterize_tray_icon_rgba(state, 32, true)?;
        let light = composite_rgba_on_bg(&tpl, 0xf5f7fa, Some(0x111827));
        let dark = composite_rgba_on_bg(&tpl, 0x181c24, Some(0xf8fafc));
        for (variant, buf) in [("template-light", light), ("template-dark", dark)] {
            let png_bytes = encode_rgba_png(32, 32, &buf)?;
            let path = out_dir.join(format!("tray-{}-{variant}.png", state.slug()));
            std::fs::write(&path, png_bytes)
                .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
            written.push(path);
        }
    }

    let summary_text = format_tray_snapshot_summary_table();
    let summary_path = out_dir.join("tray-menu-snapshots.txt");
    std::fs::write(&summary_path, summary_text)
        .map_err(|err| format!("failed to write {}: {err}", summary_path.display()))?;
    written.push(summary_path);

    Ok(written)
}

/// Formats a deterministic text table describing the menu layout for all 5 tray states.
#[must_use]
pub fn format_tray_snapshot_summary_table() -> String {
    let base_status = AudioEngineStatus {
        running: true,
        sample_rate_hz: 48_000,
        block_size_frames: 64,
        estimated_latency_ms: 3.2,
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
    };

    let mut recording_status = base_status.clone();
    recording_status.recording_active = true;

    let running_state = DaemonLifecycleState::Running { pid: Some(1234) };
    let embedded_state = DaemonLifecycleState::Embedded;
    let disconnected_state = DaemonLifecycleState::Disconnected;

    let cases: [(&str, TrayStatusInputs<'_>); 5] = [
        (
            "active",
            TrayStatusInputs {
                daemon_connected: true,
                daemon_lifecycle: &running_state,
                degraded: false,
                master_bypass: false,
                os_muted: false,
                window_visible: true,
                tray_resident: false,
                runtime_mode: RuntimeMode::AttachedClient,
                status: Some(&base_status),
                cpu_usage_pct: Some(2.5),
            },
        ),
        (
            "bypassed",
            TrayStatusInputs {
                daemon_connected: true,
                daemon_lifecycle: &running_state,
                degraded: false,
                master_bypass: true,
                os_muted: false,
                window_visible: false,
                tray_resident: false,
                runtime_mode: RuntimeMode::AttachedClient,
                status: Some(&base_status),
                cpu_usage_pct: Some(2.5),
            },
        ),
        (
            "recording",
            TrayStatusInputs {
                daemon_connected: true,
                daemon_lifecycle: &running_state,
                degraded: false,
                master_bypass: false,
                os_muted: false,
                window_visible: true,
                tray_resident: false,
                runtime_mode: RuntimeMode::AttachedClient,
                status: Some(&recording_status),
                cpu_usage_pct: Some(4.1),
            },
        ),
        (
            "degraded",
            TrayStatusInputs {
                daemon_connected: true,
                daemon_lifecycle: &embedded_state,
                degraded: true,
                master_bypass: false,
                os_muted: true,
                window_visible: true,
                tray_resident: false,
                runtime_mode: RuntimeMode::AttachedClient,
                status: Some(&base_status),
                cpu_usage_pct: Some(6.0),
            },
        ),
        (
            "disconnected",
            TrayStatusInputs {
                daemon_connected: false,
                daemon_lifecycle: &disconnected_state,
                degraded: false,
                master_bypass: false,
                os_muted: false,
                window_visible: false,
                tray_resident: false,
                runtime_mode: RuntimeMode::AttachedClient,
                status: None,
                cpu_usage_pct: None,
            },
        ),
    ];

    let mut out = String::new();
    for (name, inputs) in cases {
        let snap = build_tray_menu_snapshot(inputs);
        out.push_str(&format!(
            "[{name}] state={:?} header=\"{}\" daemon=\"{}\" bypass={} os_mute={} window=\"{}\" restart=\"{}\" restart_enabled={} open_logs_enabled={} quit_gui_enabled={}\n",
            snap.icon_state,
            snap.header_label,
            snap.daemon_status_label,
            snap.master_bypass_checked,
            snap.os_mute_checked,
            snap.window_toggle_label,
            snap.restart_daemon_label,
            snap.restart_daemon_enabled,
            snap.open_logs_enabled,
            snap.quit_gui_enabled,
        ));
    }
    out
}

#[cfg(not(target_family = "wasm"))]
fn fill_rect(canvas: &mut [u8], canvas_w: u32, x: u32, y: u32, w: u32, h: u32, rgb: u32) {
    let r = ((rgb >> 16) & 0xff) as u8;
    let g = ((rgb >> 8) & 0xff) as u8;
    let b = (rgb & 0xff) as u8;
    for dy in 0..h {
        for dx in 0..w {
            let idx = ((y + dy) as usize * canvas_w as usize + (x + dx) as usize) * 4;
            canvas[idx] = r;
            canvas[idx + 1] = g;
            canvas[idx + 2] = b;
            canvas[idx + 3] = 255;
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn blit_rgba(
    canvas: &mut [u8],
    canvas_w: u32,
    ox: u32,
    oy: u32,
    src_w: u32,
    src_h: u32,
    src: &[u8],
) {
    for y in 0..src_h {
        for x in 0..src_w {
            let s_idx = (y as usize * src_w as usize + x as usize) * 4;
            let d_idx = ((oy + y) as usize * canvas_w as usize + (ox + x) as usize) * 4;
            canvas[d_idx..d_idx + 4].copy_from_slice(&src[s_idx..s_idx + 4]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(
        runtime_mode: RuntimeMode,
        daemon_lifecycle: &DaemonLifecycleState,
        daemon_connected: bool,
        tray_resident: bool,
    ) -> TrayStatusInputs<'_> {
        TrayStatusInputs {
            daemon_connected,
            daemon_lifecycle,
            degraded: false,
            master_bypass: false,
            os_muted: false,
            window_visible: !tray_resident,
            tray_resident,
            runtime_mode,
            status: None,
            cpu_usage_pct: None,
        }
    }

    fn restart_gui_enabled(
        runtime_mode: RuntimeMode,
        lifecycle: &DaemonLifecycleState,
        connected: bool,
        tray_resident: bool,
    ) -> bool {
        build_tray_menu_snapshot(inputs(runtime_mode, lifecycle, connected, tray_resident))
            .restart_gui_enabled
    }

    #[test]
    fn root_adr0227_i1_restart_gui_enabled_when_attached_and_running() {
        let running = DaemonLifecycleState::Running { pid: Some(42) };
        assert!(restart_gui_enabled(
            RuntimeMode::AttachedClient,
            &running,
            true,
            false
        ));
    }

    #[test]
    fn root_adr0227_i1_restart_gui_enabled_when_disconnected() {
        let disconnected = DaemonLifecycleState::Disconnected;
        assert!(restart_gui_enabled(
            RuntimeMode::AttachedClient,
            &disconnected,
            false,
            false
        ));
    }

    #[test]
    fn root_adr0227_i1_restart_gui_disabled_while_restarting() {
        let restarting = DaemonLifecycleState::Restarting;
        assert!(!restart_gui_enabled(
            RuntimeMode::AttachedClient,
            &restarting,
            false,
            false
        ));
    }

    #[test]
    fn root_adr0227_i1_restart_gui_enabled_when_tray_resident() {
        let running = DaemonLifecycleState::Running { pid: None };
        assert!(restart_gui_enabled(
            RuntimeMode::AttachedClient,
            &running,
            true,
            true
        ));
    }

    #[test]
    fn root_adr0227_i1_restart_gui_disabled_in_wasm_in_process() {
        let embedded = DaemonLifecycleState::Embedded;
        assert!(!restart_gui_enabled(
            RuntimeMode::WasmInProcess,
            &embedded,
            true,
            false
        ));
    }

    #[test]
    fn root_adr0227_i1_restart_gui_enabled_matches_formula_for_all_inputs() {
        let lifecycles = [
            DaemonLifecycleState::Running { pid: Some(1) },
            DaemonLifecycleState::Stopped,
            DaemonLifecycleState::Restarting,
            DaemonLifecycleState::Embedded,
            DaemonLifecycleState::Disconnected,
            DaemonLifecycleState::Error {
                message: "boom".to_string(),
            },
        ];
        let modes = [
            RuntimeMode::HeadlessDaemon,
            RuntimeMode::AttachedClient,
            RuntimeMode::WasmInProcess,
        ];
        for lifecycle in &lifecycles {
            for mode in modes {
                for connected in [false, true] {
                    for resident in [false, true] {
                        let expected = mode == RuntimeMode::AttachedClient
                            && !matches!(lifecycle, DaemonLifecycleState::Restarting);
                        assert_eq!(
                            restart_gui_enabled(mode, lifecycle, connected, resident),
                            expected,
                            "{mode:?} {lifecycle:?} connected={connected} resident={resident}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn root_adr0227_i2_restart_gui_menu_id_maps_to_action() {
        assert_eq!(
            map_menu_id_to_action(TRAY_MENU_ID_RESTART_GUI),
            Some(TrayAction::RestartGui)
        );
        assert_eq!(TRAY_MENU_ID_RESTART_GUI, "restart_gui");
        assert_eq!(TRAY_LABEL_RESTART_GUI, "Restart GUI");
    }
}
