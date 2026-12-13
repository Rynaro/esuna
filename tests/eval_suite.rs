use esuna::builtin_filters;
use esuna::eval::{
    evaluate_suite, render_suite_report, suite_status, ReplaySummary, ScenarioReport, SuiteOptions,
    SuiteReport, SuiteVerdict,
};
use std::fs;
use std::path::Path;
use std::process::Command;

const PASS: &[&str] = &["pass", "pass", "pass", "pass", "pass"];

struct Harness {
    root: tempfile::TempDir,
}

impl Harness {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("scenarios")).unwrap();
        fs::create_dir(root.path().join("runs")).unwrap();
        fs::write(
            root.path().join("pricing.toml"),
            "\
[[model]]
label = \"placeholder\"
input_per_million = 1.0
output_per_million = 1.0
cache_read_multiplier = 1.0
cache_write_multiplier = 1.0
",
        )
        .unwrap();
        fs::write(
            root.path().join("session.json"),
            r#"{"name":"synth","calls":[{"command":"true","stdout":"ok\n","exit":0}]}"#,
        )
        .unwrap();
        Self { root }
    }

    fn scenario(&self, id: &str, min_runs: u32) {
        let session = self.root.path().join("session.json");
        let body = format!(
            "{{\"id\":\"{id}\",\"description\":\"synthetic\",\"repo\":\".\",\"sessions\":[\"{}\"],\"task\":\"synthetic\",\"min_runs\":{min_runs}}}",
            session.display()
        );
        fs::write(
            self.root
                .path()
                .join("scenarios")
                .join(format!("{id}.json")),
            body,
        )
        .unwrap();
    }

    fn runs(&self, id: &str, arm: &str, samples: &[Sample<'_>]) {
        let dir = self.root.path().join("runs").join(id);
        fs::create_dir_all(&dir).unwrap();
        for (index, sample) in samples.iter().enumerate() {
            let body = format!(
                "{{\"usage\":{{\"uncached_input\":{},\"cache_read\":{},\"cache_write\":0,\"output\":1,\"turns\":{},\"cost_usd\":{}}},\"outcome\":\"{}\",\"model\":\"placeholder\",\"notes\":\"\"}}",
                sample.uncached, sample.cache, sample.turn, sample.cost, sample.outcome
            );
            fs::write(dir.join(format!("{arm}-{}.json", index + 1)), body).unwrap();
        }
    }
}

struct Sample<'a> {
    turn: i64,
    cache: i64,
    uncached: i64,
    cost: &'a str,
    outcome: &'a str,
}

fn samples<'a>(
    turns: &[i64],
    cache: &[i64],
    uncached: &[i64],
    cost: &[&'a str],
    outcome: &[&'a str],
) -> Vec<Sample<'a>> {
    turns
        .iter()
        .enumerate()
        .map(|(index, turn)| Sample {
            turn: *turn,
            cache: cache[index],
            uncached: uncached[index],
            cost: cost[index],
            outcome: outcome[index],
        })
        .collect()
}

fn eval(harness: &Harness, tolerance: i64) -> SuiteReport {
    let recall = tempfile::tempdir().unwrap();
    evaluate_suite(
        &harness.root.path().join("scenarios"),
        &harness.root.path().join("runs"),
        &harness.root.path().join("pricing.toml"),
        &builtin_filters(),
        recall.path(),
        SuiteOptions {
            min_runs: None,
            turn_tolerance: tolerance,
        },
    )
    .unwrap()
}

fn flat(value: i64, n: usize) -> Vec<i64> {
    vec![value; n]
}

fn costs(value: &str, n: usize) -> Vec<&str> {
    vec![value; n]
}

fn same_body(turns: &[i64]) -> (Vec<i64>, Vec<i64>, Vec<&str>) {
    let n = turns.len();
    (flat(100, n), flat(100, n), costs("1.0", n))
}

#[test]
fn more_turns_uses_the_median_and_exits_2() {
    let harness = Harness::new();
    harness.scenario("synth", 5);
    let raw_turns = [3, 3, 3, 3, 3];
    let esuna_turns = [4, 4, 3, 4, 4];
    let (cache, uncached, cost) = same_body(&raw_turns);
    harness.runs(
        "synth",
        "raw",
        &samples(&raw_turns, &cache, &uncached, &cost, PASS),
    );
    harness.runs(
        "synth",
        "esuna",
        &samples(&esuna_turns, &cache, &uncached, &cost, PASS),
    );
    let report = eval(&harness, 0);
    assert_eq!(report.scenarios[0].verdict, SuiteVerdict::MoreTurns);
    assert_eq!(report.scenarios[0].turns_delta, Some(1.0));
    assert_eq!(suite_status(&report, true), 2);
    assert_eq!(suite_status(&report, false), 0);
    let text = render_suite_report(&report, false).unwrap();
    assert!(text.contains("more turns"), "{text}");
    assert!(text.contains(esuna::eval::REPLAY_ESTIMATE_NOTE), "{text}");
}

#[test]
fn cache_fracture_on_medians() {
    let harness = Harness::new();
    harness.scenario("synth", 5);
    let turns = flat(3, 5);
    harness.runs(
        "synth",
        "raw",
        &samples(&turns, &flat(900, 5), &flat(100, 5), &costs("1.0", 5), PASS),
    );
    harness.runs(
        "synth",
        "esuna",
        &samples(&turns, &flat(100, 5), &flat(400, 5), &costs("1.0", 5), PASS),
    );
    let report = eval(&harness, 0);
    assert_eq!(report.scenarios[0].verdict, SuiteVerdict::CacheFracture);
    assert_eq!(suite_status(&report, true), 2);
}

#[test]
fn cost_regression_when_ranges_do_not_overlap() {
    let harness = Harness::new();
    harness.scenario("synth", 5);
    let turns = flat(3, 5);
    let cache = flat(100, 5);
    let uncached = flat(100, 5);
    harness.runs(
        "synth",
        "raw",
        &samples(&turns, &cache, &uncached, &costs("1.0", 5), PASS),
    );
    harness.runs(
        "synth",
        "esuna",
        &samples(&turns, &cache, &uncached, &costs("2.0", 5), PASS),
    );
    let report = eval(&harness, 0);
    assert_eq!(report.scenarios[0].verdict, SuiteVerdict::CostRegression);
    assert!(
        report.scenarios[0].cost_esuna_min.unwrap() > report.scenarios[0].cost_raw_max.unwrap()
    );
    assert_eq!(suite_status(&report, true), 2);
}

#[test]
fn overlapping_cost_increase_is_inconclusive() {
    let harness = Harness::new();
    harness.scenario("synth", 5);
    let turns = flat(3, 5);
    let cache = flat(100, 5);
    let uncached = flat(100, 5);
    harness.runs(
        "synth",
        "raw",
        &samples(
            &turns,
            &cache,
            &uncached,
            &["1.0", "1.0", "1.0", "1.0", "3.0"],
            PASS,
        ),
    );
    harness.runs(
        "synth",
        "esuna",
        &samples(&turns, &cache, &uncached, &costs("1.5", 5), PASS),
    );
    let report = eval(&harness, 0);
    assert_eq!(report.scenarios[0].verdict, SuiteVerdict::Inconclusive);
    assert_eq!(suite_status(&report, true), 0);
    assert!(report.scenarios[0].detail.contains("ranges overlap"));
}

#[test]
fn fewer_than_min_runs_is_not_recorded_even_with_extra_turns() {
    let harness = Harness::new();
    harness.scenario("synth", 5);
    let (cache, uncached, cost) = same_body(&[3, 3, 3, 3]);
    harness.runs(
        "synth",
        "raw",
        &samples(
            &[3, 3, 3, 3],
            &cache,
            &uncached,
            &cost,
            &["pass", "pass", "pass", "pass"],
        ),
    );
    harness.runs(
        "synth",
        "esuna",
        &samples(
            &[4, 4, 4, 4],
            &cache,
            &uncached,
            &cost,
            &["pass", "pass", "pass", "pass"],
        ),
    );
    let report = eval(&harness, 0);
    assert_eq!(report.scenarios[0].verdict, SuiteVerdict::NotRecorded);
    assert_eq!(report.scenarios[0].detail, "n=4 (5 required)");
    assert_eq!(suite_status(&report, true), 0);
}

#[test]
fn success_regression_when_esuna_passes_more_than_one_fewer() {
    let harness = Harness::new();
    harness.scenario("synth", 5);
    let turns = flat(3, 5);
    let (cache, uncached, cost) = same_body(&turns);
    harness.runs(
        "synth",
        "raw",
        &samples(&turns, &cache, &uncached, &cost, PASS),
    );
    harness.runs(
        "synth",
        "esuna",
        &samples(
            &turns,
            &cache,
            &uncached,
            &cost,
            &["pass", "fail", "fail", "fail", "fail"],
        ),
    );
    let report = eval(&harness, 0);
    assert_eq!(report.scenarios[0].verdict, SuiteVerdict::SuccessRegression);
    assert_eq!(suite_status(&report, true), 2);
}

#[test]
fn one_fewer_pass_is_not_a_success_regression() {
    let harness = Harness::new();
    harness.scenario("synth", 5);
    let turns = flat(3, 5);
    let (cache, uncached, cost) = same_body(&turns);
    harness.runs(
        "synth",
        "raw",
        &samples(&turns, &cache, &uncached, &cost, PASS),
    );
    harness.runs(
        "synth",
        "esuna",
        &samples(
            &turns,
            &cache,
            &uncached,
            &cost,
            &["pass", "pass", "pass", "pass", "fail"],
        ),
    );
    let report = eval(&harness, 0);
    assert_eq!(report.scenarios[0].verdict, SuiteVerdict::Ok);
    assert_eq!(suite_status(&report, true), 0);
}

#[test]
fn turn_tolerance_absorbs_one_extra_median_turn() {
    let harness = Harness::new();
    harness.scenario("synth", 5);
    let (cache, uncached, cost) = same_body(&[3, 3, 3, 3, 3]);
    harness.runs(
        "synth",
        "raw",
        &samples(&[3, 3, 3, 3, 3], &cache, &uncached, &cost, PASS),
    );
    harness.runs(
        "synth",
        "esuna",
        &samples(&[4, 4, 3, 4, 4], &cache, &uncached, &cost, PASS),
    );
    let report = eval(&harness, 1);
    assert_eq!(report.scenarios[0].verdict, SuiteVerdict::Ok);
}

#[test]
fn one_fractured_pair_warns_without_changing_the_median_verdict() {
    let harness = Harness::new();
    harness.scenario("synth", 5);
    let turns = flat(3, 5);
    harness.runs(
        "synth",
        "raw",
        &samples(&turns, &flat(100, 5), &flat(100, 5), &costs("1.0", 5), PASS),
    );
    harness.runs(
        "synth",
        "esuna",
        &samples(
            &turns,
            &[100, 10, 100, 100, 100],
            &[100, 500, 100, 100, 100],
            &costs("1.0", 5),
            PASS,
        ),
    );
    let report = eval(&harness, 0);
    assert_eq!(report.scenarios[0].verdict, SuiteVerdict::Ok);
    assert_eq!(
        report.scenarios[0].warnings,
        vec!["paired run 2: cache read fell while uncached input rose".to_string()]
    );
}

#[test]
fn example_files_are_not_runs() {
    let harness = Harness::new();
    harness.scenario("synth", 5);
    let dir = harness.root.path().join("runs").join("synth");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("_example-raw-1.json"),
        r#"{"usage":{"uncached_input":1,"cache_read":1,"cache_write":0,"output":1,"turns":99},"outcome":"pass","model":"placeholder","notes":"skip"}"#,
    )
    .unwrap();
    fs::write(dir.join("README.md"), "not a run\n").unwrap();
    let report = eval(&harness, 0);
    assert_eq!(report.scenarios[0].runs_raw, 0);
    assert_eq!(report.scenarios[0].runs_esuna, 0);
    assert_eq!(report.scenarios[0].verdict, SuiteVerdict::NotRecorded);
    assert_eq!(report.scenarios[0].detail, "n=0 (5 required)");
}

#[test]
fn fidelity_violation_exits_1_before_a_regression() {
    let report = SuiteReport {
        scenarios: vec![ScenarioReport {
            id: "synth".to_string(),
            min_runs: 5,
            runs_raw: 5,
            runs_esuna: 5,
            turns_delta: Some(1.0),
            cache_read_delta: Some(0.0),
            cost_delta: Some(0.0),
            cost_raw_min: Some(1.0),
            cost_raw_max: Some(1.0),
            cost_esuna_min: Some(1.0),
            cost_esuna_max: Some(1.0),
            verdict: SuiteVerdict::MoreTurns,
            detail: "n=5".to_string(),
            warnings: Vec::new(),
            replay: vec![ReplaySummary {
                session: "session.json".to_string(),
                name: "synth".to_string(),
                calls: 1,
                bytes_raw: 10,
                bytes_filtered: 0,
                est_tokens_raw: 3,
                est_tokens_filtered: 0,
                fidelity_violations: vec!["cargo test: dropped assertion".to_string()],
                assertion_evidence: Vec::new(),
            }],
        }],
        notes: vec![esuna::eval::REPLAY_ESTIMATE_NOTE.to_string()],
    };
    assert_eq!(suite_status(&report, true), 1);
}

#[test]
fn checked_in_suite_replays_landed_scenarios_only() {
    let recall = tempfile::tempdir().unwrap();
    let report = evaluate_suite(
        Path::new("evals/scenarios"),
        Path::new("evals/runs"),
        Path::new("evals/pricing.toml"),
        &builtin_filters(),
        recall.path(),
        SuiteOptions::default(),
    )
    .unwrap();
    let ids: Vec<_> = report
        .scenarios
        .iter()
        .map(|scenario| scenario.id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "cargo-failure",
            "docker-build-fail",
            "file-read-large",
            "git-diff-large",
            "git-fs-flow",
            "grep-flood",
            "infra-flow",
            "js-flow",
            "js-jest-fail",
            "repeat-test-loop",
            "ruby-flow",
            "ruby-rspec-fail",
            "rust-flow",
            "terraform-plan-large",
        ]
    );
    for scenario in &report.scenarios {
        assert_eq!(scenario.verdict, SuiteVerdict::NotRecorded);
        assert_eq!(scenario.detail, "n=0 (5 required)");
        assert!(
            scenario
                .replay
                .iter()
                .all(|replay| replay.fidelity_violations.is_empty()),
            "{scenario:?}"
        );
    }
    assert_eq!(suite_status(&report, true), 0);
    let text = render_suite_report(&report, false).unwrap();
    assert!(text.contains(esuna::eval::REPLAY_ESTIMATE_NOTE), "{text}");
    assert!(text.contains(esuna::eval::RECORDED_USAGE_NOTE), "{text}");
    let json = render_suite_report(&report, true).unwrap();
    assert!(json.contains("not recorded"), "{json}");
    assert!(json.contains(esuna::eval::RECORDED_USAGE_NOTE), "{json}");
    let pricing = fs::read_to_string("evals/pricing.toml").unwrap();
    let lower = pricing.to_ascii_lowercase();
    assert!(lower.contains("placeholder"), "{pricing}");
    assert!(lower.contains("not a provider bill"), "{pricing}");
    assert!(!lower.contains("https://") && !lower.contains("http://"));
}

#[test]
fn checked_in_suite_command_exits_0() {
    let recall = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .args([
            "eval",
            "--suite",
            "evals/scenarios",
            "--runs",
            "evals/runs",
            "--pricing",
            "evals/pricing.toml",
            "--fail-on-regression",
        ])
        .env("ESUNA_RECALL_DIR", recall.path())
        .env("HOME", recall.path())
        .env_remove("ESUNA_FILTERS")
        .env_remove("ESUNA_CONFIG")
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("not recorded"), "{stdout}");
    assert!(stdout.contains("not a provider bill"), "{stdout}");
}

#[test]
fn bad_records_exit_2_with_the_flag() {
    let harness = Harness::new();
    harness.scenario("synth", 5);
    let (cache, uncached, cost) = same_body(&[3, 3, 3, 3, 3]);
    harness.runs(
        "synth",
        "raw",
        &samples(&[3, 3, 3, 3, 3], &cache, &uncached, &cost, PASS),
    );
    harness.runs(
        "synth",
        "esuna",
        &samples(&[4, 4, 3, 4, 4], &cache, &uncached, &cost, PASS),
    );
    let recall = tempfile::tempdir().unwrap();
    let scenarios = harness.root.path().join("scenarios");
    let runs = harness.root.path().join("runs");
    let pricing = harness.root.path().join("pricing.toml");
    let args = [
        "eval",
        "--suite",
        scenarios.to_str().unwrap(),
        "--runs",
        runs.to_str().unwrap(),
        "--pricing",
        pricing.to_str().unwrap(),
    ];
    let strict = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .args(args)
        .arg("--fail-on-regression")
        .env("ESUNA_RECALL_DIR", recall.path())
        .env("HOME", recall.path())
        .env_remove("ESUNA_FILTERS")
        .env_remove("ESUNA_CONFIG")
        .output()
        .unwrap();
    assert_eq!(
        strict.status.code(),
        Some(2),
        "stderr={}",
        String::from_utf8_lossy(&strict.stderr)
    );
    let loose = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .args(args)
        .env("ESUNA_RECALL_DIR", recall.path())
        .env("HOME", recall.path())
        .env_remove("ESUNA_FILTERS")
        .env_remove("ESUNA_CONFIG")
        .output()
        .unwrap();
    assert_eq!(loose.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&loose.stdout).contains("more turns"));
}

#[test]
fn session_stdout_matches_the_single_session_renderer() {
    let recall = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .args(["eval", "evals/sessions/cargo-failure.json"])
        .env("ESUNA_RECALL_DIR", recall.path())
        .env("HOME", recall.path())
        .env_remove("ESUNA_FILTERS")
        .env_remove("ESUNA_CONFIG")
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let archive = recall.path().join("eval");
    fs::create_dir_all(&archive).unwrap();
    let report = esuna::eval::evaluate(
        Path::new("evals/sessions/cargo-failure.json"),
        &builtin_filters(),
        &archive,
        None,
        None,
    )
    .unwrap();
    let library = esuna::eval::render_report(&report);
    assert_eq!(String::from_utf8(output.stdout).unwrap(), library);
}
