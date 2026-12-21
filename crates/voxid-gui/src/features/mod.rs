//! Feature modules of the GUI: the node editor, the foley waveform editor, and
//! the portable DSP chain dialogs (root ADR 0178).
//!
//! Feature modules hold feature state and pure logic and depend only on
//! `crate::ui`, `crate::bridge::GuiEngineBridge`, and the core crate, never on
//! the `app` module (root ADR 0229); the `impl VoxidApp` adapters that wire
//! them into the window live in `app::views`.

pub mod chain_ui;
pub mod foley_editor;
pub mod node_editor;
