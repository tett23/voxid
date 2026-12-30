//! GUI integration tests for ADR 0070: Immediate recorded asset registration and
//! Recorded tab synchronization (docs/adr/0070-register-recorded-audio-into-assets.md).

mod deck_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui::{AppContext, VisualTestContext};
use voxid::asset_catalog::AudioAssetCatalog;
use voxid::config::{AudioAssetCategory, InputDevice, OutputDevice, RecordingTarget, VoxidConfig};
use voxid::engine::{IpcRequest, IpcResponse};
use voxid::fs::save_config;
use voxid_gui::app::{SidebarTab, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0070-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config(rec_dir: &Path) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.recording.output_dir = Some(rec_dir.display().to_string());
    cfg.recording.target = RecordingTarget::Input {
        id: "mic-1".to_string(),
    };
    cfg
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let center = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected `{selector}` to be rendered"))
        .center();
    vcx.simulate_mouse_move(center, None, gpui::Modifiers::default());
    vcx.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position: center,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position: center,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
    });
    vcx.run_until_parked();
}

fn canonical(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn wait_for_recorded_frames(app: &VoxidApp) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        // `status()` does not ask the daemon.
        if app.bridge_for_test().is_some_and(|bridge| {
            bridge
                .is_recording_active_for_quit(&app.state.audio_status)
                .1
                > 0
        }) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for at least one recorded audio block");
}

#[gpui::test]
async fn adr0070_i3_a1_stop_recording_immediately_populates_recorded_tab_and_allows_playback_and_add(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i3-a1");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("recorded");
    save_config(&cfg_path, &sample_config(&rec_dir)).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            assert_eq!(this.layout().sidebar_tab(), SidebarTab::Devices);
            assert_eq!(this.assets().category(), None);
            this.assets_mut_for_test().type_search_text("stale-search");
        })
        .unwrap();

    // Start recording via topbar button
    click_selector(&mut vcx, "recording-toggle");
    window
        .update(&mut vcx, |this, _, _| {
            assert!(this.state.audio_status.recording_active);
            wait_for_recorded_frames(this);
        })
        .unwrap();

    // Stop recording via topbar button
    click_selector(&mut vcx, "recording-toggle");

    let recorded_entry = window
        .update(&mut vcx, |this, _, _| {
            assert!(!this.state.audio_status.recording_active);
            assert_eq!(this.layout().sidebar_tab(), SidebarTab::Assets);
            assert_eq!(this.assets().category(), Some(AudioAssetCategory::Recorded));
            assert!(this.assets().search_text().is_empty());
            assert!(this.recording_status_notice.is_none());

            let rec_path = this
                .state
                .audio_status
                .recording_output_path
                .as_deref()
                .expect("recording_output_path should be set after stop");
            let norm_rec = canonical(Path::new(rec_path));
            let entry = this
                .assets()
                .catalog()
                .entries
                .iter()
                .find(|e| e.path == norm_rec)
                .cloned()
                .expect("recorded WAV must be immediately registered in asset_catalog");
            assert_eq!(entry.category, AudioAssetCategory::Recorded);

            // Preview playback and adding to the foley loops are both accepted right after recording.
            // Without a monitor device `last_error` holds the notice of root ADR 0230.
            this.toggle_asset_preview(&entry);
            assert_eq!(
                this.assets().previewing(),
                Some(entry.id.as_str()),
                "{:?}",
                this.last_error
            );
            this.last_error = None;

            let inputs_before = this.state.channels.len();
            this.add_asset_to_default_deck(&entry);
            deck_support::finish_deck_adds(this);
            assert_eq!(this.last_error, None);
            // The first recorded loop also adds the Foley Loops input that plays it.
            assert_eq!(this.state.channels.len(), inputs_before + 1);
            assert_eq!(this.foley_loop_tracks().len(), 1);

            entry
        })
        .unwrap();

    assert!(Path::new(&recorded_entry.path).is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0070_i4_stale_async_scan_does_not_overwrite_new_recording(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i4");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("recorded");
    save_config(&cfg_path, &sample_config(&rec_dir)).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));
    app.update(cx, |this, _| {
        // Start recording
        this.toggle_recording();
        assert!(this.state.audio_status.recording_active);
        wait_for_recorded_frames(this);

        let stale_gen = this.assets().scan_generation_for_test();

        // Stop recording (bumps asset_scan_generation and registers the new recording)
        this.toggle_recording();
        assert!(!this.state.audio_status.recording_active);
        let rec_path = this
            .state
            .audio_status
            .recording_output_path
            .clone()
            .expect("recording_output_path should exist");
        let norm_rec = canonical(Path::new(&rec_path));

        // Now deliver a stale scan result with an old generation and an empty catalog;
        // poll_asset_scan must discard it without overwriting asset_catalog.
        let (stale_tx, stale_rx) = mpsc::channel();
        let _ = stale_tx.send((stale_gen, AudioAssetCatalog::default()));
        let real_rx = this
            .assets_mut_for_test()
            .scan_rx_mut_for_test()
            .replace(stale_rx);
        assert!(!this.poll_asset_scan());
        assert!(
            this.assets()
                .catalog()
                .entries
                .iter()
                .any(|e| e.path == norm_rec),
            "stale scan result must not overwrite newly registered recording"
        );

        // Restore real scan receiver and wait for background scan completion
        *this.assets_mut_for_test().scan_rx_mut_for_test() = real_rx;
        let deadline = Instant::now() + Duration::from_secs(2);
        while this.assets_mut_for_test().scan_rx_mut_for_test().is_some()
            && Instant::now() < deadline
        {
            let _ = this.poll_asset_scan();
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(
            this.assets()
                .catalog()
                .entries
                .iter()
                .any(|e| e.path == norm_rec),
            "new recording must survive async scan completion"
        );
    });

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0070_i5_a2_external_drop_import_preserves_recording_output_dir_assets(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i5-a2");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("custom-rec");
    let drop_src = dir.join("external-sfx.wav");
    fs::write(&drop_src, b"RIFF\x00\x00\x00\x00WAVE").unwrap();
    save_config(&cfg_path, &sample_config(&rec_dir)).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));
    app.update(cx, |this, _| {
        this.toggle_recording();
        wait_for_recorded_frames(this);
        this.toggle_recording();
        let rec_path = this
            .state
            .audio_status
            .recording_output_path
            .clone()
            .expect("recording_output_path must be set");
        let norm_rec = canonical(Path::new(&rec_path));

        this.start_external_asset_import(Some(AudioAssetCategory::Sfx), vec![drop_src.clone()]);
        let deadline = Instant::now() + Duration::from_secs(3);
        while this.assets().is_importing() && Instant::now() < deadline {
            let _ = this.poll_external_asset_import();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!this.assets().is_importing());

        assert!(
            this.assets()
                .catalog()
                .entries
                .iter()
                .any(|e| e.path == norm_rec && e.category == AudioAssetCategory::Recorded),
            "recorded asset in recording.output_dir must remain after external drop import"
        );
        assert!(
            this.assets()
                .catalog()
                .entries
                .iter()
                .any(|e| e.category == AudioAssetCategory::Sfx && e.name == "external-sfx"),
            "externally dropped SFX asset must be present"
        );
    });

    let _ = fs::remove_dir_all(&dir);
}

/// The top bar shows `Stop (MM:SS)` from this value. An attached GUI must keep reading it from
/// the daemon while the recording runs (ADR 0047, root ADR 0226).
#[gpui::test]
fn adr0047_attached_gui_advances_recording_elapsed_time(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("elapsed");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config(&dir.join("recorded"))).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));
    app.update(cx, |this, _| {
        this.toggle_recording();
        assert!(this.state.audio_status.recording_active);
        this.recording_status_notice = Some("kept".into());

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut redrawn = false;
        while this.state.audio_status.recording_elapsed_ms < 1_000 && Instant::now() < deadline {
            let dirty = this.tick_ui();
            redrawn |= dirty && this.state.audio_status.recording_elapsed_ms >= 1_000;
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(this.state.audio_status.recording_elapsed_ms >= 1_000);
        assert!(redrawn, "a new second must redraw the top bar");
        assert_eq!(
            this.recording_status_notice.as_deref(),
            Some("kept"),
            "reading the elapsed time must not clear a notice"
        );
        this.toggle_recording();
    });

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0070_i6_a3_ipc_stop_recording_updates_app_catalog_on_tick(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i6-a3");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("recorded");
    save_config(&cfg_path, &sample_config(&rec_dir)).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));
    app.update(cx, |this, _| {
        // Start and stop recording via IPC on the attached daemon
        let start_resp = this
            .bridge_mut()
            .unwrap()
            .send_ipc_request_for_test(IpcRequest::StartRecording { target: None });
        assert!(matches!(start_resp, IpcResponse::Status(_)));
        assert!(this.tick_ui_until_answered_for_test());
        assert!(this.state.audio_status.recording_active);
        wait_for_recorded_frames(this);

        let stop_resp = this
            .bridge_mut()
            .unwrap()
            .send_ipc_request_for_test(IpcRequest::StopRecording);
        assert!(matches!(stop_resp, IpcResponse::Status(_)));

        // The GUI sees the daemon's recording state on the next poll
        // (`RECORDING_STATE_POLL_INTERVAL`, root ADR 0226).
        let deadline = Instant::now() + Duration::from_secs(2);
        while this.state.audio_status.recording_active && Instant::now() < deadline {
            let _ = this.tick_ui();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!this.state.audio_status.recording_active);
        assert_eq!(this.layout().sidebar_tab(), SidebarTab::Assets);
        assert_eq!(this.assets().category(), Some(AudioAssetCategory::Recorded));
        let rec_path = this
            .state
            .audio_status
            .recording_output_path
            .clone()
            .expect("recording_output_path should be present");
        let norm_rec = canonical(Path::new(&rec_path));
        assert!(
            this.assets()
                .catalog()
                .entries
                .iter()
                .any(|e| e.path == norm_rec),
            "IPC StopRecording must register recorded file in asset_catalog on tick_ui"
        );

        // Drain any background scan
        let _ = this.tick_ui();

        // ADR 0033 compatibility: when idle (runtime not recording & no IPC event),
        // synthetic state.audio_status mutations must NOT be overwritten by bridge.
        this.state.audio_status.recording_active = true;
        this.state.audio_status.recording_elapsed_ms = 500;
        assert!(this.tick_ui());
        assert!(this.state.audio_status.recording_active);
    });

    let _ = fs::remove_dir_all(&dir);
}
