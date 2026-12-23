//! GUI integration tests for root ADR 0207: hide `rec-edit-latest` and skip auto-registration
//! for 0-frame recordings, and show an explicit notice when opening a 0-frame WAV in foley editor.
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, VisualTestContext};
use voxid::config::{InputDevice, OutputDevice, RecordingTarget, VoxidConfig};
use voxid::fs::save_config;
use voxid::recording::{WAV_HEADER_SIZE, write_wav_header_bytes};
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0207-gui-{label}-{}-{n}",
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

fn canonical(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

#[gpui::test]
fn adr0207_i2_i4_a2_zero_frame_stop_hides_edit_latest_and_skips_catalog_registration(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("zero-stop");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("recorded");
    fs::create_dir_all(&rec_dir).unwrap();
    let zero_wav_path = rec_dir.join("empty-take.wav");
    save_config(&cfg_path, &sample_config(&rec_dir)).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Case 1: handle_recording_stopped with recording_output_path == None leaves catalog untouched
    // and rec-edit-latest hidden.
    window
        .update(&mut vcx, |this, _, _| {
            let mut stopped = this.state.audio_status.clone();
            stopped.recording_active = false;
            stopped.recording_output_path = None;
            this.handle_recording_stopped_for_test(stopped);
            assert_eq!(this.state.audio_status.recording_output_path, None);
            assert!(this.assets().catalog().entries.is_empty());
        })
        .unwrap();
    vcx.refresh().unwrap();
    assert!(
        vcx.debug_bounds("rec-edit-latest").is_none(),
        "rec-edit-latest must remain hidden when recording_output_path is None"
    );

    // Case 2: defensive double-check when handle_recording_stopped directly receives a 0-frame WAV.
    fs::write(&zero_wav_path, write_wav_header_bytes(0)).unwrap();
    let norm_zero = canonical(&zero_wav_path);
    window
        .update(&mut vcx, |this, _, _| {
            let mut stopped = this.state.audio_status.clone();
            stopped.recording_active = false;
            stopped.recording_output_path = Some(zero_wav_path.display().to_string());
            this.handle_recording_stopped_for_test(stopped);
            assert_eq!(
                this.state.audio_status.recording_output_path, None,
                "zero-frame WAV path must not remain in recording_output_path"
            );
            assert!(
                !this
                    .assets()
                    .catalog()
                    .entries
                    .iter()
                    .any(|e| e.path == norm_zero),
                "zero-frame WAV must not be auto-registered in asset_catalog"
            );
        })
        .unwrap();
    vcx.refresh().unwrap();
    assert!(
        vcx.debug_bounds("rec-edit-latest").is_none(),
        "rec-edit-latest must remain hidden after defensive 0-frame stop"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0207_i5_a3_open_foley_editor_on_zero_frame_wav_shows_explicit_notice(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("zero-editor");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("recorded");
    fs::create_dir_all(&rec_dir).unwrap();
    let zero_wav_path = rec_dir.join("zero.wav");
    fs::write(&zero_wav_path, write_wav_header_bytes(0)).unwrap();

    let one_frame_wav_path = rec_dir.join("one.wav");
    let mut one_frame_wav = Vec::with_capacity(WAV_HEADER_SIZE + 8);
    one_frame_wav.extend_from_slice(&write_wav_header_bytes(8));
    one_frame_wav.extend_from_slice(&0.5f32.to_le_bytes());
    one_frame_wav.extend_from_slice(&(-0.5f32).to_le_bytes());
    fs::write(&one_frame_wav_path, &one_frame_wav).unwrap();

    save_config(&cfg_path, &sample_config(&rec_dir)).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));
    app.update(cx, |this, _| {
        this.open_foley_editor_for_path(&zero_wav_path, Some("zero".to_string()));
        assert!(
            this.ui.foley_editor().is_none(),
            "foley editor must not open for a 0-frame WAV"
        );
        let notice = this
            .recording_status_notice
            .as_deref()
            .expect("recording_status_notice must explain 0-frame WAV error");
        assert!(
            notice.contains("0 フレーム"),
            "notice must mention 0 frames in Japanese, got: {notice}"
        );
        assert!(
            !notice.contains("end of stream"),
            "notice must not leak raw `end of stream`, got: {notice}"
        );

        // 1-frame valid WAV opens cleanly in the foley editor.
        this.open_foley_editor_for_path(&one_frame_wav_path, Some("one".to_string()));
        assert!(
            this.ui.foley_editor().is_some(),
            "foley editor must open for a 1-frame valid WAV"
        );
    });

    let _ = fs::remove_dir_all(&dir);
}
