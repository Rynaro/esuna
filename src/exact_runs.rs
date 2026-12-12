//! Reversible display summaries for consecutive generated lines.

use crate::budget::{self, Budget, Parts};
use regex::Regex;
use std::borrow::Cow;
use std::sync::LazyLock;

const MARKER_PREFIX: &str = "… [esuna ";
const MIN_RUN: usize = 12;
const NO_NEWLINE: &str = "\\ No newline at end of file";

pub fn file(text: &str, limits: &Budget, min_lines: usize) -> Option<String> {
    let parts = budget::split(text);
    if parts.lines.len() <= min_lines || !can_render(&parts) {
        return None;
    }
    // Keep the same navigation landmarks as the head/tail fallback.
    let head = (limits.head.unwrap_or(0) as usize).min(parts.lines.len());
    let tail = parts
        .lines
        .len()
        .saturating_sub(limits.tail.unwrap_or(0) as usize)
        .max(head);
    let mut out = Vec::new();
    for lines in [
        &parts.lines[..head],
        &parts.lines[head..tail],
        &parts.lines[tail..],
    ] {
        compact(lines, "", Some, &mut out);
    }
    let cap = limits.max_lines.filter(|cap| *cap != 0);
    if cap.is_some_and(|cap| out.len() > cap as usize) {
        return None;
    }
    render(&parts, &out)
}

pub fn plain_patch_command(command: &str) -> bool {
    let Some(argv) = crate::rewrite::invocation_argv(command) else {
        return false;
    };
    if argv.first().map(String::as_str) != Some("git")
        || !matches!(argv.get(1).map(String::as_str), Some("diff" | "show"))
    {
        return false;
    }
    // Keep explicitly requested alternate output formats on the existing path.
    argv.iter()
        .skip(2)
        .take_while(|arg| *arg != "--")
        .all(|arg| {
            let flag = arg.split_once('=').map_or(arg.as_str(), |(flag, _)| flag);
            !matches!(
                flag,
                "--word-diff"
                    | "--word-diff-regex"
                    | "--color-words"
                    | "--raw"
                    | "--patch-with-raw"
                    | "--numstat"
                    | "--name-only"
                    | "--name-status"
                    | "--stat"
                    | "--patch-with-stat"
                    | "--compact-summary"
                    | "--shortstat"
                    | "--dirstat"
                    | "--summary"
                    | "--binary"
                    | "--output"
                    | "--check"
                    | "--ext-diff"
                    | "--combined-all-paths"
                    | "--cc"
                    | "--format"
                    | "--pretty"
                    | "-c"
                    | "-z"
            )
        })
}

pub fn diff(text: &str, limits: &Budget) -> Option<String> {
    let parts = budget::split(text);
    let total_cap = budget::diff_total_cap(limits);
    if budget::under_diff_caps(&parts.lines, total_cap) || !can_render(&parts) {
        return None;
    }
    let lines = &parts.lines;
    let mut out = Vec::new();
    let mut index = 0;
    while let Some(&line) = lines.get(index) {
        out.push(Cow::Borrowed(line));
        index += 1;
        if line.starts_with("@@") {
            let end = index + hunk_len(line, &lines[index..])?;
            compact(&lines[index..end], " in hunk", changed_payload, &mut out);
            index = end;
        } else if changed_payload(line).is_some() || line == NO_NEWLINE {
            // A change outside a hunk indicates an unsupported or malformed patch.
            return None;
        }
    }
    let rendered: Vec<&str> = out.iter().map(Cow::as_ref).collect();
    if !budget::under_diff_caps(&rendered, total_cap) {
        return None;
    }
    render(&parts, &out)
}

fn changed_payload(line: &str) -> Option<&str> {
    if line.starts_with("+++") || line.starts_with("---") {
        return None;
    }
    line.strip_prefix(['+', '-'])
}

fn hunk_len(header: &str, lines: &[&str]) -> Option<usize> {
    static HUNK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^@@ -[0-9]+(?:,([0-9]+))? \+[0-9]+(?:,([0-9]+))? @@(?: |$)").unwrap()
    });
    let counts = HUNK.captures(header)?;
    let count = |group| {
        counts
            .get(group)
            .map_or(Some(1), |m| m.as_str().parse().ok())
    };
    let (mut old, mut new): (usize, usize) = (count(1)?, count(2)?);
    let mut index = 0;
    while old != 0 || new != 0 {
        let line = lines.get(index)?;
        match line.as_bytes().first()? {
            b'-' => old = old.checked_sub(1)?,
            b'+' => new = new.checked_sub(1)?,
            b' ' => {
                old = old.checked_sub(1)?;
                new = new.checked_sub(1)?;
            }
            _ => return None,
        }
        index += 1;
        if lines.get(index) == Some(&NO_NEWLINE) {
            index += 1;
        }
    }
    Some(index)
}

fn can_render(parts: &Parts<'_>) -> bool {
    // Mixing separators would make the represented line boundaries ambiguous.
    parts
        .lines
        .iter()
        .all(|line| !line.starts_with(MARKER_PREFIX) && !line.contains(['\r', '\n']))
}

fn render(parts: &Parts<'_>, out: &[Cow<'_, str>]) -> Option<String> {
    if out.len() >= parts.lines.len() {
        return None;
    }
    let mut text = out
        .iter()
        .map(Cow::as_ref)
        .collect::<Vec<_>>()
        .join(parts.sep);
    if parts.trailing {
        text.push_str(parts.sep);
    }
    Some(text)
}

fn compact<'a>(
    lines: &[&'a str],
    location: &str,
    payload: impl Fn(&'a str) -> Option<&'a str>,
    out: &mut Vec<Cow<'a, str>>,
) {
    let eligible = |line| {
        payload(line).is_some_and(|text| !text.trim().is_empty() && !budget::is_error_class(text))
    };
    let mut index = 0;
    while index < lines.len() {
        let first = lines[index];
        let mut end = index + 1;
        let mut pattern = None;
        if lines.len() - index >= MIN_RUN && eligible(first) {
            let second = lines[end];
            if first == second {
                while lines.get(end) == Some(&first) {
                    end += 1;
                }
            } else if eligible(second) {
                if let Some((decimal, mut value)) = Decimal::between(first, second) {
                    end += 1;
                    while let Some(next) = lines.get(end).and_then(|line| decimal.value(line)) {
                        if value.checked_add(1) != Some(next) || !eligible(lines[end]) {
                            break;
                        }
                        value = next;
                        end += 1;
                    }
                    pattern = Some((decimal, value));
                }
            }
        }
        let count = end - index;
        if count < MIN_RUN {
            // A short candidate may overlap another, longer run.
            out.push(Cow::Borrowed(first));
            index += 1;
            continue;
        }
        let last = lines[end - 1];
        let description = match pattern {
            Some((decimal, last)) => {
                let start = decimal
                    .value(first)
                    .expect("first line matches the decimal")
                    + 1;
                let stop = last - 1;
                let mut field = format!(
                    "decimal at byte offset {} = {start}..={stop}",
                    decimal.prefix.len()
                );
                if decimal.width != 0 {
                    field.push_str(&format!(" zero-padded to {}", decimal.width));
                }
                field
            }
            None => "repeat previous line".to_string(),
        };
        let interior = count - 2;
        out.push(Cow::Borrowed(first));
        out.push(Cow::Owned(format!(
            "{MARKER_PREFIX}{interior} lines omitted{location}: {description}]"
        )));
        out.push(Cow::Borrowed(last));
        index = end;
    }
}

struct Decimal<'a> {
    prefix: &'a str,
    suffix: &'a str,
    width: usize,
}

impl<'a> Decimal<'a> {
    fn between(first: &'a str, second: &str) -> Option<(Self, u64)> {
        let shared = first
            .bytes()
            .zip(second.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let bytes = first.as_bytes();
        let mut start = shared;
        while start > 0 && bytes[start - 1].is_ascii_digit() {
            start -= 1;
        }
        let len = bytes[start..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if len == 0 {
            return None;
        }
        let decimal = Self {
            prefix: &first[..start],
            suffix: &first[start + len..],
            width: if len > 1 && bytes[start] == b'0' {
                len
            } else {
                0
            },
        };
        let first = decimal.value(first)?;
        let second = decimal.value(second)?;
        (first.checked_add(1) == Some(second)).then_some((decimal, second))
    }

    fn value(&self, line: &str) -> Option<u64> {
        let digits = line.strip_prefix(self.prefix)?.strip_suffix(self.suffix)?;
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if self.width == 0 {
            if digits.len() > 1 && digits.starts_with('0') {
                return None;
            }
        } else if digits.len() != self.width {
            return None;
        }
        digits.parse().ok()
    }
}
