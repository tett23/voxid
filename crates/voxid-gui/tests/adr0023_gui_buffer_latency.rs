use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use voxid::config::VoxidConfig;
use voxid_gui::bridge::GuiEngineBridge;

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = PathBuf::from("/tmp").join(format!(
        "vx23-{label}-{}-{}",
        std::process::id(),
        nanos % 1_000_000
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn adr0023_gui_bridge_respects_config_and_reinitializes_buffer_frames() {
    let dir = temp_dir("bridge");
    let config_path = dir.join("config.toml");
    let runtime_dir = dir.join("runtime");

    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 64;
    std::fs::write(&config_path, cfg.to_toml_string().expect("toml")).expect("write config");

    let mut bridge =
        GuiEngineBridge::startup_for_test(config_path.clone(), runtime_dir).expect("open bridge");
    assert_eq!(bridge.status().block_size_frames, 64);

    // Reject invalid non-power-of-two buffer size without mutating state.
    assert!(bridge.set_buffer_frames(100).is_err());
    assert_eq!(bridge.status().block_size_frames, 64);

    // Switch to 128 frames safely outside RT thread and persist.
    bridge.set_buffer_frames(128).expect("switch to 128");
    bridge.finish_background_commit_for_test().unwrap();
    let voxid::engine::IpcResponse::Status(updated) =
        bridge.send_ipc_request_for_test(voxid::engine::IpcRequest::Status)
    else {
        panic!("the daemon answers with its status");
    };
    assert_eq!(updated.block_size_frames, 128);

    let reloaded = VoxidConfig::from_toml_str(
        &std::fs::read_to_string(&config_path).expect("read persisted config"),
    )
    .expect("parse persisted config");
    assert_eq!(reloaded.audio.buffer_frames, 128);

    let _ = std::fs::remove_dir_all(&dir);
}
