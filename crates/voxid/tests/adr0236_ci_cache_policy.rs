//! Tests for the Rust caches and the toolchain of the CI: root ADR 0256
//! (docs/adr/0256-pin-rust-and-warm-ci-caches.md), and I3 of root ADR 0236
//! (docs/adr/0236-save-windows-rust-cache-outside-ci-budget.md).

#[path = "common/workflow.rs"]
mod workflow;
use workflow::*;

const CI_WORKFLOW: &str = include_str!("../../../.github/workflows/ci.yml");
const RUST_CACHE_WORKFLOW: &str = include_str!("../../../.github/workflows/rust-cache.yml");
const TOOLCHAIN_FILE: &str = include_str!("../../../rust-toolchain.toml");
const GIT_ATTRIBUTES: &str = include_str!("../../../.gitattributes");

const RUST_CACHE: &str = "Swatinem/rust-cache@";
const SAVE_ON_MAIN: &str = "${{ github.ref == 'refs/heads/main' }}";
/// Jobs of rust-cache.yml and the jobs of ci.yml that restore what they save. Their names and
/// their `shared-key` are the same.
const CACHED_JOBS: [&str; 2] = ["windows-test", "wasm-web"];
const TOOLCHAIN_SCRIPT: &str = "bash scripts/ci-rust-toolchain.sh";
/// Passes `--latest` only to the scheduled runs.
const LATEST_ON_SCHEDULE: &str = "${{ github.event_name == 'schedule' && '--latest' || '' }}";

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

/// Commands of the `run` of a step, one for each line.
fn commands<'a>(step: &[&'a str]) -> Vec<&'a str> {
    step.iter()
        .map(|line| {
            let entry = line.trim();
            let entry = entry.strip_prefix("- ").unwrap_or(entry);
            entry.strip_prefix("run:").unwrap_or(entry).trim()
        })
        .collect()
}

/// Build commands of a job with their directories, in order, without `--no-run`, the targets of
/// a shard, and the `--doc` commands, which build nothing that the cache keeps.
fn build_commands(job: &[&str]) -> Vec<String> {
    steps(job)
        .iter()
        .flat_map(|step| {
            let directory = value(step, "working-directory").unwrap_or(".");
            commands(step)
                .into_iter()
                .filter(|command| command.starts_with("cargo ") || command.starts_with("trunk "))
                .filter(|command| !command.split_whitespace().any(|word| word == "--doc"))
                .map(|command| {
                    let words: Vec<&str> = command
                        .split_whitespace()
                        .filter(|word| !["--no-run", "$targets"].contains(word))
                        .collect();
                    format!("{directory}: {}", words.join(" "))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Arguments of every call of the toolchain script in a step.
fn toolchain_calls<'a>(step: &[&'a str]) -> Vec<&'a str> {
    commands(step)
        .into_iter()
        .filter_map(|command| command.strip_prefix(TOOLCHAIN_SCRIPT))
        .map(str::trim)
        .collect()
}

/// Arguments of the toolchain script in a job, without the expression for `--latest`.
fn toolchain_targets(job: &[&str]) -> Vec<String> {
    steps(job)
        .iter()
        .flat_map(|step| toolchain_calls(step))
        .map(|arguments| arguments.replace(LATEST_ON_SCHEDULE, "").trim().to_string())
        .collect()
}

fn check_i1(ci: &str) -> Check {
    let lines = significant_lines(ci);
    let jobs = keys(&block(&lines, 0, "jobs"), 2);
    let mut found = 0;
    for name in jobs {
        let expected = if CACHED_JOBS.contains(&name) {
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

fn check_i2(ci: &str, rust_cache: &str) -> Check {
    let writers = keys(&block(&significant_lines(rust_cache), 0, "jobs"), 2);
    ensure(
        writers == CACHED_JOBS,
        format!("unexpected jobs {writers:?}"),
    )?;

    for name in CACHED_JOBS {
        let (reader, writer) = (job(ci, name), job(rust_cache, name));

        let runner = value(&writer, "runs-on");
        ensure(
            runner.is_some() && runner == value(&reader, "runs-on"),
            format!("{name}: runs-on differs"),
        )?;

        for (workflow, job) in [(ci, &reader), (rust_cache, &writer)] {
            ensure(
                !keys(&significant_lines(workflow), 0).contains(&"env")
                    && value(job, "env").is_none(),
                format!("{name}: env must not be set because it can change the cache key"),
            )?;
        }

        let targets = toolchain_targets(&writer);
        ensure(
            targets.len() == 1 && targets == toolchain_targets(&reader),
            format!("{name}: arguments of the toolchain script differ"),
        )?;

        let (read, write) = (
            steps_using(&reader, RUST_CACHE),
            steps_using(&writer, RUST_CACHE),
        );
        ensure(
            read.len() == 1 && write.len() == 1,
            format!("{name}: rust-cache must be used exactly once in each job"),
        )?;
        ensure(
            value(&read[0], "uses") == value(&write[0], "uses")
                && inputs(&read[0], "save-if") == inputs(&write[0], "save-if")
                && inputs(&read[0], "save-if") == [format!("shared-key: {name}")],
            format!("{name}: rust-cache version or inputs differ"),
        )?;
    }
    Ok(())
}

fn check_0236_i3(rust_cache: &str) -> Check {
    let on = block(&significant_lines(rust_cache), 0, "on");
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

fn check_i3(ci: &str, rust_cache: &str) -> Check {
    for name in CACHED_JOBS {
        let read = build_commands(&job(ci, name));
        let write = build_commands(&job(rust_cache, name));
        ensure(
            !read.is_empty() && read == write,
            format!("{name}: build commands differ: {read:?} / {write:?}"),
        )?;
    }
    Ok(())
}

/// `latest` is the expression that a workflow must pass before the targets, if any.
fn check_i4(yaml: &str, latest: Option<&str>) -> Check {
    ensure(
        !yaml.contains("dtolnay/rust-toolchain"),
        "the toolchain must come from the script",
    )?;
    let jobs = keys(&block(&significant_lines(yaml), 0, "jobs"), 2);
    let mut found = 0;
    for name in jobs {
        let steps = steps(&job(yaml, name));
        let Some(cache) = steps
            .iter()
            .position(|step| value(step, "uses").is_some_and(|uses| uses.starts_with(RUST_CACHE)))
        else {
            continue;
        };
        found += 1;
        let calls: Vec<(usize, &str)> = steps
            .iter()
            .enumerate()
            .flat_map(|(at, step)| {
                toolchain_calls(step)
                    .into_iter()
                    .map(move |call| (at, call))
            })
            .collect();
        let [(at, arguments)] = calls[..] else {
            return Err(format!("{name}: {} calls of the script", calls.len()));
        };
        ensure(
            at < cache,
            format!("{name}: rust-cache runs before the script"),
        )?;
        let targets = match latest {
            Some(latest) => arguments
                .strip_prefix(latest)
                .ok_or(format!("{name}: must pass {latest}"))?,
            None => arguments,
        };
        ensure(
            !targets.contains("latest") && !targets.contains("${{"),
            format!("{name}: unexpected arguments {arguments:?}"),
        )?;
    }
    ensure(found > 0, "no job uses rust-cache")
}

fn check_i5(toolchain: &str) -> Check {
    let table: toml::Table = toolchain
        .parse()
        .map_err(|error| format!("invalid TOML: {error}"))?;
    let toolchain = table.get("toolchain").ok_or("no toolchain table")?;
    let channel = toolchain
        .get("channel")
        .and_then(|channel| channel.as_str())
        .ok_or("no channel")?;
    let numbers: Vec<&str> = channel.split('.').collect();
    ensure(
        numbers.len() == 3
            && numbers[0] == "1"
            && numbers
                .iter()
                .all(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())),
        format!("channel {channel:?} is not a full version"),
    )?;
    let components: Vec<&str> = toolchain
        .get("components")
        .and_then(|components| components.as_array())
        .into_iter()
        .flatten()
        .filter_map(|component| component.as_str())
        .collect();
    ensure(
        ["rustfmt", "clippy"]
            .iter()
            .all(|component| components.contains(component)),
        format!("components {components:?} miss rustfmt or clippy"),
    )
}

#[test]
fn adr0256_i1_ci_rust_cache_steps_restrict_saving() {
    assert_eq!(check_i1(CI_WORKFLOW), Ok(()));

    let save_line = format!("          save-if: {SAVE_ON_MAIN}");
    let missing = edit_job(CI_WORKFLOW, "lint", &save_line, "          key: x");
    assert!(check_i1(&missing).is_err());

    for name in CACHED_JOBS {
        let saves_on_main = edit_job(
            CI_WORKFLOW,
            name,
            "save-if: false",
            &format!("save-if: {SAVE_ON_MAIN}"),
        );
        assert!(check_i1(&saves_on_main).is_err());
    }
}

#[test]
fn adr0256_i2_cache_key_inputs_match() {
    assert_eq!(check_i2(CI_WORKFLOW, RUST_CACHE_WORKFLOW), Ok(()));

    let env = "    env:\n      CARGO_PROFILE_TEST_DEBUG: 0\n    steps:";
    for name in CACHED_JOBS {
        let key = format!("shared-key: {name}");
        for (from, to) in [(key.as_str(), "shared-key: other"), ("    steps:", env)] {
            let ci = edit_job(CI_WORKFLOW, name, from, to);
            assert!(check_i2(&ci, RUST_CACHE_WORKFLOW).is_err());
            let cache = edit_job(RUST_CACHE_WORKFLOW, name, from, to);
            assert!(check_i2(CI_WORKFLOW, &cache).is_err());
        }
    }
    let target = "wasm32-unknown-unknown";
    let ci = edit_job(CI_WORKFLOW, "wasm-web", target, "wasm32-wasip2");
    assert!(check_i2(&ci, RUST_CACHE_WORKFLOW).is_err());
    let cache = edit_job(RUST_CACHE_WORKFLOW, "wasm-web", target, "");
    assert!(check_i2(CI_WORKFLOW, &cache).is_err());

    let workflow_env = format!("env:\n  CARGO_INCREMENTAL: 0\n{RUST_CACHE_WORKFLOW}");
    assert!(check_i2(CI_WORKFLOW, &workflow_env).is_err());
}

#[test]
fn adr0236_i3_rust_cache_triggers_are_trusted() {
    assert_eq!(check_0236_i3(RUST_CACHE_WORKFLOW), Ok(()));

    let pull_request = RUST_CACHE_WORKFLOW.replacen("  workflow_dispatch:", "  pull_request:", 1);
    assert!(check_0236_i3(&pull_request).is_err());
    let added = RUST_CACHE_WORKFLOW.replacen("  push:", "  pull_request:\n  push:", 1);
    assert!(check_0236_i3(&added).is_err());
    let any_branch = RUST_CACHE_WORKFLOW.replacen("branches: [main]", "branches: ['**']", 1);
    assert!(check_0236_i3(&any_branch).is_err());
}

#[test]
fn adr0256_i3_cache_jobs_build_the_same_things() {
    assert_eq!(check_i3(CI_WORKFLOW, RUST_CACHE_WORKFLOW), Ok(()));

    let extra_package = edit_job(
        CI_WORKFLOW,
        "windows-test",
        "cargo test -p voxid -p voxid-cli",
        "cargo test -p voxid -p voxid-cli -p voxid-pipewire",
    );
    assert!(check_i3(&extra_package, RUST_CACHE_WORKFLOW).is_err());
    let build = "trunk build --release";
    let debug = edit_job(RUST_CACHE_WORKFLOW, "wasm-web", build, "trunk build");
    assert!(check_i3(CI_WORKFLOW, &debug).is_err());
    let debug = edit_job(CI_WORKFLOW, "wasm-web", build, "trunk build");
    assert!(check_i3(&debug, RUST_CACHE_WORKFLOW).is_err());
}

#[test]
fn adr0256_i4_toolchain_comes_from_the_script() {
    // The Windows runners check files out with CRLF, which bash rejects.
    assert!(
        GIT_ATTRIBUTES
            .lines()
            .any(|line| line == "scripts/ci-rust-toolchain.sh text eol=lf")
    );
    let check_ci = |yaml: &str| check_i4(yaml, None);
    let check_cache = |yaml: &str| check_i4(yaml, Some(LATEST_ON_SCHEDULE));
    assert_eq!(check_ci(CI_WORKFLOW), Ok(()));
    assert_eq!(check_cache(RUST_CACHE_WORKFLOW), Ok(()));

    for to in [
        "bash scripts/ci-rust-toolchain.sh --latest",
        "bash scripts/ci-rust-toolchain.sh ${{ inputs.latest }}",
        "true",
    ] {
        let edited = edit_job(CI_WORKFLOW, "lint", TOOLCHAIN_SCRIPT, to);
        assert!(check_ci(&edited).is_err(), "{to}");
    }
    let action = edit_job(
        CI_WORKFLOW,
        "lint",
        "    steps:",
        "    steps:\n      - uses: dtolnay/rust-toolchain@stable",
    );
    assert!(check_ci(&action).is_err());
    let twice = edit_job(
        CI_WORKFLOW,
        "lint",
        "    steps:",
        "    steps:\n      - run: bash scripts/ci-rust-toolchain.sh",
    );
    assert!(check_ci(&twice).is_err());
    for name in CACHED_JOBS {
        for to in ["--latest", ""] {
            let edited = edit_job(RUST_CACHE_WORKFLOW, name, LATEST_ON_SCHEDULE, to);
            assert!(check_cache(&edited).is_err(), "{name}: {to:?}");
        }
    }
}

#[test]
fn adr0256_i5_toolchain_file_pins_a_full_version() {
    assert_eq!(check_i5(TOOLCHAIN_FILE), Ok(()));

    let line = TOOLCHAIN_FILE
        .lines()
        .find(|line| line.starts_with("channel = "))
        .unwrap();
    for channel in ["stable", "1.101", "1.101.x", "1.101.0-beta.1"] {
        let edited = TOOLCHAIN_FILE.replacen(line, &format!("channel = {channel:?}"), 1);
        assert!(check_i5(&edited).is_err(), "{channel}");
    }
    let no_clippy = TOOLCHAIN_FILE.replacen("\"clippy\"", "", 1);
    assert_ne!(no_clippy, TOOLCHAIN_FILE);
    assert!(check_i5(&no_clippy).is_err());
}

#[cfg(unix)]
mod script {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    /// Keeps the installed toolchains in the file `toolchains` and its arguments in `log`.
    const FAKE_RUSTUP: &str = r#"#!/bin/bash
echo "$*" >> "$SANDBOX/log"
list="$SANDBOX/toolchains"
case "$1 $2" in
  "toolchain list")
    if [[ -s "$list" ]]; then cat "$list"; else echo "no installed toolchains"; fi ;;
  "toolchain uninstall")
    if [[ -e "$SANDBOX/keep" ]]; then exit 0; fi
    for name in "${@:3}"; do
      grep -qx -- "$name" "$list" || exit 1
      grep -vx -- "$name" "$list" > "$list.new"
      mv "$list.new" "$list"
    done ;;
  "toolchain install")
    case " $* " in
      *" stable "*) echo stable-host >> "$list" ;;
      *) echo 1.101.0-host >> "$list" ;;
    esac ;;
  "override set" | "target add") ;;
  *) exit 1 ;;
esac
"#;

    struct Run {
        output: Output,
        toolchains: Vec<String>,
        log: String,
        env: String,
    }

    fn run(
        name: &str,
        toolchains: &[&str],
        keep: bool,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> Run {
        let sandbox: PathBuf =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("adr0256-{name}"));
        let _ = fs::remove_dir_all(&sandbox);
        fs::create_dir_all(sandbox.join("bin")).unwrap();
        let rustup = sandbox.join("bin/rustup");
        fs::write(&rustup, FAKE_RUSTUP).unwrap();
        fs::set_permissions(&rustup, fs::Permissions::from_mode(0o755)).unwrap();
        let lines = |items: &[&str]| {
            items
                .iter()
                .map(|item| format!("{item}\n"))
                .collect::<String>()
        };
        fs::write(sandbox.join("toolchains"), lines(toolchains)).unwrap();
        fs::write(sandbox.join("env"), "").unwrap();
        if keep {
            fs::write(sandbox.join("keep"), "").unwrap();
        }

        // The script removes toolchains, so the real rustup must be out of reach: it is not in
        // PATH, and nothing of the environment of the developer is passed on.
        assert!(
            ["/usr/bin/rustup", "/bin/rustup"]
                .iter()
                .all(|real| !Path::new(real).exists())
        );
        let path = format!("{}:/usr/bin:/bin", sandbox.join("bin").display());
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ci-rust-toolchain.sh");
        let output = Command::new("bash")
            .arg(script)
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("RUSTUP_HOME", sandbox.join("rustup-home"))
            .env("SANDBOX", &sandbox)
            .env("GITHUB_ENV", sandbox.join("env"))
            .env("HOME", "/home/someone")
            .envs(env.iter().copied())
            .output()
            .expect("bash must run");
        let read = |name: &str| fs::read_to_string(sandbox.join(name)).unwrap_or_default();
        Run {
            output,
            toolchains: read("toolchains").lines().map(str::to_string).collect(),
            log: read("log"),
            env: read("env"),
        }
    }

    const DEFAULT_ENV: &str =
        "CARGO_HOME=/home/someone/.cargo\nCARGO_INCREMENTAL=0\nCARGO_TERM_COLOR=always\n";

    #[test]
    fn adr0256_i6_script_leaves_one_toolchain_and_sets_env() {
        for installed in [&[][..], &["stable-host"], &["stable-host", "nightly-host"]] {
            let name = format!("pinned-{}", installed.len());
            let result = run(&name, installed, false, &["wasm32-wasip2"], &[]);
            assert!(result.output.status.success(), "{:?}", result.output);
            assert_eq!(result.toolchains, ["1.101.0-host"]);
            assert!(result.log.contains("target add wasm32-wasip2"));
            assert!(!result.log.contains("override"));
            assert_eq!(result.env, DEFAULT_ENV);
        }

        let latest = run("latest", &["stable-host"], false, &["--latest"], &[]);
        assert!(latest.output.status.success(), "{:?}", latest.output);
        assert_eq!(latest.toolchains, ["stable-host"]);
        assert!(latest.log.contains("override set stable"));
        assert!(!latest.log.contains("target add"));

        let kept = [("CARGO_INCREMENTAL", "1")];
        let result = run("env-one", &[], false, &[], &kept);
        assert_eq!(
            result.env,
            DEFAULT_ENV.replace("INCREMENTAL=0", "INCREMENTAL=1")
        );
        let windows = [("USERPROFILE", r"C:\Users\someone")];
        let result = run("env-windows", &[], false, &[], &windows);
        assert!(
            result
                .env
                .starts_with("CARGO_HOME=C:\\Users\\someone\\.cargo\n")
        );

        let two = run("two-left", &["stable-host"], true, &[], &[]);
        assert!(!two.output.status.success());
        assert_eq!(two.env, "");
    }
}
