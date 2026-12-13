//! Optional exact-answer checks for Jest-shaped session fixtures.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Evidence {
    pub stream: Stream,
    assertions: Vec<Assertion>,
    max_bytes: Option<usize>,
    #[serde(default)]
    recover: bool,
}

#[derive(Copy, Clone, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Stream {
    Stdout,
    Stderr,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Assertion {
    test: String,
    expected: Vec<String>,
    received: Vec<String>,
    location: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AssertionEvidenceReport {
    pub required: usize,
    pub raw_first_view: usize,
    pub first_view: usize,
    pub after_recovery: usize,
    pub recovery_calls: usize,
    pub recovery_bytes: usize,
}

impl AssertionEvidenceReport {
    pub(crate) fn summary(self) -> String {
        format!(
            "assertion_evidence raw_first_view={}/{} first_view={}/{} after_recovery={}/{} recovery_calls={} recovery_bytes={}",
            self.raw_first_view,
            self.required,
            self.first_view,
            self.required,
            self.after_recovery,
            self.required,
            self.recovery_calls,
            self.recovery_bytes,
        )
    }
}

impl Evidence {
    pub(crate) fn score(
        &self,
        raw: &str,
        first: &str,
        archive: Option<&Path>,
    ) -> Result<AssertionEvidenceReport, String> {
        if self.assertions.is_empty() {
            return Err("assertion_evidence requires at least one assertion".into());
        }
        let unbounded = self.score_view(raw);
        for (i, (assertion, found)) in self.assertions.iter().zip(unbounded).enumerate() {
            let overlapping_labels = assertion
                .expected
                .iter()
                .any(|line| assertion.received.contains(line));
            if !found || overlapping_labels || self.assertions[..i].contains(assertion) {
                return Err(format!(
                    "assertion_evidence check {} does not match the original as a distinct assertion",
                    i + 1
                ));
            }
        }

        let raw_first = self.score_view(cap(raw, self.max_bytes));
        let visible = cap(first, self.max_bytes);
        let filtered = self.score_view(visible);
        let first_view = filtered.iter().filter(|&&found| found).count();
        let mut report = AssertionEvidenceReport {
            required: filtered.len(),
            raw_first_view: raw_first.iter().filter(|&&found| found).count(),
            first_view,
            after_recovery: first_view,
            recovery_calls: 0,
            recovery_bytes: 0,
        };
        if self.recover && first_view < report.required {
            if let Some(path) = archive.filter(|path| has_pointer(visible, path)) {
                let recovered = crate::recall::read_archive(path)?;
                report.recovery_calls = 1;
                report.recovery_bytes = recovered.len();
                let text = std::str::from_utf8(&recovered).map_err(|err| err.to_string())?;
                let details = self.score_view(cap(text, self.max_bytes));
                report.after_recovery = filtered
                    .into_iter()
                    .zip(details)
                    .filter(|(first, recalled)| *first || *recalled)
                    .count();
            }
        }
        Ok(report)
    }

    fn score_view(&self, view: &str) -> Vec<bool> {
        let plain = crate::ansi::strip_ansi(view);
        let lines: Vec<_> = plain.lines().collect();
        let mut groups = Vec::new();
        for (start, line) in lines.iter().enumerate() {
            if !line.trim_start().starts_with("● ") {
                continue;
            }
            let end = lines[start + 1..]
                .iter()
                .position(|line| {
                    let line = line.trim_start();
                    ["● ", "FAIL ", "PASS ", "Test Suites:"]
                        .iter()
                        .any(|prefix| line.starts_with(prefix))
                })
                .map_or(lines.len(), |next| start + next + 1);
            groups.push(&lines[start..end]);
        }
        self.assertions
            .iter()
            .map(|assertion| groups.iter().any(|lines| assertion.matches(lines)))
            .collect()
    }
}

impl Assertion {
    fn matches(&self, lines: &[&str]) -> bool {
        if self.expected.is_empty() || self.received.is_empty() || lines[0] != self.test {
            return false;
        }
        let Some(location) = lines
            .iter()
            .enumerate()
            .skip(1)
            .find_map(|(i, line)| (*line == self.location).then_some(i))
        else {
            return false;
        };
        let assertion = &lines[1..location];
        includes_in_order(assertion, &self.expected) && includes_in_order(assertion, &self.received)
    }
}

fn includes_in_order(lines: &[&str], required: &[String]) -> bool {
    let mut lines = lines.iter();
    required
        .iter()
        .all(|required| lines.any(|line| *line == required))
}

fn cap(text: &str, max: Option<usize>) -> &str {
    let Some(limit) = max.filter(|limit| *limit < text.len()) else {
        return text;
    };
    let end = text.as_bytes()[..limit]
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |i| i + 1);
    &text[..end]
}

fn has_pointer(text: &str, path: &Path) -> bool {
    let prefix = format!("raw: {} bytes=", path.display());
    text.lines().any(|line| line.starts_with(&prefix))
}
