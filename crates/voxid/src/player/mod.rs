//! The player: a process of its own that owns the audio files of the BGM deck, the Foley deck, and
//! the SE pads (docs/adr/0262-move-audio-file-playback-out-of-daemon.md).
//!
//! `host` must not use this module, because the daemon opens no audio files for the decks.

#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod client;
pub mod config;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod diff;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod edit;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod library;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod link;
pub mod migrate;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod render;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod request;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod service;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod sound;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod writer;
