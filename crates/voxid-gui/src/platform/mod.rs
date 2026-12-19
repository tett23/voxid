//! Native OS integration helpers isolated from UI and state layers (ADR 0178).

#[cfg(target_os = "macos")]
pub mod macos_dock;
