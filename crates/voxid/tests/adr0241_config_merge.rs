//! Tests for root ADR 0241 `I1` and `I2`: three-way merge of unsaved edits.

use voxid::config::{
    AudioGraphConfig, AudioTrackConfig, ChannelGroup, ConfigProfile, EqBandConfig, GraphEdgeConfig,
    GraphNodeConfig, GraphNodeKind, GraphPortRef, GroupKind, InputDevice, ManualAudioAsset,
    MixerSend, NodePosition, ObsSceneBinding, OutputDevice, RecordingTarget, SeButtonConfig,
    SeQueueConfig, SendTap, VoxidConfig, merge_config_profile,
};
use voxid::config_merge::{MergeOutcome, merge_unsaved};

fn track(id: &str) -> AudioTrackConfig {
    AudioTrackConfig {
        playback_mode: Default::default(),
        id: id.to_string(),
        name: id.to_uppercase(),
        path: format!("/audio/{id}.wav"),
    }
}

fn send(input_id: &str, output_id: &str, level_db: f32) -> MixerSend {
    MixerSend {
        input_id: input_id.to_string(),
        output_id: output_id.to_string(),
        level_db,
        tap: SendTap::PostFader,
        enabled: true,
    }
}

fn node(id: &str, kind: GraphNodeKind, device_id: Option<&str>) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 0.0, y: 0.0 },
        params: Default::default(),
    }
}

fn edge(from: &str, to: &str) -> GraphEdgeConfig {
    let port = |node_id: &str, port: &str| GraphPortRef {
        node_id: node_id.to_string(),
        port: port.to_string(),
    };
    GraphEdgeConfig {
        from: port(from, "out"),
        to: port(to, "in"),
        enabled: true,
    }
}

fn base() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    for id in ["a", "b", "c"] {
        cfg.inputs.push(InputDevice::new(id, id.to_uppercase()));
        cfg.sends.push(send(id, "main", 0.0));
    }
    for id in ["aux", "main"] {
        cfg.outputs.push(OutputDevice::new(id, id.to_uppercase()));
    }
    let mut group = ChannelGroup::new("g", "Group", GroupKind::Dca);
    group.member_ids = vec!["a".to_string()];
    cfg.groups.push(group);
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("in-a", GraphNodeKind::Input, Some("a")),
            node("in-b", GraphNodeKind::Input, Some("b")),
            node("in-c", GraphNodeKind::Input, Some("c")),
            node("out-main", GraphNodeKind::Output, Some("main")),
        ],
        edges: vec![
            edge("in-a", "out-main"),
            edge("in-b", "out-main"),
            edge("in-c", "out-main"),
        ],
        node_groups: Vec::new(),
    });
    cfg.bgm_deck.tracks = vec![track("t1"), track("t2")];
    cfg.bgm_deck.active_track_id = Some("t1".to_string());
    cfg.foley_loops.tracks = vec![track("f1")];
    cfg.se_queues.push(SeQueueConfig {
        id: "q".to_string(),
        name: "Q".to_string(),
        max_queue_len: 4,
    });
    cfg.ui_layout.show_bottom_deck = true;
    cfg.validate().unwrap();
    cfg.normalized()
}

fn edited(edit: impl FnOnce(&mut VoxidConfig)) -> VoxidConfig {
    let mut cfg = base();
    edit(&mut cfg);
    cfg.normalized()
}

fn remove_input(cfg: &mut VoxidConfig, id: &str) {
    cfg.inputs.retain(|d| d.id != id);
    cfg.input_order.retain(|i| i != id);
    cfg.sends.retain(|s| s.input_id != id);
    for group in &mut cfg.groups {
        group.member_ids.retain(|m| m != id);
    }
    if let Some(graph) = &mut cfg.graph {
        let node_id = format!("in-{id}");
        graph.nodes.retain(|n| n.id != node_id);
        graph.edges.retain(|e| e.from.node_id != node_id);
    }
}

fn input<'a>(cfg: &'a VoxidConfig, id: &str) -> &'a InputDevice {
    cfg.inputs.iter().find(|d| d.id == id).unwrap()
}

fn input_mut<'a>(cfg: &'a mut VoxidConfig, id: &str) -> &'a mut InputDevice {
    cfg.inputs.iter_mut().find(|d| d.id == id).unwrap()
}

fn merge(ours: &VoxidConfig, theirs: &VoxidConfig) -> MergeOutcome {
    let outcome = merge_unsaved(&base(), ours, theirs).unwrap();
    assert_eq!(outcome.config.validate(), Ok(()));
    outcome
}

/// Merges and expects nothing to be dropped.
fn merged(ours: &VoxidConfig, theirs: &VoxidConfig) -> VoxidConfig {
    let outcome = merge(ours, theirs);
    assert_eq!(outcome.dropped_keys, Vec::<String>::new());
    outcome.config
}

#[test]
fn adr0241_i1_i2_equal_configs_stay_as_they_are() {
    assert_eq!(merged(&base(), &base()), base());
}

#[test]
fn adr0241_i1_closed_panel_and_external_bgm_track_are_both_kept() {
    let ours = edited(|c| c.ui_layout.show_bottom_deck = false);
    let theirs = edited(|c| c.bgm_deck.active_track_id = Some("t2".to_string()));
    let expected = edited(|c| {
        c.ui_layout.show_bottom_deck = false;
        c.bgm_deck.active_track_id = Some("t2".to_string());
    });
    assert_eq!(merged(&ours, &theirs), expected);
}

#[test]
fn adr0241_i1_edits_of_different_items_are_both_kept() {
    let ours = edited(|c| input_mut(c, "a").gain_db = -6.0);
    let theirs = edited(|c| {
        input_mut(c, "a").mute = true;
        input_mut(c, "b").gain_db = -3.0;
    });
    let result = merged(&ours, &theirs);
    assert_eq!(input(&result, "a").gain_db, -6.0);
    assert!(input(&result, "a").mute);
    assert_eq!(input(&result, "b").gain_db, -3.0);
}

#[test]
fn adr0241_i1_same_item_keeps_ours() {
    let ours = edited(|c| input_mut(c, "a").gain_db = -6.0);
    let theirs = edited(|c| input_mut(c, "a").gain_db = -3.0);
    assert_eq!(merged(&ours, &theirs), ours);
    let same = edited(|c| input_mut(c, "a").gain_db = -6.0);
    assert_eq!(merged(&ours, &same), same);
}

#[test]
fn adr0241_i1_eq_bands_are_one_item() {
    let band = |gain_db: f32| EqBandConfig {
        gain_db,
        ..EqBandConfig::default()
    };
    let ours = edited(|c| c.master_eq.bands = vec![band(1.0), band(0.0)]);
    let theirs = edited(|c| c.master_eq.bands = vec![band(0.0), band(2.0)]);
    assert_eq!(merged(&ours, &theirs).master_eq.bands, ours.master_eq.bands);
}

#[test]
fn adr0241_i1_tagged_table_is_one_item() {
    let target = |target: RecordingTarget| edited(|c| c.recording.target = target);
    let ours = target(RecordingTarget::Input {
        id: "a".to_string(),
    });
    let theirs = target(RecordingTarget::OutputBus {
        id: "main".to_string(),
    });
    assert_eq!(
        merged(&ours, &theirs).recording.target,
        ours.recording.target
    );
}

#[test]
fn adr0241_i1_elements_added_by_both_sides_are_kept() {
    let ours = edited(|c| {
        c.inputs.push(InputDevice::new("ours", "Ours"));
        let mut shared = InputDevice::new("shared", "Ours name");
        shared.gain_db = -6.0;
        c.inputs.push(shared);
    });
    let theirs = edited(|c| {
        c.inputs.push(InputDevice::new("theirs", "Theirs"));
        c.inputs.push(InputDevice::new("shared", "Theirs name"));
    });
    let result = merged(&ours, &theirs);
    let ids: Vec<&str> = result.inputs.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c", "ours", "shared", "theirs"]);
    assert_eq!(input(&result, "shared").name, "Ours name");
    assert_eq!(input(&result, "shared").gain_db, -6.0);
}

#[test]
fn adr0241_i1_elements_are_matched_by_each_kind_of_key() {
    let asset = |path: &str, name: &str| ManualAudioAsset {
        name: name.to_string(),
        path: path.to_string(),
        category: voxid::config::AudioAssetCategory::Sfx,
    };
    let scene = |name: &str, profile: Option<&str>| ObsSceneBinding {
        scene_name: name.to_string(),
        config_profile_id: profile.map(str::to_string),
        snapshot_id: None,
        profile_id: None,
    };
    let base = edited(|c| {
        c.assets.manual_assets = vec![asset("/x.wav", "X"), asset("/y.wav", "Y")];
        c.obs_websocket.scene_bindings = vec![scene("Live", Some("p")), scene("Break", Some("p"))];
    });
    let mut ours = base.clone();
    ours.assets.manual_assets[0].name = "X ours".to_string();
    ours.obs_websocket.scene_bindings[0].config_profile_id = Some("ours".to_string());
    ours.sends[0].level_db = -1.0;
    ours.graph.as_mut().unwrap().edges[0].enabled = false;
    let mut theirs = base.clone();
    theirs.assets.manual_assets[1].name = "Y theirs".to_string();
    theirs.obs_websocket.scene_bindings[1].config_profile_id = Some("theirs".to_string());
    theirs.sends[1].level_db = -2.0;
    theirs.graph.as_mut().unwrap().edges[1].enabled = false;

    let outcome = merge_unsaved(&base, &ours, &theirs).unwrap();

    let mut expected = ours.clone();
    expected.assets.manual_assets[1].name = "Y theirs".to_string();
    expected.obs_websocket.scene_bindings[1].config_profile_id = Some("theirs".to_string());
    expected.sends[1].level_db = -2.0;
    expected.graph.as_mut().unwrap().edges[1].enabled = false;
    assert_eq!(outcome.config, expected.normalized());
    assert_eq!(outcome.dropped_keys, Vec::<String>::new());
}

#[test]
fn adr0241_i1_duplicate_keys_make_the_array_one_item() {
    let dirs = |c: &mut VoxidConfig, dirs: &[&str]| {
        c.assets.asset_dirs.bgm = dirs.iter().map(|d| (*d).to_string()).collect();
    };
    let base = edited(|c| dirs(c, &["x", "x"]));
    let ours = edited(|c| dirs(c, &["x", "x", "ours"]));
    let theirs = edited(|c| dirs(c, &["x", "x", "theirs"]));
    let result = merge_unsaved(&base, &ours, &theirs).unwrap().config;
    assert_eq!(result.assets.asset_dirs.bgm, ["x", "x", "ours"]);
}

#[test]
fn adr0241_i1_our_order_is_kept_and_added_elements_are_placed() {
    let order = |ids: &[&str]| ids.iter().map(|i| (*i).to_string()).collect::<Vec<_>>();
    let base = edited(|c| c.input_order = order(&["a", "b", "c"]));
    let ours = edited(|c| c.input_order = order(&["c", "a", "b"]));
    let theirs = edited(|c| {
        c.inputs.push(InputDevice::new("d", "D"));
        c.inputs.push(InputDevice::new("e", "E"));
        c.input_order = order(&["e", "a", "d", "b", "c"]);
    });
    let result = merge_unsaved(&base, &ours, &theirs).unwrap().config;
    assert_eq!(result.input_order, ["e", "c", "a", "d", "b"]);
    // Without an order of ours, theirs decides.
    let ours = edited(|c| {
        c.input_order = order(&["a", "b", "c"]);
        input_mut(c, "a").gain_db = -6.0;
    });
    let result = merge_unsaved(&base, &ours, &theirs).unwrap().config;
    assert_eq!(result.input_order, ["e", "a", "d", "b", "c"]);
    // An external program that does not write the order still adds an input.
    let theirs = edited(|c| c.inputs.push(InputDevice::new("d", "D")));
    let ours = edited(|c| c.input_order = order(&["c", "a", "b"]));
    assert_eq!(
        merged(&ours, &theirs).effective_input_order(),
        ["c", "a", "b", "d"]
    );
}

#[test]
fn adr0241_i1_order_that_both_sides_introduced_is_ours() {
    let order = |ids: &[&str]| ids.iter().map(|i| (*i).to_string()).collect::<Vec<_>>();
    let ours = edited(|c| c.input_order = order(&["c", "a", "b"]));
    let theirs = edited(|c| c.input_order = order(&["a", "b", "c"]));
    assert_eq!(merged(&ours, &theirs).input_order, ["c", "a", "b"]);
}

#[test]
fn adr0241_i1_i2_removed_element_stays_removed_even_if_the_other_side_changed_it() {
    let removed = edited(|c| remove_input(c, "b"));
    let changed = edited(|c| {
        input_mut(c, "b").gain_db = -6.0;
        c.ui_layout.show_bottom_deck = false;
    });
    let expected = edited(|c| {
        remove_input(c, "b");
        c.ui_layout.show_bottom_deck = false;
    });
    assert_eq!(merged(&changed, &removed), expected);
    assert_eq!(merged(&removed, &changed), expected);
}

#[test]
fn adr0241_i1_removing_the_last_element_is_not_undone() {
    // `foley_loops` and `bgm_deck.tracks` are left out of the TOML when they are empty.
    let theirs = edited(|c| {
        c.foley_loops.tracks.clear();
        c.bgm_deck.tracks.clear();
        c.bgm_deck.active_track_id = None;
    });
    let ours = edited(|c| {
        c.foley_loops.tracks.push(track("f2"));
        c.bgm_deck.tracks.push(track("t3"));
    });
    let result = merged(&ours, &theirs);
    assert_eq!(result.foley_loops.tracks, [track("f2")]);
    assert_eq!(result.bgm_deck.tracks, [track("t3")]);
    let result = merged(&theirs, &ours);
    assert_eq!(result.foley_loops.tracks, [track("f2")]);
}

#[test]
fn adr0241_i2_input_put_into_an_externally_removed_group() {
    let ours = edited(|c| {
        c.groups[0].member_ids.push("b".to_string());
        c.ui_layout.show_bottom_deck = false;
    });
    let theirs = edited(|c| c.groups.clear());
    let result = merged(&ours, &theirs);
    assert!(result.groups.is_empty());
    assert!(!result.ui_layout.show_bottom_deck);
}

#[test]
fn adr0241_i2_keys_that_do_not_validate_are_dropped_and_reported() {
    let ours = edited(|c| {
        c.se_buttons.push(SeButtonConfig {
            id: "pad".to_string(),
            label: "Pad".to_string(),
            queue_id: "q".to_string(),
            asset_path: "/audio/pad.wav".to_string(),
            shortcut: None,
        });
        c.sends.push(send("a", "aux", -6.0));
        c.ui_layout.show_bottom_deck = false;
        input_mut(c, "a").gain_db = -6.0;
    });
    let theirs = edited(|c| {
        c.se_queues.clear();
        c.outputs.retain(|o| o.id != "aux");
        input_mut(c, "b").gain_db = -3.0;
    });
    let outcome = merge(&ours, &theirs);
    assert_eq!(outcome.dropped_keys, ["se_buttons", "sends"]);
    assert_eq!(outcome.config.se_buttons, []);
    assert_eq!(outcome.config.sends, theirs.sends);
    assert!(!outcome.config.ui_layout.show_bottom_deck);
    assert_eq!(input(&outcome.config, "a").gain_db, -6.0);
    assert_eq!(input(&outcome.config, "b").gain_db, -3.0);
}

#[test]
fn adr0241_i1_external_profile_switch_replaces_everything_a_profile_holds() {
    let profile_config = {
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("a", "Other A"));
        cfg.outputs.push(OutputDevice::new("main", "Main"));
        cfg.audio.buffer_frames = 128;
        cfg
    };
    let profile = ConfigProfile::from_config("other", "Other", None, true, &profile_config);
    let theirs = merge_config_profile(&base(), &profile).normalized();
    let ours = edited(|c| {
        input_mut(c, "a").gain_db = -6.0;
        c.inputs.push(InputDevice::new("new", "New"));
        c.master_eq.bypass = true;
        c.ui_layout.show_bottom_deck = false;
        c.monitor_device = Some("Headphones".to_string());
    });
    let mut expected = theirs.clone();
    expected.ui_layout.show_bottom_deck = false;
    expected.monitor_device = Some("Headphones".to_string());
    assert_eq!(merged(&ours, &theirs), expected);
}

#[test]
fn adr0241_i1_edits_made_in_the_profile_that_both_sides_switched_to_are_kept() {
    // As after a save that merged a profile switch of the GUI into the file.
    let theirs = edited(|c| c.active_config_profile = Some("live".to_string()));
    let mut ours = theirs.clone();
    input_mut(&mut ours, "a").gain_db = -6.0;
    assert_eq!(merged(&ours, &theirs), ours);
}

/// Linear congruential generator, so that a failing case can be repeated from its seed.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) % n
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len() as u64) as usize]
    }
}

/// Makes one random edit, valid or not.
fn random_edit(cfg: &mut VoxidConfig, rng: &mut Rng) {
    let gain = -(rng.below(4) as f32);
    let id = rng.pick(&["a", "b", "c", "x", "y"]);
    match rng.below(16) {
        0 => cfg.ui_layout.show_bottom_deck ^= true,
        1 => cfg.ui_layout.graph_zoom = 1.0 + gain.abs() / 4.0,
        2 | 3 => {
            if let Some(input) = cfg.inputs.iter_mut().find(|d| d.id == id) {
                input.gain_db = gain;
                input.mute ^= rng.below(2) == 0;
            }
        }
        4 => remove_input(cfg, id),
        5 => cfg.inputs.retain(|d| d.id != id),
        6 | 7 => {
            if cfg.inputs.iter().all(|d| d.id != id) {
                cfg.inputs.push(InputDevice::new(id, "New"));
            }
        }
        8 => cfg.outputs.retain(|o| o.id != rng.pick(&["aux", "main"])),
        9 => {
            let output = rng.pick(&["aux", "main"]);
            cfg.sends
                .retain(|s| (s.input_id.as_str(), s.output_id.as_str()) != (id, output));
            cfg.sends.push(send(id, output, gain));
        }
        10 => {
            cfg.input_order = cfg.effective_input_order();
            let len = cfg.input_order.len().max(1);
            cfg.input_order.rotate_left(rng.below(len as u64) as usize);
        }
        11 => cfg.bgm_deck.active_track_id = Some(rng.pick(&["t1", "t2", "t3"]).to_string()),
        12 => cfg.bgm_deck.tracks.retain(|t| t.id != "t2"),
        13 => cfg.bgm_deck.tracks.push(track(rng.pick(&["t3", "t4"]))),
        14 => {
            if let Some(group) = cfg.groups.first_mut() {
                group.member_ids = vec![id.to_string()];
            }
        }
        _ => {
            if let Some(node) = cfg.graph.as_mut().and_then(|g| g.nodes.first_mut()) {
                node.position.x = gain;
                node.params
                    .insert(id.to_string(), toml::Value::Float(f64::from(gain)));
            }
        }
    }
}

/// `start` after up to five random edits that keep it valid.
fn random_valid(start: &VoxidConfig, rng: &mut Rng) -> VoxidConfig {
    let mut cfg = start.clone();
    for _ in 0..rng.below(6) {
        let mut next = cfg.clone();
        random_edit(&mut next, rng);
        if next.validate().is_ok() {
            cfg = next.normalized();
        }
    }
    cfg
}

#[test]
fn adr0241_i2_random_merges_are_valid_and_keep_one_sided_changes() {
    let mut rng = Rng(0x0241);
    let (mut two_sided, mut dropped) = (0, 0);
    for case in 0..800 {
        let base = random_valid(&base(), &mut rng);
        let ours = random_valid(&base, &mut rng);
        let theirs = random_valid(&base, &mut rng);

        let outcome = merge_unsaved(&base, &ours, &theirs).unwrap();
        assert_eq!(outcome.config.validate(), Ok(()), "case {case}");
        assert_eq!(outcome.config, outcome.config.normalized(), "case {case}");
        assert_eq!(
            merge_unsaved(&base, &base, &theirs).unwrap(),
            MergeOutcome {
                config: theirs.clone(),
                dropped_keys: Vec::new()
            },
            "case {case}"
        );
        assert_eq!(
            merge_unsaved(&base, &ours, &base).unwrap(),
            MergeOutcome {
                config: ours.clone(),
                dropped_keys: Vec::new()
            },
            "case {case}"
        );
        // Merging the result once more, as after a save with an external change, is stable.
        if outcome.dropped_keys.is_empty() {
            let again = merge_unsaved(&base, &ours, &outcome.config).unwrap();
            assert_eq!(again.config, outcome.config, "case {case}");
        }
        // A single value follows the rule of the item it belongs to.
        if outcome.dropped_keys.is_empty() {
            let deck = |c: &VoxidConfig| c.ui_layout.show_bottom_deck;
            let expected = if deck(&ours) == deck(&base) {
                deck(&theirs)
            } else {
                deck(&ours)
            };
            assert_eq!(deck(&outcome.config), expected, "case {case}");
        }
        two_sided += u32::from(ours != base && theirs != base);
        dropped += u32::from(!outcome.dropped_keys.is_empty());
    }
    assert!(two_sided > 300, "{two_sided}");
    assert!(dropped > 3, "{dropped}");
}
