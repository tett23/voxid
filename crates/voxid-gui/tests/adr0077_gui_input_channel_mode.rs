//! Tests for ADR 0077: GUI inspector and node editor input channel mode switching.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, VisualTestContext};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    InputChannelMode, InputDevice, MixerSend, NodePosition, OutputDevice, SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, EngineCommand, RuntimeMode};
use voxid::fs as vfs;
use voxid::mixer::{InputId, StereoFrame};
use voxid::ui_state::{CenterPaneMode, ChannelId, GraphSelectionTarget, SelectionTarget};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from("/tmp").join(format!("vx77-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.sends.push(MixerSend {
        input_id: "mic".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "in-mic".to_string(),
                kind: GraphNodeKind::Input,
                label: Some("Mic".to_string()),
                device_id: Some("mic".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 40.0 },
                params: Default::default(),
            },
            GraphNodeConfig {
                id: "out-main".to_string(),
                kind: GraphNodeKind::Output,
                label: Some("Main".to_string()),
                device_id: Some("main".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 320.0, y: 40.0 },
                params: Default::default(),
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
    cfg
}

fn click_bounds(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected element `{selector}` to be rendered"));
    let center = bounds.center();
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: center,
        modifiers: Modifiers::none(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: center,
        modifiers: Modifiers::none(),
        click_count: 1,
    });
    vcx.run_until_parked();
}

#[test]
fn adr0077_i3_bridge_set_input_channel_mode_and_runtime_effect() {
    let dir = temp_dir("bridge");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    assert_eq!(bridge.mode(), RuntimeMode::AttachedClient);
    assert_eq!(
        bridge.config().inputs[0].channel_mode,
        InputChannelMode::Stereo
    );

    // Unknown channel returns error.
    assert!(
        bridge
            .set_input_channel_mode(ChannelId(99), InputChannelMode::MonoL)
            .is_err()
    );

    // Setting same Stereo is a no-op (does not mark dirty).
    bridge
        .set_input_channel_mode(ChannelId(0), InputChannelMode::Stereo)
        .unwrap();
    assert!(!bridge.has_pending_save());

    // Setting MonoL marks dirty (ADR 0072 5s debounce) and sends SetInputChannelMode without error.
    bridge
        .set_input_channel_mode(ChannelId(0), InputChannelMode::MonoL)
        .unwrap();
    assert!(bridge.has_pending_save());
    assert_eq!(
        bridge.config().inputs[0].channel_mode,
        InputChannelMode::MonoL
    );

    // Verify AudioEngineRuntime processes MonoL identically on an in-process runtime instance.
    let mut rt =
        AudioEngineRuntime::new_in_process(sample_config(), RuntimeMode::HeadlessDaemon).unwrap();
    rt.send_command(EngineCommand::SetInputChannelMode {
        id: InputId(0),
        channel_mode: InputChannelMode::MonoL,
    })
    .unwrap();
    let in_buf: Vec<StereoFrame> = vec![[0.6, 0.0]; 128];
    let mut out_buf: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut mon_buf: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let inputs: [&[StereoFrame]; 1] = [&in_buf];
    let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
    let processed = rt.process_block(&inputs, &mut outputs, &mut mon_buf, 128);
    assert_eq!(processed, 128);
    assert!(out_buf[64][0] > 0.3 && out_buf[64][1] > 0.3);
    assert!((out_buf[64][0] - out_buf[64][1]).abs() < 1e-5);

    // Flush persists MonoL to config.toml; subsequent no-op does not increase save count.
    let saves_before = bridge.config_save_count();
    bridge.flush_pending_save().unwrap();
    assert_eq!(bridge.config_save_count(), saves_before + 1);
    assert!(!bridge.has_pending_save());
    let reloaded = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(reloaded.inputs[0].channel_mode, InputChannelMode::MonoL);

    bridge
        .set_input_channel_mode(ChannelId(0), InputChannelMode::MonoL)
        .unwrap();
    assert!(!bridge.has_pending_save());
    bridge.flush_pending_save().unwrap();
    assert_eq!(bridge.config_save_count(), saves_before + 1);

    bridge.shutdown().unwrap();
}

#[gpui::test]
fn adr0077_i3_a2_bridge_and_gui_inspector_and_node_editor_switch(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("gui");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Select channel 0 in left inspector and open node editor with in-mic selected in right pane.
    window
        .update(&mut vcx, |this, window, cx| {
            this.state.selected_target = Some(SelectionTarget::Channel(ChannelId(0)));
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.state.graph_selection =
                Some(GraphSelectionTarget::GraphNode("in-mic".to_string()));
            this.state.right_pane_collapsed = false;
            // The mode buttons sit on the lower edge of the default inspector height.
            this.layout_mut_for_test()
                .edit_for_test(|c| c.inspector_height_px = 400.0);
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    // 1. Click Mono L in left inspector.
    click_bounds(&mut vcx, "insp-chmode-monol");
    window
        .update(&mut vcx, |this, _, _| {
            assert_eq!(
                this.state.channel(ChannelId(0)).unwrap().channel_mode,
                InputChannelMode::MonoL
            );
            let bridge = this.bridge_mut().unwrap();
            assert_eq!(
                bridge.config().inputs[0].channel_mode,
                InputChannelMode::MonoL
            );
            assert!(bridge.has_pending_save());
        })
        .unwrap();

    // Flush and verify no-op re-click in inspector does not mark dirty or increment save count.
    window
        .update(&mut vcx, |this, _, _| {
            this.flush_pending_save().unwrap();
        })
        .unwrap();
    let saves_after_monol = window
        .read_with(&vcx, |this, _| this.config_save_count())
        .unwrap();

    click_bounds(&mut vcx, "insp-chmode-monol");
    window
        .update(&mut vcx, |this, _, _| {
            let bridge = this.bridge_mut().unwrap();
            assert!(!bridge.has_pending_save());
            assert_eq!(this.config_save_count(), saves_after_monol);
        })
        .unwrap();

    // 2. Click Mono R in single canonical node editor inline inspector (`inline-in-chmode-monor`, ADR 0201).
    click_bounds(&mut vcx, "inline-in-chmode-monor");
    window
        .update(&mut vcx, |this, _, _| {
            assert_eq!(
                this.state.channel(ChannelId(0)).unwrap().channel_mode,
                InputChannelMode::MonoR
            );
            let bridge = this.bridge_mut().unwrap();
            assert_eq!(
                bridge.config().inputs[0].channel_mode,
                InputChannelMode::MonoR
            );
            assert!(bridge.has_pending_save());
        })
        .unwrap();

    // 3. Click Mono Sum in single canonical node editor inline inspector (`inline-in-chmode-monosum`).
    click_bounds(&mut vcx, "inline-in-chmode-monosum");
    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.state.channel(ChannelId(0)).unwrap().channel_mode,
                InputChannelMode::MonoSum
            );
        })
        .unwrap();

    // 4. Click Stereo in left inspector (`insp-chmode-stereo`) and flush to disk.
    click_bounds(&mut vcx, "insp-chmode-stereo");
    window
        .update(&mut vcx, |this, _, _| {
            assert_eq!(
                this.state.channel(ChannelId(0)).unwrap().channel_mode,
                InputChannelMode::Stereo
            );
            this.flush_pending_save().unwrap();
        })
        .unwrap();

    let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(saved.inputs[0].channel_mode, InputChannelMode::Stereo);
}
