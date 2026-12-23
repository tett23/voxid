//! root ADR 0246: overlays, menus, and selections live in one place.

#![cfg(not(target_family = "wasm"))]

use std::fs;
use std::path::PathBuf;

use gpui::AppContext as _;
use voxid::config::{GraphPortRef, VoxidConfig};
use voxid::edit::TrackDeck;
use voxid::ui_state::ChannelId;
use voxid_gui::app::state::ContextMenuState;
use voxid_gui::app::{PickerKind, VoxidApp};

fn port(node_id: &str, port: &str) -> GraphPortRef {
    GraphPortRef {
        node_id: node_id.to_string(),
        port: port.to_string(),
    }
}

fn every_menu() -> [ContextMenuState; 9] {
    let (x, y) = (10.0, 20.0);
    [
        ContextMenuState::ConfigProfileMenu,
        ContextMenuState::Channel {
            id: ChannelId(1),
            x,
            y,
        },
        ContextMenuState::Node {
            node_id: "n-a".to_string(),
            x,
            y,
        },
        ContextMenuState::Edge {
            from: port("n-a", "out"),
            to: port("n-b", "in"),
            x,
            y,
        },
        ContextMenuState::Group {
            group_id: "grp-1".to_string(),
            x,
            y,
        },
        ContextMenuState::SePad {
            button_id: "se-1".to_string(),
            x,
            y,
        },
        ContextMenuState::DeckTrack {
            deck: TrackDeck::Bgm,
            track_id: "bgm-1".to_string(),
            x,
            y,
        },
        ContextMenuState::Overflow {
            menu_id: "node-editor-view-menu",
            x,
            y,
        },
        ContextMenuState::AddNodePalette { x, y },
    ]
}

#[gpui::test]
fn adr0246_i1_every_menu_opens_and_closes_through_workspace_state(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("vxg-0246-i1-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");
    voxid::fs::save_config(&cfg_path, &VoxidConfig::default()).unwrap();
    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));

    app.update(cx, |app, _| {
        for menu in every_menu() {
            assert!(app.ui.open_context_menu(menu.clone()));
            assert_eq!(app.active_context_menu().as_ref(), Some(&menu));
            assert!(app.close_all_context_menus());
            assert!(!app.ui.close_context_menu(), "{menu:?} left a copy");

            assert!(app.open_context_menu(menu.clone()));
            assert!(app.ui.close_context_menu());
            assert_eq!(app.active_context_menu(), None, "{menu:?} left a copy");

            app.open_context_menu(menu);
            app.open_picker(PickerKind::InputSource);
            assert_eq!(app.active_context_menu(), None);
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

/// Fields that held a second copy. Each stage adds the ones it removes.
const REMOVED_FIELDS: &[(&str, &str, &[&str])] = &[(
    "app/mod.rs",
    "VoxidApp",
    &[
        // Stage 1
        "node_context_menu",
        "edge_context_menu",
        "group_context_menu",
        "se_pad_context_menu",
        "deck_track_context_menu",
        "channel_context_menu",
        "overflow_menu",
        "add_node_palette_menu",
        "config_profile_menu_open",
        "active_picker",
        "active_picker_replace_channel",
    ],
)];

/// Names of the fields in the declaration of the struct `name`.
fn field_names(src: &str, name: &str) -> Vec<String> {
    let decl = &src[src
        .find(&format!("pub struct {name} {{"))
        .unwrap_or_else(|| panic!("struct {name}"))..];
    decl[..decl.find("\n}").expect("end of the struct")]
        .lines()
        .skip(1)
        .filter_map(|line| line.trim().split_once(": "))
        .filter_map(|(field, _)| field.split_whitespace().last())
        .map(str::to_string)
        .collect()
}

#[test]
fn adr0246_a2_removed_fields_stay_removed() {
    for &(file, name, removed) in REMOVED_FIELDS {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join(file);
        let fields = field_names(&fs::read_to_string(path).unwrap(), name);
        assert!(fields.iter().any(|field| field == "ui"), "{fields:?}");
        let back: Vec<_> = removed
            .iter()
            .filter(|&&field| fields.iter().any(|f| f == field))
            .collect();
        assert_eq!(back, Vec::<&&str>::new(), "{name} in {file}");
    }

    let sample = "pub struct S {\n    /// Note: x\n    pub(crate) a: u8,\n    b: u8,\n}\n";
    assert!(field_names(sample, "S").ends_with(&["a".to_string(), "b".to_string()]));
}
