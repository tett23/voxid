//! Feature modules of the GUI: the node editor, the foley waveform editor, the
//! portable DSP chain dialogs (root ADR 0178), the deck playback state (root ADR 0238), and the
//! states of the driver, the decks, the asset library, the EQ panel, and the node editor
//! (root ADR 0240).
//!
//! Feature modules hold feature state and pure logic and depend only on
//! `crate::ui`, `crate::bridge::GuiEngineBridge`, and the core crate, never on
//! the `app` module (root ADR 0229); the `impl VoxidApp` adapters that wire
//! them into the window live in `app::views`.

pub mod asset_library;
pub mod chain_ui;
pub mod deck_playback;
pub mod deck_state;
pub mod driver_setup;
pub mod eq_panel;
pub mod foley_editor;
pub mod node_editor;
