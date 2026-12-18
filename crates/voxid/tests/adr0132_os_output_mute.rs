//! Integration tests for ADR 0132 (CoreAudio `kAudioDevicePropertyMute` scope fallback,
//! `InputDevice.mute_system_output` config backward compatibility, and `CATapMuted` dispatch).

use voxid::config::{InputDevice, InputSourceKind, VoxidConfig};
use voxid::io::{OsOutputMuteBackend, OsOutputMuteGuard, UnsupportedOsOutputMuteBackend};

#[cfg(target_os = "macos")]
mod macos_tests {
    use std::cell::RefCell;

    use voxid::io_macos::{
        CaTapMuteBehavior, CoreAudioPropertyDispatch, apply_tap_mute_behavior_with, get_mute_with,
        is_mute_settable_with, resolve_mute_scope_with, set_mute_with,
    };

    const MUTE_SELECTOR: u32 = u32::from_be_bytes(*b"mute");
    const SCOPE_OUTPUT: u32 = u32::from_be_bytes(*b"outp");
    const SCOPE_GLOBAL: u32 = u32::from_be_bytes(*b"glob");

    struct MockCoreAudioDispatch {
        output_settable: bool,
        global_settable: bool,
        muted_value: RefCell<u32>,
        calls: RefCell<Vec<(String, u32, u32)>>,
    }

    impl MockCoreAudioDispatch {
        fn new(output_settable: bool, global_settable: bool, initial_muted: bool) -> Self {
            Self {
                output_settable,
                global_settable,
                muted_value: RefCell::new(u32::from(initial_muted)),
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl CoreAudioPropertyDispatch for MockCoreAudioDispatch {
        fn is_property_settable(
            &self,
            _object_id: u32,
            selector: u32,
            scope: u32,
            element: u32,
        ) -> bool {
            assert_eq!(selector, MUTE_SELECTOR);
            assert_eq!(element, 0);
            self.calls
                .borrow_mut()
                .push(("is_settable".to_string(), selector, scope));
            if scope == SCOPE_OUTPUT {
                self.output_settable
            } else if scope == SCOPE_GLOBAL {
                self.global_settable
            } else {
                false
            }
        }

        fn get_u32_property(
            &self,
            _object_id: u32,
            selector: u32,
            scope: u32,
            element: u32,
        ) -> Result<u32, i32> {
            assert_eq!(selector, MUTE_SELECTOR);
            assert_eq!(element, 0);
            self.calls
                .borrow_mut()
                .push(("get".to_string(), selector, scope));
            Ok(*self.muted_value.borrow())
        }

        fn set_u32_property(
            &self,
            _object_id: u32,
            selector: u32,
            scope: u32,
            element: u32,
            value: u32,
        ) -> Result<(), i32> {
            assert_eq!(selector, MUTE_SELECTOR);
            assert_eq!(element, 0);
            self.calls
                .borrow_mut()
                .push(("set".to_string(), selector, scope));
            *self.muted_value.borrow_mut() = value;
            Ok(())
        }
    }

    #[test]
    fn adr0132_a3_i2_coreaudio_mute_property_scope_fallback() {
        // 1. ScopeOutput supported -> prefers ScopeOutput without trying ScopeGlobal.
        let d_out = MockCoreAudioDispatch::new(true, true, false);
        assert!(is_mute_settable_with(&d_out, 42));
        assert_eq!(resolve_mute_scope_with(&d_out, 42), Some(SCOPE_OUTPUT));
        set_mute_with(&d_out, 42, true).unwrap();
        assert!(get_mute_with(&d_out, 42).unwrap());
        assert!(
            d_out
                .calls
                .borrow()
                .iter()
                .all(|(_, sel, scope)| *sel == MUTE_SELECTOR && *scope == SCOPE_OUTPUT)
        );

        // 2. ScopeOutput unsupported, ScopeGlobal supported -> falls back to ScopeGlobal.
        let d_glob = MockCoreAudioDispatch::new(false, true, false);
        assert_eq!(resolve_mute_scope_with(&d_glob, 42), Some(SCOPE_GLOBAL));
        set_mute_with(&d_glob, 42, true).unwrap();
        assert!(get_mute_with(&d_glob, 42).unwrap());
        let calls = d_glob.calls.borrow();
        assert_eq!(
            calls[0],
            ("is_settable".to_string(), MUTE_SELECTOR, SCOPE_OUTPUT)
        );
        assert_eq!(
            calls[1],
            ("is_settable".to_string(), MUTE_SELECTOR, SCOPE_GLOBAL)
        );

        // 3. Neither supported -> returns Err.
        let d_none = MockCoreAudioDispatch::new(false, false, false);
        assert!(!is_mute_settable_with(&d_none, 42));
        assert!(set_mute_with(&d_none, 42, true).is_err());
        assert!(get_mute_with(&d_none, 42).is_err());
    }

    #[test]
    fn adr0132_a4_i4_i5_system_audio_mute_direct_tap_dispatch() {
        // mute_system_output == false: does not require setMuteBehavior:
        let mut called = false;
        apply_tap_mute_behavior_with(false, || false, |_| called = true).unwrap();
        assert!(!called);

        // mute_system_output == true and supported: dispatches CaTapMuteBehavior::Muted (1).
        let mut captured = None;
        apply_tap_mute_behavior_with(true, || true, |b| captured = Some(b)).unwrap();
        assert_eq!(captured, Some(CaTapMuteBehavior::Muted));
        assert_eq!(CaTapMuteBehavior::Muted as isize, 1);

        // mute_system_output == true and unsupported: returns explicit Err (I5).
        let err = apply_tap_mute_behavior_with(
            true,
            || false,
            |_| panic!("must not call setMuteBehavior: when unsupported"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("setMuteBehavior:"));
    }
}

#[test]
fn adr0132_a4_i4_system_audio_mute_direct_config_compat() {
    // Legacy TOML without `mute_system_output` must deserialize with `false`.
    let legacy_toml = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 128

[[inputs]]
id = "sys-1"
name = "System Audio"
enabled = true
source_kind = "system_audio"
gain_db = 0.0
pan = 0.0
mute = false
solo = false
phase_invert = false
delay_ms = 0.0
bypass = false
"#;
    let parsed = VoxidConfig::from_toml_str(legacy_toml).expect("legacy config should parse");
    assert_eq!(parsed.inputs.len(), 1);
    assert!(!parsed.inputs[0].mute_system_output);

    // Default `false` is omitted on serialization (`skip_serializing_if = "is_false"`).
    let serialized_default = parsed.to_toml_string().expect("serialize default");
    assert!(!serialized_default.contains("mute_system_output"));

    // `true` is serialized and round-trips cleanly.
    let mut cfg = VoxidConfig::default();
    let mut sys = InputDevice::new("sys-1", "System Audio");
    sys.source_kind = InputSourceKind::SystemAudio;
    sys.mute_system_output = true;
    cfg.inputs.push(sys);
    let serialized_true = cfg.to_toml_string().expect("serialize true");
    assert!(serialized_true.contains("mute_system_output = true"));
    let roundtrip = VoxidConfig::from_toml_str(&serialized_true).expect("roundtrip");
    assert!(roundtrip.inputs[0].mute_system_output);

    // Unsupported backend returns explicit Err and never panics.
    let unsupported = UnsupportedOsOutputMuteBackend;
    assert_eq!(unsupported.default_output_uid(), None);
    assert!(!unsupported.is_mute_settable("any"));
    assert!(unsupported.get_mute("any").is_err());
    assert!(unsupported.set_mute("any", true).is_err());

    // Guard does not call backend if voxid_applied_mute is false.
    let mut guard = OsOutputMuteGuard::default();
    guard.restore(&unsupported);
    assert!(!guard.voxid_applied_mute);
}
