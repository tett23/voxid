//! Integration and conformance tests for ADR 0088:
//! Design Principle - Uninterrupted Waveform Continuity (I1..I3, A1..A3).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};

use gpui::AppContext as _;
use voxid::config::{
    AudioGraphConfig, DuckingTarget, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    InputDevice, NodePosition, OutputDevice, SidechainDuckingConfig, VoiceProfileConfig,
    VoiceTuningMode, VoxidConfig,
};
use voxid::driver::{
    GuiDriverInstallOutcome, GuiDriverInstaller, MicrophonePermission,
    MicrophonePermissionProvider, Platform, SystemAudioPermission, SystemAudioPermissionProvider,
    SystemSettingsOpener, SystemSettingsPane,
};
use voxid::edit;
use voxid::fs as vfs;
use voxid::ui_state::{ChannelId, WaveformBucket};
use voxid_gui::app::{VoiceCalibrationOutcome, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0088-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Allowed structural config callers in `crates/voxid-gui/src/bridge.rs` (ADR 0088).
const ALLOWED_STRUCTURAL_CALLERS: &[&str] = &[
    "poll_ipc",
    "add_ducking_rule",
    "update_ducking_rule",
    "remove_ducking_rule",
    "add_input_from_source",
    "add_output_from_target",
    "add_virtual_io_pair",
    "add_input_device",
    "add_file_audio_input",
    "add_file_audio_input_from_asset",
    "add_bgm_track_from_asset",
    "add_foley_loop_from_asset",
    "set_loop_audio_role",
    "add_se_queue_input",
    "add_se_button_from_asset",
    "apply_predecoded_se_button",
    "apply_structural_config_for_test",
    "set_file_playback_loop_enabled",
    "add_output_device",
    "remove_device",
    "add_group_with_kind",
    "remove_group",
    "rename_device",
    "rename_group",
    "assign_device_group",
    "reorder_channel",
    "reorder_input_channel",
    "set_system_audio_mute_direct",
    "switch_snapshot",
    "set_graph",
    "ensure_graph",
    "add_graph_node",
    "remove_graph_node",
    "add_graph_edge",
    "remove_graph_edge",
];

const LIVE_NON_STRUCTURAL_METHODS: &[&str] = &[
    "set_input_enabled",
    "set_input_bypass",
    "set_bus_enabled",
    "set_group_enabled",
    "set_graph_node_enabled",
    "set_graph_node_bypass",
    "set_graph_node_param",
    "set_ducking_rule_enabled",
    "switch_profile",
    "set_monitor_device",
];

fn non_test_prefix(src: &str) -> &str {
    src.split("\n#[cfg(test)]").next().unwrap_or(src)
}

/// Extracts the nearest enclosing function name `fn <name>` above `byte_offset`.
fn enclosing_fn_name(src: &str, byte_offset: usize) -> Option<String> {
    let prefix = &src[..byte_offset];
    for line in prefix.lines().rev() {
        let trimmed = line.trim();
        if let Some(after_fn) = trimmed
            .strip_prefix("pub fn ")
            .or_else(|| trimmed.strip_prefix("pub(crate) fn "))
            .or_else(|| trimmed.strip_prefix("pub async fn "))
            .or_else(|| trimmed.strip_prefix("fn "))
            .or_else(|| trimmed.strip_prefix("async fn "))
        {
            let name: String = after_fn
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

fn find_unapproved_structural_callers(src: &str, allowlist: &[&str]) -> Vec<(usize, String)> {
    let body = non_test_prefix(src);
    let mut violations = Vec::new();
    let needle = "apply_structural_config(";
    let mut start = 0;
    while let Some(rel) = body[start..].find(needle) {
        let abs = start + rel;
        let line_start = body[..abs].rfind('\n').map_or(0, |i| i + 1);
        let line = &body[line_start..body[abs..].find('\n').map_or(body.len(), |i| abs + i)];
        let trimmed = line.trim();
        // Skip function definition itself and comments.
        if !trimmed.starts_with("fn ") && !trimmed.starts_with("//") {
            let mut fn_name =
                enclosing_fn_name(body, abs).unwrap_or_else(|| "<unknown>".to_string());
            if fn_name == "handle_embedded_ipc" {
                fn_name = "poll_ipc".to_string();
            }
            if !allowlist.contains(&fn_name.as_str()) {
                let line_no = body[..abs].bytes().filter(|b| *b == b'\n').count() + 1;
                violations.push((line_no, fn_name));
            }
        }
        start = abs + needle.len();
    }
    violations
}

/// Checks if `byte_offset` lies inside a `std::thread::spawn` closure or a `wasm32`-only block.
fn is_inside_spawn_or_wasm_fallback(src: &str, byte_offset: usize) -> bool {
    let prefix = &src[..byte_offset];
    // Walk back a small window (up to 40 lines) for `std::thread::spawn` or `target_family = "wasm"`
    let recent_lines: Vec<&str> = prefix.lines().rev().take(40).collect();
    let mut brace_depth = 0isize;
    for line in recent_lines {
        let trimmed = line.trim();
        for ch in trimmed.chars().rev() {
            match ch {
                '}' => brace_depth += 1,
                '{' => brace_depth -= 1,
                _ => {}
            }
        }
        if brace_depth < 0
            && (trimmed.contains("std::thread::spawn")
                || trimmed.contains("target_family = \"wasm\""))
        {
            return true;
        }
    }
    false
}

fn find_sync_blocking_violations(file_name: &str, src: &str) -> Vec<String> {
    let body = non_test_prefix(src);
    let mut violations = Vec::new();
    let lines: Vec<&str> = body.lines().collect();

    let mut byte_offsets = Vec::with_capacity(lines.len());
    let mut offset = 0usize;
    for line in &lines {
        byte_offsets.push(offset);
        offset += line.len() + 1;
    }

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        let line_no = idx + 1;
        let line_offset = byte_offsets[idx];
        let fn_name = enclosing_fn_name(body, line_offset).unwrap_or_default();

        if fn_name.ends_with("_for_test") {
            continue;
        }

        // 1. Synchronous Command::output() / Command::status() on main thread
        if trimmed.contains("Command::new(") && !is_inside_spawn_or_wasm_fallback(body, line_offset)
        {
            let window = lines[idx..(idx + 10).min(lines.len())].join("\n");
            if window.contains(".output()") || window.contains(".status()") {
                violations.push(format!(
                    "{file_name}:{line_no} ({fn_name}): synchronous Command::output/status outside worker thread"
                ));
            }
        }

        // 2. Synchronous calibrate_speaker_baseline on UI / main thread
        if trimmed.contains("calibrate_speaker_baseline(")
            && fn_name != "calibrate_voice_conversion_node"
            && !is_inside_spawn_or_wasm_fallback(body, line_offset)
        {
            violations.push(format!(
                "{file_name}:{line_no} ({fn_name}): synchronous calibrate_speaker_baseline outside worker thread"
            ));
        }

        // 3. Synchronous AudioIoDriver::stop / driver.stop( outside structural/shutdown/worker
        if (trimmed.contains("AudioIoDriver::stop(") || trimmed.contains("driver.stop("))
            && fn_name != "apply_structural_config"
            && fn_name != "apply_structural_config_impl"
            && fn_name != "shutdown"
            // Temporary exclusion for `set_buffer_frames` until ADR 0087 merges.
            && fn_name != "set_buffer_frames"
            && !is_inside_spawn_or_wasm_fallback(body, line_offset)
        {
            violations.push(format!(
                "{file_name}:{line_no} ({fn_name}): synchronous AudioIoDriver::stop outside structural/shutdown/worker"
            ));
        }
    }

    violations
}

fn read_dir_rs_sources(
    dir: &std::path::Path,
    root: &std::path::Path,
    out: &mut Vec<(String, String)>,
) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("read src dir")
        .map(|e| e.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            read_dir_rs_sources(&path, root, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs")
            && path.file_name().and_then(|n| n.to_str()) != Some("tests.rs")
        {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, fs::read_to_string(&path).expect("read rs file")));
        }
    }
}

#[test]
fn adr0088_i1_a1_no_sync_blocking_in_gui_sources() {
    let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    for subdir in ["app", "node_editor", "bridge"] {
        read_dir_rs_sources(&src_dir.join(subdir), &src_dir, &mut files);
    }

    let mut all = Vec::new();
    for (rel, src) in &files {
        all.extend(find_sync_blocking_violations(rel, src));
    }

    assert!(
        all.is_empty(),
        "found main-thread blocking violations:\n{}",
        all.join("\n")
    );
}

#[test]
fn adr0088_i1_i3_a1_structural_config_callers_match_allowlist() {
    let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut bridge_files = Vec::new();
    read_dir_rs_sources(&src_dir.join("bridge"), &src_dir, &mut bridge_files);
    let combined: String = bridge_files.iter().map(|(_, s)| format!("{s}\n")).collect();
    let bridge_src = combined.as_str();

    for method in LIVE_NON_STRUCTURAL_METHODS {
        assert!(
            !ALLOWED_STRUCTURAL_CALLERS.contains(method),
            "live method `{method}` must never be in ALLOWED_STRUCTURAL_CALLERS"
        );
    }

    let violations = find_unapproved_structural_callers(bridge_src, ALLOWED_STRUCTURAL_CALLERS);
    assert!(
        violations.is_empty(),
        "unapproved `apply_structural_config` callers in bridge.rs: {violations:?}"
    );

    // Boundary check (I1, I3): 28 allowed callers pass; a 29th unapproved caller must fail.
    let virtual_ok = "fn set_graph(&mut self) {\n    self.apply_structural_config(next);\n}";
    assert!(find_unapproved_structural_callers(virtual_ok, ALLOWED_STRUCTURAL_CALLERS).is_empty());

    let virtual_bad =
        "fn accidental_live_toggle(&mut self) {\n    self.apply_structural_config(next);\n}";
    let bad_found = find_unapproved_structural_callers(virtual_bad, ALLOWED_STRUCTURAL_CALLERS);
    assert_eq!(bad_found.len(), 1);
    assert_eq!(bad_found[0].1, "accidental_live_toggle");
}

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    x: f32,
    y: f32,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

fn edge_cfg(from: &str, to: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to.to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    }
}

fn sample_live_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("bgm", "BGM"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.ducking.push(SidechainDuckingConfig::new(
        "duck-a",
        "in-1",
        DuckingTarget::Input("bgm".to_string()),
    ));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 80.0),
            node_cfg("vc-1", GraphNodeKind::VoiceConversion, None, 200.0, 80.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 400.0, 80.0),
        ],
        edges: vec![edge_cfg("n-in", "vc-1"), edge_cfg("vc-1", "n-out")],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn sample_bucket(channel_id: ChannelId, seq: u64) -> WaveformBucket {
    WaveformBucket {
        channel_id,
        seq,
        peak_l_linear: 0.35,
        peak_r_linear: 0.30,
        rms_l_linear: 0.20,
        rms_r_linear: 0.18,
        true_peak_dbtp: -9.0,
        lufs_momentary: -14.0,
        clipped: false,
    }
}

fn make_profile(id: &str) -> VoiceProfileConfig {
    edit::create_voice_profile(id, Some(id), VoiceTuningMode::Manual).unwrap()
}

#[gpui::test]
fn adr0088_i2_a2_live_operations_keep_waveform_flowing(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("live-flow");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    let mut cfg = sample_live_config();
    let prof_a = make_profile("prof-a");
    let prof_b = make_profile("prof-b");
    vfs::save_profile(&cfg_path, &prof_a).unwrap();
    vfs::save_profile(&cfg_path, &prof_b).unwrap();
    cfg.active_profile = Some("prof-a".to_string());
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let app = cx
        .new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir));

    app.update(cx, |this, _cx| {
        let ch0 = ChannelId(0);
        let saves_before = this.config_save_count();
        let swaps_before = this
            .bridge_for_test()
            .unwrap()
            .structural_graph_swap_count();
        let mut seq = 1u64;

        let mut push_and_tick = |app: &mut VoxidApp| -> usize {
            assert!(app.push_waveform_bucket_for_test(sample_bucket(ch0, seq)));
            seq += 1;
            assert!(app.tick_ui());
            app.state.histories.get(&ch0).map_or(0, |h| h.buckets.len())
        };

        let mut prev_len = push_and_tick(this);
        assert!(prev_len >= 1);

        // 1. Input enable / bypass toggles
        this.bridge_mut()
            .unwrap()
            .set_input_enabled(ch0, false)
            .unwrap();
        let len = push_and_tick(this);
        assert!(len > prev_len);
        prev_len = len;

        this.bridge_mut()
            .unwrap()
            .set_input_bypass(ch0, true)
            .unwrap();
        let len = push_and_tick(this);
        assert!(len > prev_len);
        prev_len = len;

        // 2. Continuous graph node parameter updates
        for step in 0..10 {
            this.bridge_mut()
                .unwrap()
                .set_graph_node_param(
                    "vc-1",
                    "pitch_semitones",
                    toml::Value::Float(f64::from(step) * 0.5),
                )
                .unwrap();
            let len = push_and_tick(this);
            assert!(len > prev_len);
            prev_len = len;
        }

        // 3. Ducking rule toggle
        this.bridge_mut()
            .unwrap()
            .set_ducking_rule_enabled("duck-a", false)
            .unwrap();
        let len = push_and_tick(this);
        assert!(len > prev_len);
        prev_len = len;

        // 4. Voice profile switch
        this.bridge_mut().unwrap().switch_profile("prof-b").unwrap();
        let len = push_and_tick(this);
        assert!(len > prev_len);

        assert_eq!(
            this.bridge_for_test()
                .unwrap()
                .structural_graph_swap_count(),
            swaps_before,
            "live non-structural operations must not increment structural_graph_swap_count()"
        );

        // 5. Monitor device switch (non-blocking)
        this.bridge_mut()
            .unwrap()
            .set_monitor_device(Some("Built-in Output".to_string()))
            .unwrap();
        let len_after_mon = push_and_tick(this);
        assert!(len_after_mon > len);

        assert_eq!(this.config_save_count(), saves_before);
        assert!(this.bridge_mut().unwrap().pending_save());
    });

    let _ = fs::remove_dir_all(&dir);
}

struct MockMicProvider;
impl MicrophonePermissionProvider for MockMicProvider {
    fn authorization_status(&self) -> MicrophonePermission {
        MicrophonePermission::Authorized
    }
    fn request_access(&mut self) -> MicrophonePermission {
        MicrophonePermission::Authorized
    }
}

struct MockSysAudioProvider;
impl SystemAudioPermissionProvider for MockSysAudioProvider {
    fn authorization_status(&self) -> SystemAudioPermission {
        SystemAudioPermission::Authorized
    }
    fn request_access(&mut self) -> SystemAudioPermission {
        SystemAudioPermission::Authorized
    }
}

struct MockSettingsOpener;
impl SystemSettingsOpener for MockSettingsOpener {
    fn open_pane(&mut self, _pane: SystemSettingsPane) -> Result<(), String> {
        Ok(())
    }
}

struct AsyncMockDriverInstaller {
    spawn_calls: Arc<AtomicUsize>,
    rx: Option<mpsc::Receiver<GuiDriverInstallOutcome>>,
}

impl GuiDriverInstaller for AsyncMockDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome {
        GuiDriverInstallOutcome::Failed("sync fallback must not be called".to_string())
    }
    fn spawn_install(&mut self) -> Option<mpsc::Receiver<GuiDriverInstallOutcome>> {
        self.spawn_calls.fetch_add(1, Ordering::SeqCst);
        self.rx.take()
    }
}

#[gpui::test]
fn adr0088_i2_a2_async_background_tasks_do_not_stall_tick_ui(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("async-tasks");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    let hal_dir = dir.join("hal");
    fs::create_dir_all(&rt_dir).unwrap();
    fs::create_dir_all(&hal_dir).unwrap();
    vfs::save_config(&cfg_path, &sample_live_config()).unwrap();

    let (tx_drv, rx_drv) = mpsc::channel();
    let spawn_calls = Arc::new(AtomicUsize::new(0));
    let installer = AsyncMockDriverInstaller {
        spawn_calls: Arc::clone(&spawn_calls),
        rx: Some(rx_drv),
    };

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _cx| {
        this.bridge_mut().unwrap().set_preflight_environment(
            Platform::MacOs,
            hal_dir,
            Box::new(MockMicProvider),
            Box::new(MockSysAudioProvider),
            Box::new(installer),
            Box::new(MockSettingsOpener),
        );
        this.refresh_preflight();

        let ch0 = ChannelId(0);
        let mut seq = 1u64;
        let base_len = this
            .state
            .histories
            .get(&ch0)
            .map_or(0, |h| h.buckets.len());

        // 1. Driver install in progress: tick_ui continues accumulating waveform buckets.
        this.handle_install_or_update_driver();
        assert!(this.is_driver_install_in_progress());
        assert_eq!(spawn_calls.load(Ordering::SeqCst), 1);

        for _ in 0..3 {
            assert!(this.push_waveform_bucket_for_test(sample_bucket(ch0, seq)));
            seq += 1;
            assert!(this.tick_ui());
        }
        let len_during_driver = this.state.histories.get(&ch0).unwrap().buckets.len();
        assert!(len_during_driver >= base_len + 3);

        tx_drv.send(GuiDriverInstallOutcome::Cancelled).unwrap();
        assert!(this.tick_loading());
        assert!(!this.is_driver_install_in_progress());

        // 2. Voice calibration in progress: tick_ui continues accumulating waveform buckets.
        let (tx_cal, rx_cal) = mpsc::channel::<VoiceCalibrationOutcome>();
        this.inject_voice_calibration_rx_for_test("vc-1".to_string(), rx_cal);
        assert!(this.is_voice_calibration_in_progress());

        let before_cal = this.state.histories.get(&ch0).unwrap().buckets.len();
        for _ in 0..3 {
            assert!(this.push_waveform_bucket_for_test(sample_bucket(ch0, seq)));
            seq += 1;
            assert!(this.tick_ui());
        }
        let after_cal = this.state.histories.get(&ch0).unwrap().buckets.len();
        assert!(after_cal >= before_cal + 3);

        tx_cal
            .send(VoiceCalibrationOutcome {
                node_id: "vc-1".to_string(),
                result: Ok(voxid::config::SpeakerBaseline {
                    f0_median_hz: 170.0,
                    f0_iqr_hz: 10.0,
                    formant_ratios: [1.0, 1.0, 1.0],
                    sample_duration_ms: 3000,
                }),
            })
            .unwrap();
        assert!(this.tick_loading());
        assert!(!this.is_voice_calibration_in_progress());

        // 3. Recording folder picker in progress: tick_ui continues, completion updates recording_dir_input.
        let (tx_dir, rx_dir) = mpsc::channel::<Option<String>>();
        this.inject_recording_folder_picker_rx_for_test(rx_dir);
        assert!(this.is_recording_folder_picker_in_progress());

        let before_dir = this.state.histories.get(&ch0).unwrap().buckets.len();
        for _ in 0..2 {
            assert!(this.push_waveform_bucket_for_test(sample_bucket(ch0, seq)));
            seq += 1;
            assert!(this.tick_ui());
        }
        let after_dir = this.state.histories.get(&ch0).unwrap().buckets.len();
        assert!(after_dir >= before_dir + 2);

        tx_dir
            .send(Some("/tmp/voxid-recordings".to_string()))
            .unwrap();
        assert!(this.tick_loading());
        assert!(!this.is_recording_folder_picker_in_progress());
        assert_eq!(this.recording_dir_input, "/tmp/voxid-recordings");
    });

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0088_i3_a3_docs_contain_waveform_continuity_principle() {
    let specs = include_str!("../../../docs/specifications.md");
    let mockups = include_str!("../../../docs/mockups/README.md");

    for (name, doc) in [
        ("docs/specifications.md", specs),
        ("docs/mockups/README.md", mockups),
    ] {
        assert!(
            doc.contains("0088-design-principle-uninterrupted-waveform-continuity.md"),
            "{name} must link to ADR 0088"
        );
        assert!(
            doc.contains("波形非停止原則") || doc.contains("33 ms"),
            "{name} must describe the Waveform Continuity Principle"
        );
    }
}
