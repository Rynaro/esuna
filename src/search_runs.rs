//! Opt-in previews for regular runs and distinct search matches.

use crate::budget::{self, Budget};
use aho_corasick::{AhoCorasick, BuildError};
use std::num::NonZeroU64;

mod sample;

const MIN_RUN: usize = 12;
const MAX_FIELDS: usize = 16;
const BODY_BYTES: usize = 3 * 1024;
pub(crate) const DISPLAY_BYTES: usize = 4 * 1024;

#[derive(Clone, Copy)]
enum Filename {
    Auto { single_input: bool },
    Show,
    Hide,
}

#[derive(Clone, Copy)]
pub(crate) struct Preview {
    filename: Filename,
    sample: bool,
}

pub(crate) enum FocusMatcher<'a> {
    Single(&'a str),
    Multiple(AhoCorasick),
}

impl<'a> FocusMatcher<'a> {
    pub(crate) fn new(literals: &[&'a str]) -> Result<Self, BuildError> {
        match literals {
            [single] => Ok(Self::Single(single)),
            _ => AhoCorasick::new(literals).map(Self::Multiple),
        }
    }

    fn matches(&self, payload: &str) -> bool {
        match self {
            Self::Single(literal) => payload.contains(literal),
            Self::Multiple(matcher) => matcher.is_match(payload),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Focus<'a> {
    filename: Filename,
    matcher: &'a FocusMatcher<'a>,
}

pub(crate) fn focus<'a>(argv: &[&str], matcher: &'a FocusMatcher<'_>) -> Option<Focus<'a>> {
    Some(Focus {
        filename: supported_format(argv)?,
        matcher,
    })
}

pub(crate) fn enabled(argv: &[&str]) -> Option<Preview> {
    let sample = match std::env::var("ESUNA_SEARCH_RUNS").as_deref() {
        Ok("1") => false,
        Ok("sample") => true,
        _ => return None,
    };
    Some(Preview {
        filename: supported_format(argv)?,
        sample,
    })
}

fn supported_format(argv: &[&str]) -> Option<Filename> {
    let configured = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    match argv.first() {
        Some(&"rg") if configured("RIPGREP_CONFIG_PATH") => return None,
        Some(&"grep") if configured("GREP_OPTIONS") => return None,
        _ => {}
    }
    numbered_format(argv)
}

fn numbered_format(argv: &[&str]) -> Option<Filename> {
    let (tool, args) = argv.split_first()?;
    if !matches!(*tool, "rg" | "grep") {
        return None;
    }
    let mut numbered = false;
    let mut filename = None;
    let mut operands = Vec::new();
    let mut options = true;
    for &arg in args {
        if !options || arg == "-" || !arg.starts_with('-') {
            operands.push(arg);
            continue;
        }
        match arg {
            "--" => options = false,
            "--line-number" => numbered = true,
            "--with-filename" => filename = Some(true),
            "--no-filename" => filename = Some(false),
            "--no-heading" | "--fixed-strings" | "--ignore-case" | "--smart-case"
            | "--case-sensitive" | "--word-regexp" | "--line-regexp" | "--color=never"
            | "--color=auto" | "--color=always" => {}
            arg if !arg.starts_with("--") => {
                for flag in arg[1..].bytes() {
                    match flag {
                        b'n' => numbered = true,
                        b'H' => filename = Some(true),
                        b'F' | b'i' | b'w' | b'x' => {}
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
    }
    if !numbered {
        return None;
    }
    // With filenames hidden, a boundary between files would be invisible.
    // Limit that format to an explicit single file or stdin operand.
    let single_input = matches!(operands.as_slice(), [_, file] if *file == "-" || std::path::Path::new(file).is_file());
    match filename {
        Some(true) => Some(Filename::Show),
        Some(false) if single_input => Some(Filename::Hide),
        Some(false) => None,
        None => Some(Filename::Auto { single_input }),
    }
}

pub(crate) fn preview(
    text: &str,
    limits: &Budget,
    preview: Preview,
    preview_limit: usize,
) -> Option<String> {
    compact(text, limits, preview.filename, preview_limit).or_else(|| {
        if preview.sample {
            sample::render(text, limits, preview.filename, preview_limit, None)
        } else {
            None
        }
    })
}

pub(crate) fn focused_preview(
    text: &str,
    limits: &Budget,
    focus: Focus<'_>,
    preview_limit: usize,
) -> Option<String> {
    sample::render(
        text,
        limits,
        focus.filename,
        preview_limit,
        Some(focus.matcher),
    )
}

fn compact(
    text: &str,
    limits: &Budget,
    filename: Filename,
    preview_limit: usize,
) -> Option<String> {
    let max_lines = limits.max_lines.filter(|cap| *cap != 0)? as usize;
    let parts = budget::split(text);
    if parts.lines.len() <= max_lines {
        return None;
    }
    let max_bytes = limits
        .max_bytes
        .filter(|cap| *cap != 0)
        .map_or(BODY_BYTES, |cap| BODY_BYTES.min(cap as usize))
        .min(preview_limit);
    let max_line_bytes = limits.max_line_len.filter(|cap| *cap != 0).unwrap_or(300) as usize;
    // When the command leaves file prefixes implicit, choose one format for
    // the entire listing and reject rows with another plausible line number.
    let show_filename = match filename {
        Filename::Show => true,
        Filename::Hide => false,
        Filename::Auto { single_input } => {
            !single_input || line_number(parts.lines[0].split_once(':')?.0).is_none()
        }
    };
    let check_ambiguous = show_filename || matches!(filename, Filename::Auto { .. });
    let mut rows = parts
        .lines
        .iter()
        .map(|line| Row::parse(line, show_filename, check_ambiguous, max_line_bytes))
        .peekable();
    let (mut offset, mut bytes) = (0, 0);
    let mut rendered = 0;
    let mut segments = Vec::new();
    while let Some(row) = rows.next() {
        let mut last = row?;
        let mut count = 1;
        let mut cadence = None;
        while let Some(Some(next)) = rows.peek().copied() {
            let Some(step) = last.transition(next) else {
                break;
            };
            if cadence.get_or_insert(step) != &step {
                break;
            }
            rows.next();
            last = next;
            count += 1;
        }
        let segment = &parts.lines[offset..offset + count];
        offset += count;
        segments.push(segment);
        if count >= MIN_RUN {
            rendered += 3;
            bytes += segment[0].len()
                + marker(count - 2).len()
                + segment[count - 1].len()
                + 3 * parts.sep.len();
        } else {
            rendered += count;
            bytes += segment
                .iter()
                .map(|line| line.len() + parts.sep.len())
                .sum::<usize>();
        }
        if rendered > max_lines || bytes > max_bytes {
            return None;
        }
    }
    let head_fold = segments.iter().position(|run| run.len() >= MIN_RUN)?;
    let tail_fold = segments.iter().rposition(|run| run.len() >= MIN_RUN)?;
    let (head, tail) = (segments[head_fold], segments[tail_fold]);
    // Spend spare bytes on real lines at both ends, after reserving every
    // transition, while always leaving at least one omitted match per run.
    let edge_fit = |lines: &[&str], reverse: bool, rows: usize| {
        let mut remaining = (max_bytes - bytes) / 2;
        let index = |i| if reverse { lines.len() - i - 2 } else { i + 1 };
        (0..rows.min((max_lines - rendered) / 2))
            .take_while(|&i| {
                let size = lines[index(i)].len() + parts.sep.len();
                if let Some(spare) = remaining.checked_sub(size) {
                    remaining = spare;
                    true
                } else {
                    false
                }
            })
            .count()
    };
    let edge_cap = |len: usize| (len - 3) / if head_fold == tail_fold { 2 } else { 1 };
    let (extra_head, extra_tail) = (
        edge_fit(head, false, edge_cap(head.len())),
        edge_fit(tail, true, edge_cap(tail.len())),
    );
    let mut body = String::new();
    let mut push = |line: &str| {
        body.push_str(line);
        body.push_str(parts.sep);
    };
    for (i, &segment) in segments.iter().enumerate() {
        if segment.len() < MIN_RUN {
            segment.iter().for_each(|line| push(line));
            continue;
        }
        let first = 1 + if i == head_fold { extra_head } else { 0 };
        let last = segment.len() - 1 - if i == tail_fold { extra_tail } else { 0 };
        segment[..first].iter().for_each(|line| push(line));
        push(&marker(last - first));
        segment[last..].iter().for_each(|line| push(line));
    }
    if !parts.trailing {
        body.truncate(body.len() - parts.sep.len());
    }
    Some(body)
}

fn marker(omitted: usize) -> String {
    format!("… [{omitted} lines omitted from consecutive matches]")
}

#[derive(Clone, Copy)]
struct Row<'a> {
    path: &'a str,
    number: u64,
    payload: &'a str,
    protected: bool,
}

impl<'a> Row<'a> {
    fn valid_text(raw: &str, max_len: usize) -> bool {
        raw.len() <= max_len && !raw.bytes().any(|b| b.is_ascii_control() && b != b'\t')
    }

    fn parse(
        raw: &'a str,
        show_filename: bool,
        check_ambiguous: bool,
        max_len: usize,
    ) -> Option<Self> {
        if !Self::valid_text(raw, max_len) {
            return None;
        }
        let (path, numbered) = if show_filename {
            let (path, numbered) = raw.split_once(':')?;
            if path.is_empty() || path.starts_with('…') || line_number(path).is_some() {
                return None;
            }
            (path, numbered)
        } else {
            ("", raw)
        };
        let (number, payload) = numbered.split_once(':')?;
        if check_ambiguous {
            let mut remainder = payload;
            while let Some((part, rest)) = remainder.split_once(':') {
                if line_number(part).is_some() {
                    return None;
                }
                remainder = rest;
            }
        }
        Some(Self {
            path,
            number: line_number(number)?,
            payload,
            protected: budget::is_error_class(raw) || budget::is_error_class(payload),
        })
    }

    fn transition(self, next: Self) -> Option<Step> {
        if self.protected || next.protected || self.path != next.path {
            return None;
        }
        Some(Step {
            source: positive_step(self.number, next.number)?,
            fields: payload_transition(self.payload, next.payload)?,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Step {
    source: NonZeroU64,
    fields: [u64; MAX_FIELDS],
}

fn line_number(text: &str) -> Option<u64> {
    if text.starts_with('0') || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Each field must stay byte-identical or advance by the same positive step
/// throughout a run. Match literal text between fields byte for byte.
fn payload_transition(mut first: &str, mut next: &str) -> Option<[u64; MAX_FIELDS]> {
    let mut steps = [0; MAX_FIELDS];
    for field in 0..=MAX_FIELDS {
        match (decimal_field(first), decimal_field(next)) {
            (None, None) => return (first == next).then_some(steps),
            (Some((head_a, a, rest_a)), Some((head_b, b, rest_b))) if head_a == head_b => {
                let step = steps.get_mut(field)?;
                if a != b {
                    *step = decimal_step(a, b)?.get();
                }
                first = rest_a;
                next = rest_b;
            }
            _ => return None,
        }
    }
    None
}

fn decimal_field(text: &str) -> Option<(&str, &str, &str)> {
    let start = text.bytes().position(|byte| byte.is_ascii_digit())?;
    let end = start
        + text.as_bytes()[start..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
    Some((&text[..start], &text[start..end], &text[end..]))
}

fn decimal_step(first: &str, next: &str) -> Option<NonZeroU64> {
    let padded = |text: &str| text.starts_with('0') && text.len() > 1;
    if (padded(first) || padded(next)) && (!padded(first) || first.len() != next.len()) {
        return None;
    }
    positive_step(first.parse().ok()?, next.parse().ok()?)
}

fn positive_step(first: u64, next: u64) -> Option<NonZeroU64> {
    NonZeroU64::new(next.checked_sub(first)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_prefers_the_regular_preview_when_it_fits() {
        let raw: String = (1..=400)
            .map(|i| format!("tasks.log:{i}:loaded task {i:05}\n"))
            .collect();
        let limits = budget::effective("grep", None, 0).unwrap();
        let regular = preview(
            &raw,
            &limits,
            Preview {
                filename: Filename::Show,
                sample: false,
            },
            BODY_BYTES,
        )
        .unwrap();
        assert!(regular.contains("lines omitted from consecutive matches"));
        let sample = preview(
            &raw,
            &limits,
            Preview {
                filename: Filename::Show,
                sample: true,
            },
            BODY_BYTES,
        );
        assert_eq!(sample, Some(regular));
    }

    #[test]
    fn decimal_fields_require_exact_literals_and_consistent_steps() {
        let mut steps = [0; MAX_FIELDS];
        (steps[0], steps[2]) = (5, 11);
        assert_eq!(
            payload_transition("réunion 009:200 (8)", "réunion 014:200 (19)"),
            Some(steps)
        );
        for (a, b) in [
            ("result 008", "result 0090"),
            ("result 8", "result 09"),
            ("result 99", "result 0100"),
            ("result 010", "result 10"),
            ("result 10", "result 4"),
            ("result 18446744073709551615", "result 0"),
            ("result 18446744073709551616", "result 18446744073709551617"),
            ("ready 9", "failed 10"),
        ] {
            assert_eq!(payload_transition(a, b), None, "{a:?} vs {b:?}");
        }
        let too_many = "token-7 ".repeat(MAX_FIELDS + 1);
        assert_eq!(payload_transition(&too_many, &too_many), None);
        assert_eq!(positive_step(100, 100), None);
        assert_eq!(positive_step(100, 99), None);
    }

    #[test]
    fn sparse_search_runs_keep_cadence_exceptions_and_resets() {
        let rows: Vec<_> = (1..=900)
            .map(|i| {
                let source = 3 * i + usize::from(i == 530);
                let job = 4 * i + if i == 460 { 7 } else { 0 };
                format!("jobs.log:{source}:job-{job:04} slot {} status 200", 7 * i)
            })
            .collect();
        let raw = format!("{}\n", rows.join("\n"));
        let limits = budget::effective("grep", None, 0).unwrap();
        let body = compact(&raw, &limits, Filename::Show, BODY_BYTES).unwrap();
        for i in [459, 460, 461, 529, 530, 531] {
            assert!(body.lines().any(|line| line == rows[i - 1]), "{body}");
        }
        assert!(!body.lines().any(|line| line == rows[160]));
        assert!(body.len() <= BODY_BYTES);
    }

    #[test]
    fn file_and_shape_boundaries_survive_compaction_with_exact_crlf() {
        let raw = (1..=850)
            .map(|i| {
                let file = if i < 450 {
                    "batch-2025.log"
                } else {
                    "batch-2026.log"
                };
                let state = if i == 555 { "pending?" } else { "pending" };
                format!("{file}:{i}:lot {} {state}\r\n", i + 10)
            })
            .collect::<String>();
        let limits = budget::effective("grep", None, 0).unwrap();
        let body = compact(&raw, &limits, Filename::Show, BODY_BYTES).unwrap();
        assert!(body.len() <= BODY_BYTES);
        assert!(body.ends_with("\r\n"));
        assert!(!body.replace("\r\n", "").contains('\n'));
        for line in [
            "batch-2025.log:449:lot 459 pending\r\n",
            "batch-2026.log:450:lot 460 pending\r\n",
            "batch-2026.log:555:lot 565 pending?\r\n",
        ] {
            assert!(body.contains(line), "{body}");
        }
    }

    #[test]
    fn unsupported_ambiguity_and_unstructured_matches_decline_compaction() {
        let limits = budget::effective("grep", None, 0).unwrap();
        for raw in [
            (1..=350)
                .map(|i| format!("log:{i}:name:1:match\n"))
                .collect::<String>(),
            (1..=350)
                .map(|i| format!("log:{i}:value {}\n", i * i))
                .collect(),
            (1..=350).map(|i| format!("{i}:match\n")).collect(),
        ] {
            assert!(compact(
                &raw,
                &limits,
                Filename::Auto {
                    single_input: false
                },
                BODY_BYTES
            )
            .is_none());
        }
        let stdin = (1..=350)
            .map(|i| format!("{i}:match {i}\n"))
            .collect::<String>();
        let mode = numbered_format(&["rg", "--no-filename", "-n", "match", "-"]).unwrap();
        assert!(compact(&stdin, &limits, mode, BODY_BYTES).is_some());
        assert!(numbered_format(&["rg", "-n", "--no-filename", "match", "a", "b"]).is_none());
        assert!(numbered_format(&["rg", "-nC", "1", "match"]).is_none());
        assert!(numbered_format(&["rg", "--", "-n", "a"]).is_none());
    }
}
