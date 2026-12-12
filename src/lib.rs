//! Deterministic command filter. Rewrites a shell command onto `esuna`,
//! runs the real tool, and shrinks stdout without rewriting conversation history.

mod ansi;
pub mod budget;
mod cmd_discover;
mod cmd_eval_suite;
mod cmd_filters;
mod cmd_gain;
mod cmd_history;
mod cmd_init;
mod cmd_learn;
mod cmd_trust;
mod config;
mod db;
mod discover;
mod dsl;
pub mod eval;
mod exec;
mod filters;
mod guard;
mod history;
mod hook;
mod hostrules;
mod init;
mod learn;
mod pipe;
mod recall;
pub mod redact;
mod rewrite;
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
        "trust" => cmd_trust::cmd_trust(&args[1..]),
        "untrust" => cmd_trust::cmd_untrust(&args[1..]),
        "hook" => cmd_hook(&args[1..]),
        "filters" | "filter" => cmd_filters::cmd_filters(&args[1..]),
        "eval" => cmd_eval(&args[1..]),
        "init" => cmd_init::cmd_init(&args[1..]),
        "gain" => cmd_gain::cmd_gain(&args[1..]),
        "discover" => cmd_discover::cmd_discover(&args[1..]),
        "learn" => cmd_learn::cmd_learn(&args[1..]),
        "history" => cmd_history::cmd_history(&args[1..]),
        "--then" => Ok(cmd_then(&args[1..])),
        other if other.starts_with('-') => Err(format!("unknown flag {other}")),
        _ => Ok(execute(
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
        )),
    }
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
    let command = command_text(args);
    match rewrite(&command, &load_filters()) {
        Some(rewritten) => {
            println!("{rewritten}");
            3
        }
        None => 1,
    }
}

fn cmd_recall(args: &[String]) -> Result<i32, String> {
    let mut list = false;
    let mut json = false;
    let mut do_prune = false;
    let mut id: Option<&str> = None;
    for arg in args {
        match arg.as_str() {
            "--" => {}
            "--list" => list = true,
            "--json" => json = true,
            "--prune" => do_prune = true,
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => {
                if id.is_some() {
                    return Err("usage: esuna recall <hash|prefix|path>".into());
                }
                id = Some(other);
            }
        }
    }
    if json && !list {
        return Err("usage: esuna recall --list [--json]".into());
    }
    let dir = recall_dir();
    if do_prune {
        let _ = prune(&dir, &RecallPolicy::from_env());
    }
    if list {
        print_recall_list(&dir, json)?;
        return Ok(0);
    }
    if do_prune {
        return Ok(0);
    }
    let id = id.ok_or("usage: esuna recall <hash|prefix|path>")?;
    let path = resolve(&dir, id)?;
    let bytes = read_archive(&path)?;
    let mut stdout = std::io::stdout().lock();
    use std::io::Write;
    stdout.write_all(&bytes).map_err(|err| err.to_string())?;
    if let Some(hash) = recall::archive_hash(&path) {
        if let Some(dir) = path.parent() {
            let _origin = recall::originating_filter(dir, &hash);
        }
        history::record_recall(&hash, "recall");
    }
    Ok(0)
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
  esuna --then '<shaper>' [--] <tool> [args...]
                                 run the tool, then head, tail, or grep
  esuna recall <hash|prefix|path>
                                 print archived raw bytes
                                 --list [--json]   list the archive
                                 --prune           delete expired and over-cap files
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

ESUNA_DISABLED=1 on a command skips wrapping.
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
