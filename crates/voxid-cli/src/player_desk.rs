//! Changes and playback that the player carries out for the commands (root ADR 0262).

use std::path::Path;
use std::time::Duration;

use voxid::config::VoxidConfig;
use voxid::config_merge::merge_unsaved;
use voxid::engine::{EngineError, IpcRequest, IpcResponse, default_runtime_dir};
use voxid::fs::ConfigLock;
use voxid::player::client::PlayerClient;
use voxid::player::config::load_player_config;
use voxid::player::diff::{SplitChange, with_items};
use voxid::player::edit::PlayerEdit;
use voxid::player::migrate::migrate;
use voxid::player::request::PlayerLink;

use crate::engine_cmd::CliResult;
use crate::mixer_cmd::{ConfigChange, lock_config};

/// Longest wait for one answer. A change waits for the disk.
const ANSWER_WAIT: Duration = Duration::from_secs(10);

/// Moves the items of the decks out of `config.toml` when an older version has left some there.
pub fn move_items(lock: &ConfigLock) -> CliResult<()> {
    for notice in migrate(lock)?.notices() {
        eprintln!("voxid: {notice}");
    }
    Ok(())
}

/// `config`, which is that of `path`, with the items of the decks. Before the move it has them.
pub fn shown_config(path: &Path, config: VoxidConfig) -> CliResult<VoxidConfig> {
    Ok(match load_player_config(path)? {
        Some(player) => with_items(&config, &player),
        None => config,
    })
}

/// Client of the player for the configuration at `path`. It starts the player when needed.
fn client(path: &Path) -> CliResult<PlayerClient> {
    let path = std::path::absolute(path)?;
    let client = PlayerClient::new(&path, &default_runtime_dir());
    Ok(client.with_program(std::env::current_exe()?))
}

/// Has the player change its file. When it refuses one of `edits`, the others remain; sending all
/// of them again does the rest.
pub fn edit<'a>(
    path: &Path,
    profile: Option<&str>,
    edits: impl IntoIterator<Item = &'a PlayerEdit>,
) -> CliResult<()> {
    let mut edits = edits.into_iter().peekable();
    if edits.peek().is_none() {
        return Ok(());
    }
    let client = client(path)?;
    client.check_config_path(ANSWER_WAIT)?;
    for edit in edits {
        client
            .edit(profile, edit, ANSWER_WAIT)
            .map_err(plain_message)?;
    }
    Ok(())
}

/// The message of the player without a prefix that speaks of the engine.
fn plain_message(error: EngineError) -> String {
    match error {
        EngineError::InvalidConfig(message) | EngineError::Ipc(message) => message,
        other => other.to_string(),
    }
}

/// Has the player carry out a playback request, and starts it for that.
pub fn play(path: &Path, request: &IpcRequest) -> CliResult<IpcResponse> {
    match client(path)?
        .carry_out(request, ANSWER_WAIT)
        .map_err(plain_message)?
    {
        IpcResponse::Error { message, .. } => Err(message.into()),
        answer => Ok(answer),
    }
}

/// Applies `edit_fn` to the configuration with the items of the decks, and writes each file by the
/// process that it belongs to: what the player adds, then `config.toml`, then what the player
/// removes. The daemon or the player then gets `request`. A refusal takes back what was done.
pub fn modify_and_sync(
    path: &Path,
    edit_fn: impl FnOnce(&VoxidConfig) -> CliResult<VoxidConfig>,
    request: IpcRequest,
) -> CliResult<()> {
    let mut split = None;
    let change = ConfigChange::apply(path, |lock, config| {
        let before = shown_config(path, config.clone())?;
        let after = edit_fn(&before)?;
        after.validate()?;
        let change = SplitChange::between(&before, &after);
        let after_rest = after.clone().without_items();
        // The lock must not be held while the player writes its file.
        let saves_now = !change.has_edits();
        split = Some((before, after, change));
        if !saves_now {
            return Ok(config.clone());
        }
        lock.save_config(&after_rest)?;
        Ok(after_rest)
    })?;
    let Some((before, after, split)) = split else {
        return Ok(());
    };
    if !split.has_edits() {
        return if request.is_playback() {
            play_saved(path, &request)
        } else {
            change.notify_or_undo(request)
        };
    }

    let profile = after.active_config_profile.as_deref();
    let take_back = |error| {
        let back = SplitChange::between(&after, &before);
        if edit(path, profile, back.edits()).is_err() {
            eprintln!("voxid: warning: could not undo the change of player.toml");
        }
        error
    };
    edit(path, profile, &split.first).map_err(&take_back)?;
    if let Some(next) = &split.config {
        let base = before.clone().without_items();
        ConfigChange::apply(path, |lock, current| {
            let merged = merge_unsaved(&base, next, current)?.config;
            lock.save_config(&merged)?;
            Ok(merged)
        })
        .and_then(|change| change.notify_or_undo(IpcRequest::ReloadConfig))
        .map_err(&take_back)?;
    }
    edit(path, profile, &split.last)?;
    if request.is_playback() {
        play_saved(path, &request).map_err(take_back)?;
    }
    Ok(())
}

/// Plays what has been saved. Without a daemon it is only saved, as before.
fn play_saved(path: &Path, request: &IpcRequest) -> CliResult<()> {
    play(path, request).map(drop).or_else(|error| {
        let status = client(path)?.status(ANSWER_WAIT);
        if status.is_ok_and(|status| status.link == PlayerLink::NotRunning) {
            Ok(())
        } else {
            Err(error)
        }
    })
}
