//! The tests that initialize `/voxid-shm-v1` run only with `VOXID_TEST_DEFAULT_SHM=1`
//! (`common/default_shm.rs`), so every CI job that runs them on Unix must set it.

/// Trimmed lines of one job of a workflow.
fn job_lines<'a>(yaml: &'a str, name: &str) -> Vec<&'a str> {
    let header = format!("  {name}:");
    yaml.lines()
        .skip_while(|line| *line != header)
        .skip(1)
        .take_while(|line| line.is_empty() || line.starts_with("   "))
        .collect()
}

/// Whether the `env` of the job itself, not of one of its steps, sets the variable.
fn job_allows_default_shm(yaml: &str, name: &str) -> bool {
    job_lines(yaml, name)
        .into_iter()
        .skip_while(|line| *line != "    env:")
        .skip(1)
        .take_while(|line| line.starts_with("      "))
        .any(|line| line == "      VOXID_TEST_DEFAULT_SHM: 1")
}

#[test]
fn ci_jobs_run_the_default_shm_tests() {
    for (workflow, job, yaml) in [
        (
            "ci.yml",
            "build-and-test",
            include_str!("../../../.github/workflows/ci.yml"),
        ),
        (
            "release-and-nightly.yml",
            "test",
            include_str!("../../../.github/workflows/release-and-nightly.yml"),
        ),
    ] {
        assert!(
            job_allows_default_shm(yaml, job),
            "{workflow}: {job} must set VOXID_TEST_DEFAULT_SHM: 1"
        );
        let removed = yaml.replace("VOXID_TEST_DEFAULT_SHM: 1", "VOXID_TEST_DEFAULT_SHM: 0");
        assert!(!job_allows_default_shm(&removed, job));
    }
}
