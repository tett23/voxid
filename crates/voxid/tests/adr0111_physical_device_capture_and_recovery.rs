//! Integration tests for ADR 0111: physical device capture warning propagation and AUHAL setup order (I2, I3, A2, A3).

#[cfg(target_os = "macos")]
mod common;

#[cfg(target_os = "macos")]
use voxid::config::{InputDevice, InputSourceKind, OutputDevice, VoxidConfig};
#[cfg(target_os = "macos")]
use voxid::engine::{AudioEngineRuntime, RuntimeMode};
#[cfg(target_os = "macos")]
use voxid::io::open_macos_capture_stream_for_test;
#[cfg(target_os = "macos")]
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
#[cfg(target_os = "macos")]
use voxid::io_macos::{FullDuplexAuhalSetupStep, build_full_duplex_auhal_setup_steps};

#[cfg(target_os = "macos")]
#[test]
fn adr0111_i2_capture_open_failure_surfaces_warning() {
    // 1. Direct open_macos_capture_stream check for PhysicalDevice (missing UID) -> Err
    let mut missing_phys = InputDevice::new("in-missing", "Missing Mic");
    missing_phys.source_kind = InputSourceKind::PhysicalDevice;
    missing_phys.driver_device = Some("nonexistent-uid-adr0111-capture".to_string());
    let phys_res = open_macos_capture_stream_for_test(&missing_phys, 256);
    assert!(
        phys_res.is_err(),
        "missing PhysicalDevice UID must return Err, not None: {phys_res:?}"
    );

    // 2. Application with missing app_selector -> Err(InvalidConfig)
    let mut missing_app = InputDevice::new("in-app", "Missing App");
    missing_app.source_kind = InputSourceKind::Application;
    missing_app.app_selector = None;
    let app_res = open_macos_capture_stream_for_test(&missing_app, 256);
    assert!(
        app_res.is_err(),
        "Application without app_selector must return Err: {app_res:?}"
    );

    // 3. Non-capture input (BgmDeck) -> Ok(false) (Ok(None))
    let mut loop_inp = InputDevice::new("in-loop", "Loop");
    loop_inp.source_kind = InputSourceKind::BgmDeck;
    let loop_res = open_macos_capture_stream_for_test(&loop_inp, 256);
    assert_eq!(loop_res, Ok(false));

    // 4. PlatformAudioIoDriver::start_timer_fallback with missing PhysicalDevice -> faulted_slots == 1 + warning
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(missing_phys);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));

    let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime init")
        .into_graph();
    let mut driver = PlatformAudioIoDriver::new(256);
    common::isolate_driver(&mut driver);
    driver
        .start_timer_fallback(graph, &cfg)
        .map_err(|(_, e)| e)
        .expect("timer fallback should start even when capture fails");
    let stats = driver.stats();
    assert_eq!(stats.faulted_slots, 1);
    let warnings = driver.take_warnings();
    assert!(
        !warnings.is_empty(),
        "take_warnings() must contain capture failure reason"
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("in-missing") && w.contains("nonexistent-uid-adr0111-capture")),
        "warning must identify input id and device/reason: {warnings:?}"
    );
    // Drained on second call
    assert!(driver.take_warnings().is_empty());
    let _ = driver.stop();

    // 5. PlatformAudioIoDriver::start_with_config_recoverable with non-capture input (Virtual) -> faulted_slots == 0, no warnings
    let mut cfg_ok = VoxidConfig::default();
    let mut virt_inp = InputDevice::new("in-virt", "Virtual");
    virt_inp.source_kind = InputSourceKind::Virtual;
    cfg_ok.inputs.push(virt_inp);
    cfg_ok.outputs.push(OutputDevice::new("out-1", "Main"));
    let graph_ok = AudioEngineRuntime::new_in_process(cfg_ok.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime init")
        .into_graph();
    let mut driver_ok = PlatformAudioIoDriver::new(256);
    common::isolate_driver(&mut driver_ok);
    #[cfg(unix)]
    driver_ok.set_virtual_slots(voxid::engine::VirtualSlotTable::default().assign(&cfg_ok));
    driver_ok
        .start_with_config_recoverable(graph_ok, &cfg_ok)
        .map_err(|(_, e)| e)
        .expect("start virtual/loop config");
    assert_eq!(driver_ok.stats().faulted_slots, 0);
    assert!(driver_ok.take_warnings().is_empty());
    let _ = driver_ok.stop();
}

#[cfg(target_os = "macos")]
#[test]
fn adr0111_i3_fullduplex_sets_current_device_before_bus1_stream_format() {
    let steps_44k = build_full_duplex_auhal_setup_steps(42, 44_100);
    let current_dev_pos = steps_44k
        .iter()
        .position(|s| matches!(s, FullDuplexAuhalSetupStep::SetCurrentDevice { dev_id: 42 }))
        .expect("SetCurrentDevice must be present");
    let bus1_fmt_pos = steps_44k
        .iter()
        .position(|s| {
            matches!(
                s,
                FullDuplexAuhalSetupStep::SetStreamFormat {
                    element: 1,
                    sample_rate_hz: 44_100,
                    ..
                }
            )
        })
        .expect("Bus 1 SetStreamFormat must use device sample rate");
    assert!(
        current_dev_pos < bus1_fmt_pos,
        "CURRENT_DEVICE (pos {current_dev_pos}) must precede Bus 1 STREAM_FORMAT (pos {bus1_fmt_pos})"
    );

    // Fallback to SAMPLE_RATE_HZ (48_000) when device_sample_rate returns 0
    let steps_zero = build_full_duplex_auhal_setup_steps(42, 0);
    assert!(steps_zero.iter().any(|s| matches!(
        s,
        FullDuplexAuhalSetupStep::SetStreamFormat {
            element: 1,
            sample_rate_hz: 48_000,
            ..
        }
    )));
}
