//! Bounded stdout capture with immediate stderr for opt-in Cargo test runs.

use crate::filters::Filter;
use std::io::{self, Read, Write};
use std::process::{Command, ExitStatus};
use std::thread;

const STDOUT_CAP: usize = 1024 * 1024;
const READ_SIZE: usize = 8 * 1024;

pub(crate) fn enabled(argv: &[&str], filter: &Filter) -> bool {
    std::env::var("ESUNA_CARGO_LIVE_STDERR").as_deref() == Ok("1")
        && filter.is_registered_builtin("filters/cargo-test.toml", "cargo-test")
        && match argv {
            ["cargo", "test", ..] => true,
            ["cargo", toolchain, "test", ..] => toolchain.starts_with('+'),
            _ => false,
        }
}

pub(crate) struct Capture {
    pub status: ExitStatus,
    // None means the buffered prefix and all later bytes already passed through.
    pub stdout: Option<Vec<u8>>,
    // None means stderr contained NUL or invalid UTF-8.
    pub text_stderr_bytes: Option<usize>,
}

pub(crate) fn capture(mut command: Command) -> io::Result<Capture> {
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().expect("capture pipes stdout");
    let stderr = child.stderr.take().expect("capture pipes stderr");
    let (stdout, stderr) = thread::scope(|scope| {
        let stderr = scope.spawn(|| forward_stderr(stderr, io::stderr().lock()));
        let stdout = buffer_stdout(stdout, io::stdout().lock());
        (stdout, stderr.join().expect("stderr reader"))
    });
    let status = child.wait()?;
    Ok(Capture {
        status,
        stdout: stdout?,
        text_stderr_bytes: stderr?,
    })
}

fn buffer_stdout(mut input: impl Read, mut output: impl Write) -> io::Result<Option<Vec<u8>>> {
    let mut buffered = Some(Vec::with_capacity(STDOUT_CAP));
    let mut buf = [0; READ_SIZE];
    loop {
        let n = read(&mut input, &mut buf)?;
        if n == 0 {
            let _ = output.flush();
            return Ok(buffered);
        }
        if let Some(previous) = &mut buffered {
            if n <= STDOUT_CAP - previous.len() {
                previous.extend_from_slice(&buf[..n]);
                continue;
            }
            let _ = output.write_all(previous);
            buffered = None;
        }
        // Keep draining the child even when a downstream reader closes early.
        let _ = output.write_all(&buf[..n]);
        let _ = output.flush();
    }
}

fn forward_stderr(mut input: impl Read, mut output: impl Write) -> io::Result<Option<usize>> {
    let mut buf = [0; READ_SIZE + 3];
    let mut bytes = 0usize;
    // At most three bytes from an incomplete UTF-8 scalar straddle a read.
    let mut pending = Some(0);
    loop {
        let begin = pending.unwrap_or(0);
        let n = read(&mut input, &mut buf[begin..])?;
        if n == 0 {
            return Ok((pending == Some(0)).then_some(bytes));
        }
        let end = begin + n;
        bytes = bytes.saturating_add(n);
        let _ = output.write_all(&buf[begin..end]);
        let _ = output.flush();
        if pending.is_some() {
            pending = if buf[begin..end].contains(&0) {
                None
            } else {
                match std::str::from_utf8(&buf[..end]) {
                    Ok(_) => Some(0),
                    Err(err) if err.error_len().is_none() => {
                        let remaining = end - err.valid_up_to();
                        buf.copy_within(err.valid_up_to()..end, 0);
                        Some(remaining)
                    }
                    Err(_) => None,
                }
            };
        }
    }
}

fn read(input: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match input.read(buf) {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}
