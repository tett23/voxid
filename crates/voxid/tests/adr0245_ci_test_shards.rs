//! Tests for root ADR 0245: shard the slow CI test jobs
//! (docs/adr/0245-shard-slow-ci-test-jobs.md).
//! I4 is tested in `adr0236_ci_cache_policy.rs`.

const CI_WORKFLOW: &str = include_str!("../../../.github/workflows/ci.yml");
const GIT_ATTRIBUTES: &str = include_str!("../../../.gitattributes");

/// Sharded jobs, the shards of each one, and the packages it tests.
const SHARDED_JOBS: [(&str, &str, &[&str]); 3] = [
    ("test-gui", "[1, 2, 3]", &["voxid-gui"]),
    ("wasi-test", "[1, 2]", &["voxid", "voxid-shm"]),
    (
        "windows-test",
        "[1, 2, 3]",
        &["voxid", "voxid-cli", "voxid-shm"],
    ),
];

/// Checks of `build-and-test`, and the part of the matrix that runs each one.
const BUILD_CHECKS: [(&str, &str); 7] = [
    ("cargo test --workspace --exclude voxid-gui", "workspace"),
    (
        "cargo test -p voxid-pipewire --features native-pipewire",
        "pipewire",
    ),
    (
        "cargo test -p voxid-cli --features native-pipewire",
        "pipewire",
    ),
    (
        "cargo clippy -p voxid-pipewire -p voxid-cli --features native-pipewire --all-targets -- -D warnings",
        "pipewire",
    ),
    ("scripts/linux/build-deb.sh ", "pipewire"),
    ("scripts/linux/build-rpm.sh ", "pipewire"),
    ("scripts/linux/build-tarball.sh ", "pipewire"),
];

/// Trimmed lines of one job of a workflow.
fn job_lines<'a>(yaml: &'a str, name: &str) -> Vec<&'a str> {
    let header = format!("  {name}:");
    yaml.lines()
        .skip_while(|line| *line != header)
        .skip(1)
        .take_while(|line| line.is_empty() || line.starts_with("   "))
        .map(str::trim)
        .collect()
}

fn check_i2(yaml: &str, name: &str, shards: &str, packages: &[&str]) -> Result<(), String> {
    let lines = job_lines(yaml, name);
    let ensure = |ok: bool, message: &str| ok.then_some(()).ok_or(format!("{name}: {message}"));

    ensure(
        lines.contains(&"fail-fast: false") && lines.contains(&format!("shard: {shards}").as_str()),
        &format!("must run shards {shards} without fail-fast"),
    )?;

    let selection = format!(
        "targets=$(bash scripts/ci-test-shard.sh ${{{{ strategy.job-index }}}} \
         ${{{{ strategy.job-total }}}} {})",
        packages.join(" ")
    );
    let at = lines
        .iter()
        .position(|line| *line == selection)
        .ok_or(format!("{name}: missing `{selection}`"))?;
    ensure(
        lines[..at].ends_with(&["shell: bash", "run: |"]),
        "the selection must run in `shell: bash`, which stops when it fails",
    )?;

    let (doc, sharded): (Vec<&str>, Vec<&str>) = lines
        .iter()
        .filter(|line| line.contains("cargo test"))
        .partition(|line| line.contains(" --doc"));
    ensure(
        sharded.len() == 1
            && lines.get(at + 1) == sharded.first()
            && tested_packages(sharded[0]) == packages
            && sharded[0].split_whitespace().any(|word| word == "$targets"),
        &format!("must test {packages:?} with $targets after the selection, found {sharded:?}"),
    )?;
    ensure(
        doc.len() == 1
            && lines
                .windows(2)
                .any(|pair| pair == ["if: strategy.job-index == 0", doc[0]]),
        &format!("doctests must run in the first shard only, found {doc:?}"),
    )
}

/// The parts of `build-and-test` together run every check once.
fn check_build_parts(yaml: &str) -> Result<(), String> {
    let lines = job_lines(yaml, "build-and-test");
    let ensure = |ok: bool, message: String| ok.then_some(()).ok_or(message);

    ensure(
        lines.contains(&"fail-fast: false") && lines.contains(&"part: [workspace, pipewire]"),
        "must run both parts without fail-fast".to_string(),
    )?;
    for (check, part) in BUILD_CHECKS {
        let found: Vec<usize> = (0..lines.len())
            .filter(|&at| {
                let line = lines[at].strip_prefix("run: ").unwrap_or(lines[at]);
                line.starts_with(check)
            })
            .collect();
        ensure(
            found.len() == 1,
            format!("{check:?} must run once, found {}", found.len()),
        )?;
        let condition = lines[..found[0]]
            .iter()
            .rev()
            .take_while(|line| !line.starts_with("- "))
            .find_map(|line| line.strip_prefix("if: "));
        let expected = format!("matrix.part == '{part}'");
        ensure(
            condition == Some(expected.as_str()),
            format!("{check:?} must run in {part}, found {condition:?}"),
        )?;
    }
    Ok(())
}

/// Values of the `-p` options of a cargo command.
fn tested_packages(command: &str) -> Vec<&str> {
    let words: Vec<&str> = command.split_whitespace().collect();
    words
        .windows(2)
        .filter(|pair| pair[0] == "-p")
        .map(|pair| pair[1])
        .collect()
}

#[test]
fn adr0245_i2_sharded_jobs_use_strategy_context() {
    // The Windows runners check files out with CRLF, which bash rejects.
    assert!(
        GIT_ATTRIBUTES
            .lines()
            .any(|line| line == "scripts/ci-test-shard.sh text eol=lf")
    );

    for (name, shards, packages) in SHARDED_JOBS {
        assert_eq!(check_i2(CI_WORKFLOW, name, shards, packages), Ok(()));

        let start = CI_WORKFLOW.find(&format!("\n  {name}:")).unwrap();
        // Edit the steps that test, not the ones that set the job up.
        let start = start + CI_WORKFLOW[start..].find("- name: Run this shard").unwrap();
        let (before, job) = CI_WORKFLOW.split_at(start);
        for (from, to) in [
            ("${{ strategy.job-total }}", "2"),
            ("${{ strategy.job-index }}", "0"),
            ("job-total }} voxid", "job-total }} voxid-pipewire voxid"),
            (" $targets", ""),
            (" $targets", " -p voxid-pipewire $targets"),
            ("shell: bash", "shell: pwsh"),
            ("if: strategy.job-index == 0", "if: always()"),
        ] {
            assert!(job.contains(from), "{from:?} not found in {name}");
            let edited = format!("{before}{}", job.replacen(from, to, 1));
            assert!(
                check_i2(&edited, name, shards, packages).is_err(),
                "{name}: {from:?} -> {to:?} must be rejected"
            );
        }
    }
}

#[test]
fn build_and_test_parts_run_every_check_once() {
    assert_eq!(check_build_parts(CI_WORKFLOW), Ok(()));

    for (from, to) in [
        ("part: [workspace, pipewire]", "part: [workspace]"),
        (
            "if: matrix.part == 'workspace'",
            "if: matrix.part == 'pipewire'",
        ),
        ("cargo test --workspace --exclude voxid-gui", "true"),
        ("          scripts/linux/build-deb.sh", "          true"),
    ] {
        let edited = CI_WORKFLOW.replacen(from, to, 1);
        assert_ne!(edited, CI_WORKFLOW, "{from:?}");
        assert!(check_build_parts(&edited).is_err(), "{from:?} -> {to:?}");
    }
}

/// `ci` is the required check, so it waits for every other job and fails with each of them.
#[test]
fn ci_waits_for_every_job() {
    let jobs: Vec<&str> = CI_WORKFLOW
        .split_once("\njobs:\n")
        .unwrap()
        .1
        .lines()
        .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
        .filter_map(|line| line.trim().strip_suffix(':'))
        .filter(|name| *name != "ci")
        .collect();
    let lines = job_lines(CI_WORKFLOW, "ci");
    let needs = format!("needs: [{}]", jobs.join(", "));
    assert!(lines.contains(&needs.as_str()), "missing `{needs}`");
    for name in jobs {
        let result = format!("${{{{ needs.{name}.result }}}}");
        let variable = lines
            .iter()
            .find_map(|line| line.strip_suffix(&result)?.strip_suffix(": "))
            .unwrap_or_else(|| panic!("ci does not read the result of {name}"));
        let is_checked = lines.iter().any(|line| {
            line.contains(&format!("\"${variable}\" == \"success\" ]] || exit 1"))
                || line.contains(&format!("\"${variable}\" != \"success\""))
        });
        assert!(is_checked, "ci does not check {variable}");
    }
}

#[cfg(unix)]
mod script {
    use super::SHARDED_JOBS;
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn run(workspace: &Path, args: &[&str]) -> Output {
        Command::new("bash")
            .arg(root().join("scripts/ci-test-shard.sh"))
            .args(args)
            .current_dir(workspace)
            .output()
            .expect("bash must run")
    }

    fn shard(index: usize, total: usize, packages: &[&str]) -> Vec<String> {
        let (index, total) = (index.to_string(), total.to_string());
        let args: Vec<&str> = [index.as_str(), total.as_str()]
            .into_iter()
            .chain(packages.iter().copied())
            .collect();
        let output = run(&root(), &args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(!stdout.contains('\r'));
        stdout.lines().map(str::to_string).collect()
    }

    fn sources(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().path())
            .filter_map(|path| {
                let stem = path.file_stem()?.to_str()?.to_string();
                let is_target =
                    path.extension().is_some_and(|e| e == "rs") || path.join("main.rs").is_file();
                is_target.then_some(stem)
            })
            .collect()
    }

    /// Targets of a package, found from its files instead of `cargo metadata`.
    fn targets_from_files(package: &str) -> BTreeSet<String> {
        let dir = root().join("crates").join(package);
        let manifest: toml::Table = fs::read_to_string(dir.join("Cargo.toml"))
            .unwrap()
            .parse()
            .unwrap();
        let main_bin = manifest
            .get("bin")
            .and_then(|bins| bins.get(0))
            .and_then(|bin| bin.get("name"))
            .and_then(|name| name.as_str())
            .unwrap_or(package);

        let lib = dir
            .join("src/lib.rs")
            .is_file()
            .then(|| "--lib".to_string());
        let bin = dir
            .join("src/main.rs")
            .is_file()
            .then(|| format!("--bin {main_bin}"));
        let bins = sources(&dir.join("src/bin"))
            .into_iter()
            .map(|name| format!("--bin {name}"));
        let tests = sources(&dir.join("tests"))
            .into_iter()
            .map(|name| format!("--test {name}"));
        lib.into_iter()
            .chain(bin)
            .chain(bins)
            .chain(tests)
            .collect()
    }

    #[test]
    fn adr0245_i1_shards_cover_every_target_once() {
        for (job, _, packages) in SHARDED_JOBS {
            let expected: BTreeSet<String> = packages
                .iter()
                .flat_map(|package| targets_from_files(package))
                .collect();
            assert!(expected.len() > 100, "{job}: {} targets", expected.len());

            for total in [1, 2, 3, expected.len()] {
                // One shard per target is slow to check in full; its ends are enough.
                let indexes: Vec<usize> = if total > 3 {
                    vec![0, total - 1]
                } else {
                    (0..total).collect()
                };
                let shards: Vec<Vec<String>> = indexes
                    .iter()
                    .map(|index| shard(*index, total, packages))
                    .collect();
                let selected: Vec<&String> = shards.iter().flatten().collect();
                let union: BTreeSet<String> = selected.iter().map(|s| s.to_string()).collect();
                assert_eq!(
                    union.len(),
                    selected.len(),
                    "{job}: overlap in {total} shards"
                );
                if total > 3 {
                    assert!(shards.iter().all(|shard| shard.len() == 1));
                } else {
                    assert_eq!(union, expected, "{job}: {total} shards");
                }
            }
        }
    }

    #[test]
    fn adr0245_i3_undecidable_selection_fails() {
        let root = root();
        let too_many = (targets_from_files("voxid-gui").len() + 1).to_string();
        let bench = fixture("bench", "benches");
        let example = fixture("example", "examples");
        let no_targets: &[&str] = &["0", "2", "fixture"];
        let cases: [(&Path, &[&str]); 13] = [
            (&root, &["0", "2", "voxid-missing"]),
            (&root, &["0", "2", "voxid", "voxid-missing"]),
            (&root, &["2", "2", "voxid-gui"]),
            (&root, &["0", &too_many, "voxid-gui"]),
            (&root, &["0", "0", "voxid-gui"]),
            (&root, &["-1", "2", "voxid-gui"]),
            (&root, &["", "2", "voxid-gui"]),
            (&root, &["0", "two", "voxid-gui"]),
            (&root, &["0", "2"]),
            (&root, &[]),
            (Path::new("/"), &["0", "2", "voxid-gui"]),
            (&bench, no_targets),
            (&example, no_targets),
        ];
        for (workspace, args) in cases {
            let output = run(workspace, args);
            assert!(!output.status.success(), "{args:?} must fail");
            assert!(output.stdout.is_empty(), "{args:?} must print nothing");
            assert!(!output.stderr.is_empty(), "{args:?} must say why");
        }

        // The fixture itself is fine: only the unknown kind of target is refused.
        for (workspace, dir) in [(&bench, "benches"), (&example, "examples")] {
            fs::remove_dir_all(workspace.join(dir)).unwrap();
            let output = run(workspace, no_targets);
            assert!(output.status.success());
            assert_eq!(output.stdout, b"--lib\n");
        }
    }

    /// A workspace with a lib, a test, and one target in `dir`.
    fn fixture(name: &str, dir: &str) -> PathBuf {
        let workspace = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("adr0245-{name}"));
        let _ = fs::remove_dir_all(&workspace);
        for (path, text) in [
            (
                "Cargo.toml",
                "[package]\nname = \"fixture\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n",
            ),
            ("src/lib.rs", ""),
            ("tests/one.rs", ""),
            (&format!("{dir}/other.rs"), "fn main() {}\n"),
        ] {
            let path = workspace.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        workspace
    }
}
