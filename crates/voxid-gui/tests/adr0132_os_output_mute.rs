//! GUI tests for ADR 0132: OS default output mute toggle, clean-exit mute guard,
//! and System Audio `Mute OS Direct` inspector control.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{InputDevice, InputSourceKind, OutputDevice, VoxidConfig};
use voxid::io::OsOutputMuteBackend;
use voxid::ui_state::{ChannelId, SelectionTarget};
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0132-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[derive(Default)]
struct MockMuteState {
    default_uid: Option<String>,
    settable: bool,
    muted: bool,
    set_calls: Vec<(String, bool)>,
    fail_set: bool,
}

#[derive(Clone)]
struct MockOsOutputMuteBackend {
    state: Rc<RefCell<MockMuteState>>,
}

impl MockOsOutputMuteBackend {
    fn new(uid: Option<&str>, settable: bool, muted: bool) -> (Self, Rc<RefCell<MockMuteState>>) {
        let state = Rc::new(RefCell::new(MockMuteState {
            default_uid: uid.map(str::to_string),
            settable,
            muted,
            set_calls: Vec::new(),
            fail_set: false,
        }));
        (
            Self {
                state: Rc::clone(&state),
            },
            state,
        )
    }
}

impl OsOutputMuteBackend for MockOsOutputMuteBackend {
    fn default_output_uid(&self) -> Option<String> {
        self.state.borrow().default_uid.clone()
    }

    fn is_mute_settable(&self, _device_uid: &str) -> bool {
        self.state.borrow().settable
    }

    fn get_mute(&self, _device_uid: &str) -> Result<bool, String> {
        Ok(self.state.borrow().muted)
    }

    fn set_mute(&self, device_uid: &str, muted: bool) -> Result<(), String> {
        let mut st = self.state.borrow_mut();
        st.set_calls.push((device_uid.to_string(), muted));
        if st.fail_set {
            return Err("mock set_mute failure".to_string());
        }
        st.muted = muted;
        Ok(())
    }
}

#[gpui::test]
async fn adr0132_a1_top_bar_os_mute_toggle_and_unsupported_error(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a1");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    fs::write(&cfg_path, cfg.to_toml_string().unwrap()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Top-bar toggle button is rendered.
    assert!(vcx.debug_bounds("os-output-mute-toggle").is_some());

    // 1. Supported device: toggle muting ON then OFF, verifying I3 (internal mixer untouched).
    let (backend, mock_state) = MockOsOutputMuteBackend::new(Some("BuiltInSpeaker"), true, false);
    window
        .update(&mut vcx, |this, _window, cx| {
            let monitor_idx_before = this.selected_monitor_device_idx;
            let out_mon_before = this.output_monitor_enabled.clone();
            let ch_enabled_before = this.state.channel(ChannelId(0)).map(|c| c.enabled);

            this.set_os_output_mute_backend_for_test(Box::new(backend));
            assert!(!this.os_output_muted);
            assert!(this.os_output_mute_supported);

            this.toggle_os_output_mute();
            assert!(this.os_output_muted);
            assert!(this.os_output_mute_guard.voxid_applied_mute);
            assert!(mock_state.borrow().muted);
            assert_eq!(this.last_error, None);

            // I3: internal monitor/mixer states are unchanged.
            assert_eq!(this.selected_monitor_device_idx, monitor_idx_before);
            assert_eq!(this.output_monitor_enabled, out_mon_before);
            assert_eq!(
                this.state.channel(ChannelId(0)).map(|c| c.enabled),
                ch_enabled_before
            );

            this.toggle_os_output_mute();
            assert!(!this.os_output_muted);
            assert!(!this.os_output_mute_guard.voxid_applied_mute);
            assert!(!mock_state.borrow().muted);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 2. Unsupported device: returns explicit error in `last_error` and keeps `voxid_applied_mute == false`.
    let (unsupported_backend, unsupported_state) =
        MockOsOutputMuteBackend::new(Some("VirtualDriver"), false, false);
    window
        .update(&mut vcx, |this, _window, cx| {
            this.set_os_output_mute_backend_for_test(Box::new(unsupported_backend));
            assert!(!this.os_output_mute_supported);

            this.toggle_os_output_mute();
            assert!(!this.os_output_muted);
            assert!(!this.os_output_mute_guard.voxid_applied_mute);
            assert!(
                this.last_error
                    .as_deref()
                    .is_some_and(|e| e.contains("does not support mute control"))
            );
            assert!(unsupported_state.borrow().set_calls.is_empty());
            cx.notify();
        })
        .unwrap();
}

#[gpui::test]
async fn adr0132_a2_i1_os_mute_guard_restores_on_clean_exit(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a2");
    let cfg_path = dir.join("config.toml");
    fs::write(&cfg_path, VoxidConfig::default().to_toml_string().unwrap()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Case 1: Unmuted at start -> voxid mutes -> clean exit restores to false once.
    let (backend1, state1) = MockOsOutputMuteBackend::new(Some("Speaker-1"), true, false);
    window
        .update(&mut vcx, |this, _window, _cx| {
            this.set_os_output_mute_backend_for_test(Box::new(backend1));
            this.toggle_os_output_mute();
            assert!(this.os_output_mute_guard.voxid_applied_mute);

            this.restore_os_output_mute_on_exit();
            // Calling a second time (e.g., Drop after on_app_quit) must be a no-op.
            this.restore_os_output_mute_on_exit();

            assert!(!this.os_output_mute_guard.voxid_applied_mute);
            assert!(!state1.borrow().muted);
            assert_eq!(
                state1.borrow().set_calls,
                vec![
                    ("Speaker-1".to_string(), true),
                    ("Speaker-1".to_string(), false),
                ]
            );
        })
        .unwrap();

    // Case 2: Already muted at start -> clean exit must NOT call set_mute.
    let (backend2, state2) = MockOsOutputMuteBackend::new(Some("Speaker-2"), true, true);
    window
        .update(&mut vcx, |this, _window, _cx| {
            this.set_os_output_mute_backend_for_test(Box::new(backend2));
            assert!(this.os_output_muted);
            assert!(!this.os_output_mute_guard.voxid_applied_mute);

            this.restore_os_output_mute_on_exit();
            assert!(state2.borrow().set_calls.is_empty());
            assert!(state2.borrow().muted);
        })
        .unwrap();

    // Case 3: Muted by voxid, then manually unmuted -> clean exit must NOT call set_mute again.
    let (backend3, state3) = MockOsOutputMuteBackend::new(Some("Speaker-3"), true, false);
    window
        .update(&mut vcx, |this, _window, _cx| {
            this.set_os_output_mute_backend_for_test(Box::new(backend3));
            this.toggle_os_output_mute();
            this.toggle_os_output_mute();
            assert!(!this.os_output_mute_guard.voxid_applied_mute);

            let calls_before_exit = state3.borrow().set_calls.len();
            this.restore_os_output_mute_on_exit();
            assert_eq!(state3.borrow().set_calls.len(), calls_before_exit);
        })
        .unwrap();
}

#[gpui::test]
async fn adr0132_a4_gui_system_audio_mute_direct_inspector_toggle(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a4");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    let mut sys = InputDevice::new("sys-1", "System Audio");
    sys.source_kind = InputSourceKind::SystemAudio;
    cfg.inputs.push(sys);
    fs::write(&cfg_path, cfg.to_toml_string().unwrap()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _window, cx| {
            this.state.selected_target = Some(SelectionTarget::Channel(ChannelId(0)));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("insp-sys-mute-direct").is_some());

    window
        .update(&mut vcx, |this, _window, cx| {
            assert!(!this.is_system_audio_mute_direct(ChannelId(0)));
            this.toggle_system_audio_mute_direct(ChannelId(0));
            assert!(this.is_system_audio_mute_direct(ChannelId(0)));
            assert!(
                this.bridge()
                    .unwrap()
                    .config()
                    .inputs[0]
                    .mute_system_output
            );
            cx.notify();
        })
        .unwrap();
}
