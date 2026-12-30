//! Tests for root ADR 0254: `Monitor Out:` shows the device by name, and says when it is not
//! connected.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext, px, size};
use voxid::catalog::{
    AudioSourceCatalog, CatalogCapabilities, CatalogDeviceEntry, CatalogSnapshot,
};
use voxid::config::{InputDevice, MonitorDeviceMemo, VoxidConfig};
use voxid::engine::{IpcRequest, IpcResponse, engine_endpoint, send_ipc_request};
use voxid::fs::{load_config, save_config};
use voxid_gui::app::{NarrowReflowPane, PickerKind, VoxidApp};
use voxid_gui::monitor_output::{MonitorOutputLabel, monitor_output_label};
use voxid_gui::tooltip::{TOOLTIP_HOVER_DELAY_MS, TooltipPhase};
use voxid_gui::ui::control_height_px;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Short path under `/tmp` so that the socket path fits `sockaddr_un`.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from("/tmp").join(format!("vx254-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn config_path(&self) -> PathBuf {
        self.0.join("config.toml")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn catalog(outputs: &[(&str, &str)]) -> CatalogSnapshot {
    CatalogSnapshot {
        capabilities: CatalogCapabilities {
            supports_physical_outputs: true,
            ..CatalogCapabilities::default()
        },
        physical_outputs: outputs
            .iter()
            .map(|(uid, name)| CatalogDeviceEntry {
                uid: (*uid).to_string(),
                name: (*name).to_string(),
                channels: 2,
                sample_rate_hz: 48_000,
                is_default: false,
            })
            .collect(),
        ..CatalogSnapshot::default()
    }
}

fn config(monitor: Option<&str>, saved: Option<(&str, &str)>) -> VoxidConfig {
    VoxidConfig {
        monitor_device: monitor.map(str::to_string),
        last_monitor_device: saved.map(|(uid, name)| MonitorDeviceMemo {
            uid: uid.to_string(),
            name: name.to_string(),
        }),
        ..VoxidConfig::default()
    }
}

#[test]
fn adr0254_i1_i2_i3_label_follows_the_table() {
    let connected = [("dac", "FOSTEX HP-A4"), ("spk", "Speakers")];
    let gone = [("spk", "Speakers")];
    let saved = Some(("dac", "Old Name"));
    let other = Some(("spk", "Other Name"));
    for (monitor, saved, outputs, text, not_connected) in [
        (None, saved, &gone[..], "None", false),
        (Some(""), saved, &gone[..], "None", false),
        (
            Some("System Default"),
            saved,
            &gone[..],
            "System Default",
            false,
        ),
        (Some("dac"), saved, &connected[..], "FOSTEX HP-A4", false),
        (Some("dac"), None, &connected[..], "FOSTEX HP-A4", false),
        (Some("dac"), saved, &gone[..], "Old Name", true),
        (Some("dac"), other, &gone[..], "dac", true),
        (Some("dac"), None, &gone[..], "dac", true),
        (Some("dac"), saved, &[], "Old Name", false),
        (Some("dac"), other, &[], "dac", false),
        (Some("dac"), None, &[], "dac", false),
        (None, None, &[], "None", false),
        (Some("System Default"), None, &[], "System Default", false),
    ] {
        assert_eq!(
            monitor_output_label(&config(monitor, saved), &catalog(outputs)),
            MonitorOutputLabel {
                text: text.to_string(),
                not_connected,
            },
            "monitor={monitor:?} saved={saved:?} outputs={outputs:?}"
        );
    }
}

struct StubCatalog(CatalogSnapshot);

impl AudioSourceCatalog for StubCatalog {
    fn snapshot(&mut self) -> Result<CatalogSnapshot, voxid::backend::AudioBackendError> {
        Ok(self.0.clone())
    }
}

fn bounds(vcx: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
    vcx.debug_bounds(id)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{id}`"))
}

#[gpui::test]
fn adr0254_i3_choosing_a_device_saves_its_name(cx: &mut TestAppContext) {
    const DAC: &str = "nonexistent-voxid-uid-adr0254-dac";
    const OTHER: &str = "nonexistent-voxid-uid-adr0254-other";
    let dir = TempDir::new();
    save_config(&dir.config_path(), &VoxidConfig::default()).unwrap();
    let window = cx.open_window(size(px(1360.0), px(860.0)), |_, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, dir.config_path(), dir.0.clone())
    });
    let app = window.root(cx).unwrap();
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.update(|_, cx| {
        app.update(cx, |this, cx| {
            let found = catalog(&[(DAC, "FOSTEX HP-A4")]);
            this.bridge_mut_for_test()
                .unwrap()
                .set_catalog(Box::new(StubCatalog(found)));
            this.open_picker(PickerKind::MonitorDevice);
            cx.notify();
        });
    });
    vcx.run_until_parked();
    let entry = bounds(&mut vcx, "pick-mon-nonexistent-voxid-uid-adr0254-dac").center();
    vcx.simulate_click(entry, Modifiers::default());
    vcx.run_until_parked();

    let chosen = config(Some(DAC), Some((DAC, "FOSTEX HP-A4")));
    vcx.update(|_, cx| {
        app.update(cx, |this, _| {
            assert_eq!(this.last_error, None);
            assert_eq!(this.desired_config.monitor_device, chosen.monitor_device);
            assert_eq!(
                this.desired_config.last_monitor_device,
                chosen.last_monitor_device
            );
            this.finish_loading_audio_for_test();
            this.bridge_mut_for_test()
                .unwrap()
                .flush_pending_save()
                .unwrap();
        });
    });
    let saved = load_config(&dir.config_path()).unwrap().unwrap();
    assert_eq!(saved.monitor_device, chosen.monitor_device);
    assert_eq!(saved.last_monitor_device, chosen.last_monitor_device);

    let gone = catalog(&[("spk", "Speakers")]);
    assert_eq!(monitor_output_label(&saved, &gone).text, "FOSTEX HP-A4");

    let set = IpcRequest::MonitorSet {
        device: Some(OTHER.to_string()),
    };
    let answer = send_ipc_request(engine_endpoint(&dir.0), &set).unwrap();
    assert!(!matches!(answer, IpcResponse::Error { .. }), "{answer:?}");
    let Ok(IpcResponse::Config(daemon)) =
        send_ipc_request(engine_endpoint(&dir.0), &IpcRequest::GetConfig)
    else {
        panic!("the daemon must return its configuration");
    };
    assert_eq!(daemon.monitor_device.as_deref(), Some(OTHER));
    assert_eq!(
        monitor_output_label(&daemon, &gone),
        MonitorOutputLabel {
            text: OTHER.to_string(),
            not_connected: true,
        }
    );
    vcx.update(|_, cx| {
        app.update(cx, |this, _| {
            let _ = this.bridge_mut_for_test().unwrap().shutdown();
        });
    });
}

#[gpui::test]
fn adr0254_i4_monitor_button_fits_the_sidebar(cx: &mut TestAppContext) {
    let long = format!("com.vbaudio.vbcableB:{}", "7229A5CF-".repeat(8))[..80].to_string();
    for width in [1360.0, 320.0] {
        let dir = TempDir::new();
        let mut cfg = config(Some(&long), None);
        cfg.inputs.push(InputDevice::new("mic", "Mic"));
        save_config(&dir.config_path(), &cfg).unwrap();
        // At 320 px and scale 2 the button is about 1600 px from the top on macOS.
        let window = cx.open_window(size(px(width), px(2400.0)), |_, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, dir.config_path(), dir.0.clone())
        });
        let app = window.root(cx).unwrap();
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        for scale in [1.0, 2.0] {
            let at = format!("width={width} scale={scale}");
            let show = |vcx: &mut VisualTestContext, uid: &str| {
                vcx.update(|_, cx| {
                    app.update(cx, |this, cx| {
                        this.layout_mut_for_test()
                            .select_narrow_pane(NarrowReflowPane::Channels);
                        this.set_ui_text_scale(scale);
                        this.desired_config.monitor_device = Some(uid.to_string());
                        this.catalog_snapshot = catalog(&[("spk", "Spk")]);
                        cx.notify();
                    });
                });
                vcx.run_until_parked();
            };

            show(&mut vcx, "spk");
            let label_size = bounds(&mut vcx, "monitor-out-label").size;
            show(&mut vcx, &long);
            let sidebar = bounds(&mut vcx, "sidebar-scroll");
            let label = bounds(&mut vcx, "monitor-out-label");
            let button = bounds(&mut vcx, "monitor-dev");
            assert_eq!(label.size, label_size, "{at}: the heading must not shrink");
            assert!(label.left() >= sidebar.left(), "{at}: {label:?}");
            assert!(
                button.left() >= label.right(),
                "{at}: {button:?} overlaps {label:?}"
            );
            assert!(
                button.right() <= sidebar.right(),
                "{at}: {button:?} leaves {sidebar:?}"
            );
            // The text can leave the button although the button itself fits.
            let name = bounds(&mut vcx, "monitor-dev-name");
            assert!(
                name.left() >= button.left() && name.right() <= button.right(),
                "{at}: the text {name:?} leaves {button:?}"
            );
            let height = f32::from(button.size.height);
            assert!(
                (height - control_height_px(1.0, scale)).abs() < 0.5,
                "{at}: the button is {height} px high"
            );

            let note = bounds(&mut vcx, "monitor-dev-not-connected");
            assert!(note.top() >= button.bottom(), "{at}: {note:?}");
            assert_eq!(note.right(), button.right(), "{at}");
            assert!(note.left() >= sidebar.left(), "{at}: {note:?}");

            // The tooltip shows the whole text only when it is cut.
            let phase = |vcx: &mut VisualTestContext| {
                let name = bounds(vcx, "monitor-dev").center();
                let viewport = vcx.update(|window, _| window.viewport_size());
                assert!(
                    name.y < viewport.height,
                    "{at}: {name:?} is below the window {viewport:?}"
                );
                vcx.simulate_mouse_move(px_point(1.0, 1.0), None, Modifiers::default());
                vcx.simulate_mouse_move(name, None, Modifiers::default());
                vcx.update(|_, cx| app.read(cx).tooltip_state.phase().clone())
            };
            assert!(
                matches!(phase(&mut vcx), TooltipPhase::Pending { .. }),
                "{at}: the cut text needs a tooltip"
            );
            std::thread::sleep(Duration::from_millis(TOOLTIP_HOVER_DELAY_MS + 20));
            let title = vcx.update(|_, cx| {
                app.update(cx, |this, _| {
                    this.tick_ui();
                    this.visible_tooltip()
                        .map(|(content, _, _)| content.title.clone())
                })
            });
            assert_eq!(title.as_deref(), Some(long.as_str()), "{at}");
            // The button is as wide as the text, so these fit exactly.
            for uid in ["spk", "A4", "a.b", "USB1"] {
                show(&mut vcx, uid);
                assert_eq!(phase(&mut vcx), TooltipPhase::Hidden, "{at}: `{uid}` fits");
            }
        }
        vcx.update(|_, cx| {
            app.update(cx, |this, _| {
                let _ = this.bridge_mut_for_test().unwrap().shutdown();
            });
        });
    }
}

fn px_point(x: f32, y: f32) -> gpui::Point<Pixels> {
    gpui::point(px(x), px(y))
}
