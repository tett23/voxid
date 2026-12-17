//! Core library of voxid.
//!
//! The crate holds the configuration model, its deterministic TOML
//! serialization, validation, and pure editing operations
//! (docs/adr/0001-crate-layout-cli-and-plaintext-config.md).
//! It does not depend on OS-specific filesystem or audio APIs, so it builds
//! for `wasm32-unknown-unknown` and `wasm32-wasip2`.
//! Filesystem helpers live in the [`fs`] module behind the `fs` feature.

pub mod backend;
pub mod config;
pub mod edit;
#[cfg(feature = "fs")]
pub mod fs;

/// Version of the `voxid` crate.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
