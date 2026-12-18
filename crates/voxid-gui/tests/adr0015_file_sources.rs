//! Integration test for ADR 0015 A4: CLI & GuiEngineBridge control loop and one-shot sources.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{InputSourceKind, VoxidConfig};
use voxid::engine::IpcRequest;
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0015-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_test_wav(path: &Path) {
    let samples: [i16; 200] = [1000; 200];
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&48_000_u32.to_le_bytes());
    out.extend_from_slice(&(48_000_u32 * 4).to_le_bytes());
    out.extend_from_slice(&4_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    fs::write(path, out).unwrap();
}

#[test]
fn adr0015_a4_cli_and_gui_bridge_control_loop_and_oneshot_sources() {
    let dir = temp_dir("a4");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let bgm_wav = dir.join("bgm.wav");
    let sfx_wav = dir.join("sfx.wav");
    write_test_wav(&bgm_wav);
    write_test_wav(&sfx_wav);

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir.clone()).unwrap();
    bridge
        .add_file_audio_input(
            "bgm-main",
            "Stream BGM",
            InputSourceKind::LoopAudio,
            bgm_wav.to_string_lossy().as_ref(),
            true,
        )
        .unwrap();
    bridge
        .add_file_audio_input(
            "sfx-chime",
            "Alert Chime",
            InputSourceKind::OneShotAudio,
            sfx_wav.to_string_lossy().as_ref(),
            false,
        )
        .unwrap();

    // Control via GuiEngineBridge
    bridge.set_loop_playing("bgm-main", false).unwrap();
    bridge.set_loop_playing("bgm-main", true).unwrap();
    bridge.trigger_one_shot("sfx-chime").unwrap();
    bridge.stop_file_source("sfx-chime").unwrap();

    let saved = VoxidConfig::from_toml_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
    assert_eq!(saved.inputs.len(), 2);
    assert_eq!(saved.inputs[0].source_kind, InputSourceKind::LoopAudio);
    assert_eq!(saved.inputs[1].source_kind, InputSourceKind::OneShotAudio);

    // Control via IPC requests handled by bridge/server
    let resp = bridge.handle_ipc_request_for_test(IpcRequest::InputTrigger {
        id: "sfx-chime".to_string(),
    });
    assert!(matches!(resp, voxid::engine::IpcResponse::Ok));
    let resp = bridge.handle_ipc_request_for_test(IpcRequest::InputLoopPlay {
        id: "bgm-main".to_string(),
        playing: false,
    });
    assert!(matches!(resp, voxid::engine::IpcResponse::Ok));
    let resp = bridge.handle_ipc_request_for_test(IpcRequest::InputStop {
        id: "bgm-main".to_string(),
    });
    assert!(matches!(resp, voxid::engine::IpcResponse::Ok));

    // Also verify CLI binary parses `devices add --kind loop_audio` on a separate config
    let cli_cfg = dir.join("cli.toml");
    let voxid_bin = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("target/debug/voxid");
    if voxid_bin.exists() {
        let out = Command::new(&voxid_bin)
            .arg("--config")
            .arg(&cli_cfg)
            .args([
                "devices",
                "add",
                "--kind",
                "loop_audio",
                "--id",
                "bgm-cli",
                "--name",
                "CLI BGM",
                "--file",
                bgm_wav.to_str().unwrap(),
                "--auto-play",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "CLI failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
