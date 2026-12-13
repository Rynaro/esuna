//! Deterministic command filter. Rewrites a shell command onto `esuna`,
//! runs the real tool, and shrinks stdout without rewriting conversation history.

mod ansi;
mod assertion_evidence;
pub mod budget;
mod calibrate;
mod cargo_summary;
mod cmd_calibrate;
mod cmd_discover;
mod cmd_eval_suite;
mod cmd_filters;
mod cmd_gain;
mod cmd_history;
mod cmd_init;
mod cmd_learn;
mod cmd_query;
mod cmd_trust;
mod collapse;
mod config;
mod db;
mod diagnostics;
mod discover;
mod dsl;
pub mod eval;
mod exact_runs;
mod exec;
mod filters;
mod guard;
mod history;
mod hook;
mod hostrules;
mod init;
mod jest_assertions;
mod learn;
mod live_cargo;
mod overflow;
mod pipe;
mod recall;
mod records;
pub mod redact;
mod rewrite;
mod search_runs;
mod strategies;
mod tokens;
mod trust;

pub use exec::execute;
pub use filters::{builtin_filters, load_filters, parse_filter, run_filter_tests, Filter};
pub use hook::{hook_response, hook_response_with};
pub use recall::{
    list_entries, pointer, prune, read_archive, recall_dir, resolve, store, store_with, Recall,
    RecallPolicy,
};
pub use rewrite::rewrite;
pub use strategies::{apply, present, render_body, Candidate, Ctx, Fidelity, PipeKind};
pub use tokens::estimate_tokens;

pub fn entry() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match dispatch(&args) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("esuna: {err}");
            1
        }
    }
}

fn dispatch(args: &[String]) -> Result<i32, String> {
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        print_help();
        return Ok(0);
    }
    if args[0] == "-V" || args[0] == "--version" {
        println!("esuna {}", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    match args[0].as_str() {
        "rewrite" => Ok(cmd_rewrite(&args[1..])),
        "recall" => cmd_recall(&args[1..]),
        "records" => records::run(&args[1..]),
        "diagnostics" => diagnostics::run(&args[1..]),
        "trust" => cmd_trust::cmd_trust(&args[1..]),
        "untrust" => cmd_trust::cmd_untrust(&args[1..]),
        "hook" => cmd_hook(&args[1..]),
        "filters" | "filter" => cmd_filters::cmd_filters(&args[1..]),
        "eval" => cmd_eval(&args[1..]),
        "init" => cmd_init::cmd_init(&args[1..]),
        "gain" => cmd_gain::cmd_gain(&args[1..]),
        "discover" => cmd_discover::cmd_discover(&args[1..]),
        "learn" => cmd_learn::cmd_learn(&args[1..]),
        "query" => cmd_query::cmd_query(&args[1..]),
        "history" => cmd_history::cmd_history(&args[1..]),
        "calibrate" => cmd_calibrate::cmd_calibrate(&args[1..]),
        "doctor" => cmd_calibrate::cmd_doctor(&args[1..]),
        "--then" => Ok(cmd_then(&args[1..])),
        "--focus" => cmd_focus(&args[1..]),
        other if other.starts_with('-') => Err(format!("unknown flag {other}")),
        _ => Ok(execute(
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
        )),
    }
}

fn cmd_focus(args: &[String]) -> Result<i32, String> {
    let usage = "usage: esuna --focus LITERAL [--focus LITERAL ...] -- <rg|grep> -n [args...]";
    let mut rest = args;
    let mut literals = Vec::new();
    let child = loop {
        let [literal, separator, remaining @ ..] = rest else {
            return Err(usage.into());
        };
        if literal.is_empty() || literal.chars().any(char::is_control) {
            return Err("--focus requires a nonempty literal without control characters".into());
        }
        literals.push(literal.as_str());
        match separator.as_str() {
            "--focus" => rest = remaining,
            "--" => break remaining,
            _ => return Err(usage.into()),
        }
    };
    if !matches!(child.first().map(String::as_str), Some("rg" | "grep")) {
        return Err(usage.into());
    }
    let matcher = search_runs::FocusMatcher::new(&literals)
        .map_err(|_| "could not prepare --focus literals")?;
    let argv: Vec<&str> = child.iter().map(String::as_str).collect();
    Ok(exec::execute_with_focus(&argv, Some(&matcher)))
}

fn cmd_then(args: &[String]) -> i32 {
    let Some(shaper) = args.first() else {
        eprintln!("esuna: unsupported --then shaper");
        return 2;
    };
    let rest = if args.get(1).is_some_and(|arg| arg == "--") {
        &args[2..]
    } else {
        &args[1..]
    };
    if rest.is_empty() {
        eprintln!("esuna: missing command");
        return 2;
    }
    let argv: Vec<&str> = rest.iter().map(String::as_str).collect();
    exec::execute_piped(shaper, &argv)
}

fn cmd_rewrite(args: &[String]) -> i32 {
    if config::disabled() {
        return 1;
    }
    let command = command_text(args);
    match rewrite(&command, &load_filters()) {
        Some(rewritten) => {
            println!("{rewritten}");
            3
        }
        None => 1,
    }
}

const RECALL_SLICE_USAGE: &str = "usage: esuna recall <hash|prefix|path> [--lines A:B | --head N | --tail N | --grep RE | --fixed-strings LITERAL [--fixed-strings LITERAL ...] [--max-bytes N] [--page | --cursor TOKEN | --page-session]]";

fn cmd_recall(args: &[String]) -> Result<i32, String> {
    let mut list = false;
    let mut json = false;
    let mut do_prune = false;
    let mut id: Option<&str> = None;
    let mut slice: Option<RecallSlice> = None;
    let mut literals = Vec::new();
    let mut max_bytes = None;
    let mut page = None;
    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--" => {}
            "--list" => list = true,
            "--json" => json = true,
            "--prune" => do_prune = true,
            "--lines" => {
                index += 1;
                let spec = args.get(index).ok_or("usage: --lines A:B")?;
                let (start, end) = parse_line_range(spec)?;
                set_slice(&mut slice, RecallSlice::Lines { start, end })?;
            }
            "--head" => {
                index += 1;
                let spec = args.get(index).ok_or("usage: --head N")?;
                set_slice(&mut slice, RecallSlice::Head(parse_count("--head", spec)?))?;
            }
            "--tail" => {
                index += 1;
                let spec = args.get(index).ok_or("usage: --tail N")?;
                set_slice(&mut slice, RecallSlice::Tail(parse_count("--tail", spec)?))?;
            }
            "--grep" => {
                index += 1;
                let spec = args.get(index).ok_or("usage: --grep RE")?;
                let re = regex::Regex::new(spec).map_err(|err| format!("invalid regex: {err}"))?;
                set_slice(&mut slice, RecallSlice::Grep(re))?;
            }
            "--fixed-strings" => {
                index += 1;
                let term = args.get(index).ok_or("usage: --fixed-strings LITERAL")?;
                if term.is_empty() || term.contains(['\r', '\n']) {
                    return Err("usage: --fixed-strings LITERAL".into());
                }
                literals.push(term.as_str());
            }
            "--max-bytes" => {
                index += 1;
                if max_bytes.is_some() {
                    return Err("usage: --max-bytes N".into());
                }
                let value = args.get(index).ok_or("usage: --max-bytes N")?;
                max_bytes = Some(parse_count("--max-bytes", value)?);
            }
            "--page" | "--cursor" | "--page-session" => {
                if page.is_some() {
                    return Err(if arg == "--page-session"
                        || matches!(page, Some(recall::page::Request::Session))
                    {
                        "use --page, --cursor, or --page-session once per recall"
                    } else {
                        "use --page or --cursor once per recall"
                    }
                    .into());
                }
                page = Some(match arg.as_str() {
                    "--page" => recall::page::Request::First,
                    "--page-session" => recall::page::Request::Session,
                    _ => {
                        index += 1;
                        let token = args.get(index).ok_or("usage: --cursor TOKEN")?;
                        recall::page::Request::Resume(recall::page::Cursor::parse(token)?)
                    }
                });
            }
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => {
                if id.is_some() {
                    return Err(RECALL_SLICE_USAGE.into());
                }
                id = Some(other);
            }
        }
        index += 1;
    }
    if json && !list {
        return Err("usage: esuna recall --list [--json]".into());
    }
    let has_literals = !literals.is_empty();
    if page.is_some() && (!has_literals || list || json || do_prune || slice.is_some()) {
        return Err(if matches!(page, Some(recall::page::Request::Session)) {
            "--page-session requires --fixed-strings without any other recall mode"
        } else {
            "--page and --cursor require --fixed-strings without any other recall mode"
        }
        .into());
    }
    if (list && (slice.is_some() || has_literals)) || (slice.is_some() && has_literals) {
        return Err(RECALL_SLICE_USAGE.into());
    }
    if max_bytes.is_some() && !has_literals {
        return Err("--max-bytes requires --fixed-strings".into());
    }
    let dir = recall_dir();
    if do_prune {
        let _ = prune(&dir, &RecallPolicy::from_env());
    }
    if list {
        print_recall_list(&dir, json)?;
        return Ok(0);
    }
    if do_prune && id.is_none() {
        return Ok(0);
    }
    let id = id.ok_or("usage: esuna recall <hash|prefix|path>")?;
    let path = resolve(&dir, id)?;
    let bytes = read_archive(&path)?;
    if has_literals {
        return recall::literal::run(&path, &bytes, literals, max_bytes, page);
    }
    let mut stdout = std::io::stdout().lock();
    use std::io::Write;
    if let Some(slice) = slice {
        let text = String::from_utf8(bytes).map_err(|err| err.to_string())?;
        let sliced = slice_archive(&text, &slice);
        stdout
            .write_all(sliced.as_bytes())
            .map_err(|err| err.to_string())?;
        if let Some(hash) = recall::archive_hash(&path) {
            history::record_recall(&hash, "lines");
        }
        return Ok(0);
    }
    stdout.write_all(&bytes).map_err(|err| err.to_string())?;
    if let Some(hash) = recall::archive_hash(&path) {
        if let Some(dir) = path.parent() {
            let _origin = recall::originating_filter(dir, &hash);
        }
        history::record_recall(&hash, "recall");
    }
    Ok(0)
}

enum RecallSlice {
    Lines { start: usize, end: usize },
    Head(usize),
    Tail(usize),
    Grep(regex::Regex),
}

fn set_slice(slot: &mut Option<RecallSlice>, next: RecallSlice) -> Result<(), String> {
    if slot.is_some() {
        return Err(RECALL_SLICE_USAGE.into());
    }
    *slot = Some(next);
    Ok(())
}

fn parse_line_range(spec: &str) -> Result<(usize, usize), String> {
    let Some((left, right)) = spec.split_once(':') else {
        return Err("usage: --lines A:B".into());
    };
    let start = parse_count("--lines", left)?;
    let end = parse_count("--lines", right)?;
    if start == 0 || end == 0 || start > end {
        return Err("usage: --lines A:B".into());
    }
    Ok((start, end))
}

fn parse_count(flag: &str, value: &str) -> Result<usize, String> {
    if value.is_empty()
        || value.starts_with('+')
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(format!("usage: {flag} N"));
    }
    value.parse().map_err(|_| format!("usage: {flag} N"))
}

fn slice_archive(text: &str, slice: &RecallSlice) -> String {
    match slice {
        RecallSlice::Lines { start, end } => take_lines(text, *start, *end),
        RecallSlice::Head(count) => {
            if *count == 0 {
                String::new()
            } else {
                take_lines(text, 1, *count)
            }
        }
        RecallSlice::Tail(count) => {
            let total = text.lines().count();
            if *count == 0 || total == 0 {
                String::new()
            } else if *count >= total {
                take_lines(text, 1, total)
            } else {
                take_lines(text, total - count + 1, total)
            }
        }
        RecallSlice::Grep(re) => {
            let mut out = String::new();
            for piece in text.split_inclusive('\n') {
                let line = piece.trim_end_matches(['\n', '\r']);
                if re.is_match(line) {
                    out.push_str(piece);
                }
            }
            out
        }
    }
}

fn take_lines(text: &str, start: usize, end: usize) -> String {
    if start == 0 || end < start {
        return String::new();
    }
    let mut out = String::new();
    for (index, piece) in text.split_inclusive('\n').enumerate() {
        let number = index + 1;
        if number < start {
            continue;
        }
        if number > end {
            break;
        }
        out.push_str(piece);
    }
    out
}

fn print_recall_list(dir: &std::path::Path, json: bool) -> Result<(), String> {
    let rows = list_entries(dir);
    if json {
        let body: Vec<RecallListRow> = rows
            .iter()
            .map(|row| RecallListRow {
                hash: row.hash.clone(),
                bytes: row.bytes,
                path: row.path.display().to_string(),
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&body).map_err(|err| err.to_string())?
        );
        return Ok(());
    }
    for row in rows {
        println!("{}  {}  {}", row.hash, row.bytes, row.path.display());
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct RecallListRow {
    hash: String,
    bytes: u64,
    path: String,
}

fn cmd_hook(args: &[String]) -> Result<i32, String> {
    let agent = args
        .first()
        .filter(|a| *a != "--")
        .ok_or_else(|| "usage: esuna hook <claude|cursor|codex|opencode>".to_string())?;
    if config::disabled() {
        return Ok(0);
    }
    let command_arg = command_text(if args.len() > 1 { &args[1..] } else { &[] });
    let mut stdin = String::new();
    if command_arg.is_empty() {
        use std::io::Read;
        if std::io::stdin().read_to_string(&mut stdin).is_err() {
            return Ok(0);
        }
    }
    let host = hostrules::HostContext::from_env();
    match hook_response_with(agent, &stdin, &command_arg, &load_filters(), &host) {
        Some(body) => {
            println!("{body}");
            Ok(0)
        }
        None => Ok(0),
    }
}

fn cmd_eval(args: &[String]) -> Result<i32, String> {
    if args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--suite"
                | "--runs"
                | "--pricing"
                | "--min-runs"
                | "--turn-tolerance"
                | "--fail-on-regression"
        )
    }) {
        return cmd_eval_suite::run(args);
    }
    let mut session = None;
    let mut raw_usage = None;
    let mut filtered_usage = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {}
            "--raw-usage" => {
                i += 1;
                let path = args.get(i).ok_or("usage: --raw-usage <file>")?;
                raw_usage = Some(eval::read_usage(std::path::Path::new(path))?);
            }
            "--filtered-usage" => {
                i += 1;
                let path = args.get(i).ok_or("usage: --filtered-usage <file>")?;
                filtered_usage = Some(eval::read_usage(std::path::Path::new(path))?);
            }
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => session = Some(other.to_string()),
        }
        i += 1;
    }
    let session = session
        .ok_or("usage: esuna eval <session.json> [--raw-usage <file> --filtered-usage <file>]")?;
    let recall = tempfile_dir()?;
    let report = eval::evaluate(
        std::path::Path::new(&session),
        &load_filters(),
        &recall,
        raw_usage,
        filtered_usage,
    )?;
    print!("{}", eval::render_report(&report));
    Ok(eval::report_status(&report))
}

pub(crate) fn tempfile_dir() -> Result<std::path::PathBuf, String> {
    let dir = recall_dir().join("eval");
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    Ok(dir)
}

pub(crate) fn command_text(args: &[String]) -> String {
    let rest = if args.first().is_some_and(|a| a == "--") {
        &args[1..]
    } else {
        args
    };
    rest.join(" ")
}

fn print_help() {
    println!(
        "\
esuna {version} — filter agent command output

  esuna rewrite -- <command>     print a wrapped command, exit 3
                                 exit 1 when the command is left untouched
  esuna <tool> [args...]         run the tool and filter its output
  esuna --focus LITERAL [--focus LITERAL ...] -- <rg|grep> -n [args...]
                                 prioritize rows matching any literal in large numbered results
  esuna --then '<shaper>' [--] <tool> [args...]
                                 run the tool, then head, tail, or grep
  esuna recall <hash|prefix|path>
                                 print archived raw bytes
                                 --list [--json]   list the archive
                                 --prune           delete expired and over-cap files
                                 --lines A:B       print that inclusive line range
                                 --head N          print the first N lines
                                 --tail N          print the last N lines
                                 --grep RE         print lines matching RE
                                 --fixed-strings LITERAL
                                                   print whole matching lines (repeatable)
                                 --max-bytes N     limit literal lookup output (default 4000)
                                 --page            start ordered literal recovery
                                 --cursor TOKEN    continue ordered literal recovery
                                 --page-session    page from one in-memory archive snapshot
                                                   Enter for the next page, EOF to stop
  esuna query <hash|prefix> <terms...>
                                 search an overflow index
                                 --limit 5 --context 2 --max-bytes 4000
                                 --regex --fts --json
  esuna records [FILE|-]        select whole JSON or JSONL records within a byte cap
                                 esuna records --help for selection and pagination
  esuna diagnostics --format cargo|ruff|eslint [FILE|-]
                                 extract whole findings and count identical repeats
  esuna trust [--path dir] [--yes]
                                 approve project .esuna filters
  esuna trust --status [--path dir] [--json]
                                 exit 1 when a project filter is untrusted
  esuna untrust [--path dir]     forget project filter approval
  esuna hook <agent>             PreToolUse adapter (claude, cursor, codex, opencode)
  esuna filters <test|check|list|which|run>
                                 alias: esuna filter
  esuna eval <session.json>      compare raw and filtered session output
  esuna eval --suite <dir> --runs <dir> --pricing <file>
                                 compare recorded runs across scenarios
                                 --fail-on-regression exits 2 on a regression
  esuna init [--agent all]       install host hooks (--project is the default)
                                 --global --dry-run --uninstall --yes
  esuna gain [--since 7d]        local token estimates and recall rate
                                 --by filter|command|project --json
  esuna discover                 unmatched commands from host session logs
  esuna learn <class>            draft an untrusted .esuna filter
  esuna history clear            delete history rows
  esuna history prune --older-than 90d
  esuna calibrate [--since 30d] [--min-runs 20] [--threshold 0.15]
                                 dry-run; --apply writes calibration; --reset deletes it
                                 --json
  esuna doctor [--json] [--agent NAME] [--check]
                                 inspect hook setup, trust, database, recall, calibration

ESUNA_DISABLED=1 skips command wrapping and output filtering.
ESUNA_CARGO_LIVE_STDERR=1 forwards stderr live for direct built-in cargo test runs.
ESUNA_JEST_ASSERTIONS=1 retains assertion details from the default Jest reporter.
ESUNA_RECALL_DIR sets the archive directory.
ESUNA_DATA_DIR sets the history directory. ESUNA_HISTORY=0 writes no database.
ESUNA_PIPE_STATUS=shell keeps the shaper exit code. The default reports a non-zero tool status.
A rewritten command is not auto-approved. Claude omits permissionDecision.
Cursor answers ask, never allow. Codex answers allow only for a read-only
rewrite when no host deny or ask rule matches. ESUNA_CODEX_AUTO_ALLOW=0
skips that allow. ESUNA_HOOK_DEBUG=1 prints one decision line on stderr.",
        version = env!("CARGO_PKG_VERSION")
    );
}
