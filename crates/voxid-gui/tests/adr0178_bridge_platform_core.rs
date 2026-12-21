#![cfg(not(target_arch = "wasm32"))]

use std::cell::Cell;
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
use voxid_gui::bridge::platform::wasm::WasmBridgePlatformAdapter;
use voxid_gui::bridge::platform::windows::{
    WindowsMicrophonePermissionProvider, WindowsSystemAudioPermissionProvider,
    WindowsSystemSettingsOpener,
};
use voxid_gui::bridge::platform::{
    BridgeCore, BridgePlatformAdapter, NativeBridgePlatformAdapter,
    preserves_daemon_and_os_mute_on_shutdown,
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
        RuntimeMode::AttachedClient,
        DaemonLifecycleState::Embedded,
        init_path.clone(),
        cfg.clone(),
        None,
    )
    .with_obs_warnings(vec!["startup-warning".to_string()]);
    assert_eq!(core.mode, RuntimeMode::AttachedClient);
    assert_eq!(core.daemon_lifecycle_state, DaemonLifecycleState::Embedded);
    assert_eq!(core.config_path, init_path);
    assert!(!core.pending_save);
    assert_eq!(core.config_save_count, 0);
    assert!(core.last_written_toml.is_none());
    assert!(!core.shut_down);
    assert_eq!(core.obs_warnings, vec!["startup-warning".to_string()]);
    assert!(core.runtime.is_none());

    // 2) Native AttachedClient (every OS, root ADR 0226): detaches, flushes config without
    //    stopping the daemon/runtime, preserves OS mute, and is idempotent.
    let att_dir = temp_dir("attached");
    let att_cfg = att_dir.join("config.toml");
    let mut att = BridgeCore::new(
        RuntimeMode::AttachedClient,
        DaemonLifecycleState::Running { pid: Some(777) },
        att_cfg.clone(),
        cfg.clone(),
        Some(new_runtime(&cfg, RuntimeMode::AttachedClient)),
    );
    att.pending_save = true;
    let detached = Cell::new(0);
    {
        let mut adapter = NativeBridgePlatformAdapter::default()
            .with_detach_hook(|_| detached.set(detached.get() + 1));
        att.shutdown_with(&mut adapter).expect("attached shutdown");
        // Second call must be a no-op (idempotent).
        att.shutdown_with(&mut adapter)
            .expect("attached shutdown idempotent");
    }
    assert_eq!(detached.get(), 1);
    assert!(
        att.runtime.as_ref().is_some_and(|rt| rt.status().running),
        "AttachedClient shutdown must keep daemon/runtime alive"
    );
    assert!(att.shut_down);
    assert_eq!(att.daemon_lifecycle_state, DaemonLifecycleState::Stopped);
    assert!(!att.pending_save);
    assert_eq!(att.config_save_count, 1);
    assert!(att.last_written_toml.is_some());
    assert!(
        att_cfg.exists(),
        "AttachedClient shutdown must flush config.toml"
    );
    assert!(preserves_daemon_and_os_mute_on_shutdown(
        RuntimeMode::AttachedClient
    ));
    assert!(!preserves_daemon_and_os_mute_on_shutdown(
        RuntimeMode::WasmInProcess
    ));

    // 3) WasmInProcess through the wasm and native adapters: stop runtime without writing to disk.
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
    let mut win_adapter = NativeBridgePlatformAdapter::default();
    win_wasm_core
        .shutdown_with(&mut win_adapter)
        .expect("windows wasm-mode shutdown");
    assert!(win_wasm_core.runtime.is_none());
    assert_eq!(win_wasm_core.config_save_count, 0);
    assert!(!win_wasm_cfg.exists());

    // 4) GuiEngineBridge::new_wasm exercises set_window_bounds & shutdown via BridgePlatformAdapter.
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

    // 5) Cleanup temp directories.
    for dir in [base_dir, att_dir, wasm_dir, win_wasm_dir] {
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
        RuntimeMode::AttachedClient,
        DaemonLifecycleState::Embedded,
        PathBuf::from("unused.toml"),
        cfg,
        None,
    );
    let dirty_count = Cell::new(0usize);
    let polled = Cell::new(false);
    let mut adapter = NativeBridgePlatformAdapter::default()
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
