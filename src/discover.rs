//! Read host session logs for commands esuna never wrapped.

use crate::filters::{self, Filter};
use crate::history::{self, shell_words};
use crate::tokens::estimate_token_len;
use serde::Serialize;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const TRIVIAL: &[&str] = &[
    "cd", "echo", "export", "set", "pwd", "true", "false", "alias", "unset", "pushd", "popd",
    "source", "eval", "exit", "return", "local", "readonly", "umask", "hash", "type", ":", ".",
];

#[derive(Clone, Debug)]
pub struct Observed {
    pub command: String,
    pub class: String,
    pub output: String,
    pub ts: Option<i64>,
}

pub trait SessionReader {
    fn push_line(&mut self, line: &str);
    fn observations(&self) -> &[Observed];
    fn saw_json(&self) -> bool;
}

struct ClaudeReader {
    pending: Vec<(String, String, Option<i64>)>,
    out: Vec<Observed>,
    saw_json: bool,
}

struct CodexReader {
    out: Vec<Observed>,
    saw_json: bool,
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let mut source = Source::Auto;
    let mut path: Option<PathBuf> = None;
    let mut since = "30d".to_string();
    let mut min_bytes: u64 = 4096;
    let mut top: usize = 20;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--" => {}
            "--json" => json = true,
            "--from" => {
                index += 1;
                source = Source::parse(required(args, index, "--from")?)?;
            }
            "--path" => {
                index += 1;
                path = Some(PathBuf::from(required(args, index, "--path")?));
            }
            "--since" => {
                index += 1;
                since = required(args, index, "--since")?.to_string();
            }
            "--min-bytes" => {
                index += 1;
                min_bytes = required(args, index, "--min-bytes")?
                    .parse()
                    .map_err(|_| "usage: --min-bytes <n>".to_string())?;
            }
            "--top" => {
                index += 1;
                top = required(args, index, "--top")?
                    .parse()
                    .map_err(|_| "usage: --top <n>".to_string())?;
            }
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => return Err(format!("unexpected argument {other}")),
        }
        index += 1;
    }
    let cutoff = if since == "all" {
        None
    } else {
        Some(history::parse_window(&since).map(|window| now_secs().saturating_sub(window as i64))?)
    };
    let files = match path {
        Some(path) => files_from(&path)?,
        None => default_files(source),
    };
    let filters = filters::load_filters();
    let mut warnings = Vec::new();
    let mut observed = Vec::new();
    for file in &files {
        match read_file(file, source) {
            Ok(batch) => {
                if batch.observed.is_empty() && (batch.saw_json || file_nonempty(file)) {
                    warnings.push(format!(
                        "discover: 0 commands parsed from {} (format changed?)",
                        file.display()
                    ));
                }
                observed.extend(batch.observed);
            }
            Err(err) => warnings.push(format!("discover: {}: {err}", file.display())),
        }
    }
    for warning in &warnings {
        eprintln!("{warning}");
    }
    let report = summarize(&observed, &filters, cutoff, min_bytes, top);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|err| err.to_string())?
        );
    } else {
        print!("{}", render_report(&report));
    }
    Ok(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Auto,
    Claude,
    Codex,
}

impl Source {
    fn parse(text: &str) -> Result<Self, String> {
        match text {
            "auto" => Ok(Source::Auto),
            "claude" => Ok(Source::Claude),
            "codex" => Ok(Source::Codex),
            other => Err(format!("unknown --from {other}")),
        }
    }
}

pub struct ReadBatch {
    pub observed: Vec<Observed>,
    pub saw_json: bool,
}

pub fn read_file(path: &Path, source: Source) -> Result<ReadBatch, String> {
    let text = fs::read_to_string(path).map_err(|err| err.to_string())?;
    let source = match source {
        Source::Auto => detect_source(&text),
        other => other,
    };
    let mut reader: Box<dyn SessionReader> = match source {
        Source::Codex => Box::new(CodexReader {
            out: Vec::new(),
            saw_json: false,
        }),
        Source::Claude | Source::Auto => Box::new(ClaudeReader {
            pending: Vec::new(),
            out: Vec::new(),
            saw_json: false,
        }),
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        reader.push_line(trimmed);
    }
    Ok(ReadBatch {
        observed: reader.observations().to_vec(),
        saw_json: reader.saw_json(),
    })
}

fn detect_source(text: &str) -> Source {
    if text.contains("\"CommandExecution\"") || text.contains("\"event_msg\"") {
        Source::Codex
    } else {
        Source::Claude
    }
}

fn file_nonempty(path: &Path) -> bool {
    fs::read_to_string(path)
        .map(|text| text.lines().any(|line| !line.trim().is_empty()))
        .unwrap_or(false)
}

impl SessionReader for ClaudeReader {
    fn push_line(&mut self, line: &str) {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        self.saw_json = true;
        let ts = value
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(parse_timestamp);
        let Some(content) = value.pointer("/message/content").and_then(Value::as_array) else {
            return;
        };
        for part in content {
            match part.get("type").and_then(Value::as_str) {
                Some("tool_use") if part.get("name").and_then(Value::as_str) == Some("Bash") => {
                    let Some(command) = part.pointer("/input/command").and_then(Value::as_str)
                    else {
                        continue;
                    };
                    let Some(id) = part.get("id").and_then(Value::as_str) else {
                        continue;
                    };
                    self.pending.push((id.to_string(), command.to_string(), ts));
                }
                Some("tool_result") => {
                    let Some(id) = part.get("tool_use_id").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(pos) = self
                        .pending
                        .iter()
                        .position(|(pending, _, _)| pending == id)
                    else {
                        continue;
                    };
                    let (_, command, ts_use) = self.pending.remove(pos);
                    self.out.push(observe(
                        command,
                        tool_text(part.get("content")),
                        ts_use.or(ts),
                    ));
                }
                _ => {}
            }
        }
    }

    fn observations(&self) -> &[Observed] {
        &self.out
    }

    fn saw_json(&self) -> bool {
        self.saw_json
    }
}

impl SessionReader for CodexReader {
    fn push_line(&mut self, line: &str) {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        self.saw_json = true;
        let ts = value
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(parse_timestamp);
        let Some(item) = value.pointer("/payload/item") else {
            return;
        };
        if item.get("type").and_then(Value::as_str) != Some("CommandExecution") {
            return;
        }
        let Some(command) = command_text(item.get("command")) else {
            return;
        };
        let output = item
            .get("aggregated_output")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.out.push(observe(command, output, ts));
    }

    fn observations(&self) -> &[Observed] {
        &self.out
    }

    fn saw_json(&self) -> bool {
        self.saw_json
    }
}

fn observe(command: String, output: String, ts: Option<i64>) -> Observed {
    let class = history::classify_command(&command);
    Observed {
        command,
        class,
        output,
        ts,
    }
}

fn command_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Array(items) => {
            let words: Vec<String> = items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            if words.is_empty() {
                None
            } else if let Some(script) = shell_script(&words) {
                Some(script)
            } else {
                Some(words.join(" "))
            }
        }
        _ => None,
    }
}

fn shell_script(words: &[String]) -> Option<String> {
    let bin = words.first()?.rsplit(['/', '\\']).next()?;
    if !matches!(bin, "sh" | "bash" | "zsh" | "dash") {
        return None;
    }
    let mut index = 1;
    while index < words.len() {
        if words[index] == "-c" || words[index] == "-lc" || words[index] == "-cl" {
            return words.get(index + 1).cloned();
        }
        if words[index].starts_with('-') {
            index += 1;
            continue;
        }
        break;
    }
    None
}

fn tool_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                item.get("text")
                    .and_then(Value::as_str)
                    .or_else(|| item.as_str())
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DiscoverRow {
    pub class: String,
    pub calls: u64,
    pub total_bytes: u64,
    pub est_tokens: u64,
    pub p95_bytes: u64,
    pub example: String,
    pub learn: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiscoverReport {
    pub note: &'static str,
    pub commands: Vec<DiscoverRow>,
}

fn summarize(
    observed: &[Observed],
    filters: &[Filter],
    cutoff: Option<i64>,
    min_bytes: u64,
    top: usize,
) -> DiscoverReport {
    let mut groups: Vec<Group> = Vec::new();
    for item in observed {
        if let Some(cut) = cutoff {
            if item.ts.map(|ts| ts < cut).unwrap_or(false) {
                continue;
            }
        }
        if item.class.is_empty() || trivial(&item.class) || covered(&item.class, filters) {
            continue;
        }
        if let Some(group) = groups.iter_mut().find(|group| group.class == item.class) {
            group.calls += 1;
            group.total_bytes += item.output.len() as u64;
            group.est_tokens += estimate_token_len(item.output.len()) as u64;
            group.sizes.push(item.output.len() as u64);
            if item.ts >= group.example_ts {
                group.example = elide(&item.class, &item.command);
                group.example_ts = item.ts;
            }
        } else {
            groups.push(Group {
                class: item.class.clone(),
                calls: 1,
                total_bytes: item.output.len() as u64,
                est_tokens: estimate_token_len(item.output.len()) as u64,
                sizes: vec![item.output.len() as u64],
                example: elide(&item.class, &item.command),
                example_ts: item.ts,
            });
        }
    }
    let mut commands: Vec<DiscoverRow> = groups
        .into_iter()
        .filter(|group| group.total_bytes >= min_bytes)
        .map(|group| DiscoverRow {
            learn: format!("esuna learn \"{}\"", group.class),
            class: group.class,
            calls: group.calls,
            total_bytes: group.total_bytes,
            est_tokens: group.est_tokens,
            p95_bytes: percentile_95(&group.sizes),
            example: group.example,
        })
        .collect();
    commands.sort_by(|a, b| {
        b.total_bytes
            .cmp(&a.total_bytes)
            .then(a.class.cmp(&b.class))
    });
    commands.truncate(top);
    DiscoverReport {
        note: history::BILL_NOTE,
        commands,
    }
}

struct Group {
    class: String,
    calls: u64,
    total_bytes: u64,
    est_tokens: u64,
    sizes: Vec<u64>,
    example: String,
    example_ts: Option<i64>,
}

fn trivial(class: &str) -> bool {
    let argv0 = class.split_whitespace().next().unwrap_or(class);
    TRIVIAL.contains(&argv0)
}

fn covered(class: &str, filters: &[Filter]) -> bool {
    filters.iter().any(|filter| filter.pattern.is_match(class))
}

fn elide(class: &str, command: &str) -> String {
    let words = shell_words(command);
    if words.len() > class.split_whitespace().count() {
        format!("{class} …")
    } else {
        class.to_string()
    }
}

fn percentile_95(sizes: &[u64]) -> u64 {
    if sizes.is_empty() {
        return 0;
    }
    let mut sorted = sizes.to_vec();
    sorted.sort_unstable();
    let rank = ((sorted.len() as f64) * 0.95).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

pub fn render_report(report: &DiscoverReport) -> String {
    let mut out = format!("note: {}\n", report.note);
    out.push_str("class | calls | total result bytes | est tokens | p95 bytes | example\n");
    for row in &report.commands {
        out.push_str(&format!(
            "{} | {} | {} | {} | {} | {}\n",
            row.class, row.calls, row.total_bytes, row.est_tokens, row.p95_bytes, row.example
        ));
        out.push_str(&row.learn);
        out.push('\n');
    }
    out
}

fn files_from(path: &Path) -> Result<Vec<PathBuf>, String> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    if !path.is_dir() {
        return Err(format!("path not found: {}", path.display()));
    }
    let mut files = Vec::new();
    walk_jsonl(path, &mut files);
    files.sort();
    Ok(files)
}

fn walk_jsonl(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(|entry| entry.ok()) {
        let path = entry.path();
        if path.is_dir() {
            walk_jsonl(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "jsonl") {
            out.push(path);
        }
    }
}

fn default_files(source: Source) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let home = std::env::var("HOME").unwrap_or_default();
    if home.is_empty() {
        return files;
    }
    let home = PathBuf::from(home);
    if matches!(source, Source::Auto | Source::Claude) {
        walk_jsonl(&home.join(".claude/projects"), &mut files);
    }
    if matches!(source, Source::Auto | Source::Codex) {
        let codex = std::env::var("CODEX_HOME")
            .ok()
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"));
        walk_jsonl(&codex.join("sessions"), &mut files);
    }
    files.sort();
    files
}

fn required<'a>(args: &'a [String], index: usize, flag: &str) -> Result<&'a str, String> {
    args.get(index)
        .map(String::as_str)
        .ok_or_else(|| format!("usage: {flag} <value>"))
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|dur| dur.as_secs() as i64)
        .unwrap_or(0)
}

fn parse_timestamp(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let year: i64 = std::str::from_utf8(&bytes[0..4]).ok()?.parse().ok()?;
    let month: i64 = std::str::from_utf8(&bytes[5..7]).ok()?.parse().ok()?;
    let day: i64 = std::str::from_utf8(&bytes[8..10]).ok()?.parse().ok()?;
    let hour: i64 = std::str::from_utf8(&bytes[11..13]).ok()?.parse().ok()?;
    let minute: i64 = std::str::from_utf8(&bytes[14..16]).ok()?.parse().ok()?;
    let second: i64 = std::str::from_utf8(&bytes[17..19]).ok()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut days = days_before_year(year) + days_before_month(year, month) + day - 1;
    days -= days_before_year(1970);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

fn days_before_year(year: i64) -> i64 {
    let y = year - 1;
    y * 365 + y / 4 - y / 100 + y / 400
}

fn days_before_month(year: i64, month: i64) -> i64 {
    const DAYS: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let mut days = DAYS[(month as usize) - 1];
    if month > 2 && is_leap(year) {
        days += 1;
    }
    days
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_timestamps() {
        assert_eq!(parse_timestamp("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_timestamp("2026-12-11T15:00:00.000Z"),
            Some(1_797_001_200)
        );
    }
}
