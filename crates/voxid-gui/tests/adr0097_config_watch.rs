//! Integration and conformance tests for ADR 0097:
//! OS-native `config.toml` watching and non-blocking GUI reload (I1..I4, A1..A5).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui::AppContext as _;
use voxid::config::{InputDevice, OutputDevice, UiLayoutConfig, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::{CenterPaneMode, SidebarTab, Timebase, WaveformScope};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::{
    CONFIG_WATCH_DEBOUNCE, ConfigReloadOutcome, ConfigWatchEvent, GuiEngineBridge,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0097-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.normalized()
}

#[gpui::test]
fn adr0097_i1_a1_a5_os_watcher_handles_atomic_rename_without_polling_thread(
    cx: &mut gpui::TestAppContext,
) {
    // A5: `notify` must only be declared under non-wasm dependencies, never in wasm32.
    let gui_cargo = include_str!("../Cargo.toml");
    let non_wasm_section = gui_cargo
        .split("[target.'cfg(not(target_family = \"wasm\"))'.dependencies]")
        .nth(1)
        .and_then(|s| {
            s.split("[target.'cfg(target_family = \"wasm\")'.dependencies]")
                .next()
        })
        .expect("non-wasm dependencies section must exist");
    let wasm_section = gui_cargo
        .split("[target.'cfg(target_family = \"wasm\")'.dependencies]")
        .nth(1)
        .and_then(|s| s.split("[dev-dependencies]").next())
        .expect("wasm dependencies section must exist");
    assert!(
        non_wasm_section.contains("notify.workspace = true"),
        "notify must be in non-wasm dependencies"
    );
    assert!(
        !wasm_section.contains("notify"),
        "notify must not be in wasm dependencies"
    );

    // I1: no custom polling loop calling `modified()` in `crates/voxid-gui/src/`.
    fn collect_dir_sources(dir: &std::path::Path, out: &mut String) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                collect_dir_sources(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs")
                && path.file_name().and_then(|n| n.to_str()) != Some("tests.rs")
            {
                out.push_str(&fs::read_to_string(&path).unwrap());
                out.push('\n');
            }
        }
    }
    let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut bridge_src = String::new();
    let mut app_src = String::new();
    collect_dir_sources(&src_dir.join("bridge"), &mut bridge_src);
    collect_dir_sources(&src_dir.join("app"), &mut app_src);
    assert!(
        !bridge_src.contains(".modified()") && !app_src.contains(".modified()"),
        "must not poll file mtime with .modified()"
    );
    assert!(
        bridge_src.contains("notify::recommended_watcher")
            && bridge_src.contains("RecursiveMode::NonRecursive"),
        "must use notify::RecommendedWatcher with RecursiveMode::NonRecursive"
    );

    let dir = temp_dir("w");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let app = cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    app.update(cx, |this, _cx| {
        assert!(
            this.bridge_for_test().is_some(),
            "bridge startup failed: {:?}",
            this.last_error
        );
    });

    // 1. Direct write to config.toml -> wait for OS watcher + 150 ms debounce -> applied.
    let mut cfg_direct = sample_config();
    cfg_direct.ui_layout.graph_zoom = 1.45;
    let toml_direct = cfg_direct.to_toml_string().unwrap();
    fs::write(&cfg_path, toml_direct).unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        std::thread::sleep(Duration::from_millis(40));
        let mut applied = false;
        app.update(cx, |this, _cx| {
            let _ = this.tick_loading();
            if (this.layout().graph_zoom() - 1.45).abs() < 1e-4 {
                applied = true;
            }
        });
        if applied {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for OS watcher to reload direct write"
        );
    }

    // 2. Atomic rename write (temp file -> rename over config.toml) -> detected & applied.
    let mut cfg_rename = cfg_direct;
    cfg_rename.ui_layout.graph_zoom = 1.75;
    cfg_rename.ui_layout.center_pane_mode = CenterPaneMode::Split;
    let tmp_path = dir.join("config.toml.tmp-external");
    fs::write(&tmp_path, cfg_rename.to_toml_string().unwrap()).unwrap();
    fs::rename(&tmp_path, &cfg_path).unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        std::thread::sleep(Duration::from_millis(40));
        let mut applied = false;
        app.update(cx, |this, _cx| {
            let _ = this.tick_loading();
            if (this.layout().graph_zoom() - 1.75).abs() < 1e-4
                && this.state.center_pane_mode == CenterPaneMode::Split
            {
                applied = true;
            }
        });
        if applied {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for OS watcher to reload atomic rename"
        );
    }

    app.update(cx, |this, _cx| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
}

#[test]
fn adr0097_i2_a2_self_write_is_ignored_without_reload_loop() {
    let dir = temp_dir("sw");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), dir).unwrap();
    let (tx, rx) = mpsc::channel();
    bridge.inject_config_watch_rx_for_test(rx);

    let mut next_layout = UiLayoutConfig {
        graph_zoom: 1.6,
        ..bridge.config().ui_layout.clone()
    };
    bridge.set_ui_layout(next_layout.clone());
    bridge.flush_pending_save().unwrap();
    let saves_after_flush = bridge.config_save_count();
    assert!(saves_after_flush >= 1);

    let written = fs::read_to_string(&cfg_path).unwrap();
    assert_eq!(
        bridge.apply_external_config_str(&written),
        ConfigReloadOutcome::Ignored
    );
    assert_eq!(bridge.config_save_count(), saves_after_flush);
    assert!((bridge.config().ui_layout.graph_zoom - 1.6).abs() < 1e-4);

    // Also test save_config_now + watcher event through poll_config_watch().
    next_layout.graph_zoom = 1.8;
    bridge.set_ui_layout(next_layout);
    bridge.save_config_now().unwrap();
    let saves_after_now = bridge.config_save_count();

    tx.send(ConfigWatchEvent::PathModified).unwrap();
    // Before debounce elapses, poll_config_watch returns None.
    assert_eq!(bridge.poll_config_watch(), None);
    std::thread::sleep(CONFIG_WATCH_DEBOUNCE + Duration::from_millis(30));
    assert_eq!(
        bridge.poll_config_watch(),
        Some(ConfigReloadOutcome::Ignored)
    );
    assert_eq!(bridge.config_save_count(), saves_after_now);
    assert!((bridge.config().ui_layout.graph_zoom - 1.8).abs() < 1e-4);

    let _ = bridge.shutdown();
}

#[gpui::test]
fn adr0097_i3_a3_invalid_toml_preserves_state_and_recovers(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("inv");
    let cfg_path = dir.join("config.toml");
    let mut initial = sample_config();
    initial.ui_layout.graph_zoom = 1.25;
    save_config(&cfg_path, &initial).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir));

    app.update(cx, |this, _cx| {
        assert!(
            this.bridge_for_test().is_some(),
            "bridge startup failed: {:?}",
            this.last_error
        );
        assert_eq!(this.last_error, None);
        assert!((this.layout().graph_zoom() - 1.25).abs() < 1e-4);

        // Inject broken TOML -> Rejected, last_error is Some, existing config preserved.
        let outcome = this.apply_external_config_str_for_test("schema_version = [broken");
        assert!(matches!(outcome, ConfigReloadOutcome::Rejected(_)));
        assert!(this.last_error.is_some());
        assert!((this.layout().graph_zoom() - 1.25).abs() < 1e-4);
        assert_eq!(this.state.channels.len(), 2);

        // Inject invalid config (validation error: unknown schema_version) -> still Rejected.
        let outcome = this.apply_external_config_str_for_test("schema_version = 999\n");
        assert!(matches!(outcome, ConfigReloadOutcome::Rejected(_)));
        assert!(this.last_error.is_some());
        assert!((this.layout().graph_zoom() - 1.25).abs() < 1e-4);

        // Recover with valid TOML -> Applied, last_error cleared, new state applied.
        let mut recovered = sample_config();
        recovered.ui_layout.graph_zoom = 1.55;
        let outcome = this.apply_external_config_str_for_test(&recovered.to_toml_string().unwrap());
        assert_eq!(
            outcome,
            ConfigReloadOutcome::Applied {
                ui_layout_changed: true
            }
        );
        assert_eq!(this.last_error, None);
        assert!((this.layout().graph_zoom() - 1.55).abs() < 1e-4);

        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
}

#[gpui::test]
fn adr0097_i4_a4_ui_layout_and_legacy_migration_reload(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("lay");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir));

    app.update(cx, |this, _cx| {
        assert!(
            this.bridge_for_test().is_some(),
            "bridge startup failed: {:?}",
            this.last_error
        );
        let saves_before = this.bridge_for_test().unwrap().config_save_count();

        // 1. UI layout only change: updates VoxidApp state without writing back to disk.
        let mut layout_cfg = sample_config();
        layout_cfg.ui_layout.graph_zoom = 1.5;
        layout_cfg.ui_layout.graph_pan_x = 120.0;
        layout_cfg.ui_layout.graph_pan_y = -45.0;
        layout_cfg.ui_layout.center_pane_mode = CenterPaneMode::NodeEditor;
        layout_cfg.ui_layout.right_pane_collapsed = false;
        layout_cfg.ui_layout.sidebar_tab = SidebarTab::Assets;
        layout_cfg.ui_layout.waveform_scope = WaveformScope::EnabledOnly;
        layout_cfg.ui_layout.timebase = Timebase::Sec10;

        let outcome =
            this.apply_external_config_str_for_test(&layout_cfg.to_toml_string().unwrap());
        assert_eq!(
            outcome,
            ConfigReloadOutcome::Applied {
                ui_layout_changed: true
            }
        );
        assert!((this.layout().graph_zoom() - 1.5).abs() < 1e-4);
        assert!((this.layout().graph_pan().0 - 120.0).abs() < 1e-4);
        assert!((this.layout().graph_pan().1 - (-45.0)).abs() < 1e-4);
        assert_eq!(this.state.center_pane_mode, CenterPaneMode::NodeEditor);
        assert!(!this.state.right_pane_collapsed);
        assert_eq!(this.layout().sidebar_tab(), SidebarTab::Assets);
        assert_eq!(this.state.waveform_scope, WaveformScope::EnabledOnly);
        assert_eq!(this.state.timebase, Timebase::Sec10);
        assert_eq!(
            this.bridge_for_test().unwrap().config_save_count(),
            saves_before,
            "external reload must not write back to disk"
        );

        // Waveform loop tick continues to run cleanly.
        let _ = this.tick_ui();

        // 2. Legacy ADR 0061 node_groups containing an Input node + direct member edge:
        // must migrate per ADR 0095 and sync into VoxidShellState without disk overwrite.
        let legacy_toml = format!(
            "{}\n{}",
            sample_config().to_toml_string().unwrap(),
            r#"
[graph]
[[graph.nodes]]
id = "in-mic-1"
kind = "input"
device_id = "mic-1"
enabled = true
position = { x = 32.0, y = 32.0 }

[[graph.nodes]]
id = "gain-1"
kind = "gain_pan"
enabled = true
position = { x = 240.0, y = 32.0 }

[[graph.nodes]]
id = "out-main"
kind = "output"
device_id = "main"
enabled = true
position = { x = 480.0, y = 32.0 }

[[graph.node_groups]]
id = "grp-legacy"
name = "Legacy Group"
node_ids = ["in-mic-1", "gain-1"]
enabled = true
position = { x = 100.0, y = 32.0 }

[[graph.edges]]
from = { node_id = "in-mic-1", port = "out" }
to = { node_id = "gain-1", port = "in" }
enabled = true

[[graph.edges]]
from = { node_id = "gain-1", port = "out" }
to = { node_id = "out-main", port = "in" }
enabled = true
"#
        );
        // The GUI takes over what the daemon read from the file (root ADR 0241).
        fs::write(&cfg_path, &legacy_toml).unwrap();
        let outcome = this.apply_external_config_str_for_test(&legacy_toml);
        assert!(
            matches!(outcome, ConfigReloadOutcome::Applied { .. }),
            "expected Applied, got {outcome:?}"
        );
        assert_eq!(this.last_error, None);
        let graph = this
            .bridge_for_test()
            .unwrap()
            .config()
            .graph
            .as_ref()
            .expect("migrated graph must exist");
        let grp = graph
            .node_groups
            .iter()
            .find(|g| g.id == "grp-legacy")
            .expect("legacy group must be preserved");
        assert_eq!(grp.node_ids, vec!["gain-1".to_string()]);
        assert_eq!(
            this.bridge_for_test().unwrap().config_save_count(),
            saves_before,
            "legacy migration reload must not overwrite config.toml"
        );

        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
}
