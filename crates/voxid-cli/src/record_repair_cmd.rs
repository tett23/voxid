//! `voxid record repair` subcommand (root ADR 0233).

use std::path::{Path, PathBuf};

use voxid::backend::SAMPLE_RATE_HZ;
use voxid::recording::{
    WavRepairDiagnosis, diagnose_wav_header, is_active_recording_file, repair_wav_header,
};
use voxid::telemetry::AudioEngineStatus;

use crate::engine_cmd::{self, CliResult};

/// Reports, or with `write` repairs, each of `files` on one line. Fails after processing all
/// of them when any file could not be handled.
pub fn run_repair(files: &[PathBuf], write: bool) -> CliResult<()> {
    let live = engine_cmd::query_live_status();
    let failed = files
        .iter()
        .filter(|file| {
            let (message, ok) = match check_file(file, write, live.as_ref()) {
                Ok(message) => (message, true),
                Err(message) => (message, false),
            };
            println!("{}: {message}", file.display());
            !ok
        })
        .count();
    if failed == 0 {
        Ok(())
    } else {
        Err(format!("{failed} of {} files cannot be repaired", files.len()).into())
    }
}

fn check_file(
    file: &Path,
    write: bool,
    live: Option<&AudioEngineStatus>,
) -> Result<String, String> {
    if live.is_some_and(|status| is_active_recording_file(status, file)) {
        return Err("being recorded; stop the recording first".to_string());
    }
    let diagnosis = if write {
        repair_wav_header(file)
    } else {
        diagnose_wav_header(file)
    }
    .map_err(|err| format!("error: {err}"))?;
    match diagnosis {
        WavRepairDiagnosis::Intact => Ok("ok".to_string()),
        WavRepairDiagnosis::Repairable {
            header_data_bytes,
            actual_data_bytes,
        } => {
            let change = format!(
                "({:.3} s -> {:.3} s)",
                seconds(header_data_bytes),
                seconds(actual_data_bytes)
            );
            Ok(if write {
                format!("repaired {change}")
            } else {
                format!("repairable {change}; run again with --write to update the header")
            })
        }
        WavRepairDiagnosis::NotRepairable { reason } => Err(format!("not repairable ({reason})")),
    }
}

/// Length of `data_bytes` of 32-bit float stereo audio.
fn seconds(data_bytes: u32) -> f64 {
    f64::from(data_bytes) / 8.0 / f64::from(SAMPLE_RATE_HZ)
}
