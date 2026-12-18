//! Tests for ADR 0079: zero skipped tests budget
//! (docs/adr/0079-zero-skipped-tests-budget.md).

#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

const BUDGETS_MD: &str = include_str!("../../../docs/budgets.md");
const EXPECTED_BUDGETS_HEADER: &str = "| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |";

/// Split a Markdown table row into trimmed cells, preserving escaped `\|` inside cells.
fn split_markdown_row(row: &str) -> Option<Vec<String>> {
    let trimmed = row.trim();
    if !trimmed.starts_with('|') || !trimmed.ends_with('|') {
        return None;
    }

    let inner = &trimmed[1..trimmed.len() - 1];
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = inner.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(&'|') = chars.peek()
        {
            current.push('|');
            chars.next();
            continue;
        }
        if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());

    Some(cells)
}

/// Collect all `.rs` files recursively under `dir`.
#[cfg(not(target_arch = "wasm32"))]
fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read directory {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("failed to read dir entry: {e}"));
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == "target") {
                continue;
            }
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Return true if a line contains a Rust doc-test code fence with an `ignore` attribute.
#[cfg(not(target_arch = "wasm32"))]
fn has_doc_test_ignore_fence(line: &str) -> bool {
    let trimmed = line.trim_start();
    let doc_body = if let Some(rest) = trimmed.strip_prefix("///") {
        rest.trim_start()
    } else if let Some(rest) = trimmed.strip_prefix("//!") {
        rest.trim_start()
    } else {
        return false;
    };

    let Some(fence_attrs) = doc_body.strip_prefix("```") else {
        return false;
    };

    fence_attrs
        .split(|c: char| c == ',' || c.is_whitespace())
        .any(|token| token == "ignore")
}

/// Aggregate `<N> ignored;` counts across all `test result:` lines.
/// Returns `Err` if no `test result:` line with an `ignored;` count is present.
fn aggregate_ignored_counts(output: &str) -> Result<usize, &'static str> {
    let mut matched_suites = 0usize;
    let mut total_ignored = 0usize;

    for line in output.lines() {
        if !line.starts_with("test result:") {
            continue;
        }
        let Some(before_ignored) = line.split(" ignored;").next() else {
            continue;
        };
        if before_ignored.len() == line.len() {
            continue;
        }
        let digits = before_ignored
            .rsplit(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap_or("");
        if digits.is_empty() {
            continue;
        }
        let count = digits
            .parse::<usize>()
            .map_err(|_| "invalid ignored count")?;
        total_ignored += count;
        matched_suites += 1;
    }

    if matched_suites == 0 {
        Err("no test result lines found")
    } else {
        Ok(total_ignored)
    }
}

#[test]
fn adr0079_i1_a2_budgets_md_has_zero_skipped_tests_row() {
    let lines: Vec<&str> = BUDGETS_MD.lines().map(str::trim).collect();
    let header_idx = lines
        .iter()
        .position(|line| *line == EXPECTED_BUDGETS_HEADER)
        .unwrap_or_else(|| {
            panic!("docs/budgets.md must contain exact header {EXPECTED_BUDGETS_HEADER:?}")
        });

    assert!(
        lines
            .get(header_idx + 1)
            .is_some_and(|sep| sep.starts_with("| ---")),
        "docs/budgets.md table header must be followed by a Markdown separator row"
    );

    let matching_rows: Vec<Vec<String>> = lines[header_idx + 2..]
        .iter()
        .take_while(|line| line.starts_with('|'))
        .filter_map(|line| split_markdown_row(line))
        .filter(|cells| cells.first().is_some_and(|name| name == "テストスキップ数"))
        .collect();

    assert_eq!(
        matching_rows.len(),
        1,
        "docs/budgets.md must contain exactly one テストスキップ数 row; found {matching_rows:?}"
    );

    let cells = &matching_rows[0];
    assert_eq!(
        cells.len(),
        6,
        "テストスキップ数 row must have exactly 6 columns (no unescaped '|' inside cells): {cells:?}"
    );
    assert_eq!(cells[0], "テストスキップ数");
    assert_eq!(cells[1], "スキップ件数 (件)");
    assert_eq!(cells[2], "<=");
    assert_eq!(cells[3], "0");

    let cmd = &cells[4];
    assert!(
        cmd.starts_with('`') && cmd.ends_with('`') && cmd.len() > 2,
        "measurement command must be inline code: {cmd:?}"
    );
    assert!(
        cmd.contains("--no-run")
            && cmd.contains("--no-fail-fast")
            && cmd.contains("--format=terse")
            && cmd.contains("ignored;"),
        "measurement command must compile with --no-run, run with --no-fail-fast --format=terse, and count ignored; lines: {cmd:?}"
    );

    let adr_ref = &cells[5];
    assert!(
        adr_ref.contains("ADR 0079") && adr_ref.contains("A1"),
        "ADR column must reference ADR 0079 A1: {adr_ref:?}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0079_i2_workspace_contains_no_ignored_tests() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("failed to canonicalize workspace root");
    let crates_dir = workspace_root.join("crates");

    let mut rs_files = Vec::new();
    collect_rs_files(&crates_dir, &mut rs_files);
    rs_files.sort();
    assert!(
        !rs_files.is_empty(),
        "expected .rs files under {}",
        crates_dir.display()
    );

    let ignore_attr = concat!("#", "[ignore");
    let mut violations = Vec::new();

    for path in rs_files {
        let content = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        for (idx, line) in content.lines().enumerate() {
            let line_no = idx + 1;
            if line.contains(ignore_attr) {
                violations.push(format!(
                    "{}:{line_no}: found {ignore_attr}: {}",
                    path.display(),
                    line.trim()
                ));
            }
            if has_doc_test_ignore_fence(line) {
                violations.push(format!(
                    "{}:{line_no}: found doc-test ignore fence: {}",
                    path.display(),
                    line.trim()
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "found ignored tests or doc-tests in crates/:\n{}",
        violations.join("\n")
    );
}

#[test]
fn adr0079_i3_measurement_aggregation_handles_multiple_suites_and_errors() {
    let zero_output = "\
running 3 tests
...
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
";
    assert_eq!(aggregate_ignored_counts(zero_output), Ok(0));

    let nonzero_with_failure = "\
test result: FAILED. 10 passed; 1 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.05s
test result: ok. 5 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.02s
";
    assert_eq!(aggregate_ignored_counts(nonzero_with_failure), Ok(3));

    assert!(aggregate_ignored_counts("").is_err());
    assert!(aggregate_ignored_counts("error: could not compile `voxid`\n").is_err());
    assert!(aggregate_ignored_counts("test result: malformed line\n").is_err());
}
