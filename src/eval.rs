//! Session comparison. Byte estimates are a local backstop. Provider totals
//! are recorded only when a usage file is supplied.

use crate::filters::Filter;
use crate::strategies::{present, Ctx};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub name: String,
    pub calls: usize,
    pub bytes_raw: usize,
    pub bytes_filtered: usize,
    pub est_tokens_raw: usize,
    pub est_tokens_filtered: usize,
    pub recall_lines: usize,
    pub violations: Vec<String>,
    pub usage: UsageVerdict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageVerdict {
    NotRecorded,
    Ok,
    MoreTurns,
    CacheFracture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Usage {
    pub uncached_input: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub output: i64,
    pub turns: i64,
}

#[derive(Debug, Deserialize)]
struct Session {
    name: String,
    calls: Vec<Call>,
}

#[derive(Debug, Deserialize)]
struct Call {
    command: String,
    #[serde(default)]
    stdout: String,
    #[serde(default)]
    stderr: String,
    #[serde(default)]
    fixture: Option<String>,
    #[serde(default)]
    exit: i32,
}

pub fn evaluate(
    session_path: &Path,
    filters: &[Filter],
    recall_dir: &Path,
    raw_usage: Option<Usage>,
    filtered_usage: Option<Usage>,
) -> Result<Report, String> {
    let text = fs::read_to_string(session_path).map_err(|err| err.to_string())?;
    let session: Session = serde_json::from_str(&text).map_err(|err| err.to_string())?;
    let base = repo_root(session_path);
    let mut bytes_raw = 0;
    let mut bytes_filtered = 0;
    let mut recall_lines = 0;
    let mut violations = Vec::new();
    for call in &session.calls {
        let (stdout, exit_code) = load_call(call, &base)?;
        let stderr = call.stderr.clone();
        let raw = format!("{stdout}{stderr}");
        let filter = filters
            .iter()
            .find(|filter| filter.pattern.is_match(&call.command));
        let shown = match filter {
            Some(filter) => {
                let ctx = Ctx::new(&call.command, exit_code);
                let out = present(filter, &stdout, &ctx, Some(recall_dir));
                let err = if filter.filter_stderr {
                    present(filter, &stderr, &ctx, Some(recall_dir))
                } else {
                    crate::strategies::Shown {
                        text: stderr.clone(),
                        archived: None,
                        pointer: None,
                    }
                };
                format!("{}{}", out.text, err.text)
            }
            None => raw.clone(),
        };
        bytes_raw += raw.len();
        bytes_filtered += shown.len();
        recall_lines += shown
            .lines()
            .filter(|line| line.starts_with("raw: "))
            .count();
        violations.extend(fidelity_violations(&call.command, &raw, &shown, exit_code));
    }
    let usage = match (raw_usage, filtered_usage) {
        (Some(raw), Some(filtered)) => compare_usage(raw, filtered),
        _ => UsageVerdict::NotRecorded,
    };
    Ok(Report {
        name: session.name,
        calls: session.calls.len(),
        est_tokens_raw: tokens_of_len(bytes_raw),
        est_tokens_filtered: tokens_of_len(bytes_filtered),
        bytes_raw,
        bytes_filtered,
        recall_lines,
        violations,
        usage,
    })
}

fn load_call(call: &Call, base: &Path) -> Result<(String, i32), String> {
    let Some(fixture) = &call.fixture else {
        return Ok((call.stdout.clone(), call.exit));
    };
    let path = resolve_fixture(base, fixture);
    let text = fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(split_exit(&text))
}

fn tokens_of_len(len: usize) -> usize {
    if len == 0 {
        0
    } else {
        (len as f64 / 4.0).ceil() as usize
    }
}

fn repo_root(start: &Path) -> PathBuf {
    let mut dir = start.parent().unwrap_or(Path::new(".")).to_path_buf();
    loop {
        if dir.join("Cargo.toml").is_file() {
            return dir;
        }
        if !dir.pop() {
            return PathBuf::from(".");
        }
    }
}

fn resolve_fixture(base: &Path, fixture: &str) -> PathBuf {
    let direct = PathBuf::from(fixture);
    if direct.is_file() {
        return direct;
    }
    let rooted = base.join(fixture);
    if rooted.is_file() {
        return rooted;
    }
    direct
}

pub fn split_exit(text: &str) -> (String, i32) {
    match text.rsplit_once("\nEXIT:") {
        Some((body, code)) => (format!("{body}\n"), code.trim().parse().unwrap_or(0)),
        None => (text.to_string(), 0),
    }
}

pub fn fidelity_violations(command: &str, raw: &str, shown: &str, exit_code: i32) -> Vec<String> {
    if exit_code == 0 {
        return Vec::new();
    }
    let body: String = shown
        .lines()
        .filter(|line| !line.starts_with("raw: "))
        .collect::<Vec<_>>()
        .join("\n");
    let mut violations = Vec::new();
    if body.trim().is_empty() && !raw.trim().is_empty() {
        violations.push(format!("{command}: filtered failure is empty"));
    }
    for marker in [
        "assertion",
        "panicked at",
        "error:",
        "error[",
        "FAILED",
        "Traceback",
        "FAIL:",
    ] {
        if raw.contains(marker) && !body.contains(marker) {
            violations.push(format!("{command}: dropped {marker}"));
        }
    }
    let has_pointer = shown.lines().any(|line| line.starts_with("raw: "));
    for line in raw.lines() {
        if !crate::budget::is_must_keep(line) {
            continue;
        }
        if kept_must_line(&body, line, has_pointer) {
            continue;
        }
        let preview: String = line.chars().take(80).collect();
        violations.push(format!("{command}: dropped must-keep line: {preview}"));
    }
    violations
}

fn kept_must_line(body: &str, line: &str, has_pointer: bool) -> bool {
    if line.is_empty() {
        return true;
    }
    body.lines()
        .any(|shown| shown == line || (has_pointer && folded_from(shown, line)))
}

fn folded_from(shown: &str, line: &str) -> bool {
    let Some(rest) = shown.strip_prefix(line) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix("  (\u{00d7}") else {
        return false;
    };
    let Some(count) = rest.strip_suffix(')') else {
        return false;
    };
    !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn compare_usage(raw: Usage, filtered: Usage) -> UsageVerdict {
    if filtered.turns > raw.turns {
        return UsageVerdict::MoreTurns;
    }
    if filtered.cache_read < raw.cache_read && filtered.uncached_input > raw.uncached_input {
        return UsageVerdict::CacheFracture;
    }
    UsageVerdict::Ok
}

pub fn render_report(report: &Report) -> String {
    let usage = match report.usage {
        UsageVerdict::NotRecorded => "not recorded",
        UsageVerdict::Ok => "ok",
        UsageVerdict::MoreTurns => "fail: more turns",
        UsageVerdict::CacheFracture => "fail: cache read fell while uncached input rose",
    };
    let mut out = format!(
        "\
session: {name}
calls: {calls}
bytes_raw: {bytes_raw}
bytes_filtered: {bytes_filtered}
est_tokens_raw: {est_raw}
est_tokens_filtered: {est_filtered}
recall_lines: {recall}
fidelity_violations: {violations}
provider: {usage}
note: est_tokens is ceil(bytes/4), not a provider bill
",
        name = report.name,
        calls = report.calls,
        bytes_raw = report.bytes_raw,
        bytes_filtered = report.bytes_filtered,
        est_raw = report.est_tokens_raw,
        est_filtered = report.est_tokens_filtered,
        recall = report.recall_lines,
        violations = report.violations.len(),
    );
    for violation in &report.violations {
        out.push_str(violation);
        out.push('\n');
    }
    out
}

pub fn report_status(report: &Report) -> i32 {
    if !report.violations.is_empty() {
        return 1;
    }
    match report.usage {
        UsageVerdict::MoreTurns | UsageVerdict::CacheFracture => 2,
        UsageVerdict::NotRecorded | UsageVerdict::Ok => 0,
    }
}

pub fn read_usage(path: &Path) -> Result<Usage, String> {
    let text = fs::read_to_string(path).map_err(|err| err.to_string())?;
    serde_json::from_str(&text).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_that_loses_its_assertion_is_a_violation() {
        let raw = "assertion `left == right` failed\npanicked at src/lib.rs:4:14:\n";
        let shown = "cargo test: ok\n";
        let violations = fidelity_violations("cargo test", raw, shown, 101);
        assert!(violations.iter().any(|item| item.contains("assertion")));
        assert!(violations.iter().any(|item| item.contains("panicked at")));
    }

    #[test]
    fn failure_markers_and_a_folded_must_keep_line() {
        let raw = "Traceback (most recent call last):\nFAILED test_x\n--- FAIL: TestBad\n";
        let shown = "ok\n";
        let violations = fidelity_violations("pytest", raw, shown, 1);
        assert!(violations.iter().any(|item| item.contains("Traceback")));
        assert!(violations.iter().any(|item| item.contains("FAILED")));
        assert!(violations.iter().any(|item| item.contains("FAIL:")));

        let raw = "error: boom\nerror: boom\nerror: boom\n";
        let folded = "error: boom  (\u{00d7}3)\n";
        assert!(
            !fidelity_violations("cargo build", raw, folded, 1).is_empty(),
            "a fold without a pointer drops the copies"
        );
        let with_pointer = format!("{folded}raw: /tmp/x bytes=3 lines=3 exit=1\n");
        let violations = fidelity_violations("cargo build", raw, &with_pointer, 1);
        assert!(violations.is_empty(), "{violations:?}");
    }

    #[test]
    fn extra_turns_and_a_cache_fracture_fail() {
        let raw = Usage {
            uncached_input: 100,
            cache_read: 900,
            cache_write: 10,
            output: 20,
            turns: 3,
        };
        let more_turns = Usage { turns: 4, ..raw };
        assert_eq!(compare_usage(raw, more_turns), UsageVerdict::MoreTurns);
        let fracture = Usage {
            uncached_input: 400,
            cache_read: 100,
            turns: 3,
            ..raw
        };
        assert_eq!(compare_usage(raw, fracture), UsageVerdict::CacheFracture);
        let cheaper = Usage {
            uncached_input: 40,
            cache_read: 900,
            turns: 3,
            ..raw
        };
        assert_eq!(compare_usage(raw, cheaper), UsageVerdict::Ok);
    }
}
