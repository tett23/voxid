//! Minimal reader of the GitHub Actions workflows for the tests of the CI policies.
//!
//! The tests include this file with `#[path]`.
#![allow(dead_code)] // each test uses only some of these

pub type Check = Result<(), String>;

pub fn ensure(condition: bool, message: impl Into<String>) -> Check {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}

pub fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Significant lines of a workflow: neither blank nor a whole-line comment.
pub fn significant_lines(yaml: &str) -> Vec<&str> {
    yaml.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .collect()
}

/// Lines nested under the first `key:` found at exactly `depth` spaces.
pub fn block<'a>(lines: &[&'a str], depth: usize, key: &str) -> Vec<&'a str> {
    let header = format!("{key}:");
    lines
        .iter()
        .skip_while(|line| indent(line) != depth || line.trim() != header)
        .skip(1)
        .take_while(|line| indent(line) > depth)
        .copied()
        .collect()
}

/// `key` names found at exactly `depth` spaces.
pub fn keys<'a>(lines: &[&'a str], depth: usize) -> Vec<&'a str> {
    lines
        .iter()
        .filter(|line| indent(line) == depth)
        .filter_map(|line| line.trim().split_once(':'))
        .map(|(key, _)| key)
        .collect()
}

/// Scalar value of `key`, whether it starts a list item or not.
pub fn value<'a>(lines: &[&'a str], key: &str) -> Option<&'a str> {
    lines.iter().find_map(|line| {
        let entry = line.trim();
        entry
            .strip_prefix("- ")
            .unwrap_or(entry)
            .strip_prefix(key)?
            .strip_prefix(':')
            .map(str::trim)
    })
}

pub fn job<'a>(yaml: &'a str, name: &str) -> Vec<&'a str> {
    block(&block(&significant_lines(yaml), 0, "jobs"), 2, name)
}

/// Steps of a job, each as its own list of lines.
pub fn steps<'a>(job: &[&'a str]) -> Vec<Vec<&'a str>> {
    block(job, 4, "steps")
        .into_iter()
        .fold(Vec::new(), |mut steps, line| {
            if indent(line) == 6 && line.trim_start().starts_with("- ") {
                steps.push(vec![line]);
            } else if let Some(step) = steps.last_mut() {
                step.push(line);
            }
            steps
        })
}

pub fn steps_using<'a>(job: &[&'a str], action: &str) -> Vec<Vec<&'a str>> {
    steps(job)
        .into_iter()
        .filter(|step| value(step, "uses").is_some_and(|uses| uses.starts_with(action)))
        .collect()
}

/// Commands of the `run` of a step, one for each line.
pub fn commands<'a>(step: &[&'a str]) -> Vec<&'a str> {
    step.iter()
        .map(|line| {
            let entry = line.trim();
            let entry = entry.strip_prefix("- ").unwrap_or(entry);
            entry.strip_prefix("run:").unwrap_or(entry).trim()
        })
        .collect()
}

/// Replace `from` inside one job only, and require that it was there.
pub fn edit_job(yaml: &str, name: &str, from: &str, to: &str) -> String {
    let start = yaml
        .find(&format!("\n  {name}:"))
        .unwrap_or_else(|| panic!("job {name} not found"));
    let (before, after) = yaml.split_at(start);
    assert!(after.contains(from), "{from:?} not found in job {name}");
    format!("{before}{}", after.replacen(from, to, 1))
}
