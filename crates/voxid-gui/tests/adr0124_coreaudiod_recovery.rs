//! Integration tests for ADR 0124: non-blocking coreaudiod restart and I/O stall recovery (I4, I5, A2).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::AppContext;
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::io::IoClockMode;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);
static GENERATION_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0124-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config_with_missing_monitor() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.monitor_device = Some("nonexistent-device-uid-adr0124".to_string());
    cfg
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn adr_0124_a2_i4_i5_poll_ipc_starts_nonblocking_recovery_and_preserves_waveform_continuity(
    cx: &mut gpui::TestAppContext,
) {
    let _guard = GENERATION_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = temp_dir("recovery");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    fs::create_dir_all(&rt_dir).unwrap();
    save_config(&cfg_path, &sample_config_with_missing_monitor()).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));

    app.update(cx, |this, _cx| {
        let bridge = this.bridge_mut().unwrap();
        assert!(bridge.has_io_driver());
        assert!(!bridge.is_io_driver_restarting());

        // Simulate coreaudiod 'srst' service restart notification.
        voxid::io_macos::bump_service_restart_generation_for_test();

        let started_at = Instant::now();
        bridge.poll_ipc();
        assert!(
            started_at.elapsed() < Duration::from_millis(50),
            "poll_ipc must remain non-blocking when triggering recovery"
        );
        assert!(
            bridge.is_io_driver_restarting(),
            "poll_ipc must start background io_driver recovery on generation increase"
        );
        assert!(!bridge.has_io_driver());

        // Waveform tick must not block while recovery is in flight.
        let wf_at = Instant::now();
        this.tick_waveform();
        assert!(
            wf_at.elapsed() < Duration::from_millis(50),
            "tick_waveform must remain non-blocking during recovery"
        );
    });

    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let done = app.update(cx, |this, _cx| {
            this.bridge_mut().unwrap().poll_ipc();
            this.tick_waveform();
            let bridge = this.bridge_mut().unwrap();
            bridge.has_io_driver() && !bridge.is_io_driver_restarting()
        });
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for non-blocking recovery to restore io_driver"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    // Even when the configured monitor device does not exist, TimerFallback must be active
    // and continue feeding waveform buckets.
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut drained = 0usize;
    while Instant::now() < deadline {
        app.update(cx, |this, _cx| {
            let bridge = this.bridge_mut().unwrap();
            assert_eq!(bridge.io_clock_mode(), Some(IoClockMode::TimerFallback));
            bridge.drain_waveform_buckets(|_| {
                drained += 1;
            });
        });
        if drained > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        drained > 0,
        "TimerFallback must keep producing waveform buckets after recovery"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr_0124_a2_i2_i3_i5_poll_ipc_respects_clock_mode_on_stall_without_blocking(
    cx: &mut gpui::TestAppContext,
) {
    let _guard = GENERATION_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = temp_dir("stall");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    fs::create_dir_all(&rt_dir).unwrap();
    save_config(&cfg_path, &sample_config_with_missing_monitor()).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));

    app.update(cx, |this, _cx| {
        let bridge = this.bridge_mut().unwrap();
        let mode = bridge.io_clock_mode();
        bridge.backdate_io_stall_for_test(Duration::from_millis(550));

        let started_at = Instant::now();
        bridge.poll_ipc();
        assert!(started_at.elapsed() < Duration::from_millis(50));

        match mode {
            Some(IoClockMode::FullDuplexCallback | IoClockMode::OutputCallbackDirect) => {
                assert!(bridge.is_io_driver_restarting());
            }
            Some(IoClockMode::TimerFallback) => {
                assert!(
                    !bridge.is_io_driver_restarting(),
                    "TimerFallback must not trigger stall recovery without generation change"
                );
            }
            None => panic!("expected in-process io_driver"),
        }
    });

    let _ = fs::remove_dir_all(&dir);
}
