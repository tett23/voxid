//! Tests for root ADR 0236: save the Windows Rust cache outside the CI duration budget
//! (docs/adr/0236-save-windows-rust-cache-outside-ci-budget.md), and for I4 of root ADR 0245,
//! which replaces its I4 (docs/adr/0245-shard-slow-ci-test-jobs.md).

#[path = "common/workflow.rs"]
mod workflow;
use workflow::*;

const CI_WORKFLOW: &str = include_str!("../../../.github/workflows/ci.yml");
const WINDOWS_CACHE_WORKFLOW: &str = include_str!("../../../.github/workflows/windows-cache.yml");

const RUST_CACHE: &str = "Swatinem/rust-cache@";
const SAVE_ON_MAIN: &str = "${{ github.ref == 'refs/heads/main' }}";

/// `with:` inputs of a step, sorted, without `excluded`.
fn inputs<'a>(step: &[&'a str], excluded: &str) -> Vec<&'a str> {
    let mut inputs: Vec<&str> = block(step, 8, "with")
        .into_iter()
        .map(str::trim)
        .filter(|input| input.split(':').next() != Some(excluded))
        .collect();
    inputs.sort_unstable();
    inputs
}

/// Cargo commands run by a job, in order, without `--no-run`, the targets of a shard, and
/// the `--doc` commands, which build nothing that the cache keeps.
fn cargo_commands(job: &[&str]) -> Vec<String> {
    steps(job)
        .into_iter()
        .flatten()
        .map(|line| {
            let entry = line.trim();
            let entry = entry.strip_prefix("- ").unwrap_or(entry);
            entry.strip_prefix("run:").unwrap_or(entry).trim()
        })
        .filter(|command| {
            command.starts_with("cargo ") && !command.split_whitespace().any(|word| word == "--doc")
        })
        .map(|command| {
            command
                .split_whitespace()
                .filter(|word| !["--no-run", "$targets"].contains(word))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

fn check_i1(ci: &str) -> Check {
    let lines = significant_lines(ci);
    let jobs = keys(&block(&lines, 0, "jobs"), 2);
    let mut found = 0;
    for name in jobs {
        let expected = if name == "windows-test" {
            "false"
        } else {
            SAVE_ON_MAIN
        };
        for step in steps_using(&job(ci, name), RUST_CACHE) {
            found += 1;
            let actual = value(&block(&step, 8, "with"), "save-if");
            ensure(
                actual == Some(expected),
                format!("{name}: save-if is {actual:?}, expected {expected:?}"),
            )?;
        }
    }
    // Guards against a cache step the parser above does not see.
    let mentioned = lines.iter().filter(|l| l.contains(RUST_CACHE)).count();
    ensure(
        found > 0 && found == mentioned,
        format!("parsed {found} of {mentioned} rust-cache steps"),
    )
}

fn check_i2(ci: &str, windows_cache: &str) -> Check {
    let reader = job(ci, "windows-test");
    let writer = job(windows_cache, "save");

    let runner = value(&writer, "runs-on");
    ensure(
        runner.is_some() && runner == value(&reader, "runs-on"),
        "runs-on differs",
    )?;

    for (workflow, job) in [(ci, &reader), (windows_cache, &writer)] {
        ensure(
            !keys(&significant_lines(workflow), 0).contains(&"env") && value(job, "env").is_none(),
            "env must not be set because it can change the cache key",
        )?;
    }

    for action in ["dtolnay/rust-toolchain@", RUST_CACHE] {
        let (read, write) = (steps_using(&reader, action), steps_using(&writer, action));
        ensure(
            read.len() == 1 && write.len() == 1,
            format!("{action} must be used exactly once in each job"),
        )?;
        ensure(
            value(&read[0], "uses") == value(&write[0], "uses")
                && inputs(&read[0], "save-if") == inputs(&write[0], "save-if"),
            format!("{action} version or inputs differ"),
        )?;
        ensure(
            action != RUST_CACHE
                || inputs(&read[0], "save-if").contains(&"shared-key: windows-test"),
            "shared-key must be windows-test",
        )?;
    }
    Ok(())
}

fn check_i3(windows_cache: &str) -> Check {
    let on = block(&significant_lines(windows_cache), 0, "on");
    let mut triggers = keys(&on, 2);
    triggers.sort_unstable();
    ensure(
        triggers == ["push", "schedule", "workflow_dispatch"],
        format!("unexpected triggers {triggers:?}"),
    )?;
    let push = block(&on, 2, "push");
    ensure(
        push.len() == 1 && push[0].trim() == "branches: [main]",
        format!("push must be limited to main, found {push:?}"),
    )
}

fn check_i4(ci: &str, windows_cache: &str) -> Check {
    let read = cargo_commands(&job(ci, "windows-test"));
    let write = cargo_commands(&job(windows_cache, "save"));
    ensure(
        !read.is_empty() && read == write,
        format!("cargo commands differ: {read:?} / {write:?}"),
    )
}

#[test]
fn adr0236_i1_ci_rust_cache_steps_restrict_saving() {
    assert_eq!(check_i1(CI_WORKFLOW), Ok(()));

    let save_line = format!("          save-if: {SAVE_ON_MAIN}");
    let missing = edit_job(CI_WORKFLOW, "lint", &save_line, "          key: x");
    assert!(check_i1(&missing).is_err());

    let saves_on_main = edit_job(
        CI_WORKFLOW,
        "windows-test",
        "save-if: false",
        &format!("save-if: {SAVE_ON_MAIN}"),
    );
    assert!(check_i1(&saves_on_main).is_err());
}

#[test]
fn adr0236_i2_windows_cache_key_inputs_match() {
    assert_eq!(check_i2(CI_WORKFLOW, WINDOWS_CACHE_WORKFLOW), Ok(()));

    let key = "shared-key: windows-test";
    let env = "    env:\n      CARGO_PROFILE_TEST_DEBUG: 0\n    steps:";
    for (from, to) in [(key, "shared-key: other"), ("    steps:", env)] {
        let ci = edit_job(CI_WORKFLOW, "windows-test", from, to);
        assert!(check_i2(&ci, WINDOWS_CACHE_WORKFLOW).is_err());
        let cache = edit_job(WINDOWS_CACHE_WORKFLOW, "save", from, to);
        assert!(check_i2(CI_WORKFLOW, &cache).is_err());
    }

    let workflow_env = format!("env:\n  CARGO_INCREMENTAL: 0\n{WINDOWS_CACHE_WORKFLOW}");
    assert!(check_i2(CI_WORKFLOW, &workflow_env).is_err());
}

#[test]
fn adr0236_i3_windows_cache_triggers_are_trusted() {
    assert_eq!(check_i3(WINDOWS_CACHE_WORKFLOW), Ok(()));

    let pull_request =
        WINDOWS_CACHE_WORKFLOW.replacen("  workflow_dispatch:", "  pull_request:", 1);
    assert!(check_i3(&pull_request).is_err());
    let added = WINDOWS_CACHE_WORKFLOW.replacen("  push:", "  pull_request:\n  push:", 1);
    assert!(check_i3(&added).is_err());
    let any_branch = WINDOWS_CACHE_WORKFLOW.replacen("branches: [main]", "branches: ['**']", 1);
    assert!(check_i3(&any_branch).is_err());
}

#[test]
fn adr0245_i4_windows_cache_builds_same_packages() {
    assert_eq!(check_i4(CI_WORKFLOW, WINDOWS_CACHE_WORKFLOW), Ok(()));

    let extra_package = edit_job(
        CI_WORKFLOW,
        "windows-test",
        "cargo test -p voxid -p voxid-cli",
        "cargo test -p voxid -p voxid-cli -p voxid-pipewire",
    );
    assert!(check_i4(&extra_package, WINDOWS_CACHE_WORKFLOW).is_err());
}
