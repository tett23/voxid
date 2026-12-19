#![cfg(not(target_arch = "wasm32"))]

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{VoxidConfig, WindowBoundsConfig};
use voxid::driver::{
    MicrophonePermission, MicrophonePermissionProvider, SystemAudioPermission,
    SystemAudioPermissionProvider, SystemSettingsOpener, SystemSettingsPane,
};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};
use voxid_gui::bridge::GuiEngineBridge;
use voxid_gui::bridge::platform::unix::UnixBridgePlatformAdapter;
use voxid_gui::bridge::platform::wasm::WasmBridgePlatformAdapter;
use voxid_gui::bridge::platform::windows::{
    WindowsBridgePlatformAdapter, WindowsMicrophonePermissionProvider,
    WindowsSystemAudioPermissionProvider, WindowsSystemSettingsOpener,
};
use voxid_gui::bridge::platform::{
    BridgeCore, BridgePlatformAdapter, preserves_daemon_and_os_mute_on_shutdown,
};
use voxid_gui::tray::DaemonLifecycleState;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0178-core-{label}-{}-{}",
        std::process::id(),
        n
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn new_runtime(cfg: &VoxidConfig, mode: RuntimeMode) -> AudioEngineRuntime {
    AudioEngineRuntime::new_in_process(cfg.clone(), mode).expect("in-process runtime")
}

#[test]
fn adr0178_i7_a6_bridge_core_shutdown_semantics() {
    // 1) BridgeCore single constructor initializes all required fields cleanly.
    let cfg = VoxidConfig::default().normalized();
    let base_dir = temp_dir("init");
    let init_path = base_dir.join("config.toml");
    let core = BridgeCore::new(
        RuntimeMode::EmbeddedInGui,
        DaemonLifecycleState::Embedded,
        init_path.clone(),
        cfg.clone(),
        None,
    )
    .with_obs_warnings(vec!["startup-warning".to_string()]);
    assert_eq!(core.mode, RuntimeMode::EmbeddedInGui);
    assert_eq!(core.daemon_lifecycle_state, DaemonLifecycleState::Embedded);
    assert_eq!(core.config_path, init_path);
    assert!(!core.pending_save);
    assert_eq!(core.config_save_count, 0);
    assert!(core.last_written_toml.is_none());
    assert!(!core.shut_down);
    assert_eq!(core.obs_warnings, vec!["startup-warning".to_string()]);
    assert!(core.runtime.is_none());

    // 2) Windows EmbeddedInGui: stops IO, stops runtime, releases resources, flushes config, idempotent.
    let win_emb_dir = temp_dir("win-embedded");
    let win_emb_cfg = win_emb_dir.join("config.toml");
    let mut win_emb = BridgeCore::new(
        RuntimeMode::EmbeddedInGui,
        DaemonLifecycleState::Embedded,
        win_emb_cfg.clone(),
        cfg.clone(),
        Some(new_runtime(&cfg, RuntimeMode::EmbeddedInGui)),
    );
    win_emb.pending_save = true;
    let events = RefCell::new(Vec::new());
    {
        let mut adapter = WindowsBridgePlatformAdapter::default().with_embedded_hooks(
            |c| {
                assert!(c.runtime.is_some());
                events.borrow_mut().push("stop_io");
            },
            |c| {
                assert!(c.runtime.is_none());
                events.borrow_mut().push("release_resources");
            },
        );
        win_emb
            .shutdown_with(&mut adapter)
            .expect("windows embedded shutdown");
        // Second call must be a no-op (idempotent).
        win_emb
            .shutdown_with(&mut adapter)
            .expect("windows embedded shutdown idempotent");
    }
    assert_eq!(events.into_inner(), vec!["stop_io", "release_resources"]);
    assert!(win_emb.runtime.is_none());
    assert!(win_emb.shut_down);
    assert_eq!(
        win_emb.daemon_lifecycle_state,
        DaemonLifecycleState::Stopped
    );
    assert!(!win_emb.pending_save);
    assert_eq!(win_emb.config_save_count, 1);
    assert!(win_emb.last_written_toml.is_some());
    assert!(
        win_emb_cfg.exists(),
        "Windows EmbeddedInGui shutdown must flush config.toml"
    );

    // 3) Windows AttachedClient: flushes config without stopping daemon/runtime and preserves OS mute.
    let win_att_dir = temp_dir("win-attached");
    let win_att_cfg = win_att_dir.join("config.toml");
    let mut win_att = BridgeCore::new(
        RuntimeMode::AttachedClient,
        DaemonLifecycleState::Running { pid: Some(4242) },
        win_att_cfg.clone(),
        cfg.clone(),
        Some(new_runtime(&cfg, RuntimeMode::EmbeddedInGui)),
    );
    win_att.pending_save = true;
    let mut stop_io_called = false;
    {
        let mut adapter = WindowsBridgePlatformAdapter::default()
            .with_embedded_hooks(|_| stop_io_called = true, |_| {});
        win_att
            .shutdown_with(&mut adapter)
            .expect("windows attached shutdown");
    }
    assert!(
        !stop_io_called,
        "AttachedClient must not run embedded IO stop hook"
    );
    assert!(
        win_att
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.status().running),
        "AttachedClient shutdown must keep daemon/runtime alive"
    );
    assert!(win_att.shut_down);
    assert_eq!(
        win_att.daemon_lifecycle_state,
        DaemonLifecycleState::Stopped
    );
    assert!(!win_att.pending_save);
    assert_eq!(win_att.config_save_count, 1);
    assert!(
        win_att_cfg.exists(),
        "Windows AttachedClient shutdown must flush config.toml"
    );
    assert!(preserves_daemon_and_os_mute_on_shutdown(
        RuntimeMode::AttachedClient
    ));
    assert!(!preserves_daemon_and_os_mute_on_shutdown(
        RuntimeMode::EmbeddedInGui
    ));
    assert!(!preserves_daemon_and_os_mute_on_shutdown(
        RuntimeMode::WasmInProcess
    ));

    // 4) Unix EmbeddedInGui & AttachedClient lifecycle parity.
    let unix_emb_dir = temp_dir("unix-embedded");
    let unix_emb_cfg = unix_emb_dir.join("config.toml");
    let mut unix_emb = BridgeCore::new(
        RuntimeMode::EmbeddedInGui,
        DaemonLifecycleState::Embedded,
        unix_emb_cfg.clone(),
        cfg.clone(),
        Some(new_runtime(&cfg, RuntimeMode::EmbeddedInGui)),
    );
    unix_emb.pending_save = true;
    let unix_events = RefCell::new(Vec::new());
    {
        let mut adapter = UnixBridgePlatformAdapter::default().with_embedded_hooks(
            |_| unix_events.borrow_mut().push("stop_io"),
            |_| unix_events.borrow_mut().push("release_ipc"),
        );
        unix_emb
            .shutdown_with(&mut adapter)
            .expect("unix embedded shutdown");
        unix_emb
            .shutdown_with(&mut adapter)
            .expect("unix embedded shutdown idempotent");
    }
    assert_eq!(unix_events.into_inner(), vec!["stop_io", "release_ipc"]);
    assert!(unix_emb.runtime.is_none());
    assert_eq!(unix_emb.config_save_count, 1);
    assert!(unix_emb_cfg.exists());

    let unix_att_dir = temp_dir("unix-attached");
    let unix_att_cfg = unix_att_dir.join("config.toml");
    let mut unix_att = BridgeCore::new(
        RuntimeMode::AttachedClient,
        DaemonLifecycleState::Running { pid: Some(777) },
        unix_att_cfg.clone(),
        cfg.clone(),
        Some(new_runtime(&cfg, RuntimeMode::EmbeddedInGui)),
    );
    unix_att.pending_save = true;
    let mut detached = false;
    {
        let mut adapter =
            UnixBridgePlatformAdapter::default().with_detach_hook(|_| detached = true);
        unix_att
            .shutdown_with(&mut adapter)
            .expect("unix attached shutdown");
    }
    assert!(detached);
    assert!(
        unix_att
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.status().running)
    );
    assert_eq!(unix_att.config_save_count, 1);
    assert!(unix_att_cfg.exists());

    // 5) WASM and Windows WasmInProcess: stop runtime without writing to disk.
    let wasm_dir = temp_dir("wasm");
    let wasm_cfg = wasm_dir.join("config.toml");
    let mut wasm_core = BridgeCore::new(
        RuntimeMode::WasmInProcess,
        DaemonLifecycleState::Embedded,
        wasm_cfg.clone(),
        cfg.clone(),
        Some(new_runtime(&cfg, RuntimeMode::WasmInProcess)),
    );
    wasm_core.pending_save = true;
    let mut wasm_adapter = WasmBridgePlatformAdapter;
    wasm_core
        .shutdown_with(&mut wasm_adapter)
        .expect("wasm shutdown");
    assert!(wasm_core.runtime.is_none());
    assert!(wasm_core.shut_down);
    assert_eq!(
        wasm_core.daemon_lifecycle_state,
        DaemonLifecycleState::Stopped
    );
    assert_eq!(wasm_core.config_save_count, 0);
    assert!(!wasm_cfg.exists());

    let win_wasm_dir = temp_dir("win-wasm");
    let win_wasm_cfg = win_wasm_dir.join("config.toml");
    let mut win_wasm_core = BridgeCore::new(
        RuntimeMode::WasmInProcess,
        DaemonLifecycleState::Embedded,
        win_wasm_cfg.clone(),
        cfg.clone(),
        Some(new_runtime(&cfg, RuntimeMode::WasmInProcess)),
    );
    win_wasm_core.pending_save = true;
    let mut win_adapter = WindowsBridgePlatformAdapter::default();
    win_wasm_core
        .shutdown_with(&mut win_adapter)
        .expect("windows wasm-mode shutdown");
    assert!(win_wasm_core.runtime.is_none());
    assert_eq!(win_wasm_core.config_save_count, 0);
    assert!(!win_wasm_cfg.exists());

    // 6) GuiEngineBridge::new_wasm exercises set_window_bounds & shutdown via BridgePlatformAdapter.
    let mut bridge = GuiEngineBridge::new_wasm(cfg).expect("new_wasm bridge");
    let bounds = WindowBoundsConfig {
        x: 100.0,
        y: 80.0,
        width: 1280.0,
        height: 800.0,
        display_uuid: None,
    };
    assert!(!bridge.pending_save());
    bridge
        .set_window_bounds(bounds.clone())
        .expect("set bounds");
    assert!(bridge.pending_save());
    assert_eq!(bridge.config().window_bounds.as_ref(), Some(&bounds));
    bridge.shutdown().expect("bridge shutdown");
    assert_eq!(
        bridge.daemon_lifecycle_state(),
        &DaemonLifecycleState::Stopped
    );
    assert!(bridge.runtime_config().is_none());
    assert_eq!(bridge.config_save_count(), 0);

    // 7) Cleanup temp directories.
    for dir in [
        base_dir,
        win_emb_dir,
        win_att_dir,
        unix_emb_dir,
        unix_att_dir,
        wasm_dir,
        win_wasm_dir,
    ] {
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn adr0178_i7_windows_typed_adapters_replace_wasm_noop_placeholders() {
    let mut mic = WindowsMicrophonePermissionProvider;
    assert_eq!(
        mic.authorization_status(),
        MicrophonePermission::NotApplicable
    );
    assert_eq!(mic.request_access(), MicrophonePermission::NotApplicable);

    let mut sys_audio = WindowsSystemAudioPermissionProvider;
    assert_eq!(
        sys_audio.authorization_status(),
        SystemAudioPermission::NotApplicable
    );
    assert_eq!(
        sys_audio.request_access(),
        SystemAudioPermission::NotApplicable
    );

    let mut opener = WindowsSystemSettingsOpener;
    for pane in [
        SystemSettingsPane::Microphone,
        SystemSettingsPane::ScreenAndSystemAudio,
    ] {
        let err = opener
            .open_pane(pane)
            .expect_err("Windows settings opener should return typed error");
        assert!(
            err.contains("Windows"),
            "expected Windows-typed error: {err}"
        );
        assert!(
            !err.contains("browser trial"),
            "Windows settings opener must not use WASM placeholder text: {err}"
        );
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bridge_dir = root.join("crates/voxid-gui/src/bridge");
    for entry in fs::read_dir(&bridge_dir).expect("read bridge dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let content = fs::read_to_string(&path).expect("read bridge module");
            assert!(
                !content.contains("WasmNoop"),
                "WasmNoop* placeholders must live only in bridge/platform/wasm.rs, not {}",
                path.display()
            );
        }
    }
    let win_rs = fs::read_to_string(root.join("crates/voxid-gui/src/bridge/platform/windows.rs"))
        .expect("read bridge/platform/windows.rs");
    assert!(
        win_rs.contains("WindowsDriverInstaller::from_env()")
            && win_rs.contains("Win32WindowsDriverProbe"),
        "Windows platform providers must preserve ADR 0191 installer and probe"
    );
    assert!(
        !win_rs.contains("WasmNoop"),
        "Windows platform module must not reference WasmNoop* placeholders"
    );
}

#[test]
fn adr0178_i7_platform_adapter_poll_and_bounds_hooks() {
    let cfg = VoxidConfig::default().normalized();
    let mut core = BridgeCore::new(
        RuntimeMode::EmbeddedInGui,
        DaemonLifecycleState::Embedded,
        PathBuf::from("unused.toml"),
        cfg,
        None,
    );
    let dirty_count = Cell::new(0usize);
    let polled = Cell::new(false);
    let mut adapter = UnixBridgePlatformAdapter::default()
        .with_dirty_hook(|_| dirty_count.set(dirty_count.get() + 1))
        .with_poll_hook(|_| {
            polled.set(true);
            true
        });
    let bounds = WindowBoundsConfig {
        x: 10.0,
        y: 20.0,
        width: 1000.0,
        height: 700.0,
        display_uuid: None,
    };
    core.set_window_bounds_with(&mut adapter, bounds.clone());
    assert_eq!(dirty_count.get(), 1);
    assert!(core.pending_save);
    // Identical bounds must not fire dirty hook again.
    core.set_window_bounds_with(&mut adapter, bounds);
    assert_eq!(dirty_count.get(), 1);
    assert!(core.poll_background_with(&mut adapter));
    assert!(polled.get());

    // Wasm adapter poll_background always returns false.
    let mut wasm_adapter = WasmBridgePlatformAdapter;
    assert!(!wasm_adapter.poll_background(&mut core));
}
