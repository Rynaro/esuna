//! Session comparison. Byte estimates are a local backstop. Provider totals
//! are recorded only when a usage file is supplied.

pub use crate::assertion_evidence::AssertionEvidenceReport;
use crate::assertion_evidence::{Evidence, Stream};
use crate::filters::Filter;
use crate::strategies::{present, Ctx, Shown};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub name: String,
    pub calls: usize,
    pub bytes_raw: usize,
    pub bytes_filtered: usize,
    pub est_tokens_raw: usize,
    pub est_tokens_filtered: usize,
    pub recall_lines: usize,
    pub violations: Vec<String>,
    pub usage: UsageVerdict,
    pub assertion_evidence: Vec<AssertionEvidenceReport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageVerdict {
    NotRecorded,
    Ok,
    MoreTurns,
    CacheFracture,
    CostRegression,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Usage {
    pub uncached_input: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub output: i64,
    pub turns: i64,
    #[serde(default)]
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct Session {
    name: String,
    calls: Vec<Call>,
}

#[derive(Debug, Deserialize)]
struct Call {
    command: String,
    #[serde(default)]
    stdout: String,
    #[serde(default)]
    stderr: String,
    #[serde(default)]
    fixture: Option<String>,
    #[serde(default)]
    exit: i32,
    assertion_evidence: Option<Evidence>,
}

pub fn evaluate(
    session_path: &Path,
    filters: &[Filter],
    recall_dir: &Path,
    raw_usage: Option<Usage>,
    filtered_usage: Option<Usage>,
) -> Result<Report, String> {
    let text = fs::read_to_string(session_path).map_err(|err| err.to_string())?;
    let session: Session = serde_json::from_str(&text).map_err(|err| err.to_string())?;
    let base = repo_root(session_path);
    let mut bytes_raw = 0;
    let mut bytes_filtered = 0;
    let mut recall_lines = 0;
    let mut violations = Vec::new();
    let mut assertion_evidence = Vec::new();
    for call in &session.calls {
        let (stdout, exit_code) = load_call(call, &base)?;
        let stderr = &call.stderr;
        let raw = format!("{stdout}{stderr}");
        let filter = filters
            .iter()
            .find(|filter| filter.pattern.is_match(&call.command));
        let mut ctx = Ctx::new(&call.command, exit_code);
        ctx.allow_collapse = false;
        let out = if let Some(filter) = filter {
            present(filter, &stdout, &ctx, Some(recall_dir))
        } else {
            original_stream(&stdout)
        };
        let err = if let Some(filter) = filter.filter(|filter| filter.filter_stderr) {
            present(filter, stderr, &ctx, Some(recall_dir))
        } else {
            original_stream(stderr)
        };
        if let Some(evidence) = &call.assertion_evidence {
            let (original, presented) = match evidence.stream {
                Stream::Stdout => (&stdout, &out),
                Stream::Stderr => (stderr, &err),
            };
            let score = evidence
                .score(original, &presented.text, presented.archived.as_deref())
                .map_err(|err| format!("{}: {err}", call.command))?;
            if score.after_recovery < score.required {
                violations.push(format!(
                    "{}: {} required assertions missing from the scored evidence",
                    call.command,
                    score.required - score.after_recovery,
                ));
            }
            assertion_evidence.push(score);
        }
        let shown = format!("{}{}", out.text, err.text);
        bytes_raw += raw.len();
        bytes_filtered += shown.len();
        recall_lines += shown
            .lines()
            .filter(|line| line.starts_with("raw: "))
            .count();
        violations.extend(fidelity_violations(&call.command, &raw, &shown, exit_code));
    }
    let usage = match (raw_usage, filtered_usage) {
        (Some(raw), Some(filtered)) => compare_usage(raw, filtered),
        _ => UsageVerdict::NotRecorded,
    };
    Ok(Report {
        name: session.name,
        calls: session.calls.len(),
        est_tokens_raw: tokens_of_len(bytes_raw),
        est_tokens_filtered: tokens_of_len(bytes_filtered),
        bytes_raw,
        bytes_filtered,
        recall_lines,
        violations,
        usage,
        assertion_evidence,
    })
}

fn original_stream(text: &str) -> Shown {
    Shown {
        text: text.to_string(),
        archived: None,
        pointer: None,
        summary_tail: String::new(),
    }
}

fn load_call(call: &Call, base: &Path) -> Result<(String, i32), String> {
    let Some(fixture) = &call.fixture else {
        return Ok((call.stdout.clone(), call.exit));
    };
    let path = resolve_fixture(base, fixture);
    let text = fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(split_exit(&text))
}

fn tokens_of_len(len: usize) -> usize {
    if len == 0 {
        0
    } else {
        (len as f64 / 4.0).ceil() as usize
    }
}

fn repo_root(start: &Path) -> PathBuf {
    let mut dir = start.parent().unwrap_or(Path::new(".")).to_path_buf();
    loop {
        if dir.join("Cargo.toml").is_file() {
            return dir;
        }
        if !dir.pop() {
            return PathBuf::from(".");
        }
    }
}

fn resolve_fixture(base: &Path, fixture: &str) -> PathBuf {
    let direct = PathBuf::from(fixture);
    if direct.is_file() {
        return direct;
    }
    let rooted = base.join(fixture);
    if rooted.is_file() {
        return rooted;
    }
    direct
}

pub fn split_exit(text: &str) -> (String, i32) {
    match text.rsplit_once("\nEXIT:") {
        Some((body, code)) => (format!("{body}\n"), code.trim().parse().unwrap_or(0)),
        None => (text.to_string(), 0),
    }
}

pub fn fidelity_violations(command: &str, raw: &str, shown: &str, exit_code: i32) -> Vec<String> {
    if exit_code == 0 {
        return Vec::new();
    }
    let body: String = shown
        .lines()
        .filter(|line| !line.starts_with("raw: "))
        .collect::<Vec<_>>()
        .join("\n");
    let mut violations = Vec::new();
    if body.trim().is_empty() && !raw.trim().is_empty() {
        violations.push(format!("{command}: filtered failure is empty"));
    }
    for marker in [
        "assertion",
        "panicked at",
        "error:",
        "error[",
        "FAILED",
        "Traceback",
        "FAIL:",
    ] {
        if raw.contains(marker) && !body.contains(marker) {
            violations.push(format!("{command}: dropped {marker}"));
        }
    }
    let has_pointer = shown.lines().any(|line| line.starts_with("raw: "));
    for line in raw.lines() {
        if !crate::budget::is_must_keep(line) {
            continue;
        }
        if kept_must_line(&body, line, has_pointer) {
            continue;
        }
        let preview: String = line.chars().take(80).collect();
        violations.push(format!("{command}: dropped must-keep line: {preview}"));
    }
    violations
}

fn kept_must_line(body: &str, line: &str, has_pointer: bool) -> bool {
    if line.is_empty() {
        return true;
    }
    body.lines()
        .any(|shown| shown == line || (has_pointer && folded_from(shown, line)))
}

fn folded_from(shown: &str, line: &str) -> bool {
    let Some(rest) = shown.strip_prefix(line) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix("  (\u{00d7}") else {
        return false;
    };
    let Some(count) = rest.strip_suffix(')') else {
        return false;
    };
    !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn compare_usage(raw: Usage, filtered: Usage) -> UsageVerdict {
    if filtered.turns > raw.turns {
        return UsageVerdict::MoreTurns;
    }
    if filtered.cache_read < raw.cache_read && filtered.uncached_input > raw.uncached_input {
        return UsageVerdict::CacheFracture;
    }
    UsageVerdict::Ok
}

pub fn render_report(report: &Report) -> String {
    let usage = match report.usage {
        UsageVerdict::NotRecorded => "not recorded",
        UsageVerdict::Ok => "ok",
        UsageVerdict::MoreTurns => "fail: more turns",
        UsageVerdict::CacheFracture => "fail: cache read fell while uncached input rose",
        UsageVerdict::CostRegression => "fail: cost regression",
    };
    let mut out = format!(
        "\
session: {name}
calls: {calls}
bytes_raw: {bytes_raw}
bytes_filtered: {bytes_filtered}
est_tokens_raw: {est_raw}
est_tokens_filtered: {est_filtered}
recall_lines: {recall}
fidelity_violations: {violations}
provider: {usage}
note: est_tokens is ceil(bytes/4), not a provider bill
",
        name = report.name,
        calls = report.calls,
        bytes_raw = report.bytes_raw,
        bytes_filtered = report.bytes_filtered,
        est_raw = report.est_tokens_raw,
        est_filtered = report.est_tokens_filtered,
        recall = report.recall_lines,
        violations = report.violations.len(),
    );
    for evidence in &report.assertion_evidence {
        out.push_str(&evidence.summary());
        out.push('\n');
    }
    for violation in &report.violations {
        out.push_str(violation);
        out.push('\n');
    }
    out
}

pub fn report_status(report: &Report) -> i32 {
    if !report.violations.is_empty() {
        return 1;
    }
    match report.usage {
        UsageVerdict::MoreTurns | UsageVerdict::CacheFracture | UsageVerdict::CostRegression => 2,
        UsageVerdict::NotRecorded | UsageVerdict::Ok => 0,
    }
}

pub const REPLAY_ESTIMATE_NOTE: &str = "replay est_tokens is ceil(bytes/4), not a provider bill";
pub const RECORDED_USAGE_NOTE: &str =
    "recorded runs are provider usage; n and ranges shown; no percentage without n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suite {
    pub scenarios: Vec<Scenario>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Scenario {
    pub id: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub sessions: Vec<String>,
    #[serde(default)]
    pub task: String,
    #[serde(default = "default_min_runs")]
    pub min_runs: u32,
}

fn default_min_runs() -> u32 {
    5
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RunRecord {
    pub usage: Usage,
    pub outcome: String,
    pub model: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SuiteOptions {
    pub min_runs: Option<u32>,
    pub turn_tolerance: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuiteVerdict {
    NotRecorded,
    Ok,
    Inconclusive,
    MoreTurns,
    CacheFracture,
    CostRegression,
    SuccessRegression,
}

impl SuiteVerdict {
    pub fn label(self) -> &'static str {
        match self {
            SuiteVerdict::NotRecorded => "not recorded",
            SuiteVerdict::Ok => "ok",
            SuiteVerdict::Inconclusive => "inconclusive",
            SuiteVerdict::MoreTurns => "more turns",
            SuiteVerdict::CacheFracture => "cache fracture",
            SuiteVerdict::CostRegression => "cost regression",
            SuiteVerdict::SuccessRegression => "success regression",
        }
    }

    pub fn is_regression(self) -> bool {
        matches!(
            self,
            SuiteVerdict::MoreTurns
                | SuiteVerdict::CacheFracture
                | SuiteVerdict::CostRegression
                | SuiteVerdict::SuccessRegression
        )
    }
}

impl Serialize for SuiteVerdict {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.label())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplaySummary {
    pub session: String,
    pub name: String,
    pub calls: usize,
    pub bytes_raw: usize,
    pub bytes_filtered: usize,
    pub est_tokens_raw: usize,
    pub est_tokens_filtered: usize,
    pub fidelity_violations: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub assertion_evidence: Vec<AssertionEvidenceReport>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScenarioReport {
    pub id: String,
    pub min_runs: u32,
    pub runs_raw: usize,
    pub runs_esuna: usize,
    pub turns_delta: Option<f64>,
    pub cache_read_delta: Option<f64>,
    pub cost_delta: Option<f64>,
    pub cost_raw_min: Option<f64>,
    pub cost_raw_max: Option<f64>,
    pub cost_esuna_min: Option<f64>,
    pub cost_esuna_max: Option<f64>,
    pub verdict: SuiteVerdict,
    pub detail: String,
    pub warnings: Vec<String>,
    pub replay: Vec<ReplaySummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SuiteReport {
    pub scenarios: Vec<ScenarioReport>,
    pub notes: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct PricingFile {
    #[serde(default)]
    model: Vec<ModelPrice>,
}

#[derive(Debug, Deserialize)]
struct ModelPrice {
    label: String,
    input_per_million: f64,
    output_per_million: f64,
    cache_read_multiplier: f64,
    cache_write_multiplier: f64,
}

pub fn evaluate_suite(
    scenarios_dir: &Path,
    runs_dir: &Path,
    pricing_path: &Path,
    filters: &[crate::filters::Filter],
    recall_dir: &Path,
    options: SuiteOptions,
) -> Result<SuiteReport, String> {
    let pricing = load_pricing(pricing_path)?;
    let suite = load_scenarios(scenarios_dir)?;
    let mut reports = Vec::new();
    for scenario in suite.scenarios {
        reports.push(evaluate_scenario(
            &scenario, runs_dir, &pricing, filters, recall_dir, options,
        )?);
    }
    Ok(SuiteReport {
        scenarios: reports,
        notes: vec![
            REPLAY_ESTIMATE_NOTE.to_string(),
            RECORDED_USAGE_NOTE.to_string(),
        ],
    })
}

pub fn render_suite_report(report: &SuiteReport, json: bool) -> Result<String, String> {
    if json {
        let mut text = serde_json::to_string_pretty(report).map_err(|err| err.to_string())?;
        text.push('\n');
        return Ok(text);
    }
    let mut out = String::from(
        "scenario | runs_raw | runs_esuna | turns_delta | cache_read_delta | cost_delta | verdict\n",
    );
    for scenario in &report.scenarios {
        out.push_str(&format!(
            "{id} | {raw} | {esuna} | {turns} | {cache} | {cost} | {verdict}\n",
            id = scenario.id,
            raw = scenario.runs_raw,
            esuna = scenario.runs_esuna,
            turns = fmt_delta(scenario.turns_delta),
            cache = fmt_delta(scenario.cache_read_delta),
            cost = fmt_delta(scenario.cost_delta),
            verdict = scenario.verdict.label(),
        ));
    }
    out.push('\n');
    for scenario in &report.scenarios {
        out.push_str(&format!(
            "{id} detail: {detail}\n",
            id = scenario.id,
            detail = scenario.detail
        ));
        for warning in &scenario.warnings {
            out.push_str(&format!("warning: {id} {warning}\n", id = scenario.id));
        }
        for replay in &scenario.replay {
            out.push_str(&format!(
                "replay {id} {session} est_tokens_raw={raw} est_tokens_filtered={filtered} bytes_raw={bytes_raw} bytes_filtered={bytes_filtered} fidelity_violations={violations}\n",
                id = scenario.id,
                session = replay.session,
                raw = replay.est_tokens_raw,
                filtered = replay.est_tokens_filtered,
                bytes_raw = replay.bytes_raw,
                bytes_filtered = replay.bytes_filtered,
                violations = replay.fidelity_violations.len(),
            ));
            for evidence in &replay.assertion_evidence {
                out.push_str(&evidence.summary());
                out.push('\n');
            }
            for violation in &replay.fidelity_violations {
                out.push_str(violation);
                out.push('\n');
            }
        }
    }
    out.push('\n');
    for note in &report.notes {
        out.push_str("note: ");
        out.push_str(note);
        out.push('\n');
    }
    Ok(out)
}

pub fn suite_status(report: &SuiteReport, fail_on_regression: bool) -> i32 {
    let fidelity = report.scenarios.iter().any(|scenario| {
        scenario
            .replay
            .iter()
            .any(|replay| !replay.fidelity_violations.is_empty())
    });
    if fidelity {
        return 1;
    }
    if fail_on_regression
        && report
            .scenarios
            .iter()
            .any(|scenario| scenario.verdict.is_regression())
    {
        return 2;
    }
    0
}

fn evaluate_scenario(
    scenario: &Scenario,
    runs_dir: &Path,
    pricing: &PricingFile,
    filters: &[crate::filters::Filter],
    recall_dir: &Path,
    options: SuiteOptions,
) -> Result<ScenarioReport, String> {
    let mut replay = Vec::new();
    for session in &scenario.sessions {
        let report = evaluate(Path::new(session), filters, recall_dir, None, None)?;
        replay.push(ReplaySummary {
            session: session.clone(),
            name: report.name,
            calls: report.calls,
            bytes_raw: report.bytes_raw,
            bytes_filtered: report.bytes_filtered,
            est_tokens_raw: report.est_tokens_raw,
            est_tokens_filtered: report.est_tokens_filtered,
            fidelity_violations: report.violations,
            assertion_evidence: report.assertion_evidence,
        });
    }
    let min_runs = options.min_runs.unwrap_or(scenario.min_runs);
    let run_dir = runs_dir.join(&scenario.id);
    let raw = load_arm(&run_dir, "raw")?;
    let esuna = load_arm(&run_dir, "esuna")?;
    let judged = judge_arms(&raw, &esuna, min_runs, options.turn_tolerance, pricing)?;
    Ok(ScenarioReport {
        id: scenario.id.clone(),
        min_runs,
        runs_raw: raw.len(),
        runs_esuna: esuna.len(),
        turns_delta: judged.turns_delta,
        cache_read_delta: judged.cache_read_delta,
        cost_delta: judged.cost_delta,
        cost_raw_min: judged.cost_raw_min,
        cost_raw_max: judged.cost_raw_max,
        cost_esuna_min: judged.cost_esuna_min,
        cost_esuna_max: judged.cost_esuna_max,
        verdict: judged.verdict,
        detail: judged.detail,
        warnings: judged.warnings,
        replay,
    })
}

struct JudgedArm {
    verdict: SuiteVerdict,
    detail: String,
    warnings: Vec<String>,
    turns_delta: Option<f64>,
    cache_read_delta: Option<f64>,
    cost_delta: Option<f64>,
    cost_raw_min: Option<f64>,
    cost_raw_max: Option<f64>,
    cost_esuna_min: Option<f64>,
    cost_esuna_max: Option<f64>,
}

fn judge_arms(
    raw: &BTreeMap<u32, RunRecord>,
    esuna: &BTreeMap<u32, RunRecord>,
    min_runs: u32,
    turn_tolerance: i64,
    pricing: &PricingFile,
) -> Result<JudgedArm, String> {
    let needed = min_runs as usize;
    if raw.is_empty() || esuna.is_empty() || raw.len() < needed || esuna.len() < needed {
        let k = raw.len().min(esuna.len());
        return Ok(not_recorded(k, min_runs));
    }
    let warnings = pair_warnings(raw, esuna);
    let raw_runs: Vec<&RunRecord> = raw.values().collect();
    let esuna_runs: Vec<&RunRecord> = esuna.values().collect();
    let turns_raw = median_i64(raw_runs.iter().map(|run| run.usage.turns));
    let turns_esuna = median_i64(esuna_runs.iter().map(|run| run.usage.turns));
    let cache_raw = median_i64(raw_runs.iter().map(|run| run.usage.cache_read));
    let cache_esuna = median_i64(esuna_runs.iter().map(|run| run.usage.cache_read));
    let uncached_raw = median_i64(raw_runs.iter().map(|run| run.usage.uncached_input));
    let uncached_esuna = median_i64(esuna_runs.iter().map(|run| run.usage.uncached_input));
    let raw_costs = arm_costs(&raw_runs, pricing)?;
    let esuna_costs = arm_costs(&esuna_runs, pricing)?;
    let (raw_min, raw_max) = bounds(&raw_costs);
    let (esuna_min, esuna_max) = bounds(&esuna_costs);
    let cost_raw = median(&raw_costs);
    let cost_esuna = median(&esuna_costs);
    let turns_delta = Some(turns_esuna - turns_raw);
    let cache_read_delta = Some(cache_esuna - cache_raw);
    let cost_delta = Some(cost_esuna - cost_raw);
    let n = format!("n={}", raw.len().min(esuna.len()));
    let ranges = format!(
        "cost raw {}..{} esuna {}..{}",
        fmt_num(raw_min),
        fmt_num(raw_max),
        fmt_num(esuna_min),
        fmt_num(esuna_max)
    );
    let base = JudgedArm {
        verdict: SuiteVerdict::Ok,
        detail: String::new(),
        warnings,
        turns_delta,
        cache_read_delta,
        cost_delta,
        cost_raw_min: Some(raw_min),
        cost_raw_max: Some(raw_max),
        cost_esuna_min: Some(esuna_min),
        cost_esuna_max: Some(esuna_max),
    };
    if turns_esuna > turns_raw + turn_tolerance as f64 {
        return Ok(JudgedArm {
            verdict: SuiteVerdict::MoreTurns,
            detail: format!(
                "{n}; median turns {} -> {}; {ranges}",
                fmt_num(turns_raw),
                fmt_num(turns_esuna)
            ),
            ..base
        });
    }
    if cache_esuna < cache_raw && uncached_esuna > uncached_raw {
        return Ok(JudgedArm {
            verdict: SuiteVerdict::CacheFracture,
            detail: format!("{n}; median cache_read down and uncached_input up; {ranges}"),
            ..base
        });
    }
    if cost_esuna > cost_raw {
        if esuna_min > raw_max {
            return Ok(JudgedArm {
                verdict: SuiteVerdict::CostRegression,
                detail: format!("{n}; median cost up; ranges do not overlap; {ranges}"),
                ..base
            });
        }
        return Ok(JudgedArm {
            verdict: SuiteVerdict::Inconclusive,
            detail: format!("{n}; median cost up; ranges overlap; {ranges}"),
            ..base
        });
    }
    let raw_passes = raw_runs.iter().filter(|run| run.outcome == "pass").count();
    let esuna_passes = esuna_runs
        .iter()
        .filter(|run| run.outcome == "pass")
        .count();
    if raw_passes > esuna_passes && raw_passes - esuna_passes > 1 {
        return Ok(JudgedArm {
            verdict: SuiteVerdict::SuccessRegression,
            detail: format!("{n}; passes raw={raw_passes} esuna={esuna_passes}; {ranges}"),
            ..base
        });
    }
    Ok(JudgedArm {
        verdict: SuiteVerdict::Ok,
        detail: format!("{n}; {ranges}"),
        ..base
    })
}

fn not_recorded(k: usize, min_runs: u32) -> JudgedArm {
    JudgedArm {
        verdict: SuiteVerdict::NotRecorded,
        detail: format!("n={k} ({min_runs} required)"),
        warnings: Vec::new(),
        turns_delta: None,
        cache_read_delta: None,
        cost_delta: None,
        cost_raw_min: None,
        cost_raw_max: None,
        cost_esuna_min: None,
        cost_esuna_max: None,
    }
}

fn pair_warnings(raw: &BTreeMap<u32, RunRecord>, esuna: &BTreeMap<u32, RunRecord>) -> Vec<String> {
    let mut warnings = Vec::new();
    for (index, raw_run) in raw {
        let Some(esuna_run) = esuna.get(index) else {
            continue;
        };
        if esuna_run.usage.cache_read < raw_run.usage.cache_read
            && esuna_run.usage.uncached_input > raw_run.usage.uncached_input
        {
            warnings.push(format!(
                "paired run {index}: cache read fell while uncached input rose"
            ));
        }
    }
    warnings
}

fn arm_costs(runs: &[&RunRecord], pricing: &PricingFile) -> Result<Vec<f64>, String> {
    runs.iter().map(|run| billed_cost(run, pricing)).collect()
}

fn billed_cost(run: &RunRecord, pricing: &PricingFile) -> Result<f64, String> {
    if let Some(cost) = run.usage.cost_usd {
        return Ok(cost);
    }
    let rate = pricing
        .model
        .iter()
        .find(|model| model.label == run.model)
        .ok_or_else(|| format!("pricing has no model label {}", run.model))?;
    let input = rate.input_per_million;
    let million = 1_000_000.0;
    Ok((run.usage.uncached_input as f64) * input / million
        + (run.usage.cache_read as f64) * input * rate.cache_read_multiplier / million
        + (run.usage.cache_write as f64) * input * rate.cache_write_multiplier / million
        + (run.usage.output as f64) * rate.output_per_million / million)
}

fn load_scenarios(dir: &Path) -> Result<Suite, String> {
    if !dir.is_dir() {
        return Err(format!("{}: scenario directory not found", dir.display()));
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).map_err(|err| format!("{}: {err}", dir.display()))? {
        let entry = entry.map_err(|err| err.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('_') {
            continue;
        }
        paths.push(path);
    }
    paths.sort();
    let mut scenarios = Vec::new();
    for path in paths {
        let text = fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        let scenario: Scenario =
            serde_json::from_str(&text).map_err(|err| format!("{}: {err}", path.display()))?;
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("");
        if scenario.id != stem {
            return Err(format!(
                "{}: id {} does not match file name",
                path.display(),
                scenario.id
            ));
        }
        if scenarios
            .iter()
            .any(|existing: &Scenario| existing.id == scenario.id)
        {
            return Err(format!("duplicate scenario {}", scenario.id));
        }
        scenarios.push(scenario);
    }
    Ok(Suite { scenarios })
}

fn load_arm(dir: &Path, arm: &str) -> Result<BTreeMap<u32, RunRecord>, String> {
    let mut found = BTreeMap::new();
    if !dir.is_dir() {
        return Ok(found);
    }
    for entry in fs::read_dir(dir).map_err(|err| format!("{}: {err}", dir.display()))? {
        let entry = entry.map_err(|err| err.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "README.md" || name.starts_with("_example-") || name.starts_with('_') {
            continue;
        }
        let Some(index) = run_index(&name, arm) else {
            continue;
        };
        if found.contains_key(&index) {
            return Err(format!(
                "{}: duplicate {arm} run {index}",
                entry.path().display()
            ));
        }
        let text = fs::read_to_string(entry.path())
            .map_err(|err| format!("{}: {err}", entry.path().display()))?;
        let record: RunRecord = serde_json::from_str(&text)
            .map_err(|err| format!("{}: {err}", entry.path().display()))?;
        found.insert(index, record);
    }
    Ok(found)
}

fn run_index(name: &str, arm: &str) -> Option<u32> {
    let rest = name.strip_prefix(arm)?.strip_prefix('-')?;
    let digits = rest.strip_suffix(".json")?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn median_i64(values: impl Iterator<Item = i64>) -> f64 {
    let values: Vec<f64> = values.map(|value| value as f64).collect();
    median(&values)
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    }
}

fn bounds(values: &[f64]) -> (f64, f64) {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for value in values {
        if *value < min {
            min = *value;
        }
        if *value > max {
            max = *value;
        }
    }
    (min, max)
}

fn fmt_delta(value: Option<f64>) -> String {
    match value {
        Some(value) => fmt_num(value),
        None => "n/a".to_string(),
    }
}

fn fmt_num(value: f64) -> String {
    if value.is_finite() {
        let rounded = value.round();
        if (value - rounded).abs() < 1e-9 && rounded.abs() < i64::MAX as f64 {
            return format!("{}", rounded as i64);
        }
    }
    let mut text = format!("{value:.4}");
    while text.contains('.') && (text.ends_with('0') || text.ends_with('.')) {
        text.pop();
    }
    text
}

fn load_pricing(path: &Path) -> Result<PricingFile, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
    toml::from_str(&text).map_err(|err| format!("{}: {err}", path.display()))
}

pub fn read_usage(path: &Path) -> Result<Usage, String> {
    let text = fs::read_to_string(path).map_err(|err| err.to_string())?;
    serde_json::from_str(&text).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_that_loses_its_assertion_is_a_violation() {
        let raw = "assertion `left == right` failed\npanicked at src/lib.rs:4:14:\n";
        let shown = "cargo test: ok\n";
        let violations = fidelity_violations("cargo test", raw, shown, 101);
        assert!(violations.iter().any(|item| item.contains("assertion")));
        assert!(violations.iter().any(|item| item.contains("panicked at")));
    }

    #[test]
    fn failure_markers_and_a_folded_must_keep_line() {
        let raw = "Traceback (most recent call last):\nFAILED test_x\n--- FAIL: TestBad\n";
        let shown = "ok\n";
        let violations = fidelity_violations("pytest", raw, shown, 1);
        assert!(violations.iter().any(|item| item.contains("Traceback")));
        assert!(violations.iter().any(|item| item.contains("FAILED")));
        assert!(violations.iter().any(|item| item.contains("FAIL:")));

        let raw = "error: boom\nerror: boom\nerror: boom\n";
        let folded = "error: boom  (\u{00d7}3)\n";
        assert!(
            !fidelity_violations("cargo build", raw, folded, 1).is_empty(),
            "a fold without a pointer drops the copies"
        );
        let with_pointer = format!("{folded}raw: /tmp/x bytes=3 lines=3 exit=1\n");
        let violations = fidelity_violations("cargo build", raw, &with_pointer, 1);
        assert!(violations.is_empty(), "{violations:?}");
    }

    #[test]
    fn extra_turns_and_a_cache_fracture_fail() {
        let raw = Usage {
            uncached_input: 100,
            cache_read: 900,
            cache_write: 10,
            output: 20,
            turns: 3,
            cost_usd: None,
        };
        let more_turns = Usage { turns: 4, ..raw };
        assert_eq!(compare_usage(raw, more_turns), UsageVerdict::MoreTurns);
        let fracture = Usage {
            uncached_input: 400,
            cache_read: 100,
            turns: 3,
            ..raw
        };
        assert_eq!(compare_usage(raw, fracture), UsageVerdict::CacheFracture);
        let cheaper = Usage {
            uncached_input: 40,
            cache_read: 900,
            turns: 3,
            ..raw
        };
        assert_eq!(compare_usage(raw, cheaper), UsageVerdict::Ok);
        let priced = Usage {
            cost_usd: Some(9.0),
            ..cheaper
        };
        assert_eq!(compare_usage(raw, priced), UsageVerdict::Ok);
    }

    #[test]
    fn usage_without_cost_still_parses() {
        let usage: Usage = serde_json::from_str(
            r#"{"uncached_input":1,"cache_read":2,"cache_write":3,"output":4,"turns":5}"#,
        )
        .unwrap();
        assert_eq!(usage.cost_usd, None);
        assert_eq!(usage.turns, 5);
    }

    #[test]
    fn cost_regression_is_exit_2_on_a_single_report() {
        let report = Report {
            name: "priced".to_string(),
            calls: 0,
            bytes_raw: 0,
            bytes_filtered: 0,
            est_tokens_raw: 0,
            est_tokens_filtered: 0,
            recall_lines: 0,
            violations: Vec::new(),
            usage: UsageVerdict::CostRegression,
            assertion_evidence: Vec::new(),
        };
        assert_eq!(report_status(&report), 2);
        assert!(render_report(&report).contains("fail: cost regression"));
    }
}
