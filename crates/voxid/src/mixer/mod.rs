//! Stereo mixer, routing engine, and snapshots
//! (docs/adr/0003-stereo-mixer-routing-and-snapshots.md).
//!
//! The module has no OS or audio API dependencies.
//! [`MixerEngine::process`] neither allocates nor locks: every buffer is
//! sized when a snapshot is prepared.

mod engine;
mod gain;
mod snapshot;
mod types;

pub use engine::{ConversionStage, EngineSettings, MixerEngine, PreparedMixer};
pub use gain::{db_to_linear, pan_gains};
pub use types::*;
