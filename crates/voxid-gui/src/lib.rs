pub mod app;
pub mod bridge;
pub mod cpu_usage;
pub mod degraded;
pub mod features;
#[cfg(not(target_family = "wasm"))]
pub mod gui_restart;
pub mod monitor_output;
pub mod platform;
pub mod quit_guard;
pub mod state_actions;
pub mod tooltip;
pub mod tray;
#[cfg(all(not(target_family = "wasm"), feature = "system-tray"))]
pub mod tray_native;
pub mod ui;

/// Pre-0178 paths of the feature modules, kept as re-exports during the migration.
pub use features::{chain_ui, foley_editor, node_editor};
/// Pre-0178 path of the icon set, kept as a re-export during the migration.
pub use ui::icons;
#[cfg(target_family = "wasm")]
pub mod web_bridge;
