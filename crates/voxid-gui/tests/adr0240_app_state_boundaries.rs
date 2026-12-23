//! root ADR 0240: state types split from `VoxidApp` keep their fields private (I1) and know
//! neither the app nor the bridge (I2).

#![cfg(not(target_family = "wasm"))]

use std::fs;
use std::path::PathBuf;

/// State types and the files under `src/` that define them. Each stage adds the types it moves.
const STATE_TYPES: &[(&str, &str)] = &[
    ("OsOutputMute", "app/os_output_mute.rs"),
    ("BridgeLink", "app/bridge_link.rs"),
    ("ResidentWindow", "app/resident_window.rs"),
    ("DriverSetup", "features/driver_setup.rs"),
    ("FormDrafts", "app/form_drafts.rs"),
    ("ConfigProfileForm", "app/config_profile_form.rs"),
    ("LayoutState", "app/layout_state.rs"),
    ("DeckState", "features/deck_state.rs"),
    ("AssetLibraryState", "features/asset_library.rs"),
    ("WaveformFeed", "app/waveform_feed.rs"),
    ("EqPanelState", "features/eq_panel.rs"),
    ("NodeEditorState", "features/node_editor/state.rs"),
    ("NodeSelection", "features/node_editor/state.rs"),
    ("WorkspaceUiState", "app/workspace_ui.rs"),
];

/// `BridgeLink` prepares reconnections, so it may name `GuiEngineBridge` (root ADR 0240 section 2).
const MAY_USE_BRIDGE: &[&str] = &["BridgeLink"];

fn read_source(file: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join(file);
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

/// Removes `//` comments. A `//` inside a string literal is kept.
fn strip_comments(src: &str) -> String {
    src.lines()
        .map(|line| {
            let comment = line.match_indices("//").map(|(at, _)| at).find(|&at| {
                line[..at]
                    .replace("\\\"", "")
                    .replace("'\"'", "")
                    .matches('"')
                    .count()
                    % 2
                    == 0
            });
            format!("{}\n", &line[..comment.unwrap_or(line.len())])
        })
        .collect()
}

/// Returns the length of the item at the start of `src`: up to its closing brace or `;`.
fn item_len(src: &str) -> usize {
    let mut depth = 0_usize;
    for (at, ch) in src.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return at + 1;
                }
            }
            ';' if depth == 0 => return at + 1,
            _ => {}
        }
    }
    src.len()
}

/// Like [`item_len`], for the item after a `#[cfg(test)]`, which may also be a field of a struct
/// or of a struct literal. A field ends at its comma, or before the brace that closes the struct.
fn cfg_test_len(src: &str) -> usize {
    let name_end = src
        .trim_start()
        .trim_start_matches("pub(crate) ")
        .trim_start_matches("pub ")
        .trim_start_matches(|ch: char| ch.is_alphanumeric() || ch == '_');
    if !name_end.starts_with(':') || name_end.starts_with("::") {
        return item_len(src);
    }
    let mut depth = 0_usize;
    for (at, ch) in src.char_indices() {
        match ch {
            '(' | '[' | '{' | '<' => depth += 1,
            '}' if depth == 0 => return at,
            ')' | ']' | '}' | '>' => depth -= 1,
            ',' if depth == 0 => return at + 1,
            _ => {}
        }
    }
    src.len()
}

/// Source without comments and `#[cfg(test)]` items.
fn product_code(src: &str) -> String {
    const CFG_TEST: &str = "#[cfg(test)]";
    let src = strip_comments(src);
    let mut rest = src.as_str();
    let mut out = String::new();
    while let Some(at) = rest.find(CFG_TEST) {
        out.push_str(&rest[..at]);
        let item = &rest[at + CFG_TEST.len()..];
        rest = &item[cfg_test_len(item)..];
    }
    out.push_str(rest);
    out
}

/// Lines of `pub` fields in the declaration of `name`, or `None` when it is not a struct with
/// named fields.
fn public_fields(src: &str, name: &str) -> Option<Vec<String>> {
    let code = product_code(src);
    let decl = &code[code.find(&format!("struct {name} {{"))?..];
    Some(
        decl[..item_len(decl)]
            .lines()
            .skip(1)
            .map(str::trim)
            .filter(|line| line.starts_with("pub ") || line.starts_with("pub("))
            .map(str::to_string)
            .collect(),
    )
}

/// Forbidden names that the product code of `name`'s file refers to.
fn forbidden_references(src: &str, name: &str) -> Vec<&'static str> {
    let code = product_code(src);
    ["VoxidApp", "GuiEngineBridge"]
        .into_iter()
        .filter(|&word| word != "GuiEngineBridge" || !MAY_USE_BRIDGE.contains(&name))
        .filter(|word| code.contains(word))
        .collect()
}

#[test]
fn adr0240_i1_state_types_have_no_public_fields() {
    for &(name, file) in STATE_TYPES {
        assert_eq!(
            public_fields(&read_source(file), name),
            Some(Vec::new()),
            "{file}: every field of `{name}` must be private"
        );
    }

    let bad = "pub struct Sample {\n    a: u8,\n    pub b: u8, // note\n    pub(crate) c: u8,\n}\n";
    assert_eq!(
        public_fields(bad, "Sample").unwrap(),
        ["pub b: u8,", "pub(crate) c: u8,"]
    );
    assert_eq!(public_fields(bad, "Other"), None);

    let after_test_field = "struct Sample {\n    #[cfg(test)]\n    a: Map<u8, u8>,\n    pub b: u8,\n    \
                            #[cfg(test)]\n    pub c: u8\n}\n";
    assert_eq!(
        public_fields(after_test_field, "Sample").unwrap(),
        ["pub b: u8,"]
    );
}

#[test]
fn adr0240_i2_state_types_do_not_reference_app_or_bridge() {
    for &(name, file) in STATE_TYPES {
        assert_eq!(
            forbidden_references(&read_source(file), name),
            Vec::<&str>::new(),
            "{file}: `{name}` must not know the app or the bridge"
        );
    }

    let bridge_arg = "impl Sample {\n    fn f(&self, b: &mut GuiEngineBridge) {}\n}\n";
    assert_eq!(
        forbidden_references(bridge_arg, "Sample"),
        ["GuiEngineBridge"]
    );
    assert!(forbidden_references(bridge_arg, "BridgeLink").is_empty());
    let after_tests =
        "#[cfg(test)]\nmod tests {\n    use VoxidApp;\n}\nfn f(cx: &mut Context<VoxidApp>) {}\n";
    assert_eq!(
        forbidden_references(after_tests, "BridgeLink"),
        ["VoxidApp"]
    );
    let after_test_value = "fn new() -> S {\n    S {\n        #[cfg(test)]\n        n: Cell::new(0),\n    }\n}\nfn f(app: VoxidApp) {}\n";
    assert_eq!(
        forbidden_references(after_test_value, "Sample"),
        ["VoxidApp"]
    );
    let allowed = "// VoxidApp\n#[cfg(test)]\nuse GuiEngineBridge;\nfn f() {}\n";
    assert!(forbidden_references(allowed, "Sample").is_empty());
}
