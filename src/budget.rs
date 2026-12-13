//! Failure-first output budget. Reserved lines bypass the caps. Anything the
//! budget omits or folds is lossy; callers still run that text through the
//! never-worse, empty-failure, and pointer-cost rails.

use regex::Regex;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

const DIFF_CHANGED_PER_FILE: usize = 150;
const DIFF_TOTAL_DEFAULT: usize = 800;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    #[serde(default)]
    pub max_lines: Option<u32>,
    #[serde(default)]
    pub max_bytes: Option<u32>,
    #[serde(default)]
    pub head: Option<u32>,
    #[serde(default)]
    pub tail: Option<u32>,
    #[serde(default)]
    pub context: Option<u32>,
    #[serde(default)]
    pub max_line_len: Option<u32>,
    #[serde(default)]
    pub dedup: Option<DedupMode>,
    #[serde(default)]
    pub dedup_min: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DedupMode {
    #[default]
    Off,
    Consecutive,
    Global,
}

/// Every category. Callers reserve these lines on a non-zero exit.
pub fn is_must_keep(line: &str) -> bool {
    FILE_LINE.is_match(line)
        || failure_marker(line)
        || summary_line(line)
        || SECURITY.is_match(line)
        || identifier(line)
}

/// Failure and security lines stay reserved on exit 0. `file:line`, summaries,
/// and identifiers do not, so a successful `rg` listing can still be capped.
pub fn is_error_class(line: &str) -> bool {
    failure_marker(line) || SECURITY.is_match(line)
}

pub fn effective(strategy: &str, configured: Option<&Budget>, loosen: u8) -> Option<Budget> {
    let base = builtin(strategy);
    let merged = match (base, configured) {
        (None, None) => return None,
        (Some(base), None) => base,
        (None, Some(over)) => over.clone(),
        (Some(base), Some(over)) => Budget {
            max_lines: over.max_lines.or(base.max_lines),
            max_bytes: over.max_bytes.or(base.max_bytes),
            head: over.head.or(base.head),
            tail: over.tail.or(base.tail),
            context: over.context.or(base.context),
            max_line_len: over.max_line_len.or(base.max_line_len),
            dedup: over.dedup.or(base.dedup),
            dedup_min: over.dedup_min.or(base.dedup_min),
        },
    };
    if loosen == 1 {
        Some(loosen_line_caps(&merged))
    } else {
        Some(merged)
    }
}

pub(crate) fn loosen_line_caps(budget: &Budget) -> Budget {
    let mut budget = budget.clone();
    budget.max_lines = budget.max_lines.map(|value| value.saturating_mul(2));
    budget.head = budget.head.map(|value| value.saturating_mul(2));
    budget.tail = budget.tail.map(|value| value.saturating_mul(2));
    budget
}

pub fn apply(text: &str, budget: &Budget, exit_code: i32) -> String {
    apply_with_fit(text, budget, exit_code, false)
}

/// For built-in search, head and tail are fallback selections when the listing exceeds a cap.
pub(crate) fn apply_search(text: &str, budget: &Budget, exit_code: i32) -> String {
    apply_with_fit(text, budget, exit_code, true)
}

fn apply_with_fit(text: &str, budget: &Budget, exit_code: i32, keep_all_if_fit: bool) -> String {
    if text.is_empty() {
        return String::new();
    }
    let parts = split(text);
    if parts.lines.is_empty() {
        return text.to_string();
    }
    let reserved = reserved_mask(&parts.lines, exit_code);
    let keep = if keep_all_if_fit && all_lines_fit(&parts.lines, &reserved, budget) {
        vec![true; parts.lines.len()]
    } else {
        select(&parts.lines, &reserved, budget, exit_code)
    };
    let mut slots = slots_from(&parts.lines, &keep, &reserved, budget);
    dedup_slots(&mut slots, &reserved, budget);
    assemble(&parts, &slots, text, " lines omitted")
}

fn all_lines_fit(lines: &[&str], reserved: &[bool], budget: &Budget) -> bool {
    if unlimited(budget.max_lines).is_some_and(|cap| lines.len() > cap) {
        return false;
    }
    !unlimited(budget.max_bytes).is_some_and(|cap| {
        lines
            .iter()
            .zip(reserved)
            .filter(|(_, reserved)| !**reserved)
            .map(|(line, _)| line.len())
            .sum::<usize>()
            > cap
    })
}

/// Hunk-aware diff budget. File and hunk headers stay. At most 150 changed
/// lines per file are kept, with `context` unchanged neighbours, until the
/// total line cap. Inputs under both caps are returned unchanged.
pub fn apply_diff(text: &str, budget: &Budget, exit_code: i32) -> String {
    if text.is_empty() {
        return String::new();
    }
    let parts = split(text);
    if parts.lines.is_empty() {
        return text.to_string();
    }
    let total_cap = diff_total_cap(budget);
    let context_n = budget.context.unwrap_or(1) as usize;
    if under_diff_caps(&parts.lines, total_cap) {
        return text.to_string();
    }
    let mut optional = first_changed(&parts.lines, exit_code);
    let forced = forced_mask(&parts.lines, exit_code);
    let mut previous = usize::MAX;
    loop {
        let keep = diff_keep(&parts.lines, &optional, &forced, context_n);
        let mut slots = slots_from(&parts.lines, &keep, &forced, budget);
        dedup_slots(&mut slots, &forced, budget);
        let rendered = assemble(&parts, &slots, text, " lines omitted in hunk");
        let count = rendered.lines().count();
        if count <= total_cap || count >= previous {
            return rendered;
        }
        previous = count;
        match optional.iter().rposition(|flag| *flag) {
            Some(index) => optional[index] = false,
            None => return rendered,
        }
    }
}

pub(crate) fn diff_total_cap(budget: &Budget) -> usize {
    match budget.max_lines {
        None => DIFF_TOTAL_DEFAULT,
        Some(0) => usize::MAX,
        Some(value) => value as usize,
    }
}

fn builtin(strategy: &str) -> Option<Budget> {
    match strategy {
        "grep" => Some(Budget {
            max_lines: Some(200),
            head: Some(120),
            tail: Some(40),
            context: Some(0),
            max_line_len: Some(300),
            dedup: Some(DedupMode::Consecutive),
            dedup_min: Some(3),
            ..Budget::default()
        }),
        "git-diff" => Some(Budget {
            max_lines: Some(DIFF_TOTAL_DEFAULT as u32),
            context: Some(1),
            ..Budget::default()
        }),
        "rust-test" | "go-test" | "pytest" | "node-test" | "compiler" | "pkg" => Some(Budget {
            max_lines: Some(400),
            head: Some(60),
            tail: Some(80),
            context: Some(2),
            dedup: Some(DedupMode::Global),
            dedup_min: Some(3),
            ..Budget::default()
        }),
        "git-log" | "git-status" | "linter" => Some(Budget {
            dedup: Some(DedupMode::Consecutive),
            dedup_min: Some(3),
            ..Budget::default()
        }),
        _ => None,
    }
}

fn reserved_line(line: &str, exit_code: i32) -> bool {
    if exit_code != 0 {
        is_must_keep(line)
    } else {
        is_error_class(line)
    }
}

fn failure_marker(line: &str) -> bool {
    line.contains("panicked at")
        || (line.contains("assertion") && !MINITEST_TIMING.is_match(line))
        || line.contains("AssertionError")
        || line.contains("Traceback")
        || line.contains("FAILED")
        || FAIL_WORD.is_match(line)
        || ERROR_START.is_match(line)
        || line.starts_with("E  ")
        || line.contains("--- FAIL:")
        || line.contains('✖')
        || line.contains("fatal:")
        || line.contains("Exception")
}

fn summary_line(line: &str) -> bool {
    line.contains("test result:")
        || line.contains("Tests:")
        || RAN_TESTS.is_match(line)
        || PASSED_FAILED.is_match(line)
}

fn identifier(line: &str) -> bool {
    if UUID.is_match(line) || TICKET.is_match(line) {
        return true;
    }
    HEX.find_iter(line).any(|matched| {
        let prev = matched
            .start()
            .checked_sub(1)
            .and_then(|index| line.as_bytes().get(index).copied());
        // `dir/abcdef0` and `name-abcdef0` are path fragments, not a SHA an
        // agent copies as its own token. Standalone tokens still match.
        !matches!(prev, Some(b'/' | b'-' | b'.' | b'_'))
    })
}

fn reserved_mask(lines: &[&str], exit_code: i32) -> Vec<bool> {
    lines
        .iter()
        .map(|line| reserved_line(line, exit_code))
        .collect()
}

fn select(lines: &[&str], reserved: &[bool], budget: &Budget, exit_code: i32) -> Vec<bool> {
    let n = lines.len();
    let context_n = budget.context.unwrap_or(0) as usize;
    let mut context = vec![false; n];
    if context_n > 0 {
        for (index, is_reserved) in reserved.iter().enumerate() {
            if !is_reserved {
                continue;
            }
            let start = index.saturating_sub(context_n);
            let end = (index + context_n + 1).min(n);
            for slot in &mut context[start..end] {
                *slot = true;
            }
        }
        for (slot, is_reserved) in context.iter_mut().zip(reserved) {
            if *is_reserved {
                *slot = false;
            }
        }
    }
    let union = reserved
        .iter()
        .zip(context.iter())
        .filter(|(is_reserved, is_context)| **is_reserved || **is_context)
        .count();
    let max_lines = unlimited(budget.max_lines);
    let mut keep = reserved.to_vec();
    let keep_all_context = match max_lines {
        None => true,
        Some(cap) => exit_code != 0 || union <= cap,
    };
    if keep_all_context {
        for (index, is_context) in context.iter().enumerate() {
            if *is_context {
                keep[index] = true;
            }
        }
    } else if let Some(cap) = max_lines {
        let mut slots = cap.saturating_sub(reserved.iter().filter(|flag| **flag).count());
        for dist in 1..=context_n {
            if slots == 0 {
                break;
            }
            for index in 0..n {
                if slots == 0 {
                    break;
                }
                if !context[index] || keep[index] {
                    continue;
                }
                if nearest_reserved(index, reserved) == dist {
                    keep[index] = true;
                    slots -= 1;
                }
            }
        }
    }
    fill_ends(lines, reserved, &mut keep, budget, max_lines);
    keep
}

fn fill_ends(
    lines: &[&str],
    reserved: &[bool],
    keep: &mut [bool],
    budget: &Budget,
    max_lines: Option<usize>,
) {
    let max_bytes = unlimited(budget.max_bytes);
    if max_lines.is_none() && max_bytes.is_none() {
        keep.fill(true);
        return;
    }
    let mut used = bytes_used(lines, reserved, keep);
    let mut remaining = max_lines
        .map(|cap| cap.saturating_sub(keep.iter().filter(|flag| **flag).count()))
        .unwrap_or(usize::MAX);
    if max_lines.is_none() {
        for index in 0..lines.len() {
            if keep[index] {
                continue;
            }
            if !fits(used, lines[index], max_bytes) {
                continue;
            }
            keep[index] = true;
            used += lines[index].len();
        }
        return;
    }
    let (head, tail) = ends(budget, max_lines);
    let free: Vec<usize> = (0..lines.len()).filter(|&index| !keep[index]).collect();
    for index in free.iter().copied().take(head) {
        if remaining == 0 || !fits(used, lines[index], max_bytes) {
            break;
        }
        keep[index] = true;
        used += lines[index].len();
        remaining -= 1;
    }
    let tail_slots: Vec<usize> = free
        .iter()
        .rev()
        .copied()
        .filter(|index| !keep[*index])
        .take(tail)
        .collect();
    for index in tail_slots {
        if remaining == 0 || !fits(used, lines[index], max_bytes) {
            break;
        }
        keep[index] = true;
        used += lines[index].len();
        remaining -= 1;
    }
}

fn ends(budget: &Budget, max_lines: Option<usize>) -> (usize, usize) {
    match (budget.head, budget.tail, max_lines) {
        (None, None, Some(cap)) => (cap, 0),
        (head, tail, _) => (head.unwrap_or(0) as usize, tail.unwrap_or(0) as usize),
    }
}

fn unlimited(value: Option<u32>) -> Option<usize> {
    match value {
        None | Some(0) => None,
        Some(value) => Some(value as usize),
    }
}

fn bytes_used(lines: &[&str], reserved: &[bool], keep: &[bool]) -> usize {
    lines
        .iter()
        .enumerate()
        .filter(|(index, _)| keep[*index] && !reserved[*index])
        .map(|(_, line)| line.len())
        .sum()
}

fn fits(used: usize, line: &str, max_bytes: Option<usize>) -> bool {
    match max_bytes {
        None => true,
        Some(limit) => used.saturating_add(line.len()) <= limit,
    }
}

fn nearest_reserved(index: usize, reserved: &[bool]) -> usize {
    reserved
        .iter()
        .enumerate()
        .filter(|(_, flag)| **flag)
        .map(|(other, _)| index.abs_diff(other))
        .min()
        .unwrap_or(usize::MAX)
}

pub(crate) fn under_diff_caps(lines: &[&str], total_cap: usize) -> bool {
    lines.len() <= total_cap
        && changed_per_file(lines)
            .iter()
            .all(|count| *count <= DIFF_CHANGED_PER_FILE)
}

fn changed_per_file(lines: &[&str]) -> Vec<usize> {
    let mut counts = Vec::new();
    let mut current = 0usize;
    let mut started = false;
    for line in lines {
        if line.starts_with("diff --git") {
            if started {
                counts.push(current);
            }
            started = true;
            current = 0;
            continue;
        }
        if is_changed(line) {
            started = true;
            current += 1;
        }
    }
    if started {
        counts.push(current);
    }
    counts
}

fn first_changed(lines: &[&str], exit_code: i32) -> Vec<bool> {
    let mut out = vec![false; lines.len()];
    let mut kept = 0usize;
    for (index, line) in lines.iter().enumerate() {
        if line.starts_with("diff --git") {
            kept = 0;
            continue;
        }
        if !is_changed(line) || reserved_line(line, exit_code) {
            continue;
        }
        if kept < DIFF_CHANGED_PER_FILE {
            out[index] = true;
            kept += 1;
        }
    }
    out
}

fn forced_mask(lines: &[&str], exit_code: i32) -> Vec<bool> {
    lines
        .iter()
        .map(|line| is_header(line) || reserved_line(line, exit_code))
        .collect()
}

fn diff_keep(lines: &[&str], optional: &[bool], forced: &[bool], context_n: usize) -> Vec<bool> {
    let mut keep = forced.to_vec();
    for (index, flag) in optional.iter().enumerate() {
        if *flag {
            keep[index] = true;
        }
    }
    if context_n == 0 {
        return keep;
    }
    let n = lines.len();
    let anchors: Vec<usize> = (0..n)
        .filter(|&index| keep[index] && is_changed(lines[index]))
        .collect();
    for anchor in anchors {
        let start = anchor.saturating_sub(context_n);
        let end = (anchor + context_n + 1).min(n);
        for index in start..end {
            if is_context_line(lines[index]) && same_file(lines, anchor, index) {
                keep[index] = true;
            }
        }
    }
    keep
}

fn same_file(lines: &[&str], left: usize, right: usize) -> bool {
    let (lo, hi) = if left < right {
        (left, right)
    } else {
        (right, left)
    };
    !lines[lo + 1..=hi]
        .iter()
        .any(|line| line.starts_with("diff --git"))
}

fn is_header(line: &str) -> bool {
    line.starts_with("diff --git")
        || line.starts_with("index ")
        || line.starts_with("---")
        || line.starts_with("+++")
        || line.starts_with("@@")
        || line.starts_with("old mode ")
        || line.starts_with("new mode ")
        || line.starts_with("new file mode ")
        || line.starts_with("deleted file mode ")
        || line.starts_with("similarity index ")
        || line.starts_with("rename from ")
        || line.starts_with("rename to ")
        || line.starts_with("Binary files ")
        || line.starts_with("\\ No newline")
}

fn is_changed(line: &str) -> bool {
    (line.starts_with('+') || line.starts_with('-'))
        && !line.starts_with("+++")
        && !line.starts_with("---")
}

fn is_context_line(line: &str) -> bool {
    line.starts_with(' ')
}

enum Slot {
    Drop,
    Fold,
    Line(String),
}

fn slots_from(lines: &[&str], keep: &[bool], reserved: &[bool], budget: &Budget) -> Vec<Slot> {
    let limit = unlimited(budget.max_line_len);
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if !keep[index] {
                return Slot::Drop;
            }
            let text = if reserved[index] {
                (*line).to_string()
            } else if let Some(limit) = limit {
                truncate_line(line, limit)
            } else {
                (*line).to_string()
            };
            Slot::Line(text)
        })
        .collect()
}

fn truncate_line(line: &str, max_chars: usize) -> String {
    let count = line.chars().count();
    if count <= max_chars {
        return line.to_string();
    }
    let kept: String = line.chars().take(max_chars).collect();
    format!("{kept}\u{2026}[+{} chars]", count - max_chars)
}

fn dedup_slots(slots: &mut [Slot], reserved: &[bool], budget: &Budget) {
    let mode = budget.dedup.unwrap_or(DedupMode::Off);
    if mode == DedupMode::Off {
        return;
    }
    let min = match budget.dedup_min {
        None | Some(0) => 3,
        Some(value) => value as usize,
    };
    match mode {
        DedupMode::Off => {}
        DedupMode::Consecutive => fold_consecutive(slots, min, |_| true),
        DedupMode::Global => {
            fold_global(slots, reserved, min);
            fold_consecutive(slots, min, |index| reserved[index]);
        }
    }
}

fn fold_consecutive(slots: &mut [Slot], min: usize, allow: impl Fn(usize) -> bool) {
    let n = slots.len();
    let mut index = 0;
    while index < n {
        if !allow(index) {
            index += 1;
            continue;
        }
        let Some(text) = slot_text(&slots[index]).map(str::to_string) else {
            index += 1;
            continue;
        };
        // Blank lines separate sections. Folding them into `  (×N)` removes that
        // structure and changes small failure fixtures.
        if text.trim().is_empty() {
            index += 1;
            continue;
        }
        let mut end = index + 1;
        while end < n && allow(end) {
            match slot_text(&slots[end]) {
                Some(next) if next == text => end += 1,
                _ => break,
            }
        }
        let run = end - index;
        if run >= min {
            slots[index] = Slot::Line(format!("{text}  (\u{00d7}{run})"));
            for slot in &mut slots[index + 1..end] {
                *slot = Slot::Fold;
            }
        }
        index = end;
    }
}

fn fold_global(slots: &mut [Slot], reserved: &[bool], min: usize) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (index, slot) in slots.iter().enumerate() {
        if reserved[index] {
            continue;
        }
        if let Some(text) = slot_text(slot) {
            if text.trim().is_empty() {
                continue;
            }
            *counts.entry(text.to_string()).or_insert(0) += 1;
        }
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for index in 0..slots.len() {
        if reserved[index] {
            continue;
        }
        let Some(text) = slot_text(&slots[index]).map(str::to_string) else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }
        let count = counts.get(&text).copied().unwrap_or(0);
        if count < min {
            continue;
        }
        if seen.insert(text.clone()) {
            slots[index] = Slot::Line(format!("{text}  (\u{00d7}{count})"));
        } else {
            slots[index] = Slot::Fold;
        }
    }
}

fn slot_text(slot: &Slot) -> Option<&str> {
    match slot {
        Slot::Line(text) => Some(text),
        Slot::Drop | Slot::Fold => None,
    }
}

pub(crate) struct Parts<'a> {
    pub lines: Vec<&'a str>,
    pub sep: &'a str,
    pub trailing: bool,
}

pub(crate) fn split(text: &str) -> Parts<'_> {
    let sep: &str = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing = text.ends_with(sep);
    let mut lines: Vec<&str> = text.split(sep).collect();
    if trailing {
        lines.pop();
    }
    if lines.len() == 1 && lines[0].is_empty() && !trailing {
        lines.clear();
    }
    Parts {
        lines,
        sep,
        trailing,
    }
}

pub(crate) fn render_selection(parts: &Parts<'_>, keep: &[bool], original: &str) -> String {
    let slots = slots_from(&parts.lines, keep, keep, &Budget::default());
    assemble(parts, &slots, original, " lines omitted")
}

fn assemble(parts: &Parts<'_>, slots: &[Slot], original: &str, marker_tail: &str) -> String {
    let unchanged = slots.iter().enumerate().all(|(index, slot)| match slot {
        Slot::Line(text) => parts.lines.get(index).is_some_and(|line| text == line),
        Slot::Drop | Slot::Fold => false,
    });
    if unchanged {
        return original.to_string();
    }
    let mut out = Vec::new();
    let mut dropped = 0usize;
    for slot in slots {
        match slot {
            Slot::Drop => dropped += 1,
            Slot::Fold => {}
            Slot::Line(text) => {
                if dropped > 0 {
                    out.push(format!("\u{2026} [{dropped}{marker_tail}]"));
                    dropped = 0;
                }
                out.push(text.clone());
            }
        }
    }
    if dropped > 0 {
        out.push(format!("\u{2026} [{dropped}{marker_tail}]"));
    }
    join(&out, parts.sep, parts.trailing)
}

fn join(lines: &[String], sep: &str, trailing: bool) -> String {
    if lines.is_empty() {
        return if trailing {
            sep.to_string()
        } else {
            String::new()
        };
    }
    let mut out = lines.join(sep);
    if trailing {
        out.push_str(sep);
    }
    out
}

static FILE_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[\w./\\-]+\.[A-Za-z0-9]{1,6}:\d+(?::\d+)?\b").unwrap());
static FAIL_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bFAIL\b").unwrap());
static MINITEST_TIMING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^Finished in [0-9]+(?:\.[0-9]+)?s, [0-9]+(?:\.[0-9]+)? runs/s, [0-9]+(?:\.[0-9]+)? assertions/s\.$",
    )
    .unwrap()
});
static ERROR_START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[ \t]*error\b").unwrap());
static RAN_TESTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Ran \d+ tests").unwrap());
static PASSED_FAILED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b\d+ (?:passed|failed)\b").unwrap());
static SECURITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:vulnerab\w*|CVE-\d{4}-\d+|security|secret|credential)\b").unwrap()
});
static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[0-9a-fA-F]{7,40}\b").unwrap());
static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b")
        .unwrap()
});
static TICKET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[A-Z][A-Z0-9]+-\d+\b").unwrap());
