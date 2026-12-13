//! Opt-in assertion preservation for the default Jest failure reporter.

use crate::ansi::strip_ansi;
use crate::budget::{self, Budget};
use regex::Regex;
use std::sync::LazyLock;

const MAX_PREVIEW_BYTES: usize = 4_000;
static DIFF_HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[-+] (?:Expected|Received)\s+[-+] (\d+)\s*$").unwrap());
static SOURCE_FRAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^at (?:.+ \()?(.+):[0-9]+:[0-9]+\)?$").unwrap());
static SUITE_TIMING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r" \([0-9]+(?:\.[0-9]+)? s\)$").unwrap());
static SCALAR_PROPERTY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^"(?:[^"\\]|\\.)*": (?:"(?:[^"\\]|\\.)*"|-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?|true|false|null|undefined|NaN|-?Infinity),?$"#,
    )
    .unwrap()
});

pub(crate) fn enabled() -> bool {
    std::env::var("ESUNA_JEST_ASSERTIONS").as_deref() == Ok("1")
}

pub(crate) fn compact(text: &str, budget: &Budget) -> Option<String> {
    let original = budget::split(text);
    let plain = strip_ansi(text);
    let plain = budget::split(&plain);
    let lines = &plain.lines;
    let mut keep = vec![false; lines.len()];
    let mut suite = None;
    let mut suite_has_assertions = true;
    let mut found = false;

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(path) = line.strip_prefix("FAIL ") {
            if !suite_has_assertions {
                return None;
            }
            // Jest may append "(N s)" to a suite heading.
            suite = Some(SUITE_TIMING.replace(path.trim(), "").replace('\\', "/"));
            suite_has_assertions = false;
            keep[i] = true;
        } else if line.starts_with("PASS ") || line.starts_with("Test Suites:") {
            if !suite_has_assertions {
                return None;
            }
            suite = None;
        } else if line.starts_with("  ● ") {
            let path = suite.as_deref()?;
            let end = lines[i + 1..]
                .iter()
                .position(|line| boundary(line))
                .map_or(lines.len(), |next| i + 1 + next);
            if !mark_assertion(&lines[i..end], &mut keep[i..end], path) {
                return None;
            }
            suite_has_assertions = true;
            found = true;
            i = end;
            continue;
        }
        i += 1;
    }
    if !found || !suite_has_assertions {
        return None;
    }
    // Keep the post-drop body when it fits. Omission markers could otherwise
    // grow a short body and cause the size guard to restore dropped lines.
    if fits_preview(text, budget) {
        return Some(text.to_string());
    }
    for ((slot, plain), original) in keep.iter_mut().zip(lines).zip(&original.lines) {
        *slot |= budget::is_must_keep(plain)
            || budget::is_must_keep(original)
            || ["Test Suites:", "Snapshots:", "Time:"]
                .iter()
                .any(|prefix| plain.starts_with(prefix));
    }
    let preview = budget::render_selection(&original, &keep, text);

    // The full failure is safer when complete protected evidence cannot fit.
    Some(if fits_preview(&preview, budget) {
        preview
    } else {
        text.to_string()
    })
}

fn fits_preview(text: &str, budget: &Budget) -> bool {
    let max_bytes = budget
        .max_bytes
        .filter(|cap| *cap > 0)
        .map_or(MAX_PREVIEW_BYTES, |cap| {
            (cap as usize).min(MAX_PREVIEW_BYTES)
        });
    text.len() <= max_bytes
        && budget
            .max_lines
            .filter(|cap| *cap > 0)
            .map_or(true, |cap| text.lines().count() <= cap as usize)
}

fn boundary(line: &str) -> bool {
    ["  ● ", "FAIL ", "PASS ", "Test Suites:"]
        .iter()
        .any(|prefix| line.starts_with(prefix))
}

fn mark_assertion(lines: &[&str], keep: &mut [bool], suite: &str) -> bool {
    let suite = suite.trim_start_matches("./");
    let Some(frame) = lines.iter().position(|line| {
        SOURCE_FRAME
            .captures(line.trim())
            .and_then(|found| found.get(1))
            .is_some_and(|path| {
                let path = path.as_str().replace('\\', "/");
                let path = path.trim_start_matches("./");
                path == suite
                    || path
                        .strip_suffix(suite)
                        .is_some_and(|dir| dir.ends_with('/'))
            })
    }) else {
        return false;
    };
    let Some(anchor) = lines[1..frame].iter().position(|line| {
        let line = line.trim_start();
        line.starts_with("Expected: ") || line.starts_with("- Expected ")
    }) else {
        return false;
    };
    let anchor = anchor + 1;
    let details = &lines[anchor..frame];
    let selected = &mut keep[anchor..frame];
    let accepted = if details[0].trim_start().starts_with("Expected: ") {
        if !details[1..]
            .iter()
            .any(|line| line.trim_start().starts_with("Received: "))
        {
            return false;
        }
        // Jest can print either value across multiple physical lines.
        // Keep the whole assertion body through its frame.
        selected.fill(true);
        true
    } else {
        mark_diff(details, selected)
    };
    if accepted {
        keep[0] = true;
        keep[frame] = true;
        for i in 1..anchor {
            keep[i] = lines[i].trim_start().starts_with("expect(");
        }
    }
    accepted
}

fn mark_diff(lines: &[&str], keep: &mut [bool]) -> bool {
    let expected = lines[0].trim_start();
    let Some(received) = lines.get(1).map(|line| line.trim_start()) else {
        return false;
    };
    if !received.starts_with("+ Received ") {
        return false;
    }
    let count = |line| {
        DIFF_HEADER
            .captures(line)
            .and_then(|captures| captures[1].parse::<usize>().ok())
    };
    let (Some(expected), Some(received)) = (count(expected), count(received)) else {
        return false;
    };
    let mut counts = (0, 0);
    for (line, slot) in lines[2..].iter().zip(&mut keep[2..]) {
        let line = line.trim_start();
        if line.starts_with("- ") {
            counts.0 += 1;
            *slot = true;
        } else if line.starts_with("+ ") {
            counts.1 += 1;
            *slot = true;
        }
    }
    if (expected, received) != counts || counts.0 == 0 || counts.1 == 0 {
        return false;
    }
    if shallow_object_diff(&lines[2..]) {
        keep[..2].fill(true);
    } else {
        // Nesting and array indices depend on unchanged lines.
        keep.fill(true);
    }
    true
}

fn shallow_object_diff(lines: &[&str]) -> bool {
    let mut lines = lines
        .iter()
        .map(|line| line.trim())
        .skip_while(|line| line.is_empty());
    if lines.next() != Some("Object {") {
        return false;
    }
    for line in lines {
        if line == "}" {
            return true;
        }
        let line = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("+ "))
            .unwrap_or(line)
            .trim_start();
        if !SCALAR_PROPERTY.is_match(line) {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_colored_scalar_report_and_original_bytes() {
        let raw = concat!(
            "\u{1b}[31mFAIL\u{1b}[0m path/math.test.js\r\n",
            "  ● math › adds\r\n",
            "\r\n",
            "    Expected: \u{1b}[32m3\u{1b}[0m\r\n",
            "    Received: \u{1b}[31m2\u{1b}[0m\r\n",
            "\r\n",
            "       32 | // context\r\n",
            "      at Object.toBe (path/math.test.js:34:21)\r\n",
            "\r\n",
            "Tests:       1 failed, 1 total\r\n",
        );
        let preview = compact(raw, &Budget::default()).unwrap();
        assert!(preview.contains("Expected: \u{1b}[32m3\u{1b}[0m\r\n"));
        assert!(preview.contains("Received: \u{1b}[31m2\u{1b}[0m\r\n"));
        assert!(preview.contains("      at Object.toBe (path/math.test.js:34:21)\r\n"));
        assert!(preview.contains("Tests:       1 failed, 1 total\r\n"));
    }

    #[test]
    fn rejects_unsupported_or_ambiguous_reports() {
        let raw = "FAIL src/math.test.js\n  ● math › adds\n    arbitrary test reporter details\n      at Object.toBe (src/math.test.js:4:21)\n";
        assert!(compact(raw, &Budget::default()).is_none());
        let raw = "FAIL src/math.test.js\n  ● math › adds\n    Expected: 3\n    received value unavailable\n      at Object.toBe (src/math.test.js:4:21)\n";
        assert!(compact(raw, &Budget::default()).is_none());
        let raw = "FAIL src/math.test.js\n  ● math › adds\n    - Expected  - 2\n    + Received  + 1\n    -   3\n    +   2\n      at Object.toBe (src/math.test.js:4:21)\n";
        assert!(compact(raw, &Budget::default()).is_none());
    }

    #[test]
    fn keeps_full_response_when_diagnostics_cannot_fit() {
        let raw = "FAIL src/math.test.js\n  ● math › adds\n    Expected: 3\n    Received: 2\n      at Object.toBe (src/math.test.js:4:21)\n";
        let budget = Budget {
            max_lines: Some(4),
            ..Budget::default()
        };
        assert_eq!(compact(raw, &budget).as_deref(), Some(raw));
    }

    #[test]
    fn matches_root_and_space_containing_paths_without_dropping_the_timing() {
        for (suite, frame) in [
            ("./test.js", "test.js"),
            ("a b/test.js (5.123 s)", "a b/test.js"),
            ("./a b/test.js", "C:\\workspace\\a b\\test.js"),
        ] {
            let raw = format!(
                "FAIL {suite}\n  ● checks the path\n    Expected: 3\n    Received: 2\n      at Object.toBe ({frame}:4:21)\n"
            );
            let preview = compact(&raw, &Budget::default()).unwrap();
            assert!(preview.contains(&format!("FAIL {suite}\n")));
            assert!(preview.contains(&format!("({frame}:4:21)")));
        }
    }

    #[test]
    fn preserves_a_multiline_received_value_even_when_it_exceeds_the_budget() {
        let raw = format!(
            "FAIL src/test.js\n  ● scenario\n    Expected: 42\n    Received: \"part_0\n{}    part_end\"\n\n      at Object.toEqual (src/test.js:2:36)\n",
            "    continuation\n".repeat(45)
        );
        let budget = Budget {
            max_lines: Some(36),
            ..Budget::default()
        };
        assert_eq!(compact(&raw, &budget).as_deref(), Some(raw.as_str()));
    }

    #[test]
    fn keeps_nested_field_names_with_their_changed_values() {
        let diagnostic = concat!(
            "FAIL src/test.js\n  ● schedule\n    - Expected  - 2\n    + Received  + 2\n\n",
            "      Object {\n        \"billing\": Object {\n",
            "    -     \"schedule\": \"Monday\",\n    +     \"schedule\": \"Tuesday\",\n",
            "        },\n        \"shipping\": Object {\n",
            "    -     \"schedule\": \"Tuesday\",\n    +     \"schedule\": \"Monday\",\n",
            "        },\n      }\n\n      at Object.toEqual (src/test.js:5:36)\n",
            "Test Suites: 1 failed, 1 total\n",
        );
        let raw = format!("{diagnostic}{}", "Unrelated coverage detail\n".repeat(40));
        let budget = Budget {
            max_lines: Some(36),
            ..Budget::default()
        };
        let preview = compact(&raw, &budget).unwrap();
        assert!(preview.lines().count() <= 36);
        assert!(!preview.contains("Unrelated coverage detail"));
        assert!(preview.contains("\"billing\": Object {\n    -     \"schedule\": \"Monday\""));
        assert!(preview.contains("\"shipping\": Object {\n    -     \"schedule\": \"Tuesday\""));
    }
}
