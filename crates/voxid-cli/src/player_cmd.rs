//! `voxid player` (root ADR 0262).

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Subcommand;
use voxid::daemon::{ServiceRole, check_daemon_privilege};
use voxid::driver::inspect::current_privilege;
use voxid::engine::default_runtime_dir;
use voxid::file_source::SymphoniaAudioDecoder;
use voxid::player::service::{PlayerOptions, run as run_player};

use crate::CliResultAlias;
use crate::daemon_cmd::{ServiceCommandMode, ServicePlace, service_command_log};

#[derive(Debug, Subcommand)]
pub enum PlayerCommand {
    #[command(about = "Play the files of player.toml through the daemon until stopped")]
    Run {
        /// Wait while another player runs, instead of failing.
        #[arg(long)]
        wait: bool,
    },
    #[command(about = "Install the user-level service of the player")]
    Install {
        #[arg(long, help = "Print the service definition without writing files")]
        dry_run: bool,
        #[arg(long, help = "Write the service definition without starting it")]
        no_start: bool,
    },
    #[command(about = "Stop and remove the user-level service of the player")]
    Uninstall {
        #[arg(long, help = "Print what would be removed without changing anything")]
        dry_run: bool,
    },
    #[command(about = "Stop the player")]
    Stop,
}

/// Runs `voxid player`.
pub fn run(config_path: &Path, command: &PlayerCommand) -> ExitCode {
    let place = match ServicePlace::resolve(ServiceRole::Player, config_path) {
        Ok(place) => place,
        Err(code) => return code,
    };
    let log = service_command_log();
    let mode = ServiceCommandMode::new(log.as_deref());
    match command {
        PlayerCommand::Run { wait } => match play(config_path, *wait) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("voxid: error: {error}");
                ExitCode::FAILURE
            }
        },
        PlayerCommand::Install { dry_run, no_start } => {
            if let Err(code) = check_daemon_privilege(current_privilege()) {
                eprintln!("error: the player does not require root and refuses to run as root");
                return ExitCode::from(code);
            }
            place.install(mode, *dry_run, !no_start)
        }
        PlayerCommand::Uninstall { dry_run } => place.uninstall(mode, *dry_run),
        PlayerCommand::Stop => match place.stop(mode) {
            Ok(true) => {
                println!("stopped");
                ExitCode::SUCCESS
            }
            Ok(false) => {
                println!("not running");
                ExitCode::SUCCESS
            }
            Err(code) => code,
        },
    }
}

fn play(config_path: &Path, wait_for_lock: bool) -> CliResultAlias<()> {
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
        wait_for_lock,
        decoder: Arc::new(SymphoniaAudioDecoder),
        clip_locks,
    };
    Ok(run_player(options, &stop)?)
}

/// Asks a running player to end, before its files are removed.
pub fn end_running_player() {
    voxid::player::service::end_running(&default_runtime_dir());
}
