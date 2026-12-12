use crate::collapse;
use crate::filters::load_filters;
use crate::history::{self, RunRecord};
use crate::pipe::parse_shaper;
use crate::recall::archive_hash;
use crate::recall_dir;
use crate::strategies::{present, Ctx, Shown};
use crate::tokens::estimate_tokens;
use std::io::{self, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::time::Instant;

pub fn execute(argv: &[&str]) -> i32 {
    if argv.is_empty() {
        eprintln!("esuna: missing command");
        return 2;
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
    let output = match capture(argv) {
        Ok(output) => output,
        Err(code) => return code,
    };
    let code = exit_code(output.status);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let dir = recall_dir();
    let ctx = Ctx::new(&command, code);
    let shown_out = present(filter, &stdout, &ctx, Some(&dir));
    let _ = write!(io::stdout(), "{}", shown_out.text);
    let mut stats = stream_stats(&stdout, &shown_out);
    if filter.filter_stderr {
        let mut err_ctx = Ctx::new(&command, code);
        err_ctx.allow_collapse = false;
        let shown_err = present(filter, &stderr, &err_ctx, Some(&dir));
        let _ = write!(io::stderr(), "{}", shown_err.text);
        stats.add(&stream_stats(&stderr, &shown_err));
    } else {
        let _ = io::stderr().write_all(&output.stderr);
    }
    remember(started, argv, &filter.id, code, &stats, &stdout, &shown_out);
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
    let filters = load_filters();
    let filter = filters
        .iter()
        .find(|filter| filter.pattern.is_match(&command));
    let output = match capture(argv) {
        Ok(output) => output,
        Err(code) => return code,
    };
    let stage = exit_code(output.status);
    let grep = shaper.is_grep();
    let filter_stdout = filter
        .as_ref()
        .is_some_and(|item| !grep || item.pipe_lossless_only());
    let dir = recall_dir();
    let ctx = Ctx::with_pipe(&command, stage, shaper.kind());
    let mut pointers = Vec::new();
    let stdout_body = if filter_stdout {
        let matched = filter.expect("stdout filter is present when filter_stdout is set");
        let text = String::from_utf8_lossy(&output.stdout);
        let shown = present(matched, &text, &ctx, Some(&dir));
        if let Some(pointer) = shown.pointer {
            pointers.push(pointer);
        }
        shown.text.into_bytes()
    } else {
        output.stdout
    };
    if let Some(filter) = filter.filter(|item| item.filter_stderr) {
        let text = String::from_utf8_lossy(&output.stderr);
        let shown = present(filter, &text, &ctx, Some(&dir));
        if let Some(pointer) = shown.pointer {
            pointers.push(pointer);
        }
        let _ = io::stderr().write_all(shown.text.as_bytes());
    } else {
        let _ = io::stderr().write_all(&output.stderr);
    }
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
        feed_stdin(stdin, &stdout_body);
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
    code: i32,
    stats: &StreamStats,
    raw_stdout: &str,
    shown: &Shown,
) {
    let command = argv.join(" ");
    history::record(&RunRecord {
        cmd_class: history::classify_argv(argv),
        filter_id: Some(filter_id.to_string()),
        exit_code: code,
        elapsed_ms: started.elapsed().as_millis(),
        raw_bytes: stats.raw_bytes,
        shown_bytes: stats.shown_bytes,
        est_raw: stats.est_raw,
        est_shown: stats.est_shown,
        lossy: stats.lossy,
        recall_hash: stats.hash.clone(),
        command,
        shown_hash: Some(collapse::sha256_hex(shown.text.as_bytes())),
        raw_hash: collapse::sha256_hex(raw_stdout.as_bytes()),
        summary_tail: shown.summary_tail.clone(),
    });
}

fn capture(argv: &[&str]) -> Result<std::process::Output, i32> {
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match cmd.output() {
        Ok(output) => Ok(output),
        Err(err) => {
            eprintln!("[esuna: {err}]");
            Err(127)
        }
    }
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
