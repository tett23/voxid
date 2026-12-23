//! Source check for root ADR 0247: product code changes `config.toml` under a `ConfigLock`.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// These functions take a lock of their own, so a caller that has read the file before can
/// overwrite a save made in between.
const LOCKING_WRITERS: [&str; 3] = ["save_config(", "save_profile(", "delete_profile("];

#[test]
fn adr0247_i1_only_tests_replace_the_whole_config() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for krate in fs::read_dir(crates).unwrap() {
        let src = krate.unwrap().path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    assert!(files.len() > 50, "found only {} files", files.len());

    let mut calls = Vec::new();
    for file in files {
        if file.file_name().is_some_and(|name| name == "tests.rs") {
            continue;
        }
        // Git may check the sources out with CRLF on Windows.
        let text = fs::read_to_string(&file).unwrap().replace("\r\n", "\n");
        let product = text.split("#[cfg(test)]\nmod ").next().unwrap();
        for (i, line) in product.lines().enumerate() {
            let called = LOCKING_WRITERS.iter().any(|name| {
                line.match_indices(name).any(|(at, _)| {
                    let before = &line[..at];
                    !before.ends_with('.')
                        && !before.ends_with("fn ")
                        && !before.ends_with(|c: char| c == '_' || c.is_alphanumeric())
                })
            });
            if called {
                calls.push(format!("{}:{}", file.display(), i + 1));
            }
        }
    }
    assert_eq!(calls, Vec::<String>::new());
}
