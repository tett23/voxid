//! GUI integration test for root ADR 0233: the waveform editor does not open the file that is
//! being recorded.
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::AppContext;
use voxid::config::{InputDevice, OutputDevice, RecordingTarget, VoxidConfig};
use voxid::engine::{IpcRequest, IpcResponse};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("voxid-adr0233-{label}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Waits until the header of the running recording describes some audio, so that the file
/// could be decoded.
fn wait_for_header_update(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let bytes = fs::read(path).unwrap();
        if bytes.len() >= 44 && bytes[40..44] != [0; 4] {
            return;
        }
        assert!(Instant::now() < deadline, "the header was not updated");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
fn adr0233_a5_editor_rejects_active_recording(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("editor");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("recorded");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.recording.output_dir = Some(rec_dir.display().to_string());
    cfg.recording.target = RecordingTarget::Input {
        id: "mic-1".to_string(),
    };
    save_config(&cfg_path, &cfg).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));
    app.update(cx, |this, _| {
        // Another client starts the recording, so the state cached by the GUI is stale.
        let response = this
            .bridge_mut()
            .unwrap()
            .send_ipc_request_for_test(IpcRequest::StartRecording { target: None });
        let IpcResponse::Status(status) = response else {
            panic!("recording did not start: {response:?}");
        };
        assert!(!this.state.audio_status.recording_active);
        let path = PathBuf::from(status.recording_output_path.unwrap());
        wait_for_header_update(&path);

        // The asset list holds canonical paths, which may differ from the daemon's string.
        for alias in [path.clone(), fs::canonicalize(&path).unwrap()] {
            this.recording_status_notice = None;
            this.open_foley_editor_for_path(&alias, None);
            assert!(this.ui.foley_editor().is_none(), "{alias:?}");
            let notice = this.recording_status_notice.as_deref().unwrap_or_default();
            assert!(notice.contains("録音中"), "notice: {notice}");
        }

        let response = this
            .bridge_mut()
            .unwrap()
            .send_ipc_request_for_test(IpcRequest::StopRecording);
        assert!(matches!(response, IpcResponse::Status(_)), "{response:?}");
        this.open_foley_editor_for_path(&path, None);
        assert!(
            this.ui.foley_editor().is_some(),
            "the editor must open the file after the recording stops: {:?}",
            this.recording_status_notice
        );
    });
    let _ = fs::remove_dir_all(&dir);
}
