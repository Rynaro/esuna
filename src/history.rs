//! Per-run counts. Stores a command class, never argv, paths, or output text.

use crate::db;
use rusqlite::params;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const BILL_NOTE: &str = "estimated tokens are ceil(bytes/4), not a provider bill";

pub struct RunRecord {
    pub cmd_class: String,
    pub filter_id: Option<String>,
    pub exit_code: i32,
    pub elapsed_ms: u128,
    pub raw_bytes: usize,
    pub shown_bytes: usize,
    pub est_raw: usize,
    pub est_shown: usize,
    pub lossy: bool,
    pub recall_hash: Option<String>,
    pub command: String,
    pub shown_hash: Option<String>,
    pub raw_hash: String,
    pub summary_tail: Option<String>,
}

pub fn record(run: &RunRecord) {
    if !db::history_enabled() {
        return;
    }
    let Ok(conn) = db::open() else {
        return;
    };
    let class = sanitize_class(&run.cmd_class);
    let ms = i64::try_from(run.elapsed_ms).unwrap_or(i64::MAX);
    let ts = now_secs();
    let session = crate::collapse::sanitized_env_session();
    let _ = conn.execute(
        "INSERT INTO runs (ts, cmd_class, filter_id, exit, ms, raw_bytes, shown_bytes, est_raw, est_shown, lossy, recall_hash, project_hash, session, shown_hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            ts,
            class,
            run.filter_id,
            run.exit_code,
            ms,
            run.raw_bytes as i64,
            run.shown_bytes as i64,
            run.est_raw as i64,
            run.est_shown as i64,
            i64::from(run.lossy),
            run.recall_hash,
            project_hash(),
            session,
            run.shown_hash,
        ],
    );
    let Some(summary_tail) = &run.summary_tail else {
        return;
    };
    let key = crate::collapse::collapse_key(&run.command, ts);
    let _ = conn.execute(
        "INSERT INTO last_run (key, ts, shown_hash, raw_hash, exit, summary_tail)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(key) DO UPDATE SET
           ts = excluded.ts,
           shown_hash = excluded.shown_hash,
           raw_hash = excluded.raw_hash,
           exit = excluded.exit,
           summary_tail = excluded.summary_tail",
        params![
            key,
            ts,
            run.shown_hash,
            run.raw_hash,
            run.exit_code,
            summary_tail,
        ],
    );
}

/// `via` is `recall` for a full read, `lines` for `--lines` / `--head` /
/// `--tail` / `--grep`, or `query` for `esuna query`.
pub fn record_recall(recall_hash: &str, via: &str) {
    if !db::history_enabled() || recall_hash.is_empty() {
        return;
    }
    let via = match via {
        "recall" | "query" | "lines" => via,
        _ => "recall",
    };
    let Ok(conn) = db::open() else {
        return;
    };
    let _ = conn.execute(
        "INSERT INTO recalls (ts, recall_hash, via) VALUES (?1, ?2, ?3)",
        params![now_secs(), recall_hash, via],
    );
}

pub fn clear() -> Result<(), String> {
    let Some(conn) =
        db::open_existing().map_err(|_| "history database is unavailable".to_string())?
    else {
        return Ok(());
    };
    conn.execute_batch("DELETE FROM recalls; DELETE FROM runs; DELETE FROM last_run;")
        .map_err(|_| "history database is unavailable".to_string())
}

pub fn prune(older_than: &str) -> Result<usize, String> {
    let cutoff = cutoff_before(older_than)?;
    let Some(conn) =
        db::open_existing().map_err(|_| "history database is unavailable".to_string())?
    else {
        return Ok(0);
    };
    let runs = conn
        .execute("DELETE FROM runs WHERE ts < ?1", params![cutoff])
        .map_err(|_| "history database is unavailable".to_string())?;
    let recalls = conn
        .execute("DELETE FROM recalls WHERE ts < ?1", params![cutoff])
        .map_err(|_| "history database is unavailable".to_string())?;
    let last = conn
        .execute("DELETE FROM last_run WHERE ts < ?1", params![cutoff])
        .map_err(|_| "history database is unavailable".to_string())?;
    Ok(runs + recalls + last)
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct GainGroup {
    pub key: String,
    pub runs: u64,
    pub lossy_runs: u64,
    pub est_raw: u64,
    pub est_shown: u64,
    pub saved: u64,
    pub recalls: u64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct RecallRate {
    pub recalls: u64,
    pub lossy_runs: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct GainReport {
    pub note: &'static str,
    pub since: String,
    pub by: String,
    pub runs: u64,
    pub lossy_runs: u64,
    pub est_raw: u64,
    pub est_shown: u64,
    pub recalls: u64,
    pub recall_rate: RecallRate,
    pub rows: Vec<GainGroup>,
    pub top_savings: Vec<GainGroup>,
    pub top_recall_rate: Vec<GainGroup>,
}

pub fn gain(since: &str, by: &str) -> Result<GainReport, String> {
    let by = match by {
        "filter" | "command" | "project" => by.to_string(),
        other => return Err(format!("unknown --by {other}")),
    };
    let cutoff = if since == "all" {
        None
    } else {
        Some(cutoff_before(since)?)
    };
    let empty = GainReport {
        note: BILL_NOTE,
        since: since.to_string(),
        by: by.clone(),
        runs: 0,
        lossy_runs: 0,
        est_raw: 0,
        est_shown: 0,
        recalls: 0,
        recall_rate: RecallRate {
            recalls: 0,
            lossy_runs: 0,
        },
        rows: Vec::new(),
        top_savings: Vec::new(),
        top_recall_rate: Vec::new(),
    };
    let conn = match db::open_existing() {
        Ok(Some(conn)) => conn,
        _ => return Ok(empty),
    };
    let mut run_stmt = conn
        .prepare(
            "SELECT ts, cmd_class, filter_id, est_raw, est_shown, lossy, recall_hash, project_hash FROM runs",
        )
        .map_err(|_| "history database is unavailable".to_string())?;
    let run_rows = run_stmt
        .query_map([], |row| {
            Ok(RunRow {
                ts: row.get(0)?,
                cmd_class: row.get(1)?,
                filter_id: row.get(2)?,
                est_raw: row.get::<_, i64>(3)?,
                est_shown: row.get::<_, i64>(4)?,
                lossy: row.get::<_, i64>(5)?,
                recall_hash: row.get(6)?,
                project_hash: row.get(7)?,
            })
        })
        .map_err(|_| "history database is unavailable".to_string())?;
    let mut runs = Vec::new();
    for row in run_rows {
        let row = row.map_err(|_| "history database is unavailable".to_string())?;
        if cutoff.map(|cut| row.ts >= cut).unwrap_or(true) {
            runs.push(row);
        }
    }
    let mut recall_stmt = conn
        .prepare("SELECT id, ts, recall_hash FROM recalls")
        .map_err(|_| "history database is unavailable".to_string())?;
    let recall_rows = recall_stmt
        .query_map([], |row| {
            Ok(RecallRow {
                id: row.get(0)?,
                ts: row.get(1)?,
                recall_hash: row.get(2)?,
            })
        })
        .map_err(|_| "history database is unavailable".to_string())?;
    let mut recalls = Vec::new();
    for row in recall_rows {
        let row = row.map_err(|_| "history database is unavailable".to_string())?;
        if cutoff.map(|cut| row.ts >= cut).unwrap_or(true) {
            recalls.push(row);
        }
    }
    drop(recall_stmt);
    drop(run_stmt);

    let mut groups: BTreeMap<String, GainGroup> = BTreeMap::new();
    let mut hash_owner: BTreeMap<String, (i64, String)> = BTreeMap::new();
    for row in &runs {
        let key = group_key(&by, row);
        let group = groups.entry(key.clone()).or_insert_with(|| GainGroup {
            key,
            runs: 0,
            lossy_runs: 0,
            est_raw: 0,
            est_shown: 0,
            saved: 0,
            recalls: 0,
        });
        group.runs += 1;
        group.est_raw += row.est_raw.max(0) as u64;
        group.est_shown += row.est_shown.max(0) as u64;
        if row.lossy != 0 {
            group.lossy_runs += 1;
        }
        if let Some(hash) = row.recall_hash.as_deref().filter(|hash| !hash.is_empty()) {
            let owner = hash_owner
                .entry(hash.to_string())
                .or_insert((row.ts, group.key.clone()));
            if row.ts >= owner.0 {
                *owner = (row.ts, group.key.clone());
            }
        }
    }
    for group in groups.values_mut() {
        group.saved = group.est_raw.saturating_sub(group.est_shown);
    }
    for recall in &recalls {
        let key = recall
            .recall_hash
            .as_deref()
            .and_then(|hash| hash_owner.get(hash).map(|(_, key)| key.clone()))
            .unwrap_or_else(|| "(none)".to_string());
        let group = groups.entry(key.clone()).or_insert_with(|| GainGroup {
            key,
            runs: 0,
            lossy_runs: 0,
            est_raw: 0,
            est_shown: 0,
            saved: 0,
            recalls: 0,
        });
        group.recalls += 1;
    }
    let mut rows: Vec<GainGroup> = groups.into_values().collect();
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    let runs_n = rows.iter().map(|row| row.runs).sum();
    let lossy = rows.iter().map(|row| row.lossy_runs).sum();
    let est_raw = rows.iter().map(|row| row.est_raw).sum();
    let est_shown = rows.iter().map(|row| row.est_shown).sum();
    let recall_n = rows.iter().map(|row| row.recalls).sum();
    let mut top_savings = rows.clone();
    top_savings.sort_by(|a, b| b.saved.cmp(&a.saved).then(a.key.cmp(&b.key)));
    top_savings.truncate(5);
    let mut top_recall = rows
        .iter()
        .filter(|row| row.lossy_runs > 0)
        .cloned()
        .collect::<Vec<_>>();
    top_recall.sort_by(|a, b| {
        // recalls/lossy, compared crosswise to avoid floats.
        (b.recalls * a.lossy_runs)
            .cmp(&(a.recalls * b.lossy_runs))
            .then(b.recalls.cmp(&a.recalls))
            .then(a.key.cmp(&b.key))
    });
    top_recall.truncate(5);
    Ok(GainReport {
        note: BILL_NOTE,
        since: since.to_string(),
        by,
        runs: runs_n,
        lossy_runs: lossy,
        est_raw,
        est_shown,
        recalls: recall_n,
        recall_rate: RecallRate {
            recalls: recall_n,
            lossy_runs: lossy,
        },
        rows,
        top_savings,
        top_recall_rate: top_recall,
    })
}

pub fn render_gain(report: &GainReport) -> String {
    let mut out = String::new();
    out.push_str(&format!("note: {}\n", report.note));
    out.push_str(&format!("since: {}\n", report.since));
    out.push_str(&format!("by: {}\n", report.by));
    out.push_str(&format!("runs: {}\n", report.runs));
    out.push_str(&format!("lossy runs: {}\n", report.lossy_runs));
    out.push_str(&format!(
        "est tokens: {} -> {}\n",
        report.est_raw, report.est_shown
    ));
    out.push_str(&format!("recalls: {}\n", report.recalls));
    out.push_str(&format!(
        "recall rate: {}/{}\n",
        report.recall_rate.recalls, report.recall_rate.lossy_runs
    ));
    out.push_str("top savings:\n");
    for row in &report.top_savings {
        out.push_str(&format!(
            "  {}  saved {}  ({} -> {}, {} runs)\n",
            row.key, row.saved, row.est_raw, row.est_shown, row.runs
        ));
    }
    out.push_str("top recall rate:\n");
    for row in &report.top_recall_rate {
        out.push_str(&format!(
            "  {}  {}/{}\n",
            row.key, row.recalls, row.lossy_runs
        ));
    }
    out
}

/// `argv0` plus one subcommand-shaped word. Later arguments are dropped.
pub fn classify_argv(argv: &[&str]) -> String {
    let mut args: Vec<&str> = argv
        .iter()
        .copied()
        .filter(|word| !word.is_empty())
        .collect();
    if args.len() >= 2 && args[0] == "bundle" && args[1] == "exec" {
        args.drain(..2);
    }
    if let Some(script) = shell_script(&args) {
        let words = shell_words(&script);
        let refs: Vec<&str> = words.iter().map(String::as_str).collect();
        return classify_words(&refs);
    }
    classify_words(&args)
}

pub fn classify_command(command: &str) -> String {
    let words = shell_words(command);
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    classify_argv(&refs)
}

fn sanitize_class(class: &str) -> String {
    class
        .chars()
        .filter(|ch| *ch != '\n' && *ch != '\0')
        .take(128)
        .collect()
}

fn classify_words(words: &[&str]) -> String {
    let Some(argv0) = words.first() else {
        return String::new();
    };
    let argv0 = argv0.rsplit(['/', '\\']).next().unwrap_or(argv0);
    let mut class = argv0.to_string();
    for word in words.iter().skip(1) {
        if word.starts_with('-') || word.starts_with('+') {
            continue;
        }
        if word.contains('/') || word.contains('\\') || word.contains('=') || word.contains(' ') {
            break;
        }
        if is_subcommand(word) {
            class.push(' ');
            class.push_str(word);
        }
        break;
    }
    class
}

fn is_subcommand(word: &str) -> bool {
    let mut chars = word.chars();
    match chars.next() {
        Some(ch) if ch.is_ascii_alphabetic() => {}
        _ => return false,
    }
    let rest = chars.count();
    rest < 32
        && word
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn shell_script(args: &[&str]) -> Option<String> {
    let bin = args.first()?.rsplit(['/', '\\']).next()?;
    if !matches!(bin, "sh" | "bash" | "zsh" | "dash") {
        return None;
    }
    let mut index = 1;
    while index < args.len() {
        if args[index] == "-c" || args[index] == "-lc" || args[index] == "-cl" {
            return args.get(index + 1).map(|script| (*script).to_string());
        }
        if args[index].starts_with('-') {
            index += 1;
            continue;
        }
        break;
    }
    None
}

pub fn shell_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(ch) = chars.next() {
        match quote {
            Some(mark) if ch == mark => quote = None,
            Some(_) => current.push(ch),
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
            None if ch == '\\' => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

pub fn parse_window(text: &str) -> Result<u64, String> {
    if text == "all" {
        return Err("window".into());
    }
    let Some(number) = text.strip_suffix('d') else {
        return Err(format!(
            "expected a window like 7d, 30d, or all, got {text}"
        ));
    };
    let days: u64 = number
        .parse()
        .map_err(|_| format!("expected a window like 7d, 30d, or all, got {text}"))?;
    Ok(days.saturating_mul(86_400))
}

fn cutoff_before(window: &str) -> Result<i64, String> {
    let seconds = parse_window(window)?;
    Ok(now_secs().saturating_sub(i64::try_from(seconds).unwrap_or(i64::MAX)))
}

pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub(crate) fn project_hash() -> String {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let canon = cwd.canonicalize().unwrap_or(cwd);
    let bytes = canon.to_string_lossy();
    let digest = Sha256::digest(bytes.as_bytes());
    hex12(digest.as_slice())
}

fn hex12(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::new();
    for byte in bytes.iter().take(6) {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

fn group_key(by: &str, row: &RunRow) -> String {
    match by {
        "command" => {
            if row.cmd_class.is_empty() {
                "(none)".to_string()
            } else {
                row.cmd_class.clone()
            }
        }
        "project" => row.project_hash.clone().unwrap_or_else(|| "(none)".into()),
        _ => row.filter_id.clone().unwrap_or_else(|| "(none)".into()),
    }
}

struct RunRow {
    ts: i64,
    cmd_class: String,
    filter_id: Option<String>,
    est_raw: i64,
    est_shown: i64,
    lossy: i64,
    recall_hash: Option<String>,
    project_hash: Option<String>,
}

struct RecallRow {
    #[allow(dead_code)]
    id: i64,
    ts: i64,
    recall_hash: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_keeps_a_subcommand_and_drops_later_args() {
        assert_eq!(
            classify_argv(&["git", "status", "SECRET_ARG_123"]),
            "git status"
        );
        assert_eq!(
            classify_argv(&["python3", "-c", "print(1)", "SECRET_ARG_123"]),
            "python3"
        );
        assert_eq!(
            classify_argv(&["bundle", "exec", "rspec", "spec/foo_spec.rb"]),
            "rspec"
        );
        assert_eq!(
            classify_argv(&["/bin/zsh", "-lc", "docker build ."]),
            "docker build"
        );
        assert_eq!(classify_command("cargo test -- --nocapture"), "cargo test");
    }
}
