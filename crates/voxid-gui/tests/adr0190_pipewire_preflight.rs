//! Integration tests for root ADR 0190: Linux PipeWire preflight banner
//! rendering without `sudo`, `pkexec`, or `Voxid.driver`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, VisualTestContext};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::driver::{
    Compatibility, MicrophonePermission, Platform, PreflightReport, PreflightWarning,
    SystemAudioPermission, format_preflight_warning_for_gui,
};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0190-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg
}

#[gpui::test]
fn adr0190_i5_a3_linux_pipewire_unavailable_banner_has_no_sudo_and_only_refresh(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("pipewire-banner");
    let cfg_path = dir.join("config.toml");
    let runtime_dir = dir.join("runtime");
    fs::create_dir_all(&runtime_dir).unwrap();
    save_config(&cfg_path, &sample_config()).unwrap();

    let warning = PreflightWarning::PipeWireUnavailable {
        reason: "no pipewire socket".to_string(),
    };
    let rendered = format_preflight_warning_for_gui(Platform::Linux, &warning);
    assert!(rendered.contains("PipeWire audio session is unavailable (no pipewire socket)"));
    assert!(rendered.contains("Refresh"));
    assert!(!rendered.contains("sudo"));
    assert!(!rendered.contains("pkexec"));
    assert!(!rendered.contains("Voxid.driver"));

    let window = cx.add_window(|_window, cx| {
        let mut app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, runtime_dir);
        app.driver_mut_for_test()
            .set_platform_for_test(Platform::Linux);
        app.driver_mut_for_test()
            .set_preflight_for_test(PreflightReport {
                compatibility: Compatibility::NotApplicable,
                microphone: MicrophonePermission::NotApplicable,
                system_audio: SystemAudioPermission::NotApplicable,
                warnings: vec![warning.clone()],
                virtual_routing_ready: true,
            });
        app
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    assert!(
        vcx.debug_bounds("preflight-refresh").is_some(),
        "PipeWireUnavailable banner must expose Refresh button"
    );
    assert!(
        vcx.debug_bounds("preflight-action-0").is_none(),
        "PipeWireUnavailable banner must not expose sudo/install action button"
    );

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.read_with(cx, |app, _cx| {
            assert_eq!(app.driver().preflight().warnings, vec![warning]);
        });
    })
    .unwrap();

    let _ = fs::remove_dir_all(&dir);
}
