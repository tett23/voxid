//! Integration test for ADR 0015 A4: CLI & GuiEngineBridge control loop and one-shot sources.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{AudioAssetCategory, InputSourceKind, VoxidConfig};
use voxid::edit::TrackDeck;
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
fn adr0015_a4_cli_and_gui_bridge_control_deck_tracks() {
    let dir = temp_dir("a4");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let bgm_wav = dir.join("bgm.wav");
    let rain_wav = dir.join("rain.wav");
    write_test_wav(&bgm_wav);
    write_test_wav(&rain_wav);
    let entry = |name: &str, path: &Path, category| AudioAssetEntry {
        id: name.to_string(),
        name: name.to_string(),
        path: path.to_string_lossy().to_string(),
        category,
        is_manual: false,
    };

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir.clone()).unwrap();
    let bgm_id = bridge
        .add_track_from_asset(
            &entry("Stream BGM", &bgm_wav, AudioAssetCategory::Bgm),
            TrackDeck::Bgm,
        )
        .unwrap();
    let rain_id = bridge
        .add_track_from_asset(
            &entry("Rain", &rain_wav, AudioAssetCategory::Recorded),
            TrackDeck::Foley,
        )
        .unwrap();
    bridge.finish_background_commit_for_test().unwrap();

    // Control via GuiEngineBridge
    bridge.bgm_play(Some(&bgm_id), None, None).unwrap();
    bridge.bgm_stop(None, None).unwrap();
    bridge.foley_play(&rain_id, true).unwrap();
    bridge.foley_play(&rain_id, false).unwrap();
    assert!(bridge.foley_play("missing", true).is_err());

    bridge.flush_pending_save().unwrap();
    let saved = VoxidConfig::from_toml_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
    assert_eq!(
        saved
            .inputs
            .iter()
            .map(|d| d.source_kind)
            .collect::<Vec<_>>(),
        vec![InputSourceKind::BgmDeck, InputSourceKind::FoleyLoops]
    );
    assert_eq!(saved.bgm_deck.tracks.len(), 1);
    assert_eq!(saved.foley_loops.tracks.len(), 1);

    // Control via IPC requests handled by bridge/server
    for playing in [true, false] {
        let resp = bridge.send_ipc_request_for_test(IpcRequest::FoleyPlay {
            track_id: rain_id.clone(),
            playing,
        });
        assert!(matches!(resp, voxid::engine::IpcResponse::Ok));
    }

    // Also verify the CLI binary adds a track on a separate config
    let cli_cfg = dir.join("cli.toml");
    let voxid_bin = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("target/debug/voxid");
    if voxid_bin.exists() {
        let out = Command::new(&voxid_bin)
            // Keep the CLI away from the resident daemon (root ADR 0224).
            .env_remove("VOXID_CONFIG")
            .env("HOME", dir.join("home"))
            .env("VOXID_RUNTIME_DIR", dir.join("rt-cli"))
            .env("VOXID_SERVICE_COMMAND_LOG", dir.join("service.log"))
            .arg("--config")
            .arg(&cli_cfg)
            .args([
                "bgm",
                "add-track",
                "--name",
                "CLI BGM",
                "--file",
                bgm_wav.to_str().unwrap(),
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
