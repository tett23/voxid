//! `voxid player run` (root ADR 0262).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Subcommand;
use voxid::engine::default_runtime_dir;
use voxid::file_source::SymphoniaAudioDecoder;
use voxid::player::service::{PlayerOptions, run as run_player};

use crate::CliResultAlias;

#[derive(Debug, Subcommand)]
pub enum PlayerCommand {
    #[command(about = "Play the files of player.toml through the daemon until stopped")]
    Run {
        /// Wait while another player runs, instead of failing.
        #[arg(long)]
        wait: bool,
    },
}

pub fn run(config_path: &Path, command: &PlayerCommand) -> CliResultAlias<()> {
    let PlayerCommand::Run { wait } = command;
    let stop = Arc::new(AtomicBool::new(false));
    let on_signal = Arc::clone(&stop);
    ctrlc::set_handler(move || on_signal.store(true, Ordering::SeqCst))?;
    #[cfg(target_os = "macos")]
    let clip_locks = Some(voxid::clip_lock::ClipLocks::new(
        Box::new(voxid::clip_lock::MacOsPageLocker),
        voxid::clip_lock::CLIP_LOCK_BUDGET_BYTES,
    ));
    #[cfg(not(target_os = "macos"))]
    let clip_locks = None;
    let options = PlayerOptions {
        config_path: config_path.to_path_buf(),
        runtime_dir: default_runtime_dir(),
        wait_for_lock: *wait,
        decoder: Arc::new(SymphoniaAudioDecoder),
        clip_locks,
    };
    Ok(run_player(options, &stop)?)
}
