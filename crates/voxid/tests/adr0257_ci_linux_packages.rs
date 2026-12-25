//! Tests for root ADR 0257: install the Linux packages of the standard CI from the GitHub cache
//! (docs/adr/0257-cache-linux-ci-packages.md).

#[path = "common/workflow.rs"]
mod workflow;
use workflow::*;

const CI_WORKFLOW: &str = include_str!("../../../.github/workflows/ci.yml");
const PACKAGE_JOBS: [&str; 2] = ["build-and-test", "test-gui"];
const KEY: &str = "run: bash scripts/ci-linux-packages.sh key >> \"$GITHUB_OUTPUT\"";
const INSTALL: &str = "run: bash scripts/ci-linux-packages.sh install ~/linux-packages";

const RESTORE: &str = "actions/cache/restore@";
const SAVE: &str = "actions/cache/save@";
const PATH: &str = "path: ~/linux-packages";
const CACHE_KEY: &str = "key: ${{ steps.packages.outputs.key }}";
const RESTORE_KEYS: &str = "${{ steps.packages.outputs.prefix }}";
/// `restore-keys` of the job that saves: empty on `main`.
const RESTORE_KEYS_OFF_MAIN: &str =
    "${{ github.ref != 'refs/heads/main' && steps.packages.outputs.prefix || '' }}";
const SAVE_IF: &str =
    "github.ref == 'refs/heads/main' && steps.package-cache.outputs.cache-hit != 'true'";

/// Index of the only step of a job for which `matches` holds.
fn only_step(steps: &[Vec<&str>], matches: impl Fn(&[&str]) -> bool) -> Result<usize, String> {
    let found: Vec<usize> = (0..steps.len()).filter(|i| matches(&steps[*i])).collect();
    match found[..] {
        [index] => Ok(index),
        _ => Err(format!("expected one step, found {}", found.len())),
    }
}

fn has_line(step: &[&str], expected: &str) -> bool {
    step.iter().any(|line| {
        let line = line.trim();
        line.strip_prefix("- ").unwrap_or(line) == expected
    })
}

fn uses(step: &[&str], action: &str) -> bool {
    value(step, "uses").is_some_and(|uses| uses.starts_with(action))
}

fn check_i1(ci: &str) -> Check {
    let lines = significant_lines(ci);
    ensure(
        !lines
            .iter()
            .any(|line| line.contains("apt-get") || line.contains("apt install")),
        "ci.yml must not call apt",
    )?;
    let mentioned = lines
        .iter()
        .filter(|line| line.contains("ci-linux-packages.sh install"))
        .count();
    ensure(
        mentioned == PACKAGE_JOBS.len(),
        format!("{mentioned} steps install packages"),
    )?;
    for name in PACKAGE_JOBS {
        let steps = steps(&job(ci, name));
        let key = only_step(&steps, |step| has_line(step, KEY))?;
        let restore = only_step(&steps, |step| uses(step, RESTORE))?;
        let install = only_step(&steps, |step| has_line(step, INSTALL))?;
        let audio = only_step(&steps, |step| {
            value(step, "name").is_some_and(|name| name.starts_with("Start headless audio"))
        })?;
        ensure(
            key < restore && restore < install && install < audio,
            format!("{name}: wrong order of the package steps"),
        )?;
    }
    Ok(())
}

fn check_i5(ci: &str) -> Check {
    let lines = significant_lines(ci);
    let count = |action: &str| lines.iter().filter(|line| line.contains(action)).count();
    ensure(
        count("actions/cache@") == 0 && count(SAVE) == 1 && count(RESTORE) == PACKAGE_JOBS.len(),
        "only one step may save the packages",
    )?;
    for (name, restore_keys) in PACKAGE_JOBS
        .into_iter()
        .zip([RESTORE_KEYS_OFF_MAIN, RESTORE_KEYS])
    {
        let steps = steps(&job(ci, name));
        let restore = &steps[only_step(&steps, |step| uses(step, RESTORE))?];
        ensure(
            has_line(restore, "id: package-cache")
                && has_line(restore, PATH)
                && has_line(restore, CACHE_KEY)
                && value(restore, "restore-keys") == Some(restore_keys),
            format!("{name}: wrong inputs of the restore step"),
        )?;
    }
    let steps = steps(&job(ci, "build-and-test"));
    let save = only_step(&steps, |step| uses(step, SAVE))?;
    let install = only_step(&steps, |step| has_line(step, INSTALL))?;
    ensure(
        save == install + 1,
        "packages must be saved right after the installation",
    )?;
    ensure(
        value(&steps[save], "if") == Some(SAVE_IF)
            && has_line(&steps[save], PATH)
            && has_line(&steps[save], CACHE_KEY),
        "wrong condition or inputs of the save step",
    )
}

#[test]
fn adr0257_i1_ci_installs_linux_packages_only_through_script() {
    assert_eq!(check_i1(CI_WORKFLOW), Ok(()));

    for name in PACKAGE_JOBS {
        let direct = edit_job(CI_WORKFLOW, name, INSTALL, "run: sudo apt-get install -y x");
        assert!(check_i1(&direct).is_err());
        let removed = edit_job(CI_WORKFLOW, name, INSTALL, "run: true");
        assert!(check_i1(&removed).is_err());
    }
    let added = edit_job(
        CI_WORKFLOW,
        "lint",
        "- run: cargo fmt --check",
        "- run: sudo apt-get install -y x",
    );
    assert!(check_i1(&added).is_err());
}

#[test]
fn adr0257_i5_only_main_build_and_test_saves_packages() {
    assert_eq!(check_i5(CI_WORKFLOW), Ok(()));

    let save = format!("- uses: {SAVE}v6\n      - name: Install Linux packages");
    let in_gui = edit_job(
        CI_WORKFLOW,
        "test-gui",
        "- name: Install Linux packages",
        &save,
    );
    assert!(check_i5(&in_gui).is_err());
    for (from, to) in [
        (RESTORE_KEYS_OFF_MAIN, RESTORE_KEYS),
        (
            "github.ref == 'refs/heads/main' && steps.package",
            "steps.package",
        ),
        (SAVE, "actions/cache@"),
    ] {
        let edited = edit_job(CI_WORKFLOW, "build-and-test", from, to);
        assert!(check_i5(&edited).is_err(), "{from:?} -> {to:?}");
    }
}

#[cfg(unix)]
mod script {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    const SCRIPT: &str = include_str!("../../../scripts/ci-linux-packages.sh");
    const IMAGE: [(&str, &str); 3] = [
        ("RUNNER_ARCH", "X64"),
        ("ImageOS", "ubuntu26"),
        ("ImageVersion", "20261214.36.1"),
    ];

    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new(name: &str) -> Self {
            let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("adr0257-{name}"));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("bin")).unwrap();
            let sandbox = Self(root);
            sandbox.write("script.sh", SCRIPT);
            sandbox
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }

        fn write(&self, name: &str, text: &str) {
            fs::write(self.path(name), text).unwrap();
        }

        fn command(&self, name: &str, body: &str) {
            let path = format!("bin/{name}");
            self.write(&path, &format!("#!/bin/bash\n{body}\n"));
            fs::set_permissions(self.path(&path), fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
            let path = format!(
                "{}:{}",
                self.path("bin").display(),
                std::env::var("PATH").unwrap()
            );
            Command::new("bash")
                .arg(self.path("script.sh"))
                .args(args)
                .env("PATH", path)
                .env("SANDBOX", &self.0)
                .env_remove("RUNNER_ARCH")
                .env_remove("ImageOS")
                .env_remove("ImageVersion")
                .envs(env.iter().copied())
                .output()
                .expect("bash must run")
        }

        /// The `key` and the `prefix` that the script prints.
        fn key(&self, env: &[(&str, &str)]) -> (String, String) {
            let output = self.run(&["key"], env);
            assert!(output.status.success(), "{output:?}");
            let stdout = String::from_utf8(output.stdout).unwrap();
            let lines: Vec<&str> = stdout.lines().collect();
            assert_eq!(lines.len(), 2, "{stdout}");
            let get = |name: &str| {
                lines
                    .iter()
                    .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
                    .unwrap_or_else(|| panic!("{name} is missing in {stdout}"))
                    .to_string()
            };
            (get("key"), get("prefix"))
        }
    }

    #[test]
    fn adr0257_i2_key_changes_with_image_and_package_list() {
        let sandbox = Sandbox::new("key");
        let (key, prefix) = sandbox.key(&IMAGE);
        assert!(prefix.starts_with("linux-packages-X64-ubuntu26-"));
        assert_eq!(key, format!("{prefix}20261214.36.1"));

        for changed in 0..IMAGE.len() {
            let mut env = IMAGE;
            env[changed].1 = "other";
            let (other_key, other_prefix) = sandbox.key(&env);
            assert_ne!(other_key, key, "{}", env[changed].0);
            assert_eq!(
                other_prefix == prefix,
                env[changed].0 == "ImageVersion",
                "{}",
                env[changed].0
            );
        }

        let (key_without_version, same_prefix) = sandbox.key(&IMAGE[..2]);
        assert_eq!(same_prefix, prefix);
        assert_eq!(key_without_version, format!("{prefix}unknown"));
        let (_, without_os) = sandbox.key(&[IMAGE[0], ("ImageOS", ""), IMAGE[2]]);
        assert!(without_os.starts_with("linux-packages-X64-unknown-"));

        let changed = SCRIPT.replacen("pipewire-pulse", "pipewire-pulse other", 1);
        assert_ne!(changed, SCRIPT);
        sandbox.write("script.sh", &changed);
        let (other_key, other_prefix) = sandbox.key(&IMAGE);
        assert_ne!(other_key, key);
        assert_ne!(other_prefix, prefix);
    }

    /// What the fake `apt-get` and `dpkg-query` do.
    struct Case {
        name: &'static str,
        /// Files in the directory before the run, or `None` when it does not exist.
        cached: Option<&'static [&'static str]>,
        /// Whether `apt-get install --no-download` succeeds.
        cache_installs: bool,
        /// Whether every package is installed after it.
        cache_complete: bool,
        /// Whether `apt-get update` and `apt-get install` succeed.
        origin_installs: bool,
        succeeds: bool,
        uses_origin: bool,
    }

    fn check(case: &Case) {
        let name = case.name;
        let sandbox = Sandbox::new(name);
        let packages = sandbox.path("packages");
        if let Some(files) = case.cached {
            fs::create_dir(&packages).unwrap();
            for file in files {
                fs::write(packages.join(file), "cached").unwrap();
            }
        }
        let exit = |ok: bool| if ok { "true" } else { "exit 100" };
        let complete = |ok: bool| {
            if ok {
                "touch \"$SANDBOX/complete\""
            } else {
                "true"
            }
        };
        sandbox.command("sudo", "exec \"$@\"");
        sandbox.command(
            "apt-get",
            &format!(
                r#"echo "$*" >> "$SANDBOX/apt.log"
case " $* " in
  *" --no-download "*)
    {}
    {} ;;
  *" install "*)
    {}
    for word in "$@"; do
      case "$word" in Dir::Cache::archives=*) archives=${{word#*=}} ;; esac
    done
    mkdir -p "$archives/partial"
    echo new > "$archives/new.deb"
    touch "$SANDBOX/complete" ;;
  *) {} ;;
esac"#,
                exit(case.cache_installs),
                complete(case.cache_complete),
                exit(case.origin_installs),
                exit(case.origin_installs),
            ),
        );
        sandbox.command(
            "dpkg-query",
            r#"if [[ -e "$SANDBOX/complete" ]]; then echo installed; else echo not-installed; fi"#,
        );

        let output = sandbox.run(&["install", packages.to_str().unwrap()], &[]);
        assert_eq!(output.status.success(), case.succeeds, "{name}: {output:?}");

        let log = fs::read_to_string(sandbox.path("apt.log")).unwrap();
        let calls: Vec<&str> = log.lines().collect();
        let origin: Vec<&&str> = calls
            .iter()
            .filter(|call| !call.contains("--no-download"))
            .collect();
        assert_eq!(!origin.is_empty(), case.uses_origin, "{name}: {log}");
        let has_debs = case
            .cached
            .is_some_and(|files| files.iter().any(|file| file.ends_with(".deb")));
        assert_eq!(
            calls.len() - origin.len(),
            usize::from(has_debs),
            "{name}: {log}"
        );
        if has_debs {
            assert!(calls[0].contains("/packages/a.deb"), "{name}: {log}");
            // Without it, apt-get does not find the local files that it must not download.
            let archives = format!("Dir::Cache::archives={}", packages.display());
            assert!(calls[0].contains(&archives), "{name}: {log}");
        }
        if !case.succeeds {
            return;
        }
        assert!(!packages.join("partial").exists(), "{name}");
        let mut left: Vec<String> = fs::read_dir(&packages)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort_unstable();
        if case.uses_origin {
            assert_eq!(left, ["new.deb"], "{name}");
        } else {
            assert_eq!(left, case.cached.unwrap(), "{name}");
        }
    }

    #[test]
    fn adr0257_i3_i4_install_uses_cache_or_falls_back() {
        let origin = Case {
            name: "missing-directory",
            cached: None,
            cache_installs: false,
            cache_complete: false,
            origin_installs: true,
            succeeds: true,
            uses_origin: true,
        };
        let debs: Option<&'static [&'static str]> = Some(&["a.deb", "b.deb"]);
        for case in [
            Case {
                name: "empty-directory",
                cached: Some(&[]),
                ..origin
            },
            Case {
                name: "all-cached",
                cached: debs,
                cache_installs: true,
                cache_complete: true,
                uses_origin: false,
                ..origin
            },
            Case {
                name: "one-package-missing",
                cached: debs,
                cache_installs: true,
                ..origin
            },
            Case {
                name: "unmet-dependency",
                cached: debs,
                ..origin
            },
            Case {
                name: "origin-fails",
                cached: debs,
                origin_installs: false,
                succeeds: false,
                ..origin
            },
            origin,
        ] {
            check(&case);
        }
    }

    #[test]
    fn adr0257_i3_wrong_usage_fails() {
        let sandbox = Sandbox::new("usage");
        for args in [&[][..], &["install"], &["install", ""], &["other"]] {
            assert!(!sandbox.run(args, &[]).status.success(), "{args:?}");
        }
    }
}
