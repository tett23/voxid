//! Integration tests for root ADR 0233: periodic WAV header updates while recording.
#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use voxid::file_source::{AudioFileDecoder, SymphoniaAudioDecoder};
use voxid::mixer::StereoFrame;
use voxid::recording::{
    MAX_WAV_DATA_BYTES, RecordingProducer, RecordingRing, RecordingWriter, WAV_HEADER_SIZE,
    WavRepairDiagnosis, diagnose_wav_header, is_active_recording_file, repair_wav_header,
    wav_data_bytes_for_frames, write_wav_header_bytes,
};
use voxid::ui_state::AudioEngineStatus;

static COUNTER: AtomicU64 = AtomicU64::new(0);

const CHILD_DIR_ENV: &str = "VOXID_ADR0233_CHILD_DIR";
/// Frames that may be missing from the header: one update interval and one writer chunk.
const MAX_UNREPORTED_FRAMES: usize = 48_000 + 4_095;

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0233-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn ramp(frames: usize) -> Vec<StereoFrame> {
    (0..frames)
        .map(|i| {
            let v = (i % 40_000) as f32 / 40_000.0;
            [v, -v]
        })
        .collect()
}

fn header_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// Starts a recording into `dir`, pushes `frames`, and waits until the writer thread has
/// written them all, without stopping the recording.
fn record_without_stopping(
    dir: &Path,
    frames: &[StereoFrame],
) -> (RecordingWriter, RecordingProducer) {
    let (mut producer, consumer, _) = RecordingRing::new(frames.len());
    let writer = RecordingWriter::start(consumer, dir).unwrap();
    assert_eq!(producer.push_frames(frames), frames.len());
    let expected = (WAV_HEADER_SIZE + frames.len() * 8) as u64;
    let deadline = Instant::now() + Duration::from_secs(20);
    while fs::metadata(writer.path()).unwrap().len() < expected {
        assert!(Instant::now() < deadline, "writer did not drain the ring");
        std::thread::sleep(Duration::from_millis(5));
    }
    (writer, producer)
}

#[test]
fn adr0233_i1_i2_running_file_is_readable() {
    let dir = temp_dir("running");
    let input = ramp(150_000);
    let (writer, _producer) = record_without_stopping(&dir, &input);

    let copy = fs::read(writer.path()).unwrap();
    let data = header_u32(&copy, 40);
    assert!(data > 0, "the header of a running recording must not be 0");
    assert_eq!(data % 8, 0);
    assert_eq!(header_u32(&copy, 4), data + 36);
    assert!(data as usize <= copy.len() - WAV_HEADER_SIZE);

    let clip = SymphoniaAudioDecoder.decode_bytes(&copy, None).unwrap();
    assert_eq!(clip.frames.len(), data as usize / 8);
    assert_eq!(&clip.frames[..], &input[..clip.frames.len()]);

    let (_, summary) = writer.stop().unwrap();
    assert_eq!(summary.frames_written, input.len() as u64);
    let _ = fs::remove_dir_all(&dir);
}

/// Runs itself as a child process that aborts in the middle of a recording.
#[test]
fn adr0233_a1_aborted_process_leaves_playable_wav() {
    const FRAMES: usize = 200_000;
    if let Some(dir) = std::env::var_os(CHILD_DIR_ENV) {
        let _recording = record_without_stopping(Path::new(&dir), &ramp(FRAMES));
        std::process::abort();
    }

    let dir = temp_dir("abort");
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "adr0233_a1_aborted_process_leaves_playable_wav"])
        .env(CHILD_DIR_ENV, &dir)
        .status()
        .unwrap();
    assert!(!status.success(), "the child must abort");

    let wavs: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(wavs.len(), 1, "{wavs:?}");
    let clip = SymphoniaAudioDecoder.decode_stereo_48khz(&wavs[0]).unwrap();
    assert!(
        clip.frames.len() >= FRAMES - MAX_UNREPORTED_FRAMES,
        "only {} frames are readable",
        clip.frames.len()
    );
    assert_eq!(&clip.frames[..], &ramp(FRAMES)[..clip.frames.len()]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0233_i2_i6_size_is_capped() {
    assert_eq!(MAX_WAV_DATA_BYTES, 4_294_967_256);
    for (frames, data) in [
        (0, 0),
        (1, 8),
        (536_870_906, 4_294_967_248),
        (536_870_907, 4_294_967_256),
        (536_870_908, 4_294_967_256),
        (u64::MAX, 4_294_967_256),
    ] {
        assert_eq!(wav_data_bytes_for_frames(frames), data, "{frames} frames");
        let header = write_wav_header_bytes(data);
        assert_eq!(data % 8, 0);
        assert_eq!(header_u32(&header, 4), data + 36);
    }
}

fn wav_with_header(header_data_bytes: u32, body: &[u8]) -> Vec<u8> {
    [&write_wav_header_bytes(header_data_bytes)[..], body].concat()
}

#[test]
fn adr0233_i7_a2_repair_changes_only_sizes() {
    let dir = temp_dir("repair");
    let path = dir.join("take.wav");
    let samples: Vec<u8> = ramp(100)
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();

    // (file, data size after the repair)
    let repairable = [
        (wav_with_header(0, &samples), 800),
        (wav_with_header(400, &samples), 800),
        // One frame and 3 stray bytes: the stray bytes stay but are not counted.
        (wav_with_header(0, &samples[..11]), 8),
    ];
    for (before, repaired_data) in repairable {
        fs::write(&path, &before).unwrap();
        let expected = WavRepairDiagnosis::Repairable {
            header_data_bytes: header_u32(&before, 40),
            actual_data_bytes: repaired_data,
        };
        assert_eq!(diagnose_wav_header(&path).unwrap(), expected);
        assert_eq!(fs::read(&path).unwrap(), before, "diagnosis must not write");

        assert_eq!(repair_wav_header(&path).unwrap(), expected);
        let after = fs::read(&path).unwrap();
        assert_eq!(after.len(), before.len());
        assert_eq!(header_u32(&after, 40), repaired_data);
        assert_eq!(header_u32(&after, 4), repaired_data + 36);
        for (i, (a, b)) in after.iter().zip(&before).enumerate() {
            assert!(
                a == b || (4..8).contains(&i) || (40..44).contains(&i),
                "byte {i} changed"
            );
        }
        let clip = SymphoniaAudioDecoder.decode_stereo_48khz(&path).unwrap();
        assert_eq!(
            &clip.frames[..],
            &ramp(100)[..repaired_data as usize / 8],
            "every complete frame must be readable"
        );
        assert_eq!(
            diagnose_wav_header(&path).unwrap(),
            WavRepairDiagnosis::Intact
        );
    }

    // `LIST` chunk after the samples, counted by the `RIFF` size.
    let mut with_list = wav_with_header(800, &samples);
    with_list.extend_from_slice(b"LIST\x04\x00\x00\x00INFO");
    with_list[4..8].copy_from_slice(&(36u32 + 800 + 12).to_le_bytes());
    let mut other_format = wav_with_header(0, &samples);
    other_format[22] = 1;
    let untouched = [
        (wav_with_header(0, &[]), true),
        (wav_with_header(800, &samples), true),
        (with_list, false),
        (other_format, false),
        (wav_with_header(808, &samples), false),
        (wav_with_header(12, &samples), false),
        (samples[..20].to_vec(), false),
        (Vec::new(), false),
    ];
    for (i, (before, intact)) in untouched.into_iter().enumerate() {
        fs::write(&path, &before).unwrap();
        let diagnosis = repair_wav_header(&path).unwrap();
        assert_eq!(
            diagnosis == WavRepairDiagnosis::Intact,
            intact,
            "case {i}: {diagnosis:?}"
        );
        assert!(!matches!(diagnosis, WavRepairDiagnosis::Repairable { .. }));
        assert_eq!(fs::read(&path).unwrap(), before, "case {i}");
    }

    assert!(matches!(
        repair_wav_header(&dir).unwrap(),
        WavRepairDiagnosis::NotRepairable { .. }
    ));
    assert!(repair_wav_header(&dir.join("missing.wav")).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0233_i10_active_recording_is_found_through_other_paths() {
    let dir = temp_dir("same-file");
    let sub = dir.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let active = dir.join("active.wav");
    let other = dir.join("other.wav");
    fs::write(&active, write_wav_header_bytes(0)).unwrap();
    fs::write(&other, write_wav_header_bytes(0)).unwrap();
    let status = |recording_active: bool, path: &Path| AudioEngineStatus {
        running: true,
        sample_rate_hz: 48_000,
        block_size_frames: 256,
        estimated_latency_ms: 5.33,
        latency_metrics: Default::default(),
        clock_mode: Default::default(),
        howling_mode: Default::default(),
        howling_tripped: false,
        current_attenuation_db: 0.0,
        recording_active,
        recording_elapsed_ms: 0,
        recording_dropped_frames: 0,
        recording_output_path: Some(path.display().to_string()),
        recording_start_path: None,
        recording_error: None,
        config_revision: 0,
    };

    let mut aliases = vec![active.clone(), sub.join("../active.wav")];
    #[cfg(unix)]
    {
        let file_link = dir.join("link.wav");
        std::os::unix::fs::symlink(&active, &file_link).unwrap();
        let dir_link = dir.join("dir-link");
        std::os::unix::fs::symlink(&dir, &dir_link).unwrap();
        let hard_link = dir.join("hard.wav");
        fs::hard_link(&active, &hard_link).unwrap();
        aliases.extend([file_link, dir_link.join("active.wav"), hard_link]);
    }
    for alias in &aliases {
        assert!(
            is_active_recording_file(&status(true, &active), alias),
            "{alias:?}"
        );
        assert!(
            is_active_recording_file(&status(true, alias), &active),
            "{alias:?}"
        );
        assert!(!is_active_recording_file(&status(false, &active), alias));
    }
    assert!(!is_active_recording_file(&status(true, &active), &other));

    // The daemon may report a path relative to its own working directory.
    let relative = Path::new("elsewhere/active.wav");
    assert!(is_active_recording_file(&status(true, relative), &active));
    assert!(!is_active_recording_file(&status(true, relative), &other));
    let _ = fs::remove_dir_all(&dir);
}
