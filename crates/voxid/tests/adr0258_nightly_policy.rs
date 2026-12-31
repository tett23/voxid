//! Tests for root ADR 0258: test under the same conditions at night as in the standard CI, and
//! report the failures in issues (docs/adr/0258-align-nightly-tests-with-ci-and-report-failures.md).
//! I5 is tested in `crates/voxid-gui/src/bridge/startup.rs`.

#[path = "common/workflow.rs"]
mod workflow;
use workflow::*;

const CI: &str = include_str!("../../../.github/workflows/ci.yml");
const NIGHTLY: &str = include_str!("../../../.github/workflows/release-and-nightly.yml");
const RUST_CACHE: &str = include_str!("../../../.github/workflows/rust-cache.yml");
const CI_FAILURE: &str = include_str!("../../../.github/workflows/ci-failure.yml");
/// Every workflow of the repository.
const WORKFLOWS: [(&str, &str); 4] = [
    ("ci-failure.yml", CI_FAILURE),
    ("ci.yml", CI),
    ("release-and-nightly.yml", NIGHTLY),
    ("rust-cache.yml", RUST_CACHE),
];

/// Targets and runners of the nightly jobs.
const TARGETS: [(&str, &str); 4] = [
    ("aarch64-apple-darwin", "macos-latest"),
    ("x86_64-pc-windows-msvc", "windows-latest"),
    ("x86_64-unknown-linux-gnu", "ubuntu-latest"),
    ("aarch64-unknown-linux-gnu", "ubuntu-24.04-arm"),
];
const LINUX: &str = "runner.os == 'Linux'";
/// Test commands of the nightly `test` job, and whether only Linux runs them. The first two
/// cover the whole workspace.
const TESTS: [(&str, bool); 4] = [
    (
        "cargo test --workspace --exclude voxid-gui --no-fail-fast",
        false,
    ),
    (
        "cargo test -p voxid-gui --no-fail-fast -- --test-threads=1",
        false,
    ),
    (
        "cargo test -p voxid-pipewire --features native-pipewire --no-fail-fast",
        true,
    ),
    (
        "cargo test -p voxid-cli --features native-pipewire --no-fail-fast",
        true,
    ),
];
const AUDIO: &str = "bash scripts/ci-headless-audio.sh";

fn is_test(command: &str) -> bool {
    command.starts_with("cargo test")
}

fn check_i1(nightly: &str) -> Check {
    let job = job(nightly, "test");
    let matrix = block(&block(&job, 4, "strategy"), 6, "matrix");
    let include: Vec<&str> = block(&matrix, 8, "include")
        .into_iter()
        .map(str::trim)
        .collect();
    let expected: Vec<String> = TARGETS
        .iter()
        .flat_map(|(target, os)| [format!("- target: {target}"), format!("os: {os}")])
        .collect();
    ensure(
        include == expected && value(&job, "runs-on") == Some("${{ matrix.os }}"),
        format!("the tests must run on every target, found {include:?}"),
    )?;
    let env = block(&job, 4, "env");
    ensure(
        value(&env, "CARGO_PROFILE_TEST_DEBUG") == Some("0"),
        "the tests must be built without debug information, as in ci.yml",
    )?;

    let found: Vec<(String, String)> = steps(&job)
        .iter()
        .flat_map(|step| {
            let condition = value(step, "if").unwrap_or_default().to_string();
            commands(step)
                .into_iter()
                .filter(|command| is_test(command))
                .map(move |command| (command.to_string(), condition.clone()))
                .collect::<Vec<_>>()
        })
        .collect();
    let expected: Vec<(String, String)> = TESTS
        .iter()
        .map(|(command, only_linux)| {
            let condition = if *only_linux {
                format!("${{{{ {LINUX} && !cancelled() }}}}")
            } else {
                "${{ !cancelled() }}".to_string()
            };
            (command.to_string(), condition)
        })
        .collect();
    ensure(
        found == expected,
        format!("unexpected test commands {found:?}"),
    )
}

fn check_i2(nightly: &str) -> Check {
    let jobs = keys(&block(&significant_lines(nightly), 0, "jobs"), 2);
    ensure(
        jobs == ["build", "swap-time", "test"],
        format!("unexpected jobs {jobs:?}"),
    )?;
    for name in jobs {
        ensure(
            !keys(&job(nightly, name), 4).contains(&"needs"),
            format!("{name} must not wait for another job"),
        )?;
    }
    Ok(())
}

/// The time of the swap is measured on a schedule or by hand, and never for a release (root ADR
/// 0279 A3).
fn check_swap_time(nightly: &str) -> Check {
    let measures = |name: &str| {
        let job = job(nightly, name);
        let steps = steps(&job);
        steps
            .iter()
            .flat_map(|step| commands(step))
            .any(|command| command.contains("adr0279_a3"))
    };
    ensure(
        measures("swap-time") && !measures("build") && !measures("test"),
        "only `swap-time` may measure",
    )?;
    ensure(
        value(&job(nightly, "swap-time"), "if")
            == Some("github.event_name == 'schedule' || github.event_name == 'workflow_dispatch'"),
        "a release must not measure",
    )
}

fn check_i3(yaml: &str, name: &str, only_linux: bool) -> Check {
    let steps = steps(&job(yaml, name));
    let audio: Vec<usize> = (0..steps.len())
        .filter(|at| commands(&steps[*at]).contains(&AUDIO))
        .collect();
    let [audio] = audio[..] else {
        return Err(format!("{name}: {} steps start the audio", audio.len()));
    };
    ensure(
        value(&steps[audio], "if") == only_linux.then_some(LINUX),
        format!("{name}: wrong condition of the audio step"),
    )?;
    let first_test = steps
        .iter()
        .position(|step| commands(step).iter().any(|command| is_test(command)))
        .ok_or(format!("{name}: no tests"))?;
    ensure(
        audio < first_test,
        format!("{name}: the audio must start before the tests"),
    )
}

/// `bash -e` does not stop when a command that starts with `!` fails.
fn check_i4(yaml: &str) -> Check {
    let negated: Vec<&str> = significant_lines(yaml)
        .into_iter()
        .filter(|line| {
            let line = line.trim();
            let line = line.strip_prefix("- ").unwrap_or(line);
            let command = line.strip_prefix("run:").unwrap_or(line).trim();
            command == "!" || command.starts_with("! ")
        })
        .collect();
    ensure(
        negated.is_empty(),
        format!("negated commands do not stop the job: {negated:?}"),
    )
}

fn check_i6(reporter: &str, names: &[&str]) -> Check {
    let lines = significant_lines(reporter);
    let on = block(&lines, 0, "on");
    ensure(
        keys(&on, 2) == ["workflow_run"],
        format!("unexpected triggers {:?}", keys(&on, 2)),
    )?;
    let run = block(&on, 2, "workflow_run");
    let watched: Vec<&str> = value(&run, "workflows")
        .and_then(|list| list.strip_prefix('[')?.strip_suffix(']'))
        .ok_or("no list of workflows")?
        .split(',')
        .map(str::trim)
        .collect();
    ensure(
        watched.len() == 2 && watched.iter().all(|name| names.contains(name)),
        format!("{watched:?} are not all workflows of {names:?}"),
    )?;
    ensure(
        value(&run, "types") == Some("[completed]"),
        "must wait for the end of the run",
    )?;

    let jobs = keys(&block(&lines, 0, "jobs"), 2);
    ensure(jobs == ["report"], format!("unexpected jobs {jobs:?}"))?;
    let job = job(reporter, "report");
    let condition: Vec<&str> = job
        .iter()
        .skip_while(|line| line.trim() != "if: >-")
        .skip(1)
        .take_while(|line| indent(line) > 4)
        .map(|line| line.trim())
        .collect();
    ensure(
        condition
            == [
                "github.event.workflow_run.head_branch == 'main' &&",
                "(github.event.workflow_run.event == 'schedule' ||",
                "github.event.workflow_run.event == 'workflow_dispatch') &&",
                "github.event.workflow_run.conclusion != 'cancelled'",
            ],
        format!("unexpected condition {condition:?}"),
    )?;
    let permissions: Vec<&str> = block(&job, 4, "permissions")
        .into_iter()
        .map(str::trim)
        .collect();
    ensure(
        permissions == ["actions: read", "contents: read", "issues: write"],
        format!("unexpected permissions {permissions:?}"),
    )?;
    // The only checkout is the pinned dotfiles.
    let checkouts = steps_using(&job, "actions/checkout@");
    let [checkout] = &checkouts[..] else {
        return Err(format!("{} checkouts", checkouts.len()));
    };
    let commit = value(checkout, "ref").unwrap_or_default();
    ensure(
        value(checkout, "repository") == Some("tett23/dotfiles")
            && commit.len() == 40
            && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "must check out a fixed commit of the dotfiles only",
    )
}

/// `name` of every workflow.
fn names() -> Vec<&'static str> {
    WORKFLOWS
        .iter()
        .map(|(file, yaml)| {
            value(&significant_lines(yaml), "name").unwrap_or_else(|| panic!("{file} has no name"))
        })
        .collect()
}

#[test]
fn adr0258_i1_nightly_tests_every_package_on_every_target() {
    assert_eq!(check_i1(NIGHTLY), Ok(()));

    for (from, to) in [
        ("- target: aarch64-unknown-linux-gnu", "- target: other"),
        ("--exclude voxid-gui", "--exclude voxid-gui --exclude voxid"),
        ("cargo test -p voxid-gui", "cargo test -p voxid-cli"),
        (" --no-fail-fast", ""),
        ("if: ${{ !cancelled() }}", "if: runner.os != 'macOS'"),
        ("CARGO_PROFILE_TEST_DEBUG: 0", "CARGO_PROFILE_TEST_DEBUG: 1"),
    ] {
        let edited = edit_job(NIGHTLY, "test", from, to);
        assert!(check_i1(&edited).is_err(), "{from:?} -> {to:?}");
    }
}

#[test]
fn adr0258_i2_build_and_test_are_independent() {
    assert_eq!(check_i2(NIGHTLY), Ok(()));

    for (name, other) in [("build", "test"), ("test", "build")] {
        let needs = format!("    needs: {other}\n    steps:");
        let edited = edit_job(NIGHTLY, name, "    steps:", &needs);
        assert!(check_i2(&edited).is_err(), "{name}");
    }
}

#[test]
fn adr0279_a3_is_measured_apart_from_releases() {
    assert_eq!(check_swap_time(NIGHTLY), Ok(()));
    for (from, to) in [
        (
            "github.event_name == 'schedule'",
            "github.event_name == 'push'",
        ),
        ("adr0279_a3", "adr0279_i3"),
    ] {
        let edited = edit_job(NIGHTLY, "swap-time", from, to);
        assert!(check_swap_time(&edited).is_err(), "{from:?}");
    }
}

#[test]
fn adr0258_i3_linux_test_jobs_start_headless_audio() {
    for (yaml, name, only_linux) in [
        (CI, "build-and-test", false),
        (CI, "test-gui", false),
        (NIGHTLY, "test", true),
    ] {
        assert_eq!(check_i3(yaml, name, only_linux), Ok(()));
        let edited = edit_job(yaml, name, AUDIO, "true");
        assert!(check_i3(&edited, name, only_linux).is_err(), "{name}");
    }
}

#[test]
fn adr0258_i4_no_negated_command_in_workflows() {
    #[cfg(not(target_family = "wasm"))]
    {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort_unstable();
        assert_eq!(files, WORKFLOWS.map(|(file, _)| file));
    }
    for (file, yaml) in WORKFLOWS {
        assert_eq!(check_i4(yaml), Ok(()), "{file}");
    }

    for negated in [
        "    steps:\n      - run: ! grep x y",
        "    steps:\n      - run: |\n          ! grep x y",
    ] {
        let edited = edit_job(NIGHTLY, "build", "    steps:", negated);
        assert!(check_i4(&edited).is_err());
    }
}

#[test]
fn adr0258_i6_reporter_runs_only_for_main_schedule_and_dispatch() {
    let names = names();
    assert_eq!(check_i6(CI_FAILURE, &names), Ok(()));

    let renamed: Vec<&str> = names
        .iter()
        .map(|name| if *name == "Rust Cache" { "Other" } else { name })
        .collect();
    assert!(check_i6(CI_FAILURE, &renamed).is_err());
    for (from, to) in [
        ("head_branch == 'main'", "head_branch != ''"),
        ("event == 'schedule'", "event == 'push'"),
        ("conclusion != 'cancelled'", "conclusion != ''"),
        (
            "      issues: write",
            "      issues: write\n      packages: write",
        ),
        ("repository: tett23/dotfiles", "repository: tett23/voxid"),
    ] {
        let edited = CI_FAILURE.replacen(from, to, 1);
        assert_ne!(edited, CI_FAILURE, "{from:?}");
        assert!(check_i6(&edited, &names).is_err(), "{from:?} -> {to:?}");
    }
}
