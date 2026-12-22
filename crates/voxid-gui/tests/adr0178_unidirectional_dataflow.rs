//! Integration tests for root ADR 0178 Phase 5 (PR-6):
//! unidirectional dataflow completion (`I4`, `A3`, `A5`).

#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gpui::{AppContext as _, Modifiers, MouseButton, VisualTestContext, point, px};
use voxid::config::{
    AudioGraphConfig, GraphNodeConfig, GraphNodeKind, InputDevice, NodeGroupConfig, NodePosition,
    OutputDevice, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, IpcRequest, IpcResponse, IpcServer, RuntimeLock,
    RuntimeMode, engine_endpoint,
};
use voxid::fs as vfs;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;
use voxid_gui::app::actions::{
    AppAction, AppEffect, BridgeEffect, SessionAudioState, reduce_with_session,
};
use voxid_gui::state_actions::StateAction;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0178-p6-{label}-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    x: f32,
    y: f32,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("mic"), 60.0, 120.0),
            node_cfg("n-gain", GraphNodeKind::GainPan, None, 260.0, 120.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("stream"), 500.0, 120.0),
        ],
        edges: Vec::new(),
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: Vec::new(),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 260.0, y: 280.0 },
        }],
    });
    cfg.normalized()
}

fn non_test_prefix(src: &str) -> &str {
    src.split("\n#[cfg(test)]").next().unwrap_or(src)
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

#[gpui::test]
fn adr0178_i4_a3_master_bypass_and_actions_rollback_on_bridge_error(cx: &mut gpui::TestAppContext) {
    // 1. Pure reducer (`reduce_with_session`) manages SessionAudioState::master_bypass.
    let cfg = sample_config();
    let s0 = SessionAudioState::default();
    assert!(!s0.master_bypass);

    let (c1, s1) =
        reduce_with_session(&cfg, &s0, AppAction::SetMasterBypass { bypass: true }).unwrap();
    assert_eq!(c1, cfg.normalized());
    assert!(s1.master_bypass);

    let (c2, s2) = reduce_with_session(
        &c1,
        &s1,
        StateAction::SetInputGainDb {
            id: "mic".to_string(),
            gain_db: -6.0,
        },
    )
    .unwrap();
    assert!((c2.inputs[0].gain_db - (-6.0)).abs() < 1e-5);
    assert!(
        s2.master_bypass,
        "unrelated action must preserve session state"
    );

    let (c3, s3) =
        reduce_with_session(&c2, &s2, AppAction::SetMasterBypass { bypass: false }).unwrap();
    assert_eq!(c3, c2);
    assert!(!s3.master_bypass);

    assert!(
        reduce_with_session(
            &cfg,
            &s0,
            StateAction::SetInputGainDb {
                id: "missing".to_string(),
                gain_db: -3.0,
            }
        )
        .is_err()
    );

    // 2. Embedded runtime: dispatch_action updates session_audio + projected state.
    let dir_ok = temp_dir("mb-ok");
    let cfg_path_ok = dir_ok.join("config.toml");
    let rt_dir_ok = dir_ok.join("rt");
    fs::create_dir_all(&rt_dir_ok).unwrap();
    vfs::save_config(&cfg_path_ok, &cfg).unwrap();

    let app_ok =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path_ok, rt_dir_ok));
    app_ok.update(cx, |this, _| {
        assert!(!this.session_audio.master_bypass);
        assert!(!this.state.master_bypass);
        assert!(this.dispatch_action(AppAction::SetMasterBypass { bypass: true }));
        assert!(this.session_audio.master_bypass);
        assert!(this.state.master_bypass);
        assert!(this.last_error.is_none());

        assert!(this.dispatch_action(AppAction::SetMasterBypass { bypass: false }));
        assert!(!this.session_audio.master_bypass);
        assert!(!this.state.master_bypass);
        assert!(this.last_error.is_none());

        // AppEffect / BridgeEffect dispatch works without panicking or losing errors.
        assert!(this.dispatch_effect(AppEffect::SaveConfigNow));
        assert!(this.dispatch_effect(BridgeEffect::FlushPendingSave));
        assert!(this.dispatch_effect(BridgeEffect::ResetHowlingGuard));
        assert!(this.last_error.is_none());

        if let Some(b) = this.bridge_mut_for_test() {
            let _ = b.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir_ok);

    // 3. AttachedClient rejecting SetMasterBypass and CommitConfig/LiveCommit rolls back both.
    let dir_err = temp_dir("mb-err");
    let cfg_path_err = dir_err.join("config.toml");
    let rt_dir_err = dir_err.join("rt");
    fs::create_dir_all(&rt_dir_err).unwrap();
    vfs::save_config(&cfg_path_err, &cfg).unwrap();

    let _daemon_lock = RuntimeLock::acquire(&rt_dir_err).unwrap();
    let sock_path = engine_endpoint(&rt_dir_err);
    let server = IpcServer::bind(&sock_path).unwrap();
    let runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let status = runtime.status();
    let cfg_srv = cfg.clone();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop_flag);
    let handle = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| match req {
                IpcRequest::Status => IpcResponse::Status(status.clone()),
                IpcRequest::GetConfig => IpcResponse::Config(cfg_srv.clone()),
                IpcRequest::SendCommand(EngineCommand::SetMasterBypass(_)) => IpcResponse::Error {
                    code: "rejected".to_string(),
                    message: "simulated bypass failure".to_string(),
                },
                IpcRequest::LiveCommit(_) | IpcRequest::CommitConfig { .. } => IpcResponse::Error {
                    code: "rejected".to_string(),
                    message: "simulated commit failure".to_string(),
                },
                _ => IpcResponse::Ok,
            });
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });

    let app_err = cx
        .new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path_err, rt_dir_err));
    app_err.update(cx, |this, _| {
        let before_cfg = this.desired_config.clone();
        assert!(!this.dispatch_action(AppAction::SetMasterBypass { bypass: true }));
        assert!(!this.session_audio.master_bypass);
        assert!(!this.state.master_bypass);
        assert_eq!(this.desired_config, before_cfg);
        assert!(
            this.last_error
                .as_deref()
                .is_some_and(|e| e.contains("simulated bypass failure")),
            "expected bypass error in last_error, got {:?}",
            this.last_error
        );

        assert!(!this.dispatch_with_undo(StateAction::SetInputGainDb {
            id: "mic".to_string(),
            gain_db: -9.0,
        }));
        assert_eq!(this.desired_config, before_cfg);
        assert!(this.undo_stack.is_empty());
        assert!(
            this.last_error
                .as_deref()
                .is_some_and(|e| e.contains("simulated commit failure")),
            "expected commit error in last_error, got {:?}",
            this.last_error
        );

        if let Some(b) = this.bridge_mut_for_test() {
            let _ = b.shutdown();
        }
    });

    stop_flag.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir_err);
}

#[gpui::test]
fn adr0178_i4_a3_node_drag_preview_commits_once_on_mouse_up(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("drag-preview");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let node_bounds = vcx
        .debug_bounds("graph-node-n-gain")
        .expect("n-gain node bounds");
    let start_pt = node_bounds.center();
    let step1 = start_pt + point(px(16.0), px(12.0));
    let step2 = start_pt + point(px(40.0), px(32.0));
    let end_pt = start_pt + point(px(64.0), px(48.0));

    let initial_pos = NodePosition { x: 260.0, y: 120.0 };

    vcx.simulate_mouse_move(start_pt, None, Modifiers::default());
    vcx.simulate_mouse_down(start_pt, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(step1, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(step2, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(end_pt, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();

    // During drag, bridge and desired_config must remain untouched; only drag_preview_graph moves.
    window
        .update(&mut vcx, |this, _, _| {
            let committed_pos = this
                .bridge_for_test()
                .unwrap()
                .committed_config()
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-gain")
                .unwrap()
                .position;
            let desired_pos = this
                .desired_config
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-gain")
                .unwrap()
                .position;
            let preview_pos = this
                .node_editor()
                .preview_graph()
                .expect("drag_preview_graph must be populated during drag")
                .nodes
                .iter()
                .find(|n| n.id == "n-gain")
                .unwrap()
                .position;
            assert_eq!(
                committed_pos, initial_pos,
                "drag move must not mutate bridge before mouse_up"
            );
            assert_eq!(
                desired_pos, initial_pos,
                "drag move must not mutate desired_config before mouse_up"
            );
            assert_ne!(
                preview_pos, initial_pos,
                "drag preview position must update during mouse_move"
            );
            assert!(
                this.undo_stack.is_empty(),
                "drag move must not push undo entries before mouse_up"
            );
        })
        .unwrap();

    // On mouse_up, commit SetGraph once and record exactly 1 undo entry.
    vcx.simulate_mouse_up(end_pt, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            assert!(this.node_editor().preview_graph().is_none());
            assert_eq!(this.undo_stack.len(), 1);
            let committed_pos = this
                .bridge_for_test()
                .unwrap()
                .committed_config()
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-gain")
                .unwrap()
                .position;
            let desired_pos = this
                .desired_config
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-gain")
                .unwrap()
                .position;
            assert_eq!(committed_pos, desired_pos);
            assert_ne!(committed_pos, initial_pos);

            // Single undo restores initial position cleanly.
            assert!(this.undo_config());
            let restored = this
                .desired_config
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-gain")
                .unwrap()
                .position;
            assert_eq!(restored, initial_pos);

            if let Some(b) = this.bridge_mut_for_test() {
                let _ = b.shutdown();
            }
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0178_i4_a3_no_direct_desired_config_assignment() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("src");
    let actions_path = src_dir.join("app").join("actions.rs");
    assert!(actions_path.exists(), "app/actions.rs must exist");

    let mut files = Vec::new();
    collect_rs_files(&src_dir, &mut files);
    files.sort();

    // Approved `let _ = .*bridge\.` allowlist is empty in Phase 5.
    const ALLOWED_DISCARDED_BRIDGE_CALLS: &[(&str, &str)] = &[];

    let mut desired_violations = Vec::new();
    let mut bridge_discard_violations = Vec::new();
    let mut removed_symbol_violations = Vec::new();

    for path in &files {
        let rel = path
            .strip_prefix(&src_dir)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let full_src = fs::read_to_string(path).unwrap();
        let src = non_test_prefix(&full_src);

        for (idx, line) in src.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            if rel != "app/actions.rs"
                && (line.contains("self.desired_config =")
                    || line.contains("this.desired_config ="))
            {
                desired_violations.push(format!("{rel}:{}: {trimmed}", idx + 1));
            }
            if line.contains("drag_start_graph_snapshot")
                || line.contains("can_swap_compiled_graph_in_place")
            {
                removed_symbol_violations.push(format!("{rel}:{}: {trimmed}", idx + 1));
            }
            if let Some(after) = trimmed.strip_prefix("let _ =")
                && after.contains("bridge.")
            {
                let allowed = ALLOWED_DISCARDED_BRIDGE_CALLS
                    .iter()
                    .any(|(f, pat)| *f == rel && trimmed.contains(pat));
                if !allowed {
                    bridge_discard_violations.push(format!("{rel}:{}: {trimmed}", idx + 1));
                }
            }
        }
    }

    assert!(
        desired_violations.is_empty(),
        "direct desired_config assignments outside app/actions.rs:\n{}",
        desired_violations.join("\n")
    );
    assert!(
        removed_symbol_violations.is_empty(),
        "removed Phase 5 symbols still present in src/:\n{}",
        removed_symbol_violations.join("\n")
    );
    assert!(
        bridge_discard_violations.is_empty(),
        "unapproved `let _ = .*bridge.` calls in src/:\n{}",
        bridge_discard_violations.join("\n")
    );

    let actions_src = fs::read_to_string(&actions_path).unwrap();
    for required in [
        "pub type AppAction",
        "pub type AppEffect",
        "pub enum BridgeEffect",
        "pub fn dispatch_action",
        "pub fn dispatch_effect",
        "reduce_with_session",
    ] {
        assert!(
            actions_src.contains(required),
            "app/actions.rs missing `{required}`"
        );
    }
    assert!(
        !actions_src.contains("if let crate::state_actions::StateAction::SetMasterBypass")
            && !actions_src.contains("if let StateAction::SetMasterBypass"),
        "app/actions.rs must route SetMasterBypass via reduce_with_session instead of a special-case branch"
    );

    let app_src = fs::read_to_string(src_dir.join("app/views/node_editor/render.rs")).unwrap();
    assert!(
        !app_src.contains("let _ = this.handle_endpoint_drag_mouse_move("),
        "app.rs must handle the return value of handle_endpoint_drag_mouse_move cleanly"
    );
}
