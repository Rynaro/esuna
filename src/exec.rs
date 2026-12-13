use crate::collapse;
use crate::filters::{load_filters, Filter};
use crate::history::{self, RunRecord};
use crate::live_cargo;
use crate::pipe::parse_shaper;
use crate::recall::archive_hash;
use crate::recall_dir;
use crate::search_runs::FocusMatcher;
use crate::strategies::{present, present_with_search, Ctx, Shown};
use crate::tokens::{estimate_token_len, estimate_tokens};
use std::io::{self, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::time::Instant;

pub fn execute(argv: &[&str]) -> i32 {
    execute_with_focus(argv, None)
}

pub(crate) fn execute_with_focus(argv: &[&str], matcher: Option<&FocusMatcher<'_>>) -> i32 {
    if argv.is_empty() {
        eprintln!("esuna: missing command");
        return 2;
    }
    if crate::config::disabled() {
        return passthrough(argv);
    }
    let started = Instant::now();
    let command = argv.join(" ");
    let filters = load_filters();
    let Some(filter) = filters
        .iter()
        .find(|filter| filter.pattern.is_match(&command))
    else {
        return passthrough(argv);
    };
    if live_cargo::enabled(argv, filter) {
        return execute_live_cargo(argv, &command, filter, started);
    }
    let output = match capture(argv) {
        Ok(output) => output,
        Err(code) => return code,
    };
    let code = exit_code(output.status);
    let Some((stdout, stderr)) = text_streams(&output) else {
        let _ = io::stdout().write_all(&output.stdout);
        let _ = io::stderr().write_all(&output.stderr);
        return code;
    };
    let dir = recall_dir();
    let mut ctx = Ctx::new(&command, code);
    ctx.allow_collapse = matcher.is_none();
    let (search_format, focus) = if code == 0 && stderr.is_empty() && filter.is_builtin_grep() {
        (
            crate::search_runs::enabled(argv),
            matcher.and_then(|matcher| crate::search_runs::focus(argv, matcher)),
        )
    } else {
        (None, None)
    };
    let shown_out = present_with_search(filter, stdout, &ctx, Some(&dir), search_format, focus);
    let _ = write!(io::stdout(), "{}", shown_out.text);
    let mut stats = stream_stats(stdout, &shown_out);
    if filter.filter_stderr {
        let mut err_ctx = Ctx::new(&command, code);
        err_ctx.allow_collapse = false;
        let shown_err = present(filter, stderr, &err_ctx, Some(&dir));
        let _ = write!(io::stderr(), "{}", shown_err.text);
        stats.add(&stream_stats(stderr, &shown_err));
    } else {
        let _ = io::stderr().write_all(&output.stderr);
    }
    remember(started, argv, &filter.id, &ctx, &stats, stdout, &shown_out);
    code
}

fn execute_live_cargo(argv: &[&str], command: &str, filter: &Filter, started: Instant) -> i32 {
    let output = match live_cargo::capture(captured_command(argv)) {
        Ok(output) => output,
        Err(err) => {
            eprintln!("[esuna: {err}]");
            return 127;
        }
    };
    let code = exit_code(output.status);
    let Some(raw_stdout) = output.stdout else {
        return code;
    };
    let (Some(stdout), Some(stderr_bytes)) = (safe_text(&raw_stdout), output.text_stderr_bytes)
    else {
        let _ = io::stdout().write_all(&raw_stdout);
        return code;
    };

    let dir = recall_dir();
    let ctx = Ctx::new(command, code);
    let shown = present(filter, stdout, &ctx, Some(&dir));
    let _ = io::stdout().write_all(shown.text.as_bytes());
    let mut stats = stream_stats(stdout, &shown);
    // Stderr is already visible and never participates in storage or collapse.
    stats.raw_bytes += stderr_bytes;
    stats.shown_bytes += stderr_bytes;
    stats.est_raw += estimate_token_len(stderr_bytes);
    stats.est_shown += estimate_token_len(stderr_bytes);
    remember(started, argv, &filter.id, &ctx, &stats, stdout, &shown);
    code
}

/// Run `argv`, filter stdout, and feed that body to a head/tail/grep shaper.
///
/// Default status is `propagate`: a non-zero tool status wins, otherwise the
/// shaper's status is used. That differs from POSIX on purpose so `cmd | tail`
/// cannot hide a tool failure. `ESUNA_PIPE_STATUS=shell` keeps the shaper's
/// status only. A shaper that closes stdin early (EPIPE) is not an error.
pub fn execute_piped(shaper: &str, argv: &[&str]) -> i32 {
    let Some(shaper) = parse_shaper(shaper) else {
        eprintln!("esuna: unsupported --then shaper");
        return 2;
    };
    if argv.is_empty() {
        eprintln!("esuna: missing command");
        return 2;
    }
    let command = argv.join(" ");
    let filters = (!crate::config::disabled()).then(load_filters);
    let filter = filters.as_ref().and_then(|filters| {
        filters
            .iter()
            .find(|filter| filter.pattern.is_match(&command))
    });
    let output = match capture(argv) {
        Ok(output) => output,
        Err(code) => return code,
    };
    let stage = exit_code(output.status);
    let mut pointers = Vec::new();
    let presented = filter
        .zip(text_streams(&output))
        .map(|(filter, (stdout, stderr))| {
            let dir = recall_dir();
            let ctx = Ctx::with_pipe(&command, stage, shaper.kind());
            let mut filter_stream = |text| pipe_stream(filter, text, &ctx, &dir, &mut pointers);
            let stdout =
                (!shaper.is_grep() || filter.pipe_lossless_only()).then(|| filter_stream(stdout));
            let stderr = filter.filter_stderr.then(|| filter_stream(stderr));
            (stdout, stderr)
        });
    let (stdout, stderr) = presented.unwrap_or_default();
    let stdout_body = stdout
        .as_deref()
        .map_or(output.stdout.as_slice(), str::as_bytes);
    let stderr_body = stderr
        .as_deref()
        .map_or(output.stderr.as_slice(), str::as_bytes);
    let _ = io::stderr().write_all(stderr_body);
    let argv = shaper.argv();
    let mut child = match Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            eprintln!("[esuna: {err}]");
            write_pointers(&pointers);
            return 127;
        }
    };
    if let Some(stdin) = child.stdin.take() {
        feed_stdin(stdin, stdout_body);
    }
    let shaper_code = match child.wait() {
        Ok(status) => exit_code(status),
        Err(err) => {
            eprintln!("[esuna: {err}]");
            write_pointers(&pointers);
            return 127;
        }
    };
    write_pointers(&pointers);
    combine_status(stage, shaper_code)
}

fn text_streams(output: &std::process::Output) -> Option<(&str, &str)> {
    Some((safe_text(&output.stdout)?, safe_text(&output.stderr)?))
}

fn safe_text(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes).ok()?;
    (!text.contains('\0')).then_some(text)
}

fn pipe_stream(
    filter: &Filter,
    text: &str,
    ctx: &Ctx<'_>,
    dir: &std::path::Path,
    pointers: &mut Vec<String>,
) -> String {
    let shown = present(filter, text, ctx, Some(dir));
    pointers.extend(shown.pointer);
    shown.text
}

struct StreamStats {
    raw_bytes: usize,
    shown_bytes: usize,
    est_raw: usize,
    est_shown: usize,
    lossy: bool,
    hash: Option<String>,
}

fn stream_stats(raw: &str, shown: &Shown) -> StreamStats {
    StreamStats {
        raw_bytes: raw.len(),
        shown_bytes: shown.text.len(),
        est_raw: estimate_tokens(raw),
        est_shown: estimate_tokens(&shown.text),
        lossy: shown.archived.is_some(),
        hash: shown.archived.as_deref().and_then(archive_hash),
    }
}

impl StreamStats {
    fn add(&mut self, other: &StreamStats) {
        self.raw_bytes += other.raw_bytes;
        self.shown_bytes += other.shown_bytes;
        self.est_raw += other.est_raw;
        self.est_shown += other.est_shown;
        self.lossy = self.lossy || other.lossy;
        if self.hash.is_none() {
            self.hash.clone_from(&other.hash);
        }
    }
}

fn remember(
    started: Instant,
    argv: &[&str],
    filter_id: &str,
    ctx: &Ctx<'_>,
    stats: &StreamStats,
    raw_stdout: &str,
    shown: &Shown,
) {
    history::record(&RunRecord {
        cmd_class: history::classify_argv(argv),
        filter_id: Some(filter_id.to_string()),
        exit_code: ctx.exit_code,
        elapsed_ms: started.elapsed().as_millis(),
        raw_bytes: stats.raw_bytes,
        shown_bytes: stats.shown_bytes,
        est_raw: stats.est_raw,
        est_shown: stats.est_shown,
        lossy: stats.lossy,
        recall_hash: stats.hash.clone(),
        command: ctx.command.to_owned(),
        shown_hash: Some(collapse::sha256_hex(shown.text.as_bytes())),
        raw_hash: collapse::sha256_hex(raw_stdout.as_bytes()),
        summary_tail: ctx.allow_collapse.then(|| shown.summary_tail.clone()),
    });
}

fn capture(argv: &[&str]) -> Result<std::process::Output, i32> {
    match captured_command(argv).output() {
        Ok(output) => Ok(output),
        Err(err) => {
            eprintln!("[esuna: {err}]");
            Err(127)
        }
    }
}

fn captured_command(argv: &[&str]) -> Command {
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn feed_stdin(mut stdin: impl Write, body: &[u8]) {
    if let Err(err) = stdin.write_all(body) {
        if err.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("[esuna: {err}]");
        }
        return;
    }
    if let Err(err) = stdin.flush() {
        if err.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("[esuna: {err}]");
        }
    }
}

fn write_pointers(pointers: &[String]) {
    for pointer in pointers {
        let _ = writeln!(io::stderr(), "{pointer}");
    }
}

fn combine_status(stage: i32, shaper: i32) -> i32 {
    if std::env::var("ESUNA_PIPE_STATUS").ok().as_deref() == Some("shell") {
        return shaper;
    }
    if stage != 0 {
        stage
    } else {
        shaper
    }
}

fn passthrough(argv: &[&str]) -> i32 {
    match Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
    {
        Ok(status) => exit_code(status),
        Err(err) => {
            eprintln!("[esuna: {err}]");
            127
        }
    }
}

fn exit_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}
