//! Ordered filter stages. Stages call `budget` for caps and dedup; they do not
//! reimplement that engine. A stage cannot read the environment, the clock, or
//! the filesystem.

use crate::ansi::strip_ansi;
use crate::budget::{self, Budget, DedupMode};
use crate::filters::Filter;
use crate::strategies::{self, Candidate, Ctx, Fidelity};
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
    },
    Keep {
        patterns: Vec<Regex>,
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
    },
    Budget(Budget),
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
            Stage::Budget(_) => "budget",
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
        Stage::Drop { patterns } => {
            changed(select_lines(text, ctx.exit_code, true, patterns), text)
        }
        Stage::Keep { patterns } => {
            changed(select_lines(text, ctx.exit_code, false, patterns), text)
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
        } => changed(
            short_circuit(text, ctx, filter, when, unless.as_ref(), emit, *exit),
            text,
        ),
        Stage::Budget(budget) => changed(budget::apply(text, budget, ctx.exit_code), text),
        Stage::Strategy { name } => {
            let candidate = strategies::apply_named(filter, name, text, ctx);
            let lossy = candidate.text != text && candidate.fidelity != Fidelity::Lossless;
            (candidate.text, lossy)
        }
    }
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
