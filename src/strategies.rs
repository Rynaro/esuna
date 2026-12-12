use crate::ansi::strip_ansi;
use crate::budget;
use crate::filters::Filter;
use crate::guard::never_worse;
use crate::recall;
use std::path::Path;

pub use crate::pipe::PipeKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fidelity {
    Lossless,
    Lossy,
}

pub struct Candidate {
    pub text: String,
    pub fidelity: Fidelity,
}

pub struct Ctx<'a> {
    pub command: &'a str,
    pub exit_code: i32,
    pub pipe: Option<PipeKind>,
    /// When false, [`present`] does not consult the collapse index.
    pub allow_collapse: bool,
    /// When set, collapse reads this file and does not use the process database path.
    pub history_db: Option<std::path::PathBuf>,
}

impl<'a> Ctx<'a> {
    pub fn new(command: &'a str, exit_code: i32) -> Self {
        Self {
            command,
            exit_code,
            pipe: None,
            allow_collapse: true,
            history_db: None,
        }
    }

    pub fn with_pipe(command: &'a str, exit_code: i32, pipe: PipeKind) -> Self {
        Self {
            command,
            exit_code,
            pipe: Some(pipe),
            allow_collapse: false,
            history_db: None,
        }
    }
}

pub struct Shown {
    pub text: String,
    pub archived: Option<std::path::PathBuf>,
    /// Set when `ctx.pipe` is present. The body stays free of this line so a
    /// downstream head/tail/grep cannot drop the archive pointer.
    pub pointer: Option<String>,
    /// Line count and last lines of the filtered body, before a collapse replacement.
    pub summary_tail: String,
}

pub fn apply(filter: &Filter, raw: &str, ctx: &Ctx<'_>) -> Candidate {
    if filter.loosen >= 2 {
        return Candidate {
            text: strip_ansi(raw),
            fidelity: Fidelity::Lossless,
        };
    }
    if !filter.stages.is_empty() {
        return crate::dsl::run(filter, raw, ctx);
    }
    apply_named(filter, &filter.strategy, raw, ctx)
}

pub(crate) fn apply_named(filter: &Filter, strategy: &str, raw: &str, ctx: &Ctx<'_>) -> Candidate {
    match strategy {
        "rust-test" => drop_lines(raw, rust_noise, filter, strategy, ctx),
        "go-test" => drop_lines(raw, go_noise, filter, strategy, ctx),
        "pytest" => drop_lines(raw, pytest_noise, filter, strategy, ctx),
        "node-test" => drop_lines(raw, node_noise, filter, strategy, ctx),
        "compiler" => drop_lines(raw, compiler_noise, filter, strategy, ctx),
        "linter" => finalize(linter(raw, filter, ctx), strategy, filter, ctx),
        "git-status" => finalize(git_status(raw), strategy, filter, ctx),
        "git-log" => finalize(git_log(raw, ctx.command), strategy, filter, ctx),
        "git-diff" => ansi_then(raw, filter, strategy, ctx, true),
        "grep" => ansi_then(raw, filter, strategy, ctx, false),
        "pkg" => drop_lines(raw, pkg_noise, filter, strategy, ctx),
        "lines" => lines_mode(raw, filter, strategy, ctx),
        _ => finalize(
            Candidate {
                text: raw.to_string(),
                fidelity: Fidelity::Lossless,
            },
            strategy,
            filter,
            ctx,
        ),
    }
}

/// A grep shaper must see every line. Budgeting is skipped there so the pipe
/// stays lossless; head and tail still receive the budgeted body.
fn budget_suppressed(ctx: &Ctx<'_>) -> bool {
    matches!(ctx.pipe, Some(PipeKind::Grep))
}

fn finalize(candidate: Candidate, strategy: &str, filter: &Filter, ctx: &Ctx<'_>) -> Candidate {
    if budget_suppressed(ctx) {
        return candidate;
    }
    let Some(limits) = budget::effective(strategy, filter.budget.as_ref(), filter.loosen) else {
        return candidate;
    };
    let text = if strategy == "git-diff" {
        budget::apply_diff(&candidate.text, &limits, ctx.exit_code)
    } else {
        budget::apply(&candidate.text, &limits, ctx.exit_code)
    };
    let fidelity = if text == candidate.text {
        candidate.fidelity
    } else {
        Fidelity::Lossy
    };
    Candidate { text, fidelity }
}

fn ansi_then(raw: &str, filter: &Filter, strategy: &str, ctx: &Ctx<'_>, diff: bool) -> Candidate {
    let stripped = strip_ansi(raw);
    if budget_suppressed(ctx) {
        return Candidate {
            text: stripped,
            fidelity: Fidelity::Lossless,
        };
    }
    let Some(limits) = budget::effective(strategy, filter.budget.as_ref(), filter.loosen) else {
        return Candidate {
            text: stripped,
            fidelity: Fidelity::Lossless,
        };
    };
    let text = if diff {
        budget::apply_diff(&stripped, &limits, ctx.exit_code)
    } else {
        budget::apply(&stripped, &limits, ctx.exit_code)
    };
    let fidelity = if text == stripped {
        Fidelity::Lossless
    } else {
        Fidelity::Lossy
    };
    Candidate { text, fidelity }
}

pub fn render_body(filter: &Filter, raw: &str, ctx: &Ctx<'_>) -> String {
    shown_body(filter, raw, ctx).0
}

pub(crate) fn preview(filter: &Filter, raw: &str, ctx: &Ctx<'_>) -> (String, Fidelity) {
    shown_body(filter, raw, ctx)
}

fn shown_body(filter: &Filter, raw: &str, ctx: &Ctx<'_>) -> (String, Fidelity) {
    let candidate = apply(filter, raw, ctx);
    if ctx.exit_code != 0 && candidate.text.trim().is_empty() && !raw.trim().is_empty() {
        return (raw.to_string(), Fidelity::Lossless);
    }
    (
        never_worse(raw, &candidate.text).to_string(),
        candidate.fidelity,
    )
}

pub fn present(filter: &Filter, raw: &str, ctx: &Ctx<'_>, recall_dir: Option<&Path>) -> Shown {
    let mut shown = present_filtered(filter, raw, ctx, recall_dir);
    let summary_tail = crate::collapse::encode_summary(&shown.text);
    if let Some(text) = crate::collapse::replace(filter.repeat_collapse, raw, ctx, &shown.text) {
        shown.text = text;
    }
    shown.summary_tail = summary_tail;
    shown
}

fn present_filtered(filter: &Filter, raw: &str, ctx: &Ctx<'_>, recall_dir: Option<&Path>) -> Shown {
    let (body, fidelity) = shown_body(filter, raw, ctx);
    if fidelity == Fidelity::Lossless || body == raw {
        return pack(body, None, None);
    }
    let Some(dir) = recall_dir else {
        return pack(raw.to_string(), None, None);
    };
    let Ok(stored) = recall::store_shown(dir, raw, &body, ctx.command, ctx.exit_code) else {
        return pack(raw.to_string(), None, None);
    };
    if let Some(hash) = recall::archive_hash(&stored.path) {
        let _ = recall::note_origin(dir, &hash, &filter.id);
    }
    let full = recall::pointer(&stored, ctx.exit_code);
    let Some(pointer) = pointer_that_fits(&body, &full, raw) else {
        return pack(raw.to_string(), None, None);
    };
    if ctx.pipe.is_some() {
        return pack(body, Some(stored.path), Some(pointer));
    }
    let shown = with_pointer(&body, &pointer);
    pack(shown, Some(stored.path), None)
}

fn pack(text: String, archived: Option<std::path::PathBuf>, pointer: Option<String>) -> Shown {
    Shown {
        text,
        archived,
        pointer,
        summary_tail: String::new(),
    }
}

/// Append `pointer`, which may include the query hint on a second line.
/// Callers count that extra line and may pass the raw line alone when the
/// hint would cost more than the shrink.
fn pointer_that_fits(body: &str, pointer: &str, raw: &str) -> Option<String> {
    let full = with_pointer(body, pointer);
    if crate::tokens::estimate_tokens(&full) <= crate::tokens::estimate_tokens(raw) {
        return Some(pointer.to_string());
    }
    if let Some((head, _)) = pointer.split_once('\n') {
        let trimmed = with_pointer(body, head);
        if crate::tokens::estimate_tokens(&trimmed) <= crate::tokens::estimate_tokens(raw) {
            return Some(head.to_string());
        }
    }
    None
}

fn with_pointer(body: &str, pointer: &str) -> String {
    let mut out = body.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(pointer);
    out.push('\n');
    out
}

fn drop_lines(
    raw: &str,
    noise: fn(&str) -> bool,
    filter: &Filter,
    strategy: &str,
    ctx: &Ctx<'_>,
) -> Candidate {
    let kept: Vec<&str> = raw.lines().filter(|line| !noise(line)).collect();
    finish(raw, kept, filter, strategy, ctx)
}

fn finish(raw: &str, kept: Vec<&str>, filter: &Filter, strategy: &str, ctx: &Ctx<'_>) -> Candidate {
    let collapsed = collapse(kept);
    if collapsed.is_empty() {
        if ctx.exit_code == 0 {
            let line = filter
                .ok_line
                .clone()
                .unwrap_or_else(|| format!("{}: ok", filter.tool));
            return finalize(
                Candidate {
                    text: format!("{line}\n"),
                    fidelity: Fidelity::Lossy,
                },
                strategy,
                filter,
                ctx,
            );
        }
        return finalize(
            Candidate {
                text: String::new(),
                fidelity: Fidelity::Lossy,
            },
            strategy,
            filter,
            ctx,
        );
    }
    let text = format!("{}\n", collapsed.join("\n"));
    let fidelity = if text == raw {
        Fidelity::Lossless
    } else {
        Fidelity::Lossy
    };
    finalize(Candidate { text, fidelity }, strategy, filter, ctx)
}

fn collapse(lines: Vec<&str>) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for line in lines {
        if line.trim().is_empty() && out.last().is_some_and(|prev| prev.trim().is_empty()) {
            continue;
        }
        out.push(line);
    }
    while out.first().is_some_and(|line| line.trim().is_empty()) {
        out.remove(0);
    }
    while out.last().is_some_and(|line| line.trim().is_empty()) {
        out.pop();
    }
    out
}

fn rust_noise(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("Compiling ")
        || trimmed.starts_with("Finished ")
        || trimmed.starts_with("Downloading ")
        || trimmed.starts_with("Downloaded ")
        || trimmed.starts_with("Running ")
        || trimmed.starts_with("Doc-tests ")
        || trimmed.starts_with("Checking ")
        || line.starts_with("running ")
        || (line.starts_with("test ") && line.ends_with("... ok"))
        || line.starts_with("For more information about this error")
}

fn go_noise(line: &str) -> bool {
    line.starts_with("=== RUN") || line.starts_with("--- PASS:")
}

fn pytest_noise(line: &str) -> bool {
    let progress = regex_progress(line);
    progress || (line.starts_with("===") && line.ends_with("==="))
}

fn regex_progress(line: &str) -> bool {
    let bytes = line.as_bytes();
    if bytes.is_empty()
        || !matches!(
            bytes[0],
            b'.' | b'F' | b'E' | b's' | b'x' | b'X' | b'p' | b'P'
        )
    {
        return false;
    }
    let mut i = 0;
    while i < bytes.len()
        && matches!(
            bytes[i],
            b'.' | b'F' | b'E' | b's' | b'x' | b'X' | b'p' | b'P'
        )
    {
        i += 1;
    }
    let rest = line[i..].trim();
    rest.is_empty() || (rest.starts_with('[') && rest.ends_with("%]"))
}

fn node_noise(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with('✔')
        || trimmed.starts_with('✓')
        || trimmed.starts_with("ℹ suites")
        || trimmed.starts_with("ℹ cancelled")
        || trimmed.starts_with("ℹ skipped")
        || trimmed.starts_with("ℹ todo")
        || trimmed.starts_with("ℹ duration_ms")
}

fn compiler_noise(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("Compiling ")
        || trimmed.starts_with("Finished ")
        || trimmed.starts_with("Downloading ")
        || trimmed.starts_with("Downloaded ")
        || trimmed.starts_with("Checking ")
        || line.starts_with("For more information about this error")
}

fn pkg_noise(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("npm timing")
        || trimmed.starts_with("npm http")
        || trimmed.starts_with("npm notice")
        || trimmed.contains("idealTree")
        || trimmed.contains("reify:")
}

fn linter(raw: &str, filter: &Filter, ctx: &Ctx<'_>) -> Candidate {
    let stripped = strip_ansi(raw);
    let trim = stripped.trim();
    if ctx.exit_code == 0 && (trim.is_empty() || trim == "[]") {
        let line = filter
            .ok_line
            .clone()
            .unwrap_or_else(|| format!("{}: clean", filter.tool));
        return Candidate {
            text: format!("{line}\n"),
            fidelity: Fidelity::Lossy,
        };
    }
    Candidate {
        text: stripped,
        fidelity: if strip_ansi(raw) == raw {
            Fidelity::Lossless
        } else {
            Fidelity::Lossy
        },
    }
}

fn git_status(raw: &str) -> Candidate {
    if raw
        .lines()
        .any(|line| line.trim() == "nothing to commit, working tree clean")
    {
        let branch = raw.lines().find_map(|line| line.strip_prefix("On branch "));
        let text = match branch {
            Some(name) => format!("git status: clean ({})\n", name.trim()),
            None => "git status: clean\n".to_string(),
        };
        return Candidate {
            text,
            fidelity: Fidelity::Lossy,
        };
    }
    let kept: Vec<&str> = raw
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.starts_with("(use ")
                && !trimmed.starts_with("no changes added to commit")
                && !trimmed.starts_with("nothing added to commit")
        })
        .collect();
    let collapsed = collapse(kept);
    let text = if collapsed.is_empty() {
        String::new()
    } else {
        format!("{}\n", collapsed.join("\n"))
    };
    Candidate {
        text,
        fidelity: Fidelity::Lossy,
    }
}

fn git_log(raw: &str, command: &str) -> Candidate {
    if command
        .split_whitespace()
        .any(|arg| arg == "-p" || arg == "--patch")
    {
        return Candidate {
            text: strip_ansi(raw),
            fidelity: Fidelity::Lossless,
        };
    }
    let mut out: Vec<&str> = Vec::new();
    let mut state = LogState::Outside;
    for line in raw.lines() {
        if line.starts_with("commit ") {
            out.push(line);
            state = LogState::Header;
            continue;
        }
        match state {
            LogState::Header if line.starts_with("Date:") => {
                out.push(line);
                state = LogState::AfterDate;
            }
            LogState::Header => {}
            LogState::AfterDate if line.trim().is_empty() => {
                out.push(line);
                state = LogState::Subject;
            }
            LogState::Subject
                if !line.trim().is_empty() && (line.starts_with(' ') || line.starts_with('\t')) =>
            {
                out.push(line);
                state = LogState::Body;
            }
            LogState::Subject | LogState::Body | LogState::AfterDate | LogState::Outside => {}
        }
    }
    let collapsed = collapse(out);
    let text = if collapsed.is_empty() {
        raw.to_string()
    } else {
        format!("{}\n", collapsed.join("\n"))
    };
    let fidelity = if text == raw {
        Fidelity::Lossless
    } else {
        Fidelity::Lossy
    };
    Candidate { text, fidelity }
}

enum LogState {
    Outside,
    Header,
    AfterDate,
    Subject,
    Body,
}

fn lines_mode(raw: &str, filter: &Filter, strategy: &str, ctx: &Ctx<'_>) -> Candidate {
    let kept: Vec<&str> = raw
        .lines()
        .filter(|line| {
            if !filter.keep.is_empty() {
                return filter.keep.iter().any(|re| re.is_match(line));
            }
            !filter.drop.iter().any(|re| re.is_match(line))
        })
        .collect();
    finish(raw, kept, filter, strategy, ctx)
}
