//! Core library of voxid.
//!
//! The crate holds the configuration model, its deterministic TOML
//! serialization, validation, and pure editing operations
//! (docs/adr/0001-crate-layout-cli-and-plaintext-config.md).
//! It does not depend on OS-specific filesystem or audio APIs, so it builds
//! for `wasm32-unknown-unknown` and `wasm32-wasip2`.
//! Filesystem helpers live in the [`fs`] module behind the `fs` feature.
//! The [`mixer`] module holds the stereo mixer, routing engine, and
//! snapshots (docs/adr/0003-stereo-mixer-routing-and-snapshots.md).

// The unit tests share helpers with the tests of the crate, which name it `voxid`.
#[cfg(test)]
extern crate self as voxid;

pub mod asset_catalog;
pub mod backend;
pub mod capture;
pub mod catalog;
pub mod chain;
pub mod clip_lock;
pub mod config;
pub mod config_merge;
pub mod config_migration;
pub mod daemon;
#[cfg(all(test, unix))]
#[path = "../tests/common/default_shm.rs"]
mod default_shm;
pub mod diagnostics;
pub mod driver;
pub mod edit;
pub mod engine;
pub mod file_source;
#[cfg(feature = "fs")]
pub mod fs;
pub mod graph;
pub mod group_sync;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod host;
pub mod install;
pub mod io;
#[cfg(all(target_os = "macos", not(target_family = "wasm")))]
pub mod io_macos;
pub mod metering;
#[cfg(not(target_family = "wasm"))]
pub mod missing_files;
pub mod mixer;
#[cfg(feature = "fs")]
pub mod player;
pub mod profiler;
pub mod recording;
pub mod rt_workgroup;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod stream_shm;
pub mod telemetry;
pub mod ui_layout;
pub mod ui_state;
pub mod web_trial;
#[cfg(windows)]
pub(crate) mod win32;

/// Version of the `voxid` crate.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
