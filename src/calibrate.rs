//! Recall-driven calibration. Reads a user file and never rewrites it at runtime.
//! `--apply` is the only writer, and it only loosens.

use crate::db;
use crate::history::{self, BILL_NOTE};
use crate::recall::{self, RecallPolicy};
use crate::trust;
use rusqlite::Connection;
use serde::Deserialize;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ratio {
    pub num: u128,
    pub den: u128,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowStats {
    pub lossy_runs: u64,
    pub recalls: u64,
    pub median_saved_tokens: u64,
}

impl WindowStats {
    pub fn empty() -> Self {
        Self {
            lossy_runs: 0,
            recalls: 0,
            median_saved_tokens: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Sample {
    pub ts: i64,
    pub filter_id: String,
    pub lossy: bool,
    pub est_raw: u64,
    pub est_shown: u64,
    pub recall_hash: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RecallSample {
    pub ts: i64,
    pub recall_hash: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct FilterRow {
    pub id: String,
    pub lossy_runs: u64,
    pub recalls: u64,
    pub recall_rate: String,
    pub median_saved_tokens: u64,
    pub loosen: u8,
    pub proposed: u8,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub note: &'static str,
    pub since: String,
    pub min_runs: u64,
    pub threshold: String,
    pub dry_run: bool,
    pub filters: Vec<FilterRow>,
}

pub fn parse_ratio(text: &str) -> Result<Ratio, String> {
    if text.is_empty() || text.starts_with('+') || text.starts_with('-') {
        return Err(format!("invalid threshold {text}"));
    }
    let (whole, frac) = match text.split_once('.') {
        Some((whole, frac)) => (whole, frac),
        None => (text, ""),
    };
    if whole.is_empty() && frac.is_empty() {
        return Err(format!("invalid threshold {text}"));
    }
    if !whole.bytes().all(|byte| byte.is_ascii_digit())
        || !frac.bytes().all(|byte| byte.is_ascii_digit())
        || frac.len() > 6
    {
        return Err(format!("invalid threshold {text}"));
    }
    let den = if frac.is_empty() {
        1u128
    } else {
        10u128.pow(frac.len() as u32)
    };
    let whole_n: u128 = if whole.is_empty() {
        0
    } else {
        whole
            .parse()
            .map_err(|_| format!("invalid threshold {text}"))?
    };
    let frac_n: u128 = if frac.is_empty() {
        0
    } else {
        frac.parse()
            .map_err(|_| format!("invalid threshold {text}"))?
    };
    let num = whole_n
        .checked_mul(if frac.is_empty() { 1 } else { den })
        .and_then(|value| value.checked_add(frac_n))
        .ok_or_else(|| format!("invalid threshold {text}"))?;
    Ok(Ratio { num, den })
}

pub fn rate_above(recalls: u64, lossy: u64, threshold: &Ratio) -> bool {
    if lossy == 0 || threshold.den == 0 {
        return false;
    }
    let recalls = u128::from(recalls);
    let lossy = u128::from(lossy);
    recalls.saturating_mul(threshold.den) > threshold.num.saturating_mul(lossy)
}

pub fn median(values: &mut [u64]) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        values[mid - 1].saturating_add(values[mid]) / 2
    }
}

pub fn propose(
    current: u8,
    full: &WindowStats,
    since_cal: &WindowStats,
    min_runs: u64,
    threshold: &Ratio,
) -> u8 {
    let current = current.min(2);
    if current >= 2 {
        return 2;
    }
    if current == 0 {
        if full.lossy_runs >= min_runs && rate_above(full.recalls, full.lossy_runs, threshold) {
            return 1;
        }
        return 0;
    }
    if since_cal.lossy_runs > 0 && rate_above(since_cal.recalls, since_cal.lossy_runs, threshold) {
        return 2;
    }
    1
}

pub fn accumulate(
    runs: &[Sample],
    recalls: &[RecallSample],
    since: i64,
) -> BTreeMap<String, WindowStats> {
    let mut saved: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let mut lossy: BTreeMap<String, u64> = BTreeMap::new();
    let mut owners: BTreeMap<String, Vec<(i64, String)>> = BTreeMap::new();
    for run in runs {
        if run.ts < since {
            continue;
        }
        let id = if run.filter_id.is_empty() {
            "(none)".to_string()
        } else {
            run.filter_id.clone()
        };
        if !run.lossy {
            continue;
        }
        *lossy.entry(id.clone()).or_insert(0) += 1;
        saved
            .entry(id.clone())
            .or_default()
            .push(run.est_raw.saturating_sub(run.est_shown));
        if let Some(hash) = run.recall_hash.as_deref().filter(|hash| !hash.is_empty()) {
            owners
                .entry(hash.to_string())
                .or_default()
                .push((run.ts, id));
        }
    }
    let mut recall_counts: BTreeMap<String, u64> = BTreeMap::new();
    for recall in recalls {
        if recall.ts < since || recall.recall_hash.is_empty() {
            continue;
        }
        let Some(candidates) = owners.get(&recall.recall_hash) else {
            continue;
        };
        let Some((_, id)) = candidates
            .iter()
            .filter(|(ts, _)| *ts <= recall.ts)
            .max_by_key(|(ts, _)| *ts)
        else {
            continue;
        };
        *recall_counts.entry(id.clone()).or_insert(0) += 1;
    }
    let mut out = BTreeMap::new();
    for (id, lossy_runs) in lossy {
        let mut tokens = saved.remove(&id).unwrap_or_default();
        out.insert(
            id.clone(),
            WindowStats {
                lossy_runs,
                recalls: recall_counts.remove(&id).unwrap_or(0),
                median_saved_tokens: median(&mut tokens),
            },
        );
    }
    out
}

pub fn calibration_path() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    if home.is_empty() {
        return None;
    }
    Some(Path::new(&home).join(".config/esuna/calibration.toml"))
}

pub fn read_levels_from(path: &Path) -> BTreeMap<String, u8> {
    let Ok(text) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let Ok(file) = toml::from_str::<CalFile>(&text) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (id, row) in file.filters {
        let level = row.loosen.min(2);
        if level > 0 {
            out.insert(id, level);
        }
    }
    out
}

pub fn read_levels() -> BTreeMap<String, u8> {
    match calibration_path() {
        Some(path) if path.is_file() => read_levels_from(&path),
        _ => BTreeMap::new(),
    }
}

pub fn render_calibration(levels: &BTreeMap<String, u8>) -> String {
    let mut out = String::from("# written by esuna calibrate; delete or run --reset to undo\n");
    for (id, loosen) in levels {
        let loosen = (*loosen).min(2);
        if loosen == 0 {
            continue;
        }
        out.push('\n');
        out.push_str("[filters.");
        out.push_str(&toml_key(id));
        out.push_str("]\nloosen = ");
        out.push_str(&loosen.to_string());
        out.push('\n');
    }
    out
}

fn toml_key(id: &str) -> String {
    let bare = !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
    if bare {
        id.to_string()
    } else {
        format!("\"{}\"", id.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

pub fn report(
    since: &str,
    min_runs: u64,
    threshold_text: &str,
    dry_run: bool,
) -> Result<Report, String> {
    let threshold = parse_ratio(threshold_text)?;
    let seconds = history::parse_window(since)?;
    let now = history::now_secs();
    let cutoff = now.saturating_sub(i64::try_from(seconds).unwrap_or(i64::MAX));
    let (runs, recalls) = load_samples()?;
    let full = accumulate(&runs, &recalls, cutoff);
    let calibrated = calibration_path().filter(|path| path.is_file());
    let since_cut = calibrated
        .as_ref()
        .and_then(|path| file_mtime(path))
        .unwrap_or(i64::MAX);
    let since_cal = if calibrated.is_some() {
        accumulate(&runs, &recalls, since_cut)
    } else {
        BTreeMap::new()
    };
    let current = read_levels();
    let mut ids: BTreeMap<String, ()> = BTreeMap::new();
    for id in full.keys().chain(since_cal.keys()).chain(current.keys()) {
        if id != "(none)" {
            ids.insert(id.clone(), ());
        }
    }
    let mut filters = Vec::new();
    for id in ids.into_keys() {
        let full_stats = full.get(&id).cloned().unwrap_or_else(WindowStats::empty);
        let since_stats = since_cal
            .get(&id)
            .cloned()
            .unwrap_or_else(WindowStats::empty);
        let loosen = current.get(&id).copied().unwrap_or(0).min(2);
        let proposed = propose(loosen, &full_stats, &since_stats, min_runs, &threshold);
        if full_stats.lossy_runs == 0 && loosen == 0 && proposed == 0 {
            continue;
        }
        filters.push(FilterRow {
            id,
            lossy_runs: full_stats.lossy_runs,
            recalls: full_stats.recalls,
            recall_rate: format!("{}/{}", full_stats.recalls, full_stats.lossy_runs),
            median_saved_tokens: full_stats.median_saved_tokens,
            loosen,
            proposed,
        });
    }
    Ok(Report {
        note: BILL_NOTE,
        since: since.to_string(),
        min_runs,
        threshold: threshold_text.to_string(),
        dry_run,
        filters,
    })
}

pub fn render_report(report: &Report) -> String {
    let mut out = String::new();
    out.push_str(&format!("note: {}\n", report.note));
    out.push_str(&format!("since: {}\n", report.since));
    out.push_str(&format!("min_runs: {}\n", report.min_runs));
    out.push_str(&format!("threshold: {}\n", report.threshold));
    out.push_str(if report.dry_run {
        "mode: dry-run\n"
    } else {
        "mode: apply\n"
    });
    for row in &report.filters {
        out.push_str(&format!(
            "{}  lossy_runs={}  recalls={}  recall_rate={}  median_saved_tokens={}  loosen={}  proposed={}\n",
            row.id,
            row.lossy_runs,
            row.recalls,
            row.recall_rate,
            row.median_saved_tokens,
            row.loosen,
            row.proposed
        ));
    }
    out
}

pub fn apply(report: &Report) -> Result<PathBuf, String> {
    let path = calibration_path().ok_or("HOME is not set")?;
    let mut levels = read_levels();
    for row in &report.filters {
        let proposed = row.proposed.min(2);
        if proposed == 0 || row.id == "(none)" || row.id.is_empty() {
            continue;
        }
        let current = levels.get(&row.id).copied().unwrap_or(0);
        let next = current.max(proposed).min(2);
        if next >= 1 {
            levels.insert(row.id.clone(), next);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let text = render_calibration(&levels);
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, text).map_err(|err| err.to_string())?;
    fs::rename(&tmp, &path).map_err(|err| err.to_string())?;
    Ok(path)
}

pub fn reset() -> Result<(), String> {
    let Some(path) = calibration_path() else {
        return Ok(());
    };
    if path.is_file() {
        fs::remove_file(&path).map_err(|err| err.to_string())?;
    }
    Ok(())
}

fn file_mtime(path: &Path) -> Option<i64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let secs = modified.duration_since(UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(secs).ok()
}

fn load_samples() -> Result<(Vec<Sample>, Vec<RecallSample>), String> {
    let Some(conn) =
        db::open_existing().map_err(|_| "history database is unavailable".to_string())?
    else {
        return Ok((Vec::new(), Vec::new()));
    };
    read_samples(&conn)
}

fn read_samples(conn: &Connection) -> Result<(Vec<Sample>, Vec<RecallSample>), String> {
    let mut run_stmt = conn
        .prepare("SELECT ts, filter_id, est_raw, est_shown, lossy, recall_hash FROM runs")
        .map_err(|_| "history database is unavailable".to_string())?;
    let run_rows = run_stmt
        .query_map([], |row| {
            let est_raw: Option<i64> = row.get(2)?;
            let est_shown: Option<i64> = row.get(3)?;
            let lossy: Option<i64> = row.get(4)?;
            Ok(Sample {
                ts: row.get(0)?,
                filter_id: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                lossy: lossy.unwrap_or(0) != 0,
                est_raw: est_raw.unwrap_or(0).max(0) as u64,
                est_shown: est_shown.unwrap_or(0).max(0) as u64,
                recall_hash: row.get(5)?,
            })
        })
        .map_err(|_| "history database is unavailable".to_string())?;
    let mut runs = Vec::new();
    for row in run_rows {
        runs.push(row.map_err(|_| "history database is unavailable".to_string())?);
    }
    drop(run_stmt);
    let mut recall_stmt = conn
        .prepare("SELECT ts, recall_hash FROM recalls")
        .map_err(|_| "history database is unavailable".to_string())?;
    let recall_rows = recall_stmt
        .query_map([], |row| {
            Ok(RecallSample {
                ts: row.get(0)?,
                recall_hash: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            })
        })
        .map_err(|_| "history database is unavailable".to_string())?;
    let mut recalls = Vec::new();
    for row in recall_rows {
        recalls.push(row.map_err(|_| "history database is unavailable".to_string())?);
    }
    Ok((runs, recalls))
}

pub fn render_doctor() -> String {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let home = std::env::var("HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let binary = std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    let mut out = String::new();
    out.push_str(&format!("esuna {}\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!("binary: {binary}\n"));
    for (name, paths) in host_paths(&cwd, home.as_deref()) {
        out.push_str(&host_line(name, &paths));
        out.push('\n');
    }
    out.push_str(&project_block(&cwd));
    out.push_str(&database_line());
    out.push('\n');
    out.push_str(&recall_line());
    out.push('\n');
    out.push_str(&calibration_block());
    out.push_str(&format!("note: {BILL_NOTE}\n"));
    out
}

fn host_paths(cwd: &Path, home: Option<&Path>) -> Vec<(&'static str, Vec<PathBuf>)> {
    let mut claude = vec![cwd.join(".claude/settings.json")];
    let mut cursor = vec![cwd.join(".cursor/hooks.json")];
    let mut codex = vec![cwd.join(".codex/hooks.json")];
    let mut opencode = vec![cwd.join(".opencode/plugins/esuna.ts")];
    if let Some(home) = home {
        claude.push(home.join(".claude/settings.json"));
        cursor.push(home.join(".cursor/hooks.json"));
        codex.push(home.join(".codex/hooks.json"));
        opencode.push(home.join(".config/opencode/plugins/esuna.ts"));
    }
    if let Some(dir) = nonempty_env("CLAUDE_CONFIG_DIR") {
        claude.push(dir.join("settings.json"));
    }
    if let Some(dir) = nonempty_env("CODEX_HOME") {
        codex.push(dir.join("hooks.json"));
    }
    vec![
        ("claude", claude),
        ("cursor", cursor),
        ("codex", codex),
        ("opencode", opencode),
    ]
}

fn nonempty_env(key: &str) -> Option<PathBuf> {
    let value = std::env::var(key).ok()?;
    if value.is_empty() {
        None
    } else {
        Some(PathBuf::from(value))
    }
}

fn host_line(name: &str, paths: &[PathBuf]) -> String {
    let mut hits = Vec::new();
    for path in paths {
        if marks_hook(path) {
            hits.push(path.display().to_string());
        }
    }
    hits.sort();
    hits.dedup();
    if hits.is_empty() {
        format!("{name}: not installed")
    } else {
        format!("{name}: installed {}", hits.join(", "))
    }
}

fn marks_hook(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    if text.contains("esuna hook") {
        return true;
    }
    path.file_name().is_some_and(|name| name == "esuna.ts")
        && text.contains("esuna")
        && text.contains("hook")
}

fn project_block(cwd: &Path) -> String {
    let Some(root) = trust::project_root(cwd) else {
        return "project filters: none\n".to_string();
    };
    let files = trust::inspect(&root);
    if files.is_empty() {
        return "project filters: none\n".to_string();
    }
    let store = trust::load_store();
    let mut rows: Vec<String> = files
        .iter()
        .map(|file| format!("  {} {}", file.relative, store.label(&root, file)))
        .collect();
    rows.sort();
    let mut out = String::from("project filters:\n");
    for row in rows {
        out.push_str(&row);
        out.push('\n');
    }
    out
}

fn database_line() -> String {
    match db::db_path() {
        Some(path) if path.is_file() => {
            let bytes = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            format!("database: {} {bytes} bytes", path.display())
        }
        _ => "database: none".to_string(),
    }
}

fn recall_line() -> String {
    let policy = RecallPolicy::from_env();
    let dir = recall::recall_dir();
    let bytes = if dir.is_dir() { dir_bytes(&dir) } else { 0 };
    let mut line = format!(
        "recall: {} {bytes} bytes (cap {}, ttl {}d)",
        dir.display(),
        policy.max_total_bytes,
        policy.ttl_days
    );
    if bytes > policy.max_total_bytes {
        line.push_str(" over cap");
    }
    line
}

fn dir_bytes(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn calibration_block() -> String {
    let levels = read_levels();
    if levels.is_empty() {
        return "calibration: none\n".to_string();
    }
    let mut out = String::from("calibration:\n");
    for (id, level) in levels {
        out.push_str(&format!("  {id} loosen={level}\n"));
    }
    out
}

#[derive(Deserialize, Default)]
struct CalFile {
    #[serde(default)]
    filters: BTreeMap<String, LoosenFilter>,
}

#[derive(Deserialize, Default)]
struct LoosenFilter {
    #[serde(default)]
    loosen: u8,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ratio(text: &str) -> Ratio {
        parse_ratio(text).unwrap()
    }

    #[test]
    fn recall_rate_is_strictly_above_the_threshold() {
        let threshold = ratio("0.15");
        assert!(!rate_above(3, 20, &threshold));
        assert!(rate_above(4, 20, &threshold));
        assert!(rate_above(3, 19, &threshold));
        assert!(!rate_above(0, 10, &threshold));
        assert!(!rate_above(1, 0, &threshold));
        assert_eq!(ratio("0.15"), Ratio { num: 15, den: 100 });
        assert_eq!(ratio("1"), Ratio { num: 1, den: 1 });
    }

    #[test]
    fn median_uses_the_lower_average_on_an_even_count() {
        assert_eq!(median(&mut []), 0);
        assert_eq!(median(&mut [5]), 5);
        assert_eq!(median(&mut [10, 1, 2]), 2);
        assert_eq!(median(&mut [1, 4, 2, 3]), 2);
    }

    #[test]
    fn hysteresis_only_loosens_and_uses_the_since_window() {
        let threshold = ratio("0.15");
        let hot = WindowStats {
            lossy_runs: 20,
            recalls: 4,
            median_saved_tokens: 3,
        };
        let cold = WindowStats {
            lossy_runs: 100,
            recalls: 1,
            median_saved_tokens: 1,
        };
        let one = WindowStats {
            lossy_runs: 1,
            recalls: 1,
            median_saved_tokens: 1,
        };
        let none = WindowStats::empty();
        assert_eq!(propose(0, &hot, &none, 20, &threshold), 1);
        assert_eq!(
            propose(
                0,
                &WindowStats {
                    lossy_runs: 19,
                    recalls: 19,
                    median_saved_tokens: 1,
                },
                &none,
                20,
                &threshold
            ),
            0
        );
        assert_eq!(propose(1, &cold, &hot, 20, &threshold), 2);
        assert_eq!(propose(1, &cold, &one, 20, &threshold), 2);
        assert_eq!(propose(1, &cold, &none, 20, &threshold), 1);
        assert_eq!(
            propose(
                1,
                &hot,
                &WindowStats {
                    lossy_runs: 20,
                    recalls: 3,
                    median_saved_tokens: 1,
                },
                20,
                &threshold
            ),
            1
        );
        assert_eq!(propose(2, &cold, &cold, 20, &threshold), 2);
        assert_eq!(propose(9, &hot, &hot, 20, &threshold), 2);
    }

    #[test]
    fn recalls_follow_the_latest_lossy_hash_owner() {
        let runs = vec![
            Sample {
                ts: 10,
                filter_id: "cargo-test".into(),
                lossy: true,
                est_raw: 10,
                est_shown: 4,
                recall_hash: Some("abc".into()),
            },
            Sample {
                ts: 20,
                filter_id: "pytest".into(),
                lossy: true,
                est_raw: 8,
                est_shown: 2,
                recall_hash: Some("abc".into()),
            },
            Sample {
                ts: 5,
                filter_id: "cargo-test".into(),
                lossy: false,
                est_raw: 4,
                est_shown: 4,
                recall_hash: Some("abc".into()),
            },
        ];
        let recalls = vec![
            RecallSample {
                ts: 30,
                recall_hash: "abc".into(),
            },
            RecallSample {
                ts: 1,
                recall_hash: "abc".into(),
            },
            RecallSample {
                ts: 30,
                recall_hash: "missing".into(),
            },
        ];
        let stats = accumulate(&runs, &recalls, 0);
        assert_eq!(stats["cargo-test"].lossy_runs, 1);
        assert_eq!(stats["cargo-test"].recalls, 0);
        assert_eq!(stats["pytest"].lossy_runs, 1);
        assert_eq!(stats["pytest"].recalls, 1);
        let later = accumulate(&runs, &recalls, 15);
        assert!(!later.contains_key("cargo-test"));
        assert_eq!(later["pytest"].recalls, 1);
    }

    #[test]
    fn calibration_file_writes_only_loosen_one_or_two() {
        let mut levels = BTreeMap::new();
        levels.insert("cargo-test".into(), 1);
        levels.insert("git-diff".into(), 0);
        levels.insert("pytest".into(), 2);
        let text = render_calibration(&levels);
        assert!(text.starts_with("# written by esuna calibrate; delete or run --reset to undo\n"));
        assert!(text.contains("[filters.cargo-test]\nloosen = 1\n"));
        assert!(text.contains("[filters.pytest]\nloosen = 2\n"));
        assert!(!text.contains("git-diff"));
        assert!(!text.contains("loosen = 0"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("calibration.toml");
        fs::write(&path, &text).unwrap();
        assert_eq!(read_levels_from(&path).get("cargo-test"), Some(&1));
        assert_eq!(read_levels_from(&path).get("pytest"), Some(&2));
        fs::write(&path, "this is not toml {{{").unwrap();
        assert!(read_levels_from(&path).is_empty());
        fs::write(&path, "[filters.cargo-test]\nloosen = 9\n").unwrap();
        assert_eq!(read_levels_from(&path).get("cargo-test"), Some(&2));
    }
}
