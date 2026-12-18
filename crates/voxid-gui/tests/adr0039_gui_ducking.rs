//! GUI bridge and inspector/mixer ducking control tests for ADR 0039 (A3).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    DuckingTarget, InputDevice, OutputDevice, SidechainDuckingConfig, VoxidConfig,
};
use voxid::edit::DuckingRuleUpdate;
use voxid::fs::{load_config, save_config};
use voxid::ui_state::ChannelId;
use voxid_gui::bridge::{GuiEngineBridge, OUTPUT_CHANNEL_ID_OFFSET};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0039-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.inputs.push(InputDevice::new("bgm", "BGM"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    cfg
}

#[test]
fn adr0039_a3_gui_ducking_controls_persist_and_sync() {
    let dir = temp_dir("a3");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config()).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    let bus_cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET);
    let bgm_cid = ChannelId(0); // normalized order: "bgm" (0), "mic" (1)

    let target_bus = bridge
        .channel_ducking_target(bus_cid)
        .expect("bus ducking target");
    assert_eq!(target_bus, DuckingTarget::OutputBus("stream".to_string()));

    let triggers = bridge.eligible_ducking_triggers(bgm_cid);
    assert_eq!(triggers.len(), 1);
    assert_eq!(triggers[0].0, "mic");

    let rule_id = bridge.next_unique_ducking_id("duck");
    bridge
        .add_ducking_rule(SidechainDuckingConfig::new(
            rule_id.clone(),
            "mic",
            target_bus,
        ))
        .expect("add ducking rule via GUI bridge");

    assert_eq!(bridge.ducking_rules_for_channel(bus_cid).len(), 1);
    let saved = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(saved.ducking.len(), 1);
    assert_eq!(saved.ducking[0].id, rule_id);

    bridge
        .update_ducking_rule(
            &rule_id,
            DuckingRuleUpdate {
                threshold_db: Some(-24.0),
                range_db: Some(-12.0),
                ..Default::default()
            },
        )
        .expect("update ducking rule");
    bridge
        .set_ducking_rule_enabled(&rule_id, false)
        .expect("disable ducking rule");
    assert!(bridge.pending_save());
    bridge
        .flush_pending_save()
        .expect("flush debounced ducking toggle");

    let saved = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(saved.ducking[0].threshold_db, -24.0);
    assert_eq!(saved.ducking[0].range_db, -12.0);
    assert!(!saved.ducking[0].enabled);

    bridge
        .remove_ducking_rule(&rule_id)
        .expect("remove ducking rule");
    assert!(bridge.ducking_rules().is_empty());
    assert!(load_config(&cfg_path).unwrap().unwrap().ducking.is_empty());

    let _ = fs::remove_dir_all(&dir);
}
