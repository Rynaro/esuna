//! Repeat-run collapse. The index stores a hash, never the session, cwd, or argv.

use crate::db;
use crate::history;
use crate::strategies::Ctx;
use crate::tokens::estimate_tokens;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::io::IsTerminal;

const TAIL_LINES: usize = 5;
const DEFAULT_WINDOW_SECS: u64 = 20 * 60;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Tail,
    Marker,
    Off,
}

/// Keep `[A-Za-z0-9_-]` and cap the result at 64 characters.
pub(crate) fn sanitize_session(raw: &str) -> Option<String> {
    let mut out = String::new();
    for ch in raw.chars() {
        if out.len() >= 64 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

pub(crate) fn line_count(text: &str) -> usize {
    text.lines().count()
}

pub(crate) fn last_lines(text: &str, count: usize) -> String {
    if count == 0 || text.is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return String::new();
    }
    let start = lines.len().saturating_sub(count);
    let mut out = lines[start..].join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// `lines` plus a record separator plus the tail. The separator is not shown.
pub(crate) fn encode_summary(shown: &str) -> String {
    let lines = line_count(shown);
    let tail = last_lines(shown, TAIL_LINES);
    format!("{lines}\u{1e}{tail}")
}

pub(crate) fn decode_summary(stored: &str) -> (usize, &str) {
    match stored.split_once('\u{1e}') {
        Some((raw, tail)) => match raw.parse::<usize>() {
            Ok(lines) => (lines, tail),
            Err(_) => (line_count(stored), stored),
        },
        None => (line_count(stored), stored),
    }
}

pub(crate) fn normalize_argv(command: &str) -> String {
    let mut rest = command;
    while let Some(after) = rest.strip_prefix("ESUNA_SESSION=") {
        let Some((id, tail)) = after.split_once(|ch: char| ch.is_ascii_whitespace()) else {
            if sanitize_session(after).is_some() {
                return String::new();
            }
            break;
        };
        if sanitize_session(id).is_none() {
            break;
        }
        rest = tail.trim_start();
    }
    rest.to_string()
}

pub(crate) fn session_component(session: Option<&str>, now: i64, window: u64) -> String {
    if let Some(id) = session.and_then(sanitize_session) {
        return id;
    }
    let span = i64::try_from(window.max(1)).unwrap_or(i64::MAX).max(1);
    now.div_euclid(span).to_string()
}

pub(crate) fn key_from_parts(component: &str, project_hash: &str, argv: &str) -> String {
    sha256_hex(format!("{component}\n{project_hash}\n{argv}").as_bytes())
}

pub(crate) fn collapse_key(command: &str, now: i64) -> String {
    let window = window_secs();
    let session = std::env::var("ESUNA_SESSION")
        .ok()
        .and_then(|raw| sanitize_session(&raw));
    let component = session_component(session.as_deref(), now, window);
    key_from_parts(
        &component,
        &history::project_hash(),
        &normalize_argv(command),
    )
}

pub(crate) fn within_window(now: i64, previous: i64, window: u64) -> bool {
    if previous > now {
        return false;
    }
    let window = i64::try_from(window).unwrap_or(i64::MAX);
    now.saturating_sub(previous) <= window
}

pub(crate) fn window_secs() -> u64 {
    match std::env::var("ESUNA_COLLAPSE_WINDOW_SECS") {
        Ok(value) => match value.parse::<u64>() {
            Ok(secs) if secs > 0 => secs,
            _ => DEFAULT_WINDOW_SECS,
        },
        Err(_) => DEFAULT_WINDOW_SECS,
    }
}

pub(crate) fn render_block(
    mode_tail: bool,
    exit_code: i32,
    lines: usize,
    raw_hash: &str,
    tail: &str,
) -> String {
    let hash8 = &raw_hash[..raw_hash.len().min(8)];
    let mut out = format!(
        "esuna: identical to the previous run of this command (exit={exit_code}, {lines} lines, raw={hash8}); showing the last 5 lines\n"
    );
    if !mode_tail {
        return out;
    }
    out.push_str(tail);
    if !tail.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

pub(crate) fn collapse_fits(block: &str, shown: &str, raw: &str) -> bool {
    let block_tokens = estimate_tokens(block);
    block_tokens <= estimate_tokens(shown) && block_tokens <= estimate_tokens(raw)
}

struct Prior {
    ts: i64,
    raw_hash: String,
    exit_code: i64,
    summary_tail: String,
}

/// Replace `shown` when the collapse index has an identical recent run.
/// Missing, locked, or disabled history returns `None` and leaves the body.
pub(crate) fn replace(
    repeat_collapse: bool,
    raw: &str,
    ctx: &Ctx<'_>,
    shown: &str,
) -> Option<String> {
    if !repeat_collapse || !ctx.allow_collapse || ctx.pipe.is_some() {
        return None;
    }
    if std::env::var("ESUNA_COLLAPSE").ok().as_deref() == Some("0") {
        return None;
    }
    if std::io::stdout().is_terminal() {
        return None;
    }
    let mode = current_mode();
    if mode == Mode::Off {
        return None;
    }
    let now = history::now_secs();
    let window = window_secs();
    let key = collapse_key(ctx.command, now);
    let conn = open_conn(ctx)?;
    let prior = lookup(&conn, &key)?;
    if prior.exit_code != i64::from(ctx.exit_code) {
        return None;
    }
    let raw_hash = sha256_hex(raw.as_bytes());
    if prior.raw_hash != raw_hash {
        return None;
    }
    if !within_window(now, prior.ts, window) {
        return None;
    }
    let (lines, tail) = decode_summary(&prior.summary_tail);
    let block = render_block(mode == Mode::Tail, ctx.exit_code, lines, &raw_hash, tail);
    collapse_fits(&block, shown, raw).then_some(block)
}

fn current_mode() -> Mode {
    match crate::config::load().collapse {
        crate::config::CollapseMode::Tail => Mode::Tail,
        crate::config::CollapseMode::Marker => Mode::Marker,
        crate::config::CollapseMode::Off => Mode::Off,
    }
}

fn open_conn(ctx: &Ctx<'_>) -> Option<Connection> {
    if !db::history_enabled() {
        return None;
    }
    let opened = if let Some(path) = &ctx.history_db {
        db::open_existing_at(path)
    } else {
        db::open_existing()
    };
    opened.unwrap_or_default()
}

fn lookup(conn: &Connection, key: &str) -> Option<Prior> {
    conn.query_row(
        "SELECT ts, raw_hash, exit, summary_tail FROM last_run WHERE key = ?1",
        [key],
        |row| {
            Ok(Prior {
                ts: row.get(0)?,
                raw_hash: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                exit_code: row.get::<_, Option<i64>>(2)?.unwrap_or(0),
                summary_tail: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
            })
        },
    )
    .ok()
}

pub(crate) fn sanitized_env_session() -> Option<String> {
    std::env::var("ESUNA_SESSION")
        .ok()
        .and_then(|raw| sanitize_session(&raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_keeps_only_safe_characters_and_caps_length() {
        let hostile = format!("$({} -rf ~)\n\"'", "rm");
        assert_eq!(sanitize_session(&hostile).as_deref(), Some("rm-rf"));
        assert_eq!(sanitize_session(""), None);
        assert_eq!(sanitize_session("$$$"), None);
        assert_eq!(sanitize_session(&"a".repeat(80)).unwrap().len(), 64);
        assert_eq!(
            sanitize_session("fixture-claude").as_deref(),
            Some("fixture-claude")
        );
    }

    #[test]
    fn key_parts_change_with_session_project_or_argv() {
        let base = key_from_parts("sess", "proj", "cargo test");
        assert_eq!(base.len(), 64);
        assert!(base.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_ne!(base, key_from_parts("other", "proj", "cargo test"));
        assert_ne!(base, key_from_parts("sess", "else", "cargo test"));
        assert_ne!(base, key_from_parts("sess", "proj", "cargo test --lib"));
        assert!(!base.contains("cargo test"));
    }

    #[test]
    fn unset_session_uses_a_window_bucket() {
        let window = 1200u64;
        assert_eq!(
            session_component(None, 10, window),
            session_component(None, 1199, window)
        );
        assert_ne!(
            session_component(None, 1199, window),
            session_component(None, 1200, window)
        );
        assert_eq!(
            session_component(Some("fixture-claude"), 10, window),
            session_component(Some("fixture-claude"), 5000, window)
        );
    }

    #[test]
    fn normalize_strips_a_session_prefix() {
        assert_eq!(
            normalize_argv("ESUNA_SESSION=fixture-claude cargo test --lib"),
            "cargo test --lib"
        );
        assert_eq!(normalize_argv("cargo test"), "cargo test");
    }

    #[test]
    fn window_includes_the_boundary() {
        assert!(within_window(2_000, 800, 1_200));
        assert!(!within_window(2_001, 800, 1_200));
        assert!(!within_window(100, 200, 1_200));
    }

    #[test]
    fn block_is_deterministic_and_must_fit() {
        let tail = "one\ntwo\nthree\nfour\nfive\n";
        let hash = sha256_hex(b"raw-bytes");
        let tail_block = render_block(true, 101, 12, &hash, tail);
        assert_eq!(tail_block, render_block(true, 101, 12, &hash, tail));
        assert!(tail_block.starts_with(
            "esuna: identical to the previous run of this command (exit=101, 12 lines, raw="
        ));
        assert!(tail_block.ends_with(tail));
        let marker = render_block(false, 101, 12, &hash, tail);
        assert_eq!(marker.lines().count(), 1);
        assert!(!marker.contains("five"));

        let raw = "x".repeat(400);
        let shown = "x".repeat(200);
        assert!(!collapse_fits(&"y".repeat(300), &shown, &raw));
        assert!(collapse_fits(&"y".repeat(40), &shown, &raw));
        assert!(!collapse_fits(&"y".repeat(500), &"z".repeat(600), &raw));
    }
}
