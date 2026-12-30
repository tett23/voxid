#![cfg(all(unix, not(target_arch = "wasm32")))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{VisualTestContext, point};
use voxid::catalog::{
    AudioSourceCatalog, CatalogCapabilities, CatalogDeviceEntry, CatalogSnapshot,
};
use voxid::config::{
    AudioGraphConfig, InputDevice, InputSourceKind, MAX_MIXER_INPUTS, MAX_MIXER_OUTPUTS,
    OutputDevice, OutputTargetKind, VoxidConfig,
};
use voxid::driver::{Compatibility, PipeWireStatus, Platform};
use voxid::fs::save_config;
use voxid::ui_state::{ChannelId, SelectionTarget};
use voxid::web_trial::{BrowserTrialBannerState, RuntimeTarget};
use voxid_gui::app::{
    DevicePicker, PickerKind, SettingsTab, VIRTUAL_INPUT_PICKER_LABEL,
    VIRTUAL_IO_PAIR_PICKER_LABEL, VIRTUAL_OUTPUT_PICKER_LABEL, VoxidApp,
    matches_virtual_io_pair_query, resolve_channel_inspector_role,
};
use voxid_gui::bridge::{
    OUTPUT_CHANNEL_ID_OFFSET, next_unique_input_id_in, next_unique_output_id_in,
    next_unique_virtual_io_pair_names_in,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir =
        PathBuf::from("/tmp").join(format!("vx221-{label}-{}-{n}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct StubCatalog(CatalogSnapshot);

impl AudioSourceCatalog for StubCatalog {
    fn snapshot(&mut self) -> Result<CatalogSnapshot, voxid::backend::AudioBackendError> {
        Ok(self.0.clone())
    }
}

fn virtual_supported_snapshot() -> CatalogSnapshot {
    CatalogSnapshot {
        capabilities: CatalogCapabilities {
            supports_physical_inputs: true,
            supports_physical_outputs: true,
            supports_application_audio: false,
            supports_system_audio: false,
        },
        physical_inputs: vec![CatalogDeviceEntry {
            uid: "phys-in-uid".to_string(),
            name: "USB Mic".to_string(),
            sample_rate_hz: 48_000,
            channels: 1,
            is_default: false,
        }],
        physical_outputs: vec![CatalogDeviceEntry {
            uid: "phys-out-uid".to_string(),
            name: "Studio Headphones".to_string(),
            sample_rate_hz: 48_000,
            channels: 2,
            is_default: false,
        }],
        applications: Vec::new(),
        system_audio_available: false,
    }
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected selector `{selector}` to be rendered"));
    let center = point(
        bounds.origin.x + bounds.size.width / 2.0,
        bounds.origin.y + bounds.size.height / 2.0,
    );
    vcx.simulate_click(center, gpui::Modifiers::default());
    vcx.run_until_parked();
}

#[gpui::test]
fn adr0221_i1_i2_a1_picker_os_direction_labels_and_pair_filter(cx: &mut gpui::TestAppContext) {
    let root = temp_dir("picker");
    let cfg_path = root.join("config.toml");
    let rt_dir = root.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();
    save_config(&cfg_path, &VoxidConfig::default()).unwrap();

    let (view, cx) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    view.update(cx, |app, cx| {
        app.catalog_snapshot = virtual_supported_snapshot();
        app.ui.open_picker(DevicePicker {
            kind: PickerKind::InputSource,
            replace_channel: None,
        });
        app.picker_search_query.clear();
        cx.notify();
    });
    cx.run_until_parked();

    assert!(cx.debug_bounds("pick-in-virtual").is_some());
    assert!(cx.debug_bounds("pick-in-virtual-pair").is_some());

    view.update(cx, |app, cx| {
        let in_all = app.input_picker_visible_labels();
        assert_eq!(
            in_all
                .iter()
                .filter(|l| l.as_str() == VIRTUAL_INPUT_PICKER_LABEL)
                .count(),
            1
        );
        assert_eq!(
            in_all
                .iter()
                .filter(|l| l.as_str() == VIRTUAL_IO_PAIR_PICKER_LABEL)
                .count(),
            1
        );

        app.picker_search_query = "OS Output".to_string();
        assert_eq!(
            app.input_picker_visible_labels(),
            vec![VIRTUAL_INPUT_PICKER_LABEL.to_string()]
        );

        // Alias match must return exactly 1 pair entry even when multiple aliases match.
        for alias in ["Virtual Pair", "Add Virtual I/O Pair", "virtual"] {
            app.picker_search_query = alias.to_string();
            assert!(matches_virtual_io_pair_query(alias));
            let labels = app.input_picker_visible_labels();
            assert_eq!(
                labels
                    .iter()
                    .filter(|l| l.as_str() == VIRTUAL_IO_PAIR_PICKER_LABEL)
                    .count(),
                1,
                "alias `{alias}` must yield exactly 1 pair label: {labels:?}"
            );
        }

        // Output picker labels and alias filter.
        app.ui.open_picker(DevicePicker {
            kind: PickerKind::OutputTarget,
            replace_channel: None,
        });
        app.picker_search_query = "OS Input".to_string();
        assert_eq!(
            app.output_picker_visible_labels(),
            vec![VIRTUAL_OUTPUT_PICKER_LABEL.to_string()]
        );
        app.picker_search_query = "Virtual Pair".to_string();
        assert_eq!(
            app.output_picker_visible_labels(),
            vec![VIRTUAL_IO_PAIR_PICKER_LABEL.to_string()]
        );

        app.picker_search_query.clear();
        cx.notify();
    });
    cx.run_until_parked();

    assert!(cx.debug_bounds("pick-out-virtual").is_some());
    assert!(cx.debug_bounds("pick-out-virtual-pair").is_some());

    // Replace mode hides the pair option and guards add_virtual_io_pair().
    view.update(cx, |app, cx| {
        app.ui.open_picker(DevicePicker {
            kind: PickerKind::InputSource,
            replace_channel: Some(ChannelId(0)),
        });
        app.picker_search_query = "Virtual Pair".to_string();
        assert!(app.input_picker_visible_labels().is_empty());
        assert!(!app.add_virtual_io_pair());
        assert!(app.desired_config.inputs.is_empty());
        assert!(app.desired_config.outputs.is_empty());
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pick-in-virtual-pair").is_none());

    view.update(cx, |app, cx| {
        app.ui.open_picker(DevicePicker {
            kind: PickerKind::OutputTarget,
            replace_channel: Some(ChannelId(0)),
        });
        app.picker_search_query = "Virtual Pair".to_string();
        assert!(app.output_picker_visible_labels().is_empty());
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pick-out-virtual-pair").is_none());

    let _ = fs::remove_dir_all(&root);
}

#[gpui::test]
fn adr0221_i3_a2_inspector_virtual_vs_physical_direction_labels(cx: &mut gpui::TestAppContext) {
    let root = temp_dir("inspector");
    let cfg_path = root.join("config.toml");
    let rt_dir = root.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    let mut phys_in = InputDevice::new("in-phys", "Mic");
    phys_in.source_kind = InputSourceKind::PhysicalDevice;
    phys_in.driver_device = Some("mic-uid".to_string());
    let mut phys_out = OutputDevice::new("out-phys", "Speakers");
    phys_out.target_kind = OutputTargetKind::PhysicalDevice;
    phys_out.driver_device = Some("spk-uid".to_string());

    let initial = VoxidConfig {
        inputs: vec![InputDevice::new("in-virt", "Virtual In 1"), phys_in],
        outputs: vec![OutputDevice::new("out-virt", "Virtual Out 1"), phys_out],
        ..VoxidConfig::default()
    };
    save_config(&cfg_path, &initial).unwrap();

    let (view, cx) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    // Check both with bridge attached and with bridge == None (I3).
    for detach_bridge in [false, true] {
        if detach_bridge {
            view.update(cx, |app, _cx| {
                app.detach_bridge_for_test();
            });
        }

        // Virtual Input (resolve by ID because normalized() sorts inputs by ID)
        view.update(cx, |app, cx| {
            let pos = app
                .desired_config
                .inputs
                .iter()
                .position(|d| d.id == "in-virt")
                .unwrap();
            let cid = ChannelId(pos as u32);
            assert_eq!(
                resolve_channel_inspector_role(&app.desired_config, cid, false).0,
                VIRTUAL_INPUT_PICKER_LABEL
            );
            assert!(
                resolve_channel_inspector_role(&app.desired_config, cid, false)
                    .1
                    .is_some()
            );
            app.state.selected_target = Some(SelectionTarget::Channel(cid));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("insp-title-dev").is_some());
        assert!(cx.debug_bounds("insp-virtual-direction-hint").is_some());

        // Physical Input
        view.update(cx, |app, cx| {
            let pos = app
                .desired_config
                .inputs
                .iter()
                .position(|d| d.id == "in-phys")
                .unwrap();
            let cid = ChannelId(pos as u32);
            assert_eq!(
                resolve_channel_inspector_role(&app.desired_config, cid, false),
                ("Input", None)
            );
            app.state.selected_target = Some(SelectionTarget::Channel(cid));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("insp-title-dev").is_some());
        assert!(cx.debug_bounds("insp-virtual-direction-hint").is_none());

        // Virtual Output
        view.update(cx, |app, cx| {
            let pos = app
                .desired_config
                .outputs
                .iter()
                .position(|d| d.id == "out-virt")
                .unwrap();
            let cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET + pos as u32);
            assert_eq!(
                resolve_channel_inspector_role(&app.desired_config, cid, true).0,
                VIRTUAL_OUTPUT_PICKER_LABEL
            );
            assert!(
                resolve_channel_inspector_role(&app.desired_config, cid, true)
                    .1
                    .is_some()
            );
            app.state.selected_target = Some(SelectionTarget::Channel(cid));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("insp-title-dev").is_some());
        assert!(cx.debug_bounds("insp-virtual-direction-hint").is_some());

        // Physical Output
        view.update(cx, |app, cx| {
            let pos = app
                .desired_config
                .outputs
                .iter()
                .position(|d| d.id == "out-phys")
                .unwrap();
            let cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET + pos as u32);
            assert_eq!(
                resolve_channel_inspector_role(&app.desired_config, cid, true),
                ("Physical Output", None)
            );
            app.state.selected_target = Some(SelectionTarget::Channel(cid));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("insp-title-dev").is_some());
        assert!(cx.debug_bounds("insp-virtual-direction-hint").is_none());
    }

    // Missing kind fallback defaults
    assert_eq!(
        resolve_channel_inspector_role(&VoxidConfig::default(), ChannelId(99), false),
        ("Input", None)
    );
    assert_eq!(
        resolve_channel_inspector_role(
            &VoxidConfig::default(),
            ChannelId(OUTPUT_CHANNEL_ID_OFFSET + 99),
            true
        ),
        ("Output", None)
    );

    let _ = fs::remove_dir_all(&root);
}

#[gpui::test]
fn adr0221_i4_i5_a4_pair_add_numbering_atomic_save_and_single_undo(cx: &mut gpui::TestAppContext) {
    let root = temp_dir("pair-add");
    let cfg_path = root.join("config.toml");
    let rt_dir = root.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    // Seed with existing "Virtual In 1", explicit graph (Some), and explicit order arrays.
    let initial = VoxidConfig {
        inputs: vec![
            InputDevice::new("in-existing", "Virtual In 1"),
            InputDevice::new("in-dup-a", "Virtual In 2"),
            InputDevice::new("in-dup-b", "Virtual In 2"),
        ],
        outputs: vec![OutputDevice::new("out-existing", "Existing Out")],
        input_order: vec![
            "in-existing".to_string(),
            "in-dup-a".to_string(),
            "in-dup-b".to_string(),
        ],
        output_order: vec!["out-existing".to_string()],
        graph: Some(AudioGraphConfig {
            nodes: Vec::new(),
            edges: Vec::new(),
            node_groups: Vec::new(),
        }),
        ..VoxidConfig::default()
    };
    save_config(&cfg_path, &initial).unwrap();

    let (view, cx) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    view.update(cx, |app, _cx| {
        // Pure helper collision avoidance
        assert_eq!(
            next_unique_virtual_io_pair_names_in(&app.desired_config),
            ("Virtual In 3".to_string(), "Virtual Out 3".to_string())
        );
        let (expected_in_id, _) = next_unique_input_id_in(&app.desired_config);
        let (expected_out_id, _) = next_unique_output_id_in(&app.desired_config);

        if let Some(bridge) = app.bridge_mut_for_test() {
            bridge.set_catalog(Box::new(StubCatalog(virtual_supported_snapshot())));
        }
        let saves_before = app.bridge_for_test().unwrap().config_save_count();
        let undo_before = app.undo_stack.len();
        let in_order_before = app.desired_config.input_order.clone();
        let out_order_before = app.desired_config.output_order.clone();

        app.ui.open_picker(DevicePicker {
            kind: PickerKind::InputSource,
            replace_channel: None,
        });
        assert!(app.add_virtual_io_pair());
        assert!(app.ui.picker().is_none());
        app.finish_loading_audio_for_test();

        let saves_after = app.bridge_for_test().unwrap().config_save_count();
        assert_eq!(saves_after - saves_before, 1);
        assert_eq!(app.undo_stack.len() - undo_before, 1);
        assert_eq!(app.desired_config.inputs.len(), 4);
        assert_eq!(app.desired_config.outputs.len(), 2);
        assert_eq!(app.desired_config.input_order, in_order_before);
        assert_eq!(app.desired_config.output_order, out_order_before);
        assert!(app.desired_config.sends.is_empty());

        let added_in = app
            .desired_config
            .inputs
            .iter()
            .find(|d| d.id == expected_in_id)
            .expect("added virtual input");
        assert_eq!(added_in.name, "Virtual In 3");
        assert_eq!(added_in.source_kind, InputSourceKind::Virtual);

        let added_out = app
            .desired_config
            .outputs
            .iter()
            .find(|d| d.id == expected_out_id)
            .expect("added virtual output");
        assert_eq!(added_out.name, "Virtual Out 3");
        assert_eq!(added_out.target_kind, OutputTargetKind::Virtual);

        let selected_pos = app
            .desired_config
            .inputs
            .iter()
            .position(|d| d.id == expected_in_id)
            .unwrap();
        assert_eq!(
            app.state.selected_target,
            Some(SelectionTarget::Channel(ChannelId(selected_pos as u32)))
        );

        let graph = app.desired_config.graph.as_ref().unwrap();
        assert!(graph.edges.is_empty());
        assert!(
            graph
                .nodes
                .iter()
                .any(|n| n.id == format!("in-{expected_in_id}"))
        );
        assert!(
            graph
                .nodes
                .iter()
                .any(|n| n.id == format!("out-{expected_out_id}"))
        );

        // Single undo removes both devices; single redo restores both.
        assert!(app.undo_config());
        assert_eq!(app.desired_config.inputs.len(), 3);
        assert_eq!(app.desired_config.outputs.len(), 1);
        assert!(app.redo_config());
        assert_eq!(app.desired_config.inputs.len(), 4);
        assert_eq!(app.desired_config.outputs.len(), 2);
    });

    // Limit check (MAX_MIXER_INPUTS = 32 / MAX_MIXER_OUTPUTS = 32): atomic failure.
    view.update(cx, |app, _cx| {
        let mut full_inputs_cfg = VoxidConfig::default();
        for i in 0..MAX_MIXER_INPUTS {
            full_inputs_cfg
                .inputs
                .push(InputDevice::new(format!("in-lim-{i}"), format!("In {i}")));
        }
        app.bridge_mut_for_test()
            .unwrap()
            .apply_structural_config_for_test(full_inputs_cfg)
            .unwrap();
        app.sync_desired_from_bridge();
        app.undo_stack.clear();
        app.ui.open_picker(DevicePicker {
            kind: PickerKind::InputSource,
            replace_channel: None,
        });
        assert!(!app.add_virtual_io_pair());
        assert!(app.last_error.is_some());
        assert!(app.ui.picker().is_some());
        assert_eq!(app.desired_config.inputs.len(), MAX_MIXER_INPUTS);
        assert_eq!(app.desired_config.outputs.len(), 0);
        assert!(app.undo_stack.is_empty());

        let mut full_outputs_cfg = VoxidConfig::default();
        for i in 0..MAX_MIXER_OUTPUTS {
            full_outputs_cfg.outputs.push(OutputDevice::new(
                format!("out-lim-{i}"),
                format!("Out {i}"),
            ));
        }
        app.bridge_mut_for_test()
            .unwrap()
            .apply_structural_config_for_test(full_outputs_cfg)
            .unwrap();
        app.sync_desired_from_bridge();
        app.last_error = None;
        app.ui.open_picker(DevicePicker {
            kind: PickerKind::OutputTarget,
            replace_channel: None,
        });
        assert!(!app.add_virtual_io_pair());
        assert!(app.last_error.is_some());
        assert!(app.ui.picker().is_some());
        assert_eq!(app.desired_config.inputs.len(), 0);
        assert_eq!(app.desired_config.outputs.len(), MAX_MIXER_OUTPUTS);
        assert!(app.undo_stack.is_empty());
    });

    // bridge == None: limit exceeded fails with last_error and keeps picker open.
    view.update(cx, |app, _cx| {
        app.detach_bridge_for_test();
        let mut full_inputs_cfg = VoxidConfig::default();
        for i in 0..MAX_MIXER_INPUTS {
            full_inputs_cfg
                .inputs
                .push(InputDevice::new(format!("in-lim-{i}"), format!("In {i}")));
        }
        app.desired_config = full_inputs_cfg;
        app.catalog_snapshot = virtual_supported_snapshot();
        app.last_error = None;
        app.undo_stack.clear();
        app.ui.open_picker(DevicePicker {
            kind: PickerKind::InputSource,
            replace_channel: None,
        });
        assert!(!app.add_virtual_io_pair());
        assert!(app.last_error.is_some());
        assert!(app.ui.picker().is_some());
        assert_eq!(app.desired_config.inputs.len(), MAX_MIXER_INPUTS);
        assert!(app.desired_config.outputs.is_empty());
        assert!(app.undo_stack.is_empty());

        // bridge == None with valid config succeeds in-memory with 1 undo entry.
        app.desired_config = VoxidConfig::default();
        app.last_error = None;
        assert!(app.add_virtual_io_pair());
        assert!(app.ui.picker().is_none());
        assert_eq!(app.desired_config.inputs.len(), 1);
        assert_eq!(app.desired_config.outputs.len(), 1);
        assert_eq!(app.undo_stack.len(), 1);
    });

    let _ = fs::remove_dir_all(&root);
}

#[gpui::test]
fn adr0221_i6_a3_a5_settings_driver_pair_and_density_budgets(cx: &mut gpui::TestAppContext) {
    let root = temp_dir("driver-tab");
    let cfg_path = root.join("nested").join("config.toml");
    let rt_dir = root.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    let (view, cx) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    // ADR 0218: clean startup with missing config.toml keeps !config_path.exists().
    view.update(cx, |app, cx| {
        assert!(!cfg_path.exists());
        if let Some(bridge) = app.bridge_mut_for_test() {
            bridge.set_catalog(Box::new(StubCatalog(virtual_supported_snapshot())));
        }
        app.open_settings_panel();
        app.set_settings_tab(SettingsTab::Driver);
        cx.notify();
    });
    cx.run_until_parked();

    assert!(cx.debug_bounds("settings-driver-direction-guide").is_some());
    assert!(
        cx.debug_bounds("settings-driver-add-virtual-pair-btn")
            .is_some()
    );
    assert!(
        !cfg_path.exists(),
        "opening Settings -> Driver must not create config.toml"
    );

    // NotInstalled -> disabled
    view.update(cx, |app, cx| {
        app.driver_mut_for_test()
            .edit_status_for_test(|status| status.compatibility = Compatibility::NotInstalled);
        cx.notify();
    });
    cx.run_until_parked();
    click_selector(cx, "settings-driver-add-virtual-pair-btn");
    view.update(cx, |app, _cx| {
        assert!(app.desired_config.inputs.is_empty());
        assert!(!cfg_path.exists());
    });

    // Linux + PipeWire Unreachable -> disabled
    view.update(cx, |app, cx| {
        app.driver_mut_for_test()
            .set_platform_for_test(Platform::Linux);
        app.driver_mut_for_test()
            .edit_status_for_test(|status| status.compatibility = Compatibility::NotApplicable);
        app.driver_mut_for_test().edit_status_for_test(|status| {
            status.pipewire = Some(PipeWireStatus::Unreachable {
                reason: "socket missing".to_string(),
            })
        });
        cx.notify();
    });
    cx.run_until_parked();
    click_selector(cx, "settings-driver-add-virtual-pair-btn");
    view.update(cx, |app, _cx| {
        assert!(app.desired_config.inputs.is_empty());
        assert!(!cfg_path.exists());
    });

    // BrowserDemo -> disabled even if Compatible
    view.update(cx, |app, cx| {
        app.driver_mut_for_test()
            .set_platform_for_test(Platform::MacOs);
        app.driver_mut_for_test()
            .edit_status_for_test(|status| status.compatibility = Compatibility::Compatible);
        app.trial_banner = BrowserTrialBannerState::new(RuntimeTarget::BrowserDemo);
        cx.notify();
    });
    cx.run_until_parked();
    click_selector(cx, "settings-driver-add-virtual-pair-btn");
    view.update(cx, |app, _cx| {
        assert!(app.desired_config.inputs.is_empty());
        assert!(!cfg_path.exists());
    });

    // Linux + PipeWire Connected -> enabled and triggers first explicit save!
    view.update(cx, |app, cx| {
        app.trial_banner = BrowserTrialBannerState::new(RuntimeTarget::Native);
        app.driver_mut_for_test()
            .set_platform_for_test(Platform::Linux);
        app.driver_mut_for_test()
            .edit_status_for_test(|status| status.compatibility = Compatibility::NotApplicable);
        app.driver_mut_for_test().edit_status_for_test(|status| {
            status.pipewire = Some(PipeWireStatus::Connected {
                server_version: "1.2.0".to_string(),
            })
        });
        cx.notify();
    });
    cx.run_until_parked();
    click_selector(cx, "settings-driver-add-virtual-pair-btn");
    view.update(cx, |app, _cx| {
        app.finish_loading_audio_for_test();
        assert_eq!(app.desired_config.inputs.len(), 1);
        assert_eq!(app.desired_config.outputs.len(), 1);
        assert!(
            cfg_path.exists(),
            "explicit pair add must persist config.toml"
        );
    });

    // bridge == None -> disabled
    view.update(cx, |app, cx| {
        app.detach_bridge_for_test();
        app.driver_mut_for_test()
            .edit_status_for_test(|status| status.compatibility = Compatibility::Compatible);
        cx.notify();
    });
    cx.run_until_parked();
    click_selector(cx, "settings-driver-add-virtual-pair-btn");
    view.update(cx, |app, _cx| {
        assert_eq!(app.desired_config.inputs.len(), 1);
        assert_eq!(app.desired_config.outputs.len(), 1);
    });

    let _ = fs::remove_dir_all(&root);
}
