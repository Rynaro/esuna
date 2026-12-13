//! Ordered filter stages. Stages call `budget` for caps and dedup; they do not
//! reimplement that engine. A stage cannot read the environment, the clock, or
//! the filesystem.

use crate::ansi::strip_ansi;
use crate::budget::{self, Budget, DedupMode};
use crate::filters::Filter;
use crate::strategies::{self, Candidate, Ctx, Fidelity, PipeKind};
use regex::Regex;

pub(crate) const MAX_PATTERN_CHARS: usize = 2000;
pub(crate) const MAX_PATTERNS: usize = 64;
pub(crate) const MAX_STAGES: usize = 32;

#[derive(Clone, Debug)]
pub enum Stage {
    StripAnsi,
    Replace {
        pattern: Regex,
        with: String,
    },
    Drop {
        patterns: Vec<Regex>,
        /// When set, the stage runs only for this command exit code.
        exit: Option<i32>,
    },
    Keep {
        patterns: Vec<Regex>,
        /// When set, the stage runs only for this command exit code.
        exit: Option<i32>,
    },
    Dedup {
        mode: DedupMode,
        min: u32,
    },
    ShortCircuit {
        when: Regex,
        unless: Option<Regex>,
        emit: String,
        exit: i32,
        /// When set, the stage runs only if the command matches.
        command: Option<Regex>,
    },
    Budget {
        limits: Budget,
        /// When set, inputs of at most this many lines stay byte-identical.
        min_lines: Option<u32>,
    },
    ContextTrim {
        keep_context: u32,
        min_lines: u32,
    },
    GroupPaths {
        min_lines: u32,
    },
    Strategy {
        name: String,
    },
}

impl Stage {
    pub fn kind(&self) -> &'static str {
        match self {
            Stage::StripAnsi => "strip_ansi",
            Stage::Replace { .. } => "replace",
            Stage::Drop { .. } => "drop",
            Stage::Keep { .. } => "keep",
            Stage::Dedup { .. } => "dedup",
            Stage::ShortCircuit { .. } => "short_circuit",
            Stage::Budget { .. } => "budget",
            Stage::ContextTrim { .. } => "context_trim",
            Stage::GroupPaths { .. } => "group_paths",
            Stage::Strategy { .. } => "strategy",
        }
    }
}

pub(crate) fn compile_regex(pattern: &str, multiline: bool) -> Result<Regex, String> {
    if pattern.chars().count() > MAX_PATTERN_CHARS {
        return Err(format!("pattern exceeds {MAX_PATTERN_CHARS} characters"));
    }
    let mut builder = regex::RegexBuilder::new(pattern);
    builder.size_limit(1 << 20);
    builder.dfa_size_limit(1 << 20);
    if multiline {
        builder.multi_line(true);
    }
    builder.build().map_err(|err| err.to_string())
}

pub(crate) fn run(filter: &Filter, raw: &str, ctx: &Ctx<'_>) -> Candidate {
    let mut text = raw.to_string();
    let mut lossy = false;
    for stage in &filter.stages {
        let (next, stage_lossy) = apply_stage(stage, &text, filter, ctx);
        if stage_lossy {
            lossy = true;
        }
        text = next;
    }
    Candidate {
        text,
        fidelity: if lossy {
            Fidelity::Lossy
        } else {
            Fidelity::Lossless
        },
    }
}

fn changed(next: String, previous: &str) -> (String, bool) {
    let lossy = next != previous;
    (next, lossy)
}

fn apply_stage(stage: &Stage, text: &str, filter: &Filter, ctx: &Ctx<'_>) -> (String, bool) {
    match stage {
        Stage::StripAnsi => (strip_ansi(text), false),
        Stage::Replace { pattern, with } => {
            changed(replace_lines(text, ctx.exit_code, pattern, with), text)
        }
        Stage::Drop { patterns, exit } => {
            if !exit_matches(*exit, ctx.exit_code) {
                (text.to_string(), false)
            } else {
                changed(select_lines(text, ctx.exit_code, true, patterns), text)
            }
        }
        Stage::Keep { patterns, exit } => {
            if !exit_matches(*exit, ctx.exit_code) {
                (text.to_string(), false)
            } else {
                changed(select_lines(text, ctx.exit_code, false, patterns), text)
            }
        }
        Stage::Dedup { mode, min } => {
            let budget = Budget {
                dedup: Some(*mode),
                dedup_min: Some(*min),
                ..Budget::default()
            };
            changed(budget::apply(text, &budget, ctx.exit_code), text)
        }
        Stage::ShortCircuit {
            when,
            unless,
            emit,
            exit,
            command,
        } => {
            if command
                .as_ref()
                .is_some_and(|pattern| !pattern.is_match(ctx.command))
            {
                (text.to_string(), false)
            } else {
                changed(
                    short_circuit(text, ctx, filter, when, unless.as_ref(), emit, *exit),
                    text,
                )
            }
        }
        Stage::Budget { limits, min_lines } => {
            let limits = if filter.loosen == 1 {
                budget::loosen_line_caps(limits)
            } else {
                limits.clone()
            };
            if min_lines.is_some_and(|min| line_count(text) <= min as usize) {
                (text.to_string(), false)
            } else {
                let jest_preview = (ctx.exit_code == 1
                    && ctx.pipe.is_none()
                    && filter.is_registered_builtin("filters/jest.toml", "jest")
                    && crate::jest_assertions::enabled()
                    && !ctx.command.contains("--reporters")
                    && !ctx.command.contains("--json"))
                .then(|| crate::jest_assertions::compact(text, &limits))
                .flatten();
                changed(
                    jest_preview.unwrap_or_else(|| budget::apply(text, &limits, ctx.exit_code)),
                    text,
                )
            }
        }
        Stage::ContextTrim {
            keep_context,
            min_lines,
        } => {
            if matches!(ctx.pipe, Some(PipeKind::Grep)) {
                (text.to_string(), false)
            } else {
                changed(context_trim(text, *keep_context, *min_lines), text)
            }
        }
        Stage::GroupPaths { min_lines } => changed(group_paths(text, *min_lines), text),
        Stage::Strategy { name } => {
            let candidate = strategies::apply_named(filter, name, text, ctx);
            let lossy = candidate.text != text && candidate.fidelity != Fidelity::Lossless;
            (candidate.text, lossy)
        }
    }
}

fn exit_matches(expected: Option<i32>, exit_code: i32) -> bool {
    match expected {
        Some(code) => code == exit_code,
        None => true,
    }
}

fn line_count(text: &str) -> usize {
    split_owned(text).lines.len()
}

fn short_circuit(
    text: &str,
    ctx: &Ctx<'_>,
    filter: &Filter,
    when: &Regex,
    unless: Option<&Regex>,
    emit: &str,
    exit: i32,
) -> String {
    if ctx.exit_code != exit {
        return text.to_string();
    }
    if ctx.exit_code != 0 && !filter.allow_failure_short_circuit {
        return text.to_string();
    }
    let Some(caps) = when.captures(text) else {
        return text.to_string();
    };
    if unless.is_some_and(|pattern| pattern.is_match(text)) {
        return text.to_string();
    }
    let capture = caps.get(1).map(|group| group.as_str()).unwrap_or("");
    format!("{}\n", emit.replace("{0}", capture))
}

fn replace_lines(text: &str, exit_code: i32, pattern: &Regex, with: &str) -> String {
    let parts = split_owned(text);
    let mut out = Vec::with_capacity(parts.lines.len());
    for line in &parts.lines {
        let next = pattern.replace_all(line, with).into_owned();
        if exit_code != 0 && budget::is_must_keep(line) && next != *line {
            out.push(line.clone());
        } else {
            out.push(next);
        }
    }
    join_lines(&out, &parts.sep, parts.trailing)
}

fn select_lines(text: &str, exit_code: i32, drop: bool, patterns: &[Regex]) -> String {
    let parts = split_owned(text);
    let mut out = Vec::with_capacity(parts.lines.len());
    for line in &parts.lines {
        let matched = patterns.iter().any(|pattern| pattern.is_match(line));
        let selected = if drop { !matched } else { matched };
        if selected || (exit_code != 0 && budget::is_must_keep(line)) {
            out.push(line.clone());
        }
    }
    join_lines(&out, &parts.sep, parts.trailing)
}

struct OwnedLines {
    sep: String,
    trailing: bool,
    lines: Vec<String>,
}

fn split_owned(text: &str) -> OwnedLines {
    if text.is_empty() {
        return OwnedLines {
            sep: "\n".to_string(),
            trailing: false,
            lines: Vec::new(),
        };
    }
    let sep = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing = text.ends_with(sep);
    let mut lines: Vec<String> = text.split(sep).map(str::to_string).collect();
    if trailing {
        lines.pop();
    }
    if lines.len() == 1 && lines[0].is_empty() && !trailing {
        lines.clear();
    }
    OwnedLines {
        sep: sep.to_string(),
        trailing,
        lines,
    }
}

fn context_trim(text: &str, keep_context: u32, min_lines: u32) -> String {
    let parts = split_owned(text);
    if parts.lines.len() <= min_lines as usize {
        return text.to_string();
    }
    let mut keep = vec![true; parts.lines.len()];
    let mut index = 0;
    while index < parts.lines.len() {
        if !parts.lines[index].starts_with("@@") {
            index += 1;
            continue;
        }
        let start = index + 1;
        let mut end = start;
        while end < parts.lines.len()
            && !parts.lines[end].starts_with("@@")
            && !parts.lines[end].starts_with("diff --git")
        {
            end += 1;
        }
        trim_hunk(
            &parts.lines[start..end],
            &mut keep[start..end],
            keep_context as usize,
        );
        index = end;
    }
    if keep.iter().all(|flag| *flag) {
        return text.to_string();
    }
    let kept: Vec<String> = parts
        .lines
        .into_iter()
        .zip(keep)
        .filter_map(|(line, flag)| flag.then_some(line))
        .collect();
    join_lines(&kept, &parts.sep, parts.trailing)
}

fn trim_hunk(lines: &[String], keep: &mut [bool], keep_context: usize) {
    let changed: Vec<bool> = lines.iter().map(|line| is_diff_change(line)).collect();
    let mut nearest = vec![usize::MAX; lines.len()];
    let mut last = None;
    for (index, flag) in changed.iter().enumerate() {
        if *flag {
            last = Some(index);
        }
        if let Some(at) = last {
            nearest[index] = index - at;
        }
    }
    last = None;
    for index in (0..lines.len()).rev() {
        if changed[index] {
            last = Some(index);
        }
        if let Some(at) = last {
            nearest[index] = nearest[index].min(at - index);
        }
    }
    for (index, line) in lines.iter().enumerate() {
        if diff_protected(line) || !line.starts_with(' ') {
            continue;
        }
        if nearest[index] != usize::MAX && nearest[index] > keep_context {
            keep[index] = false;
        }
    }
}

fn diff_protected(line: &str) -> bool {
    line.starts_with("diff --git")
        || line.starts_with("index ")
        || line.starts_with("---")
        || line.starts_with("+++")
        || line.starts_with("@@")
        || line.starts_with('+')
        || line.starts_with('-')
        || line.starts_with("\\ No newline")
}

fn is_diff_change(line: &str) -> bool {
    (line.starts_with('+') || line.starts_with('-'))
        && !line.starts_with("+++")
        && !line.starts_with("---")
}

fn group_paths(text: &str, min_lines: u32) -> String {
    let parts = split_owned(text);
    if parts.lines.len() <= min_lines as usize {
        return text.to_string();
    }
    let mut out = Vec::new();
    let mut index = 0;
    while index < parts.lines.len() {
        if path_parts(&parts.lines[index]).is_none() {
            out.push(parts.lines[index].clone());
            index += 1;
            continue;
        }
        let mut end = index + 1;
        while end < parts.lines.len() && path_parts(&parts.lines[end]).is_some() {
            end += 1;
        }
        let mut cursor = index;
        while cursor < end {
            let (dir, base) = path_parts(&parts.lines[cursor]).expect("path line");
            let mut bases = vec![base];
            let mut next = cursor + 1;
            while next < end {
                let Some((next_dir, next_base)) = path_parts(&parts.lines[next]) else {
                    break;
                };
                if next_dir != dir {
                    break;
                }
                bases.push(next_base);
                next += 1;
            }
            if bases.len() >= 3 {
                out.push(format!("{dir} ({}): {}", bases.len(), bases.join(", ")));
            } else {
                out.extend(parts.lines[cursor..next].iter().cloned());
            }
            cursor = next;
        }
        index = end;
    }
    join_lines(&out, &parts.sep, parts.trailing)
}

fn path_parts(line: &str) -> Option<(String, String)> {
    if line.is_empty() || line.ends_with('/') || line.starts_with([' ', '\t']) {
        return None;
    }
    if diag_prefix(line) {
        return None;
    }
    match line.rfind('/') {
        Some(index) => {
            let base = &line[index + 1..];
            if base.is_empty() {
                None
            } else {
                Some((format!("{}/", &line[..index]), base.to_string()))
            }
        }
        None => Some(("./".to_string(), line.to_string())),
    }
}

fn diag_prefix(line: &str) -> bool {
    const PREFIXES: [&str; 4] = ["find:", "error:", "fatal:", "warning:"];
    PREFIXES.iter().any(|prefix| {
        line.len() >= prefix.len()
            && line.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
    })
}

fn join_lines(lines: &[String], sep: &str, trailing: bool) -> String {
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
