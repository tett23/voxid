//! GUI integration tests for ADR 0063: Foley Waveform Editor, Undo/Redo, and Preview.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, TestAppContext};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::engine::audio_edit::{FoleyEqPreset, FrameRange, encode_wav_f32_stereo};
use voxid::file_source::DecodedAudioClip;
use voxid::fs::save_config;
use voxid::mixer::StereoFrame;
use voxid_gui::app::{FOLEY_EDIT_UNDO_LIMIT, VoxidApp, WaveformEditorSession};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0063-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0063_i5_session_undo_redo_limit_and_non_destructive_preview() {
    let dir = temp_dir("undo-limit");
    let wav_path = dir.join("foley.wav");
    let frames: Vec<StereoFrame> = (0..2_000)
        .map(|i| {
            let v = ((i as f32) * 0.05).sin() * 0.4;
            [v, -v]
        })
        .collect();
    let wav_bytes = encode_wav_f32_stereo(&frames, 48_000).unwrap();
    fs::write(&wav_path, &wav_bytes).unwrap();

    let clip = DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(frames),
    };
    let mut session =
        WaveformEditorSession::from_clip(wav_path.clone(), "foley.wav".to_string(), clip);

    // 65 consecutive edits cap undo_stack at FOLEY_EDIT_UNDO_LIMIT (64)
    for step in 0..65 {
        let len = session.working_frames.len();
        session.set_selection(Some(FrameRange {
            start: 0,
            end: len.saturating_sub(1),
        }));
        session.trim_selection().unwrap();
        assert!(session.undo_stack.len() <= FOLEY_EDIT_UNDO_LIMIT);
        assert_eq!(session.working_frames.len(), 2_000 - (step + 1));
    }
    assert_eq!(session.undo_stack.len(), FOLEY_EDIT_UNDO_LIMIT);

    // Undo then immediately Redo reproduces the exact working_frames and eq_config
    session.apply_eq_preset(FoleyEqPreset::VoicePresence);
    let after_edit_frames = session.working_frames.clone();
    let after_edit_eq = session.eq_config.clone();

    assert!(session.undo());
    assert!(session.redo());
    assert_eq!(session.working_frames, after_edit_frames);
    assert_eq!(session.eq_config, after_edit_eq);

    // Disk file remains untouched throughout non-destructive editing & preview build
    let (preview_clip, offset) = session.build_preview_clip().unwrap();
    assert_eq!(offset, 0);
    assert_eq!(preview_clip.frames.len(), session.working_frames.len());
    assert_eq!(fs::read(&wav_path).unwrap(), wav_bytes);

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0063_a3_gui_foley_editor_open_zoom_select_and_eq_preset(cx: &mut TestAppContext) {
    let dir = temp_dir("gui-modal");
    let rec_dir = dir.join("recordings");
    fs::create_dir_all(&rec_dir).unwrap();
    let wav_path = rec_dir.join("take-01.wav");

    let frames: Vec<StereoFrame> = (0..4_800)
        .map(|i| {
            let v = ((i as f32) * 0.03).sin() * 0.5;
            [v, v * 0.8]
        })
        .collect();
    let wav_bytes = encode_wav_f32_stereo(&frames, 48_000).unwrap();
    fs::write(&wav_path, &wav_bytes).unwrap();

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.recording.output_dir = Some(rec_dir.display().to_string());
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &cfg).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));

    app.update(cx, |this, _cx| {
        this.open_foley_editor_for_path(&wav_path, Some("take-01.wav".to_string()));
        let session = this
            .ui
            .foley_editor_mut()
            .expect("foley editor session should open");
        assert_eq!(session.working_frames.len(), 4_800);
        assert_eq!(session.view_start, 0);
        assert_eq!(session.view_end, 4_800);
        assert!(!session.dirty);

        // Zoom in, scroll, and Fit
        session.zoom_in();
        assert_eq!(session.view_end - session.view_start, 2_400);
        session.scroll_by_fraction(0.25);
        assert_eq!(session.view_start, 1_800);
        session.zoom_fit();
        assert_eq!((session.view_start, session.view_end), (0, 4_800));

        // Select and Trim -> Cut -> Preset
        session.set_selection(Some(FrameRange {
            start: 400,
            end: 2_400,
        }));
        session.trim_selection().unwrap();
        assert_eq!(session.working_frames.len(), 2_000);
        assert!(session.dirty);

        session.set_selection(Some(FrameRange {
            start: 100,
            end: 500,
        }));
        session.cut_selection().unwrap();
        assert_eq!(session.working_frames.len(), 1_600);

        session.apply_eq_preset(FoleyEqPreset::CrispFoley);
        assert_eq!(session.eq_config, FoleyEqPreset::CrispFoley.to_config());

        // Closing while dirty arms confirm_discard_on_close instead of closing immediately
        this.request_close_foley_editor();
        assert!(this.ui.foley_editor().is_some());
        assert!(this.ui.foley_editor().unwrap().confirm_discard_on_close);

        // Force close clears session
        this.close_foley_editor_force();
        assert!(this.ui.foley_editor().is_none());
    });

    // Original WAV on disk was never modified
    assert_eq!(fs::read(&wav_path).unwrap(), wav_bytes);
    let _ = fs::remove_dir_all(&dir);
}
