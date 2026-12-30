//! The player: a process of its own that owns the audio files of the BGM deck, the Foley deck, and
//! the SE pads (docs/adr/0262-move-audio-file-playback-out-of-daemon.md).
//!
//! `host` must not use this module, because the daemon opens no audio files for the decks.

pub mod config;
pub mod migrate;
