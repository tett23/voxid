//! Unit and integration tests for root ADR 0167:
//! Multiple configuration profiles management and declarative switching.

#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    AudioGraphConfig, AudioSettings, BgmDeckConfig, ConfigProfile, GraphEdgeConfig,
    GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice, LocalBridgeConfig, NodePosition,
    ObsSceneBinding, ObsWebSocketConfig, OutputDevice, RecordingConfig, RecordingTarget,
    UiLayoutConfig, ValidationError, VoxidConfig, WindowBoundsConfig, is_valid_config_profile_id,
    merge_config_profile, validate_obs_websocket_config,
};
#[cfg(feature = "ipc")]
use voxid::config::{MixerSnapshot, SCHEMA_VERSION, VoiceProfileConfig};
#[cfg(feature = "ipc")]
use voxid::engine::apply_obs_scene_binding_with_config_profile;
use voxid::engine::{
    AudioEngineRuntime, EngineReconciler, ReconcilePlan, RuntimeMode,
    commit_config_on_runtime_with_crossfade,
};
use voxid::fs as vfs;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn lock(config_path: &std::path::Path) -> vfs::ConfigLock {
    vfs::ConfigLock::acquire(config_path, vfs::CONFIG_LOCK_WAIT).unwrap()
}

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0167-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig {
        audio: AudioSettings {
            sample_rate: 48_000,
            buffer_frames: 256,
            ..Default::default()
        },
        inputs: vec![InputDevice::new("mic", "Mic")],
        outputs: vec![OutputDevice::new("main", "Main")],
        monitor_device: Some("Built-in Output".to_string()),
        window_bounds: Some(WindowBoundsConfig {
            x: 120.0,
            y: 80.0,
            width: 1280.0,
            height: 800.0,
            display_uuid: None,
        }),
        ui_layout: UiLayoutConfig {
            split_ratio: 0.42,
            ..UiLayoutConfig::default()
        },
        recording: RecordingConfig {
            output_dir: Some("/tmp/voxid-recordings".to_string()),
            target: RecordingTarget::Input {
                id: "mic".to_string(),
            },
        },
        local_bridge: LocalBridgeConfig {
            enabled: true,
            port: 19_900,
            auth_token: Some("bridge-secret".to_string()),
        },
        obs_websocket: ObsWebSocketConfig {
            enabled: true,
            url: "ws://127.0.0.1:4455".to_string(),
            ..ObsWebSocketConfig::default()
        },
        ..VoxidConfig::default()
    };
    cfg.assets.asset_dirs.bgm = vec!["/tmp/voxid-bgm".to_string()];
    cfg
}

#[test]
fn adr0167_i1_merge_preserves_machine_local_and_optional_audio() {
    let base = base_config();

    let mut other = base.clone();
    other.inputs[0].gain_db = -6.0;
    other.active_snapshot = Some("talk".to_string());
    other.active_profile = Some("moe-voice".to_string());
    other.bgm_deck = BgmDeckConfig {
        fade_seconds: 3.5,
        ..BgmDeckConfig::default()
    };
    other.audio = AudioSettings {
        sample_rate: 48_000,
        buffer_frames: 128,
        ..Default::default()
    };

    // audio = None inherits base.audio
    let profile_inherit = ConfigProfile::from_config("chat", "Chat", None, false, &other);
    assert!(profile_inherit.audio.is_none());
    let merged_inherit = merge_config_profile(&base, &profile_inherit);
    assert_eq!(
        merged_inherit.active_config_profile.as_deref(),
        Some("chat")
    );
    assert_eq!(merged_inherit.audio, base.audio);
    assert_eq!(merged_inherit.inputs[0].gain_db, -6.0);
    assert_eq!(merged_inherit.active_snapshot.as_deref(), Some("talk"));
    assert_eq!(merged_inherit.active_profile.as_deref(), Some("moe-voice"));
    assert_eq!(merged_inherit.bgm_deck.fade_seconds, 3.5);
    // All 7 machine-local settings remain identical to base.
    assert_eq!(merged_inherit.window_bounds, base.window_bounds);
    assert_eq!(merged_inherit.ui_layout, base.ui_layout);
    assert_eq!(merged_inherit.local_bridge, base.local_bridge);
    assert_eq!(merged_inherit.obs_websocket, base.obs_websocket);
    assert_eq!(merged_inherit.recording, base.recording);
    assert_eq!(merged_inherit.assets, base.assets);
    assert_eq!(merged_inherit.monitor_device, base.monitor_device);

    // audio = Some overrides base.audio
    let profile_override = ConfigProfile::from_config(
        "game",
        "Game",
        Some("Low-latency".to_string()),
        true,
        &other,
    );
    assert_eq!(
        profile_override.audio,
        Some(AudioSettings {
            sample_rate: 48_000,
            buffer_frames: 128,
            ..Default::default()
        })
    );
    let merged_override = merge_config_profile(&base, &profile_override);
    assert_eq!(merged_override.audio.buffer_frames, 128);
    assert_eq!(merged_override.window_bounds, base.window_bounds);
    assert_eq!(merged_override.obs_websocket, base.obs_websocket);
    assert_eq!(merged_override.local_bridge, base.local_bridge);
    assert_eq!(merged_override.recording, base.recording);
    assert_eq!(merged_override.assets, base.assets);
    assert_eq!(merged_override.monitor_device, base.monitor_device);
    assert_eq!(merged_override.ui_layout, base.ui_layout);
}

#[test]
fn adr0167_i2_a1_crud_export_import_and_path_traversal_rejected() {
    let dir = temp_dir("crud");
    let cfg_path = dir.join("config.toml");
    let cfg = base_config();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    // Invalid IDs must all be rejected by validator, path resolver, and CRUD.
    for bad in ["", ".", "..", "../etc", "a/b", "a\\b", ".hidden", "a b"] {
        assert!(
            !is_valid_config_profile_id(bad),
            "expected invalid id: {bad:?}"
        );
        assert!(vfs::config_profile_path(&cfg_path, bad).is_err());
        assert!(vfs::load_config_profile(&cfg_path, bad).is_err());

        let mut bad_cfg = cfg.clone();
        bad_cfg.active_config_profile = Some(bad.to_string());
        assert!(matches!(
            bad_cfg.validate(),
            Err(ValidationError::InvalidConfigProfileId { .. })
        ));
    }

    // Save As and collision check.
    let prof = ConfigProfile::from_config("stream", "Stream", None, false, &cfg);
    vfs::save_config_profile_with_overwrite(&lock(&cfg_path), &prof, false).unwrap();
    assert!(matches!(
        vfs::save_config_profile_with_overwrite(&lock(&cfg_path), &prof, false),
        Err(vfs::FsError::ConfigProfileAlreadyExists { .. })
    ));
    vfs::save_config_profile_with_overwrite(&lock(&cfg_path), &prof, true).unwrap();

    // Duplicate does not change active_config_profile.
    let dup = vfs::duplicate_config_profile(
        &lock(&cfg_path),
        "stream",
        "stream-copy",
        Some("Stream Copy"),
        false,
    )
    .unwrap();
    assert_eq!(dup.id, "stream-copy");
    assert_eq!(dup.name, "Stream Copy");
    assert!(
        vfs::load_config(&cfg_path)
            .unwrap()
            .unwrap()
            .active_config_profile
            .is_none()
    );

    // Export and Import without modifying root config.toml.
    let exported = dir.join("exports/stream.toml");
    vfs::export_config_profile(&cfg_path, "stream", &exported).unwrap();
    assert!(exported.exists());

    // Importing same id without force fails.
    assert!(matches!(
        vfs::import_config_profile(
            &cfg_path,
            vfs::CONFIG_LOCK_WAIT,
            &exported,
            None,
            None,
            false
        ),
        Err(vfs::FsError::ConfigProfileAlreadyExists { .. })
    ));
    let imported = vfs::import_config_profile(
        &cfg_path,
        vfs::CONFIG_LOCK_WAIT,
        &exported,
        Some("imported"),
        Some("Imported"),
        false,
    )
    .unwrap();
    assert_eq!(imported.id, "imported");
    assert_eq!(imported.name, "Imported");

    // ID mismatch on load is rejected.
    let mismatch_path = vfs::config_profile_path(&cfg_path, "wrong-name").unwrap();
    fs::write(
        &mismatch_path,
        prof.to_toml_string().unwrap(), // declares id = "stream"
    )
    .unwrap();
    assert!(matches!(
        vfs::load_config_profile(&cfg_path, "wrong-name"),
        Err(vfs::FsError::ConfigProfileIdMismatch { .. })
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0167_i3_a2_switch_plan_classification_without_unnecessary_rebuild() {
    let base = base_config();
    let mut rt =
        AudioEngineRuntime::new_in_process(base.clone(), RuntimeMode::HeadlessDaemon).unwrap();

    // 1. Parameter-only change -> LiveCommands (no stream rebuild, no SwapCompiledGraph).
    let mut param_cfg = base.clone();
    param_cfg.inputs[0].gain_db = -3.0;
    let param_prof = ConfigProfile::from_config("param", "Param", None, false, &param_cfg);
    let candidate_param = merge_config_profile(rt.config(), &param_prof);
    let plan_param =
        commit_config_on_runtime_with_crossfade(&mut rt, candidate_param, None, Some(30.0))
            .unwrap();
    assert!(
        matches!(plan_param, ReconcilePlan::LiveCommands { .. }),
        "expected LiveCommands, got {plan_param:?}"
    );
    assert_eq!(rt.config().inputs[0].gain_db, -3.0);

    // 2. Graph topology change with same audio/devices -> Structural { requires_stream_rebuild: false }.
    let mut topo_cfg = rt.config().clone();
    topo_cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "in-mic".to_string(),
                kind: GraphNodeKind::Input,
                device_id: Some("mic".to_string()),
                label: None,
                enabled: true,
                bypass: false,
                params: Default::default(),
                position: NodePosition { x: 0.0, y: 0.0 },
            },
            GraphNodeConfig {
                id: "out-main".to_string(),
                kind: GraphNodeKind::Output,
                device_id: Some("main".to_string()),
                label: None,
                enabled: true,
                bypass: false,
                params: Default::default(),
                position: NodePosition { x: 0.0, y: 0.0 },
            },
        ],
        edges: vec![GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "in-mic".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "out-main".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        }],
        node_groups: Vec::new(),
    });
    let topo_prof = ConfigProfile::from_config("topo", "Topo", None, false, &topo_cfg);
    let candidate_topo = merge_config_profile(rt.config(), &topo_prof);
    let plan_topo =
        commit_config_on_runtime_with_crossfade(&mut rt, candidate_topo, None, Some(30.0)).unwrap();
    assert!(
        matches!(
            plan_topo,
            ReconcilePlan::Structural {
                requires_stream_rebuild: false,
                ..
            }
        ),
        "expected Structural(requires_stream_rebuild=false), got {plan_topo:?}"
    );

    // 3. audio.buffer_frames change -> Structural { requires_stream_rebuild: true }.
    let mut buf_cfg = rt.config().clone();
    buf_cfg.audio.buffer_frames = 128;
    let buf_prof = ConfigProfile::from_config("low-lat", "Low Latency", None, true, &buf_cfg);
    let candidate_buf = merge_config_profile(rt.config(), &buf_prof);
    let plan_buf = EngineReconciler::diff(rt.config(), &candidate_buf).unwrap();
    assert!(
        matches!(
            plan_buf,
            ReconcilePlan::Structural {
                requires_stream_rebuild: true,
                ..
            }
        ),
        "expected Structural(requires_stream_rebuild=true), got {plan_buf:?}"
    );

    // 4. Device count change -> Structural { requires_stream_rebuild: true }.
    let mut dev_cfg = rt.config().clone();
    dev_cfg.inputs.push(InputDevice::new("game", "Game"));
    let dev_prof = ConfigProfile::from_config("two-in", "Two In", None, false, &dev_cfg);
    let candidate_dev = merge_config_profile(rt.config(), &dev_prof);
    let plan_dev = EngineReconciler::diff(rt.config(), &candidate_dev).unwrap();
    assert!(matches!(
        plan_dev,
        ReconcilePlan::Structural {
            requires_stream_rebuild: true,
            ..
        }
    ));
}

#[test]
fn adr0167_i4_a2_failed_switch_rolls_back_completely() {
    let dir = temp_dir("rollback");
    let cfg_path = dir.join("config.toml");
    let mut base = base_config();
    base.active_config_profile = Some("orig".to_string());
    let orig_prof = ConfigProfile::from_config("orig", "Orig", None, false, &base);
    vfs::save_config_profile(&lock(&cfg_path), &orig_prof).unwrap();
    vfs::save_config(&cfg_path, &base).unwrap();
    let orig_toml = fs::read_to_string(&cfg_path).unwrap();

    let mut rt =
        AudioEngineRuntime::new_in_process(base.clone(), RuntimeMode::HeadlessDaemon).unwrap();

    // Missing profile.
    assert!(vfs::switch_active_config_profile(&lock(&cfg_path), &base, "missing").is_err());

    // Invalid TOML.
    let bad_toml_path = vfs::config_profile_path(&cfg_path, "broken").unwrap();
    fs::write(&bad_toml_path, "not valid toml === [[[").unwrap();
    assert!(vfs::switch_active_config_profile(&lock(&cfg_path), &base, "broken").is_err());

    // ID mismatch.
    let mismatch_path = vfs::config_profile_path(&cfg_path, "mismatch").unwrap();
    fs::write(&mismatch_path, orig_prof.to_toml_string().unwrap()).unwrap();
    assert!(vfs::switch_active_config_profile(&lock(&cfg_path), &base, "mismatch").is_err());

    // Dangling recording.target ("mic" removed while base.recording.target points to "mic").
    let mut dangling_cfg = base.clone();
    dangling_cfg.inputs = vec![InputDevice::new("other", "Other")];
    let dangling_prof =
        ConfigProfile::from_config("dangling", "Dangling", None, false, &dangling_cfg);
    vfs::save_config_profile(&lock(&cfg_path), &dangling_prof).unwrap();
    assert!(vfs::switch_active_config_profile(&lock(&cfg_path), &base, "dangling").is_err());

    let candidate_dangling = merge_config_profile(rt.config(), &dangling_prof);
    assert!(
        commit_config_on_runtime_with_crossfade(&mut rt, candidate_dangling, None, None).is_err()
    );

    // Nothing changed on disk or in runtime.
    assert_eq!(rt.config().active_config_profile.as_deref(), Some("orig"));
    assert_eq!(rt.config().inputs[0].id, "mic");
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), orig_toml);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0167_i5_a1_delete_guard_and_rename_updates_references() {
    let dir = temp_dir("delete-rename");
    let cfg_path = dir.join("config.toml");
    let mut cfg = base_config();
    cfg.active_config_profile = Some("a".to_string());
    cfg.obs_websocket.scene_bindings.push(ObsSceneBinding {
        scene_name: "MainScene".to_string(),
        config_profile_id: Some("a".to_string()),
        snapshot_id: None,
        profile_id: None,
    });
    assert!(validate_obs_websocket_config(&cfg.obs_websocket).is_ok());
    let prof_a = ConfigProfile::from_config("a", "Profile A", None, false, &cfg);
    vfs::save_config_profile(&lock(&cfg_path), &prof_a).unwrap();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    // Deleting active profile without fallback_inline must fail with ConfigProfileInUse.
    assert!(matches!(
        vfs::delete_config_profile(&lock(&cfg_path), "a", &cfg, false),
        Err(vfs::FsError::ConfigProfileInUse { .. })
    ));
    assert!(vfs::config_profile_path(&cfg_path, "a").unwrap().exists());

    // Rename updates file, active_config_profile, and obs_websocket.scene_bindings.
    let (renamed, updated_cfg) =
        vfs::rename_config_profile(&lock(&cfg_path), "a", "b", Some("Profile B")).unwrap();
    assert_eq!(renamed.id, "b");
    assert_eq!(renamed.name, "Profile B");
    assert!(!vfs::config_profile_path(&cfg_path, "a").unwrap().exists());
    assert!(vfs::config_profile_path(&cfg_path, "b").unwrap().exists());
    let updated_cfg = updated_cfg.unwrap();
    assert_eq!(updated_cfg.active_config_profile.as_deref(), Some("b"));
    assert_eq!(
        updated_cfg.obs_websocket.scene_bindings[0]
            .config_profile_id
            .as_deref(),
        Some("b")
    );

    // Deleting active profile with fallback_inline clears active_config_profile and deletes file.
    let after_del = vfs::delete_config_profile(&lock(&cfg_path), "b", &updated_cfg, true)
        .unwrap()
        .unwrap();
    assert!(after_del.active_config_profile.is_none());
    assert!(!vfs::config_profile_path(&cfg_path, "b").unwrap().exists());
    assert!(
        vfs::load_config(&cfg_path)
            .unwrap()
            .unwrap()
            .active_config_profile
            .is_none()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
#[test]
fn adr0167_i1_i3_i4_a3_obs_binding_merges_config_profile_snapshot_and_voice() {
    let mut base = base_config();
    base.obs_websocket.scene_bindings.push(ObsSceneBinding {
        scene_name: "Combo".to_string(),
        config_profile_id: Some("stream-cp".to_string()),
        snapshot_id: Some("talk-snap".to_string()),
        profile_id: Some("moe-voice".to_string()),
    });
    base.obs_websocket.scene_bindings.push(ObsSceneBinding {
        scene_name: "OnlyCp".to_string(),
        config_profile_id: Some("stream-cp".to_string()),
        snapshot_id: None,
        profile_id: None,
    });
    assert!(validate_obs_websocket_config(&base.obs_websocket).is_ok());

    let mut cp_cfg = base.clone();
    cp_cfg.inputs[0].gain_db = -9.0;
    cp_cfg.bgm_deck.fade_seconds = 4.0;
    let cp = ConfigProfile::from_config("stream-cp", "Stream CP", None, false, &cp_cfg);

    let mut snap = MixerSnapshot {
        schema_version: SCHEMA_VERSION,
        id: "talk-snap".to_string(),
        name: "Talk".to_string(),
        inputs: cp_cfg.inputs.clone(),
        outputs: cp_cfg.outputs.clone(),
        groups: Vec::new(),
        sends: Vec::new(),
    };
    snap.inputs[0].gain_db = -2.5; // snapshot overrides config profile gain

    let mut vp = VoiceProfileConfig::new("moe-voice", "Moe Voice");
    vp.params.pitch_semitones = 4.0;

    let mut rt =
        AudioEngineRuntime::new_in_process(base.clone(), RuntimeMode::HeadlessDaemon).unwrap();

    // Config-profile-only binding works.
    let only_cp =
        apply_obs_scene_binding_with_config_profile(rt.config(), "OnlyCp", Some(&cp), None, None)
            .unwrap()
            .unwrap();
    assert_eq!(only_cp.active_config_profile.as_deref(), Some("stream-cp"));
    assert_eq!(only_cp.inputs[0].gain_db, -9.0);
    assert_eq!(only_cp.bgm_deck.fade_seconds, 4.0);
    assert_eq!(only_cp.obs_websocket, base.obs_websocket);

    // Combined binding applies cp -> snapshot -> voice profile in a single commit.
    let desired = apply_obs_scene_binding_with_config_profile(
        rt.config(),
        "Combo",
        Some(&cp),
        Some(&snap),
        Some(&vp),
    )
    .unwrap()
    .unwrap();
    assert_eq!(desired.active_config_profile.as_deref(), Some("stream-cp"));
    assert_eq!(desired.active_snapshot.as_deref(), Some("talk-snap"));
    assert_eq!(desired.active_profile.as_deref(), Some("moe-voice"));
    assert_eq!(desired.inputs[0].gain_db, -2.5);
    assert_eq!(desired.bgm_deck.fade_seconds, 4.0);
    assert_eq!(desired.window_bounds, base.window_bounds);
    assert_eq!(desired.obs_websocket, base.obs_websocket);

    let plan = commit_config_on_runtime_with_crossfade(&mut rt, desired, None, Some(30.0)).unwrap();
    assert!(matches!(plan, ReconcilePlan::LiveCommands { .. }));
    assert_eq!(
        rt.config().active_config_profile.as_deref(),
        Some("stream-cp")
    );
    assert_eq!(rt.config().active_snapshot.as_deref(), Some("talk-snap"));
    assert_eq!(rt.config().active_profile.as_deref(), Some("moe-voice"));
    assert_eq!(rt.config().inputs[0].gain_db, -2.5);
}
