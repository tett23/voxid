use voxid::ui_state::CenterPaneMode;

#[test]
fn adr0102_i2_i3_center_pane_mode_toggle_invariants() {
    // Waveform2D
    assert!(CenterPaneMode::Waveform2D.is_waveform_visible());
    assert!(!CenterPaneMode::Waveform2D.is_node_editor_visible());
    assert_eq!(
        CenterPaneMode::Waveform2D.toggle_waveform(),
        CenterPaneMode::Waveform2D
    );
    assert_eq!(
        CenterPaneMode::Waveform2D.toggle_node_editor(),
        CenterPaneMode::Split
    );

    // NodeEditor
    assert!(!CenterPaneMode::NodeEditor.is_waveform_visible());
    assert!(CenterPaneMode::NodeEditor.is_node_editor_visible());
    assert_eq!(
        CenterPaneMode::NodeEditor.toggle_waveform(),
        CenterPaneMode::Split
    );
    assert_eq!(
        CenterPaneMode::NodeEditor.toggle_node_editor(),
        CenterPaneMode::NodeEditor
    );

    // Split
    assert!(CenterPaneMode::Split.is_waveform_visible());
    assert!(CenterPaneMode::Split.is_node_editor_visible());
    assert_eq!(
        CenterPaneMode::Split.toggle_waveform(),
        CenterPaneMode::NodeEditor
    );
    assert_eq!(
        CenterPaneMode::Split.toggle_node_editor(),
        CenterPaneMode::Waveform2D
    );

    // Minimum 1 pane visible invariant across all modes and toggles
    for mode in [
        CenterPaneMode::Waveform2D,
        CenterPaneMode::NodeEditor,
        CenterPaneMode::Split,
    ] {
        for next in [mode.toggle_waveform(), mode.toggle_node_editor()] {
            assert!(
                next.is_waveform_visible() || next.is_node_editor_visible(),
                "at least one pane must remain visible after toggle from {mode:?} to {next:?}"
            );
        }
    }
}
