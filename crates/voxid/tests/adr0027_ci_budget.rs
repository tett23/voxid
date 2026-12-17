//! Tests for ADR 0027: standard CI duration budget (300s) and Nightly/Release exemption
//! (docs/adr/0027-standard-ci-duration-budget.md).

const CI_WORKFLOW: &str = include_str!("../../../.github/workflows/ci.yml");
const RELEASE_AND_NIGHTLY_WORKFLOW: &str =
    include_str!("../../../.github/workflows/release-and-nightly.yml");
const BUDGETS_MD: &str = include_str!("../../../docs/budgets.md");

const EXPECTED_BUDGETS_HEADER: &str = "| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |";

/// Extract `(job_name, Option<timeout_minutes>)` for every job under `jobs:` in a workflow YAML.
fn parse_job_timeouts(workflow_yaml: &str) -> Vec<(String, Option<u64>)> {
    let mut in_jobs = false;
    let mut jobs: Vec<(String, Option<u64>)> = Vec::new();

    for raw_line in workflow_yaml.lines() {
        let line = raw_line.trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            in_jobs = trimmed == "jobs:";
            continue;
        }

        if !in_jobs {
            continue;
        }

        // Top-level keys under `jobs:` are indented by 2 spaces and end with `:`.
        if indent == 2 && trimmed.ends_with(':') {
            let job_name = trimmed.trim_end_matches(':').trim().to_string();
            jobs.push((job_name, None));
            continue;
        }

        // Job-level `timeout-minutes: <n>` is indented by 4 spaces.
        if indent == 4
            && let Some(rest) = trimmed.strip_prefix("timeout-minutes:")
            && let Some(current) = jobs.last_mut()
        {
            let value_str = rest.split('#').next().unwrap_or("").trim();
            let parsed = value_str.parse::<u64>().unwrap_or_else(|e| {
                panic!(
                    "invalid timeout-minutes value {:?} in job {:?}: {e}",
                    value_str, current.0
                )
            });
            current.1 = Some(parsed);
        }
    }

    jobs
}

#[test]
fn adr0027_i1_ci_workflow_has_300s_timeout() {
    let jobs = parse_job_timeouts(CI_WORKFLOW);
    let expected_jobs = [
        "changes",
        "adr",
        "build-and-test",
        "wasm-web",
        "wasi-test",
        "ci",
    ];

    let job_names: Vec<&str> = jobs.iter().map(|(name, _)| name.as_str()).collect();
    for expected in expected_jobs {
        assert!(
            job_names.contains(&expected),
            "ci.yml is missing expected job {expected:?}; found {job_names:?}"
        );
    }

    for (job_name, timeout) in &jobs {
        let minutes = timeout.unwrap_or_else(|| {
            panic!("ci.yml job {job_name:?} must define timeout-minutes <= 5 (300s)")
        });
        assert!(
            (1..=5).contains(&minutes),
            "ci.yml job {job_name:?} has timeout-minutes={minutes}, expected 1..=5"
        );
    }
}

#[test]
fn adr0027_i2_release_and_nightly_exempt_from_300s_budget() {
    assert!(
        RELEASE_AND_NIGHTLY_WORKFLOW.contains("schedule:"),
        "release-and-nightly.yml must define schedule trigger"
    );
    assert!(
        RELEASE_AND_NIGHTLY_WORKFLOW.contains("release:")
            && RELEASE_AND_NIGHTLY_WORKFLOW.contains("published"),
        "release-and-nightly.yml must define release published trigger"
    );
    assert!(
        RELEASE_AND_NIGHTLY_WORKFLOW.contains("tags:")
            && RELEASE_AND_NIGHTLY_WORKFLOW.contains("v*"),
        "release-and-nightly.yml must define push v* tag trigger"
    );

    let jobs = parse_job_timeouts(RELEASE_AND_NIGHTLY_WORKFLOW);
    assert!(
        !jobs.is_empty(),
        "release-and-nightly.yml must define at least one job"
    );

    for (job_name, timeout) in &jobs {
        if let Some(minutes) = timeout {
            assert!(
                *minutes > 5,
                "release-and-nightly.yml job {job_name:?} must not be restricted to <= 5 minutes (found {minutes})"
            );
        }
    }
}

#[test]
fn adr0027_i3_a2_budgets_md_matches_adr_and_schema() {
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

    let has_ci_budget_row = lines[header_idx + 2..].iter().any(|row| {
        let has_adr_ref = row.contains("| ADR 0027 A1 |")
            || (row.contains("[ADR 0027](") && row.contains(") A1 |"));
        row.starts_with('|')
            && row.contains("| <= |")
            && row.contains("| 300 |")
            && has_adr_ref
            && row.contains('`')
    });

    assert!(
        has_ci_budget_row,
        "docs/budgets.md must contain normal CI duration row with <=, 300, inline command, and ADR 0027 A1"
    );
}
