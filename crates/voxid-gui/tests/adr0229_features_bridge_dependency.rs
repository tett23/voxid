//! Source-reading tests for root ADR 0229: `features/` may depend on `bridge/` only through
//! borrowed `GuiEngineBridge` parameters (`I1`, `I2`), and `bridge/` references `features/` or
//! `app/` only through the named `bridge/graph.rs` exception (`I3`).

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::{Path, PathBuf};

const GUI_ENGINE_BRIDGE_IMPORT: &str = "use crate::bridge::GuiEngineBridge;";

fn src_dir(sub: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join(sub)
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("read_dir {}: {err}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    entries
        .into_iter()
        .flat_map(|path| {
            if path.is_dir() {
                rust_files(&path)
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                vec![path]
            } else {
                Vec::new()
            }
        })
        .collect()
}

/// Non-comment lines of every `.rs` file under `dir`, as `(relative path, line number, line)`.
/// A line is a comment when its first non-whitespace characters are `//`.
fn code_lines(dir: &Path, include: impl Fn(&Path) -> bool) -> Vec<(String, usize, String)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    rust_files(dir)
        .into_iter()
        .filter(|path| include(path))
        .flat_map(|path| {
            let rel = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            fs::read_to_string(&path)
                .unwrap()
                .lines()
                .enumerate()
                .filter(|(_, line)| !line.trim_start().starts_with("//"))
                .map(|(idx, line)| (rel.clone(), idx + 1, line.to_string()))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn is_not_tests_rs(path: &Path) -> bool {
    path.file_name().is_none_or(|name| name != "tests.rs")
}

fn features_code_lines() -> Vec<(String, usize, String)> {
    code_lines(&src_dir("features"), is_not_tests_rs)
}

/// Matches `^\s*\w+: &(mut )?GuiEngineBridge,?$`.
fn is_borrowed_bridge_parameter(line: &str) -> bool {
    let trimmed = line.trim_start();
    let Some((name, rest)) = trimmed.split_once(": ") else {
        return false;
    };
    let name_ok = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    let ty = rest.strip_suffix(',').unwrap_or(rest);
    name_ok && (ty == "&GuiEngineBridge" || ty == "&mut GuiEngineBridge")
}

fn mentions_features_or_app(line: &str) -> bool {
    [
        "crate::app",
        "crate::features",
        "crate::node_editor",
        "crate::foley_editor",
        "crate::chain_ui",
    ]
    .iter()
    .any(|name| {
        line.match_indices(name).any(|(idx, _)| {
            line[idx + name.len()..]
                .chars()
                .next()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
        })
    })
}

fn format_hits(hits: &[(String, usize, String)]) -> String {
    hits.iter()
        .map(|(path, line_no, line)| format!("{path}:{line_no}: {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn adr0229_i1_features_import_only_gui_engine_bridge() {
    let violations: Vec<_> = features_code_lines()
        .into_iter()
        .filter(|(_, _, line)| line.contains("crate::bridge"))
        .filter(|(_, _, line)| line.trim() != GUI_ENGINE_BRIDGE_IMPORT)
        .collect();
    assert!(
        violations.is_empty(),
        "features/ may reference crate::bridge only via `{GUI_ENGINE_BRIDGE_IMPORT}`:\n{}",
        format_hits(&violations)
    );
}

#[test]
fn adr0229_i2_features_borrow_gui_engine_bridge_only_as_parameter() {
    let violations: Vec<_> = features_code_lines()
        .into_iter()
        .filter(|(_, _, line)| line.contains("GuiEngineBridge"))
        .filter(|(_, _, line)| line.trim() != GUI_ENGINE_BRIDGE_IMPORT)
        .filter(|(_, _, line)| !is_borrowed_bridge_parameter(line))
        .collect();
    assert!(
        violations.is_empty(),
        "features/ may use GuiEngineBridge only as a `&` / `&mut` function parameter:\n{}",
        format_hits(&violations)
    );
}

#[test]
fn adr0229_i2_parameter_pattern_accepts_and_rejects_boundary_lines() {
    assert!(is_borrowed_bridge_parameter(
        "    bridge: &mut GuiEngineBridge,"
    ));
    assert!(is_borrowed_bridge_parameter("    bridge: &GuiEngineBridge"));
    assert!(!is_borrowed_bridge_parameter(
        "    bridge: GuiEngineBridge,"
    ));
    assert!(!is_borrowed_bridge_parameter(
        "    let b = GuiEngineBridge::startup(cfg);"
    ));
    assert!(!is_borrowed_bridge_parameter(
        "fn f(bridge: &GuiEngineBridge) {}"
    ));
}

#[test]
fn adr0229_i3_bridge_does_not_reference_features_or_app() {
    let hits: Vec<_> = code_lines(&src_dir("bridge"), |_| true)
        .into_iter()
        .filter(|(_, _, line)| mentions_features_or_app(line))
        .collect();
    let allowed = |(path, _, line): &(String, usize, String)| {
        path == "bridge/graph.rs" && line.contains("crate::node_editor::layout_group_members(")
    };
    assert_eq!(
        hits.len(),
        1,
        "bridge/ must reference features/ or app/ only via the bridge/graph.rs exception:\n{}",
        format_hits(&hits)
    );
    assert!(
        hits.iter().all(allowed),
        "unexpected bridge/ reference:\n{}",
        format_hits(&hits)
    );
}

#[test]
fn adr0229_i3_name_matcher_respects_word_boundaries() {
    assert!(mentions_features_or_app(
        "        crate::node_editor::layout_group_members(&g, &mut n);"
    ));
    assert!(mentions_features_or_app("use crate::features::chain_ui;"));
    assert!(mentions_features_or_app("use crate::app;"));
    assert!(!mentions_features_or_app("use crate::application_state;"));
}
