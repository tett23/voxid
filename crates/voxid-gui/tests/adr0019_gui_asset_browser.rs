//! Integration tests for ADR 0019: Asset Browser, Drop-to-Input, Loop Toggle, and Node Editor Drop.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, InputDevice, InputSourceKind, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid_gui::bridge::GuiEngineBridge;
use voxid_gui::node_editor::place_or_move_channel_node_at;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0019-gui-{label}-{}-{n}",
        std::process::id()
    ));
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
fn adr0211_i2_i4_a2_adr0019_i3_a3_drop_asset_maps_category_to_input_kind_and_group() {
    let dir = temp_dir("i3");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let bgm_wav = dir.join("bgm.wav");
    let sfx_wav = dir.join("sfx.wav");
    let rec_wav = dir.join("rec.wav");
    write_test_wav(&bgm_wav);
    write_test_wav(&sfx_wav);
    write_test_wav(&rec_wav);

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    bridge.add_group("g1", "Soundboard").unwrap();

    let bgm_entry = AudioAssetEntry {
        id: "asset-bgm".to_string(),
        name: "Battle BGM".to_string(),
        path: bgm_wav.to_string_lossy().to_string(),
        category: AudioAssetCategory::Bgm,
        is_manual: false,
    };
    let sfx_entry = AudioAssetEntry {
        id: "asset-sfx".to_string(),
        name: "Hit SFX".to_string(),
        path: sfx_wav.to_string_lossy().to_string(),
        category: AudioAssetCategory::Sfx,
        is_manual: false,
    };
    let rec_entry = AudioAssetEntry {
        id: "asset-rec".to_string(),
        name: "Voice Take".to_string(),
        path: rec_wav.to_string_lossy().to_string(),
        category: AudioAssetCategory::Recorded,
        is_manual: false,
    };

    let bgm_id = bridge
        .add_file_audio_input_from_asset(&bgm_entry, None, None)
        .unwrap();
    let sfx_id = bridge
        .add_file_audio_input_from_asset(&sfx_entry, Some("g1"), None)
        .unwrap();
    let rec_id = bridge
        .add_file_audio_input_from_asset(&rec_entry, Some("g1"), None)
        .unwrap();

    let saved = VoxidConfig::from_toml_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
    let bgm_dev = saved.inputs.iter().find(|d| d.id == bgm_id).unwrap();
    assert_eq!(bgm_dev.source_kind, InputSourceKind::LoopAudio);
    assert!(bgm_dev.audio_file.as_ref().unwrap().auto_play);

    let sfx_dev = saved.inputs.iter().find(|d| d.id == sfx_id).unwrap();
    assert_eq!(sfx_dev.source_kind, InputSourceKind::OneShotAudio);
    assert!(!sfx_dev.audio_file.as_ref().unwrap().auto_play);

    let rec_dev = saved.inputs.iter().find(|d| d.id == rec_id).unwrap();
    assert_eq!(rec_dev.source_kind, InputSourceKind::LoopAudio);
    assert!(rec_dev.audio_file.as_ref().unwrap().auto_play);

    let grp = saved.groups.iter().find(|g| g.id == "g1").unwrap();
    assert!(grp.member_ids.contains(&sfx_id));
    assert!(grp.member_ids.contains(&rec_id));

    // Toggle loop disabled on recorded input (root ADR 0211)
    bridge
        .set_file_playback_loop_enabled(&rec_id, false)
        .unwrap();
    let saved_after = VoxidConfig::from_toml_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
    let rec_after = saved_after.inputs.iter().find(|d| d.id == rec_id).unwrap();
    assert_eq!(rec_after.source_kind, InputSourceKind::OneShotAudio);
    assert!(!rec_after.audio_file.as_ref().unwrap().auto_play);

    // Toggle loop back enabled on recorded input
    bridge
        .set_file_playback_loop_enabled(&rec_id, true)
        .unwrap();
    let saved_back = VoxidConfig::from_toml_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
    let rec_back = saved_back.inputs.iter().find(|d| d.id == rec_id).unwrap();
    assert_eq!(rec_back.source_kind, InputSourceKind::LoopAudio);
    assert!(rec_back.audio_file.as_ref().unwrap().auto_play);

    // Loop play / stop command succeeds
    bridge.set_loop_playing(&bgm_id, true).unwrap();
    bridge.set_loop_playing(&bgm_id, false).unwrap();
}

#[test]
fn adr0019_i4_manual_asset_rejects_empty_path_and_invalid_wav_isolates_fault() {
    let dir = temp_dir("i4");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let valid_wav = dir.join("valid.wav");
    let corrupt_wav = dir.join("corrupt.wav");
    write_test_wav(&valid_wav);
    fs::write(&corrupt_wav, b"NOT_A_WAV").unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    let valid_entry = AudioAssetEntry {
        id: "asset-valid".to_string(),
        name: "Valid BGM".to_string(),
        path: valid_wav.to_string_lossy().to_string(),
        category: AudioAssetCategory::Bgm,
        is_manual: false,
    };
    bridge
        .add_file_audio_input_from_asset(&valid_entry, None, None)
        .unwrap();

    let before_cfg = bridge.config().clone();
    let before_toml = fs::read_to_string(&cfg_path).unwrap();

    // Empty / whitespace-only path must fail without changing config
    assert!(
        bridge
            .register_manual_asset("Bad", "", AudioAssetCategory::Bgm)
            .is_err()
    );
    assert!(
        bridge
            .register_manual_asset("Bad", "   ", AudioAssetCategory::Sfx)
            .is_err()
    );
    assert_eq!(bridge.config(), &before_cfg);
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), before_toml);

    // Corrupt WAV drop must fail without changing config or stopping existing channels
    let corrupt_entry = AudioAssetEntry {
        id: "asset-corrupt".to_string(),
        name: "Corrupt".to_string(),
        path: corrupt_wav.to_string_lossy().to_string(),
        category: AudioAssetCategory::Bgm,
        is_manual: false,
    };
    assert!(
        bridge
            .add_file_audio_input_from_asset(&corrupt_entry, None, None)
            .is_err()
    );
    assert_eq!(bridge.config(), &before_cfg);
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), before_toml);

    // Missing WAV drop must also fail cleanly
    let missing_entry = AudioAssetEntry {
        id: "asset-missing".to_string(),
        name: "Missing".to_string(),
        path: dir.join("missing.wav").to_string_lossy().to_string(),
        category: AudioAssetCategory::Sfx,
        is_manual: false,
    };
    assert!(
        bridge
            .add_file_audio_input_from_asset(&missing_entry, None, None)
            .is_err()
    );
    assert_eq!(bridge.config(), &before_cfg);
}

#[test]
fn adr0019_node_editor_drop_input_output_and_asset_places_node_at_coords() {
    let dir = temp_dir("node-drop");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();

    // Drop input channel onto node editor canvas at (240, 160)
    let in_node_id = place_or_move_channel_node_at(
        &mut bridge,
        "in-1",
        true,
        NodePosition { x: 240.0, y: 160.0 },
    )
    .unwrap();
    assert_eq!(in_node_id, "in-in-1");

    // Drop output channel onto node editor canvas at (620, 200)
    let out_node_id = place_or_move_channel_node_at(
        &mut bridge,
        "out-1",
        false,
        NodePosition { x: 620.0, y: 200.0 },
    )
    .unwrap();
    assert_eq!(out_node_id, "out-out-1");

    bridge.flush_debounced_save().unwrap();
    let saved = VoxidConfig::from_toml_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
    let graph = saved.graph.as_ref().unwrap();
    let in_node = graph.nodes.iter().find(|n| n.id == "in-in-1").unwrap();
    assert_eq!(in_node.position, NodePosition { x: 240.0, y: 160.0 });
    let out_node = graph.nodes.iter().find(|n| n.id == "out-out-1").unwrap();
    assert_eq!(out_node.position, NodePosition { x: 620.0, y: 200.0 });
}
