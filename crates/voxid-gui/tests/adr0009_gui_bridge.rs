use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{InputDevice, InputSoloMode, VoxidConfig};
use voxid::engine::{
    AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, RuntimeLock, RuntimeMode,
    engine_endpoint, lock_file_path, socket_file_path,
};
use voxid::fs as vfs;
use voxid::ui_state::ChannelId;
use voxid_gui::bridge::{GuiEngineBridge, config_pan_to_ui_pan, ui_pan_to_config_pan};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0009-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        id: "mic-1".to_string(),
        name: "Mic 1".to_string(),
        enabled: true,
        source_kind: voxid::config::InputSourceKind::Virtual,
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
    cfg
}

#[test]
fn adr0009_i1_a1_gui_startup_selects_attached_or_embedded_mode() {
    let dir_embedded = temp_dir("embedded");
    let cfg_path_embedded = dir_embedded.join("config.toml");
    let rt_dir_embedded = dir_embedded.join("run");

    let mut bridge =
        GuiEngineBridge::startup_for_test(cfg_path_embedded, rt_dir_embedded.clone()).unwrap();
    assert_eq!(bridge.mode(), RuntimeMode::AttachedClient);
    assert!(lock_file_path(&rt_dir_embedded).exists());
    // Windows uses a named pipe instead.
    #[cfg(unix)]
    assert!(socket_file_path(&rt_dir_embedded).exists());
    bridge.shutdown().unwrap();

    // Now simulate an already running headless daemon holding lock and socket.
    let dir_attached = temp_dir("attached");
    let cfg_path_attached = dir_attached.join("config.toml");
    let rt_dir_attached = dir_attached.join("run");
    let cfg = sample_config();
    vfs::save_config(&cfg_path_attached, &cfg).unwrap();

    let _daemon_lock = RuntimeLock::acquire(&rt_dir_attached).unwrap();
    let sock_path = engine_endpoint(&rt_dir_attached);
    let server = IpcServer::bind(&sock_path).unwrap();
    let runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let status = runtime.status();

    let handle = std::thread::spawn(move || {
        let mut served = 0usize;
        while served < 2 {
            served += server
                .poll(|req| match req {
                    IpcRequest::Status => IpcResponse::Status(status.clone()),
                    IpcRequest::GetConfig => IpcResponse::Config(cfg.clone()),
                    _ => IpcResponse::Ok,
                })
                .unwrap_or(0);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });

    let mut attached =
        GuiEngineBridge::startup_for_test(cfg_path_attached, rt_dir_attached.clone()).unwrap();
    assert_eq!(attached.mode(), RuntimeMode::AttachedClient);
    assert_eq!(attached.config().inputs.len(), 1);
    attached.shutdown().unwrap();

    handle.join().unwrap();
}

#[test]
fn adr0009_i2_a2_bridge_wires_commands_and_preserves_config_on_error() {
    let dir = temp_dir("bridge-cmd");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let cfg = sample_config();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();

    // Valid gain update
    bridge.set_input_gain_db(ChannelId(0), -6.5).unwrap();
    assert!((bridge.config().inputs[0].gain_db - (-6.5)).abs() < 1e-5);

    // Invalid structural operation: duplicate device id
    let before_cfg = bridge.config().clone();
    let before_disk = fs::read_to_string(&cfg_path).unwrap();
    let err = bridge.add_input_device("mic-1", "Duplicate Mic");
    assert!(err.is_err());
    assert_eq!(bridge.config(), &before_cfg);
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), before_disk);

    // Invalid structural operation: remove non-existent device
    let err = bridge.remove_device("nonexistent-id");
    assert!(err.is_err());
    assert_eq!(bridge.config(), &before_cfg);

    bridge.shutdown().unwrap();
}

#[test]
fn adr0009_i3_pan_scale_conversion_clamps_and_roundtrips() {
    assert!((ui_pan_to_config_pan(-1.5) - (-100.0)).abs() < 1e-5);
    assert!((config_pan_to_ui_pan(-150.0) - (-1.0)).abs() < 1e-5);

    for &ui in &[-1.0_f32, -0.5, 0.0, 0.35, 1.0] {
        let cfg = ui_pan_to_config_pan(ui);
        let back = config_pan_to_ui_pan(cfg);
        assert!((back - ui).abs() <= 1e-5, "ui={ui} cfg={cfg} back={back}");
    }
}

#[test]
fn adr0009_i8_a1_graceful_shutdown_flushes_config_and_releases_lock() {
    let dir = temp_dir("shutdown");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let cfg = sample_config();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir.clone()).unwrap();
    bridge.set_input_gain_db(ChannelId(0), 3.25).unwrap();
    // Shutdown immediately before 5s debounce timer expires
    bridge.shutdown().unwrap();

    let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert!((saved.inputs[0].gain_db - 3.25).abs() < 1e-5);
    assert!(!lock_file_path(&rt_dir).exists());
    assert!(!socket_file_path(&rt_dir).exists());
}

#[test]
fn dynamic_io_management_multiple_virtual_outputs_and_routing() {
    let dir = temp_dir("dynamic-io");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    let mut state = voxid::ui_state::VoxidShellState::new(
        voxid::ui_state::SnapshotId("default".to_string()),
        vec![voxid::ui_state::SnapshotId("default".to_string())],
        voxid::ui_state::AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 256,
            estimated_latency_ms: 5.33,
            latency_metrics: Default::default(),
            clock_mode: Default::default(),
            howling_mode: Default::default(),
            howling_tripped: false,
            current_attenuation_db: 0.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            recording_start_path: None,
            recording_error: None,
            config_revision: 0,
        },
    );
    let mut monitors = std::collections::HashMap::new();

    // Empty config yields zero mock channels/groups.
    bridge.sync_into_shell_state(&mut state, &mut monitors);
    assert!(state.channels.is_empty());
    assert!(state.groups.is_empty());

    // Add 2 inputs and 4 virtual outputs dynamically.
    for i in 1..=2 {
        let (id, name) = bridge.next_unique_input_id();
        assert!(!id.is_empty());
        bridge.add_input_device(&id, &format!("Mic {i}")).unwrap();
        let _ = name;
    }
    for i in 1..=4 {
        let (id, name) = bridge.next_unique_output_id();
        assert!(!id.is_empty());
        bridge
            .add_output_device(&id, &format!("Virtual Out {i}"))
            .unwrap();
        let _ = name;
    }
    bridge.sync_into_shell_state(&mut state, &mut monitors);
    assert_eq!(bridge.config().inputs.len(), 2);
    assert_eq!(bridge.config().outputs.len(), 4);
    assert_eq!(state.channels.len(), 6);

    // Route input 0 -> output 1, 3 and input 1 -> output 2, 3.
    bridge
        .set_send(
            ChannelId(0),
            voxid::ui_state::BusId(1),
            0.0,
            voxid::ui_state::PrePostMode::PostFader,
            true,
        )
        .unwrap();
    bridge
        .set_send(
            ChannelId(0),
            voxid::ui_state::BusId(3),
            -3.0,
            voxid::ui_state::PrePostMode::PreFader,
            true,
        )
        .unwrap();
    bridge
        .set_send(
            ChannelId(1),
            voxid::ui_state::BusId(2),
            0.0,
            voxid::ui_state::PrePostMode::PostFader,
            true,
        )
        .unwrap();
    bridge
        .set_send(
            ChannelId(1),
            voxid::ui_state::BusId(3),
            0.0,
            voxid::ui_state::PrePostMode::PostFader,
            true,
        )
        .unwrap();
    bridge.sync_into_shell_state(&mut state, &mut monitors);

    let ch0 = state.channel(ChannelId(0)).unwrap();
    assert_eq!(ch0.bus_sends.len(), 2);
    assert!(ch0.bus_sends.iter().any(|s| s.bus_id.0 == 1 && s.enabled));
    assert!(ch0.bus_sends.iter().any(|s| s.bus_id.0 == 3 && s.enabled));

    // Remove virtual output 1 via channel_config_id.
    let out1_cid = ChannelId(voxid_gui::bridge::OUTPUT_CHANNEL_ID_OFFSET + 1);
    let out1_id = bridge.channel_config_id(out1_cid).unwrap();
    bridge.remove_device(&out1_id).unwrap();
    bridge.sync_into_shell_state(&mut state, &mut monitors);

    assert_eq!(bridge.config().outputs.len(), 3);
    assert_eq!(state.channels.len(), 5);
    let ch0_after = state.channel(ChannelId(0)).unwrap();
    assert_eq!(ch0_after.bus_sends.len(), 1);

    bridge.shutdown().unwrap();
}
