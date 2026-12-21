//! Diagnosis and repair of recordings whose WAV header is shorter than the samples in the
//! file (root ADR 0233).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::telemetry::AudioEngineStatus;

use super::{
    BYTES_PER_FRAME, MAX_WAV_DATA_BYTES, WAV_HEADER_SIZE, wav_data_bytes_for_frames,
    write_wav_header_bytes,
};

/// Result of comparing the header sizes of a WAV file with its contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WavRepairDiagnosis {
    /// The size fields match the complete frames in the file.
    Intact,
    /// The file holds more complete frames than the size fields say.
    Repairable {
        header_data_bytes: u32,
        actual_data_bytes: u32,
    },
    /// The header is not one that voxid writes, its sizes exceed the file, or its sizes are
    /// already at the limit while the file is longer.
    NotRepairable { reason: String },
}

/// Diagnoses the WAV header of `path` without changing the file.
pub fn diagnose_wav_header(path: &Path) -> io::Result<WavRepairDiagnosis> {
    open_and_diagnose(path, OpenOptions::new().read(true)).map(|(_, diagnosis)| diagnosis)
}

/// Rewrites the size fields of `path` when it is [`WavRepairDiagnosis::Repairable`], and
/// returns the diagnosis made before the change. Other files are left untouched.
pub fn repair_wav_header(path: &Path) -> io::Result<WavRepairDiagnosis> {
    // Only a repairable file is opened for writing, so that a read-only intact file is fine.
    let diagnosis = diagnose_wav_header(path)?;
    if !matches!(diagnosis, WavRepairDiagnosis::Repairable { .. }) {
        return Ok(diagnosis);
    }
    let (file, diagnosis) = open_and_diagnose(path, OpenOptions::new().read(true).write(true))?;
    if let (
        Some(mut file),
        WavRepairDiagnosis::Repairable {
            actual_data_bytes, ..
        },
    ) = (file, &diagnosis)
    {
        // The rest of the header already equals `write_wav_header_bytes`, so only the two
        // size fields change.
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&write_wav_header_bytes(*actual_data_bytes))?;
        file.sync_all()?;
    }
    Ok(diagnosis)
}

/// Returns `true` when `status` says that `path` is the file being recorded.
///
/// `recording_output_path` is a string made by the daemon, so symbolic links, `..`, and hard
/// links are resolved before comparing. A relative path depends on the working directory of
/// the daemon, which is unknown here; it matches any file of the same name to stay safe.
#[must_use]
pub fn is_active_recording_file(status: &AudioEngineStatus, path: &Path) -> bool {
    let Some(recording) = status
        .recording_output_path
        .as_deref()
        .filter(|_| status.recording_active)
        .map(Path::new)
    else {
        return false;
    };
    if recording == path || is_same_file(recording, path) {
        return true;
    }
    recording.is_relative()
        && fs::canonicalize(path)
            .is_ok_and(|candidate| candidate.file_name() == recording.file_name())
}

fn is_same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (fs::metadata(a), fs::metadata(b)) {
            return (a.dev(), a.ino()) == (b.dev(), b.ino());
        }
    }
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

fn open_and_diagnose(
    path: &Path,
    options: &OpenOptions,
) -> io::Result<(Option<File>, WavRepairDiagnosis)> {
    // Checked before opening because opening a FIFO blocks.
    if !fs::metadata(path)?.is_file() {
        return Ok((None, not_repairable("not a regular file")));
    }
    let mut file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Ok((None, not_repairable("not a regular file")));
    }
    let mut header = Vec::with_capacity(WAV_HEADER_SIZE);
    (&mut file)
        .take(WAV_HEADER_SIZE as u64)
        .read_to_end(&mut header)?;
    Ok((Some(file), diagnose(&header, metadata.len())))
}

/// Diagnoses a file of `file_len` bytes that starts with `header`.
fn diagnose(header: &[u8], file_len: u64) -> WavRepairDiagnosis {
    let Ok(header) = <[u8; WAV_HEADER_SIZE]>::try_from(header) else {
        return not_repairable("not a voxid recording");
    };
    let header_data_bytes = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
    if header != write_wav_header_bytes(header_data_bytes)
        || u64::from(header_data_bytes) % BYTES_PER_FRAME != 0
        || header_data_bytes > MAX_WAV_DATA_BYTES
    {
        return not_repairable("not a voxid recording");
    }
    let frames = file_len.saturating_sub(WAV_HEADER_SIZE as u64) / BYTES_PER_FRAME;
    let header_frames = u64::from(header_data_bytes) / BYTES_PER_FRAME;
    if header_frames == frames {
        WavRepairDiagnosis::Intact
    } else if header_frames > frames {
        not_repairable("the header is longer than the file")
    } else if header_data_bytes == MAX_WAV_DATA_BYTES {
        not_repairable("the header is already at the 4 GiB limit")
    } else {
        WavRepairDiagnosis::Repairable {
            header_data_bytes,
            actual_data_bytes: wav_data_bytes_for_frames(frames),
        }
    }
}

fn not_repairable(reason: &str) -> WavRepairDiagnosis {
    WavRepairDiagnosis::NotRepairable {
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0233_i6_diagnosis_at_the_size_limit() {
        let max_len = WAV_HEADER_SIZE as u64 + u64::from(MAX_WAV_DATA_BYTES);
        let at_limit = write_wav_header_bytes(MAX_WAV_DATA_BYTES);
        assert_eq!(diagnose(&at_limit, max_len), WavRepairDiagnosis::Intact);
        assert!(matches!(
            diagnose(&at_limit, max_len + 8),
            WavRepairDiagnosis::NotRepairable { .. }
        ));
        for len in [max_len, max_len + 8] {
            assert_eq!(
                diagnose(&write_wav_header_bytes(0), len),
                WavRepairDiagnosis::Repairable {
                    header_data_bytes: 0,
                    actual_data_bytes: MAX_WAV_DATA_BYTES,
                }
            );
        }
        // Earlier versions wrote `u32::MAX`, which is not a multiple of 8.
        assert!(matches!(
            diagnose(&write_wav_header_bytes(u32::MAX), max_len + 8),
            WavRepairDiagnosis::NotRepairable { .. }
        ));
    }
}
