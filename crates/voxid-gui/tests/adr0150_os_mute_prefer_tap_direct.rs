//! GUI tests for ADR 0150: Prefer `Mute OS Direct` (`CATapMuted`) over hardware mute
//! (`kAudioDevicePropertyMute`) when any `InputSourceKind::SystemAudio` input is present.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{AppAudioSelector, InputDevice, InputSourceKind, OutputDevice, VoxidConfig};
use voxid::io::OsOutputMuteBackend;
use voxid::ui_state::ChannelId;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0150-{label}-{}-{n}", std::process::id()));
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
        st.muted = muted;
        Ok(())
    }
}

fn find_cid(app: &VoxidApp, id: &str) -> ChannelId {
    let idx = app
        .bridge()
        .unwrap()
        .config()
        .inputs
        .iter()
        .position(|d| d.id == id)
        .unwrap();
    ChannelId(idx as u32)
}

#[gpui::test]
async fn adr0150_a1_i1_i4_os_mute_prefers_tap_direct_when_system_audio_present(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("a1");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-mic", "Mic"));
    let mut sys1 = InputDevice::new("sys-1", "System Audio 1");
    sys1.source_kind = InputSourceKind::SystemAudio;
    sys1.mute_system_output = false;
    cfg.inputs.push(sys1);
    let mut sys2 = InputDevice::new("sys-2", "System Audio 2");
    sys2.source_kind = InputSourceKind::SystemAudio;
    sys2.mute_system_output = true;
    cfg.inputs.push(sys2);
    let mut app_in = InputDevice::new("app-1", "App Audio");
    app_in.source_kind = InputSourceKind::Application;
    app_in.app_selector = Some(AppAudioSelector {
        bundle_id: Some("com.example.App".to_string()),
        process_name: Some("App".to_string()),
        pid: Some(123),
    });
    app_in.mute_system_output = false;
    cfg.inputs.push(app_in);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    fs::write(&cfg_path, cfg.to_toml_string().unwrap()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let (supported_backend, supported_state) =
        MockOsOutputMuteBackend::new(Some("BuiltInSpeaker"), true, false);
    window
        .update(&mut vcx, |this, _window, _cx| {
            let sys1_cid = find_cid(this, "sys-1");
            let sys2_cid = find_cid(this, "sys-2");
            let app_cid = find_cid(this, "app-1");

            this.set_os_output_mute_backend_for_test(Box::new(supported_backend));
            this.toggle_os_output_mute();

            assert!(this.os_mute().tap_fallback().active);
            assert!(!this.os_mute().is_output_muted());
            assert_eq!(this.last_error, None);
            assert!(supported_state.borrow().set_calls.is_empty());
            assert!(!supported_state.borrow().muted);
            assert_eq!(
                this.os_mute().tap_fallback().previous_states,
                vec![(sys1_cid, false), (sys2_cid, true)]
            );
            assert!(this.is_system_audio_mute_direct(sys1_cid));
            assert!(this.is_system_audio_mute_direct(sys2_cid));
            assert!(!this.is_system_audio_mute_direct(app_cid));

            // Second toggle restores pre-fallback values and keeps hardware mute untouched.
            this.toggle_os_output_mute();
            assert!(!this.os_mute().tap_fallback().active);
            assert!(this.os_mute().tap_fallback().previous_states.is_empty());
            assert!(!this.os_mute().is_output_muted());
            assert_eq!(this.last_error, None);
            assert!(supported_state.borrow().set_calls.is_empty());
            assert!(!this.is_system_audio_mute_direct(sys1_cid));
            assert!(this.is_system_audio_mute_direct(sys2_cid));
            assert!(!this.is_system_audio_mute_direct(app_cid));
        })
        .unwrap();
}

#[gpui::test]
async fn adr0150_a2_i2_os_mute_uses_hardware_mute_without_system_audio(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("a2");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-mic", "Mic"));
    let mut app_in = InputDevice::new("app-1", "App Audio");
    app_in.source_kind = InputSourceKind::Application;
    app_in.app_selector = Some(AppAudioSelector {
        bundle_id: Some("com.example.App".to_string()),
        process_name: Some("App".to_string()),
        pid: Some(123),
    });
    app_in.mute_system_output = false;
    cfg.inputs.push(app_in);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    fs::write(&cfg_path, cfg.to_toml_string().unwrap()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let (supported_backend, supported_state) =
        MockOsOutputMuteBackend::new(Some("BuiltInSpeaker"), true, false);
    window
        .update(&mut vcx, |this, _window, _cx| {
            let app_cid = find_cid(this, "app-1");

            this.set_os_output_mute_backend_for_test(Box::new(supported_backend));
            this.toggle_os_output_mute();

            assert!(!this.os_mute().tap_fallback().active);
            assert!(this.os_mute().is_output_muted());
            assert_eq!(this.last_error, None);
            assert!(supported_state.borrow().muted);
            assert_eq!(
                supported_state.borrow().set_calls,
                vec![("BuiltInSpeaker".to_string(), true)]
            );
            assert!(!this.is_system_audio_mute_direct(app_cid));

            this.toggle_os_output_mute();
            assert!(!this.os_mute().tap_fallback().active);
            assert!(!this.os_mute().is_output_muted());
            assert_eq!(this.last_error, None);
            assert!(!supported_state.borrow().muted);
            assert_eq!(
                supported_state.borrow().set_calls,
                vec![
                    ("BuiltInSpeaker".to_string(), true),
                    ("BuiltInSpeaker".to_string(), false),
                ]
            );
        })
        .unwrap();
}

#[gpui::test]
async fn adr0150_a3_i3_os_mute_unmutes_hardware_mute_first_when_already_muted(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("a3");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    let mut sys1 = InputDevice::new("sys-1", "System Audio 1");
    sys1.source_kind = InputSourceKind::SystemAudio;
    sys1.mute_system_output = false;
    cfg.inputs.push(sys1);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    fs::write(&cfg_path, cfg.to_toml_string().unwrap()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let (already_muted_backend, backend_state) =
        MockOsOutputMuteBackend::new(Some("BuiltInSpeaker"), true, true);
    window
        .update(&mut vcx, |this, _window, _cx| {
            let sys1_cid = find_cid(this, "sys-1");

            this.set_os_output_mute_backend_for_test(Box::new(already_muted_backend));
            assert!(this.os_mute().is_output_muted());
            assert!(!this.os_mute().tap_fallback().active);

            // First toggle unmutes hardware mute before switching to tap direct.
            this.toggle_os_output_mute();
            assert!(!this.os_mute().is_output_muted());
            assert!(!this.os_mute().tap_fallback().active);
            assert_eq!(this.last_error, None);
            assert!(!backend_state.borrow().muted);
            assert_eq!(
                backend_state.borrow().set_calls,
                vec![("BuiltInSpeaker".to_string(), false)]
            );
            assert!(!this.is_system_audio_mute_direct(sys1_cid));

            // Next toggle activates Mute OS Direct without touching hardware mute.
            this.toggle_os_output_mute();
            assert!(this.os_mute().tap_fallback().active);
            assert!(!this.os_mute().is_output_muted());
            assert_eq!(this.last_error, None);
            assert!(this.is_system_audio_mute_direct(sys1_cid));
            assert_eq!(backend_state.borrow().set_calls.len(), 1);
        })
        .unwrap();
}

#[gpui::test]
async fn adr0150_a4_i1_reconcile_adr0135_tap_fallback_expectations(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a4");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    let mut sys1 = InputDevice::new("sys-1", "System Audio 1");
    sys1.source_kind = InputSourceKind::SystemAudio;
    sys1.mute_system_output = false;
    cfg.inputs.push(sys1);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    fs::write(&cfg_path, cfg.to_toml_string().unwrap()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let (unsupported_backend, unsupported_state) =
        MockOsOutputMuteBackend::new(Some("FOSTEX-USB-DAC"), false, false);
    window
        .update(&mut vcx, |this, _window, _cx| {
            let sys1_cid = find_cid(this, "sys-1");

            this.set_os_output_mute_backend_for_test(Box::new(unsupported_backend));
            this.toggle_os_output_mute();
            assert!(this.os_mute().tap_fallback().active);
            assert!(!this.os_mute().is_output_muted());
            assert_eq!(this.last_error, None);
            assert!(unsupported_state.borrow().set_calls.is_empty());
            assert!(this.is_system_audio_mute_direct(sys1_cid));

            this.restore_os_output_mute_on_exit();
            assert!(!this.os_mute().tap_fallback().active);
            assert!(!this.is_system_audio_mute_direct(sys1_cid));
        })
        .unwrap();
}

#[gpui::test]
async fn adr0154_a1_i1_disabled_system_audio_uses_hardware_mute(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("adr0154-a1");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    let mut sys1 = InputDevice::new("sys-1", "System Audio 1");
    sys1.source_kind = InputSourceKind::SystemAudio;
    sys1.enabled = false;
    sys1.mute_system_output = false;
    cfg.inputs.push(sys1);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    fs::write(&cfg_path, cfg.to_toml_string().unwrap()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let (supported_backend, supported_state) =
        MockOsOutputMuteBackend::new(Some("BuiltInSpeaker"), true, false);
    window
        .update(&mut vcx, |this, _window, _cx| {
            let sys1_cid = find_cid(this, "sys-1");

            this.set_os_output_mute_backend_for_test(Box::new(supported_backend));
            this.toggle_os_output_mute();

            assert!(!this.os_mute().tap_fallback().active);
            assert!(this.os_mute().is_output_muted());
            assert_eq!(this.last_error, None);
            assert_eq!(
                supported_state.borrow().set_calls,
                vec![("BuiltInSpeaker".to_string(), true)]
            );
            assert!(!this.is_system_audio_mute_direct(sys1_cid));
        })
        .unwrap();
}

#[gpui::test]
async fn adr0154_a2_i2_enabled_system_audio_prefers_tap_direct(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("adr0154-a2");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    let mut sys1 = InputDevice::new("sys-1", "System Audio 1");
    sys1.source_kind = InputSourceKind::SystemAudio;
    sys1.enabled = true;
    sys1.mute_system_output = false;
    cfg.inputs.push(sys1);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    fs::write(&cfg_path, cfg.to_toml_string().unwrap()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let (supported_backend, supported_state) =
        MockOsOutputMuteBackend::new(Some("BuiltInSpeaker"), true, false);
    window
        .update(&mut vcx, |this, _window, _cx| {
            let sys1_cid = find_cid(this, "sys-1");

            this.set_os_output_mute_backend_for_test(Box::new(supported_backend));
            this.toggle_os_output_mute();

            assert!(this.os_mute().tap_fallback().active);
            assert!(!this.os_mute().is_output_muted());
            assert_eq!(this.last_error, None);
            assert!(supported_state.borrow().set_calls.is_empty());
            assert!(this.is_system_audio_mute_direct(sys1_cid));
        })
        .unwrap();
}

#[gpui::test]
async fn adr0154_a3_i3_disabled_system_audio_reports_error_when_hw_mute_unsupported(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("adr0154-a3");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    let mut sys1 = InputDevice::new("sys-1", "System Audio 1");
    sys1.source_kind = InputSourceKind::SystemAudio;
    sys1.enabled = false;
    sys1.mute_system_output = false;
    cfg.inputs.push(sys1);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    fs::write(&cfg_path, cfg.to_toml_string().unwrap()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let (unsupported_backend, unsupported_state) =
        MockOsOutputMuteBackend::new(Some("FOSTEX-USB-DAC"), false, false);
    window
        .update(&mut vcx, |this, _window, _cx| {
            let sys1_cid = find_cid(this, "sys-1");

            this.set_os_output_mute_backend_for_test(Box::new(unsupported_backend));
            this.toggle_os_output_mute();

            assert!(!this.os_mute().tap_fallback().active);
            assert!(!this.os_mute().is_output_muted());
            assert!(this.last_error.is_some());
            assert!(unsupported_state.borrow().set_calls.is_empty());
            assert!(!this.is_system_audio_mute_direct(sys1_cid));
        })
        .unwrap();
}
