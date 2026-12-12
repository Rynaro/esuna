use crate::eval::{self, SuiteOptions};
use crate::load_filters;
use std::path::Path;

pub(crate) fn run(args: &[String]) -> Result<i32, String> {
    let mut suite = None;
    let mut runs = None;
    let mut pricing = None;
    let mut min_runs = None;
    let mut turn_tolerance = 0i64;
    let mut json = false;
    let mut fail_on_regression = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {}
            "--suite" => {
                i += 1;
                suite = Some(required(args, i, "--suite")?.to_string());
            }
            "--runs" => {
                i += 1;
                runs = Some(required(args, i, "--runs")?.to_string());
            }
            "--pricing" => {
                i += 1;
                pricing = Some(required(args, i, "--pricing")?.to_string());
            }
            "--min-runs" => {
                i += 1;
                let text = required(args, i, "--min-runs")?;
                min_runs = Some(
                    text.parse::<u32>()
                        .map_err(|_| format!("--min-runs expects an integer, got {text}"))?,
                );
            }
            "--turn-tolerance" => {
                i += 1;
                let text = required(args, i, "--turn-tolerance")?;
                turn_tolerance = text
                    .parse::<i64>()
                    .map_err(|_| format!("--turn-tolerance expects an integer, got {text}"))?;
            }
            "--json" => json = true,
            "--fail-on-regression" => fail_on_regression = true,
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => return Err(format!("unexpected argument {other}\n{USAGE}")),
        }
        i += 1;
    }
    let suite = suite.ok_or_else(|| format!("missing --suite\n{USAGE}"))?;
    let runs = runs.ok_or_else(|| format!("missing --runs\n{USAGE}"))?;
    let pricing = pricing.ok_or_else(|| format!("missing --pricing\n{USAGE}"))?;
    let recall = crate::tempfile_dir()?;
    let report = eval::evaluate_suite(
        Path::new(&suite),
        Path::new(&runs),
        Path::new(&pricing),
        &load_filters(),
        &recall,
        SuiteOptions {
            min_runs,
            turn_tolerance,
        },
    )?;
    let text = eval::render_suite_report(&report, json)?;
    print!("{text}");
    Ok(eval::suite_status(&report, fail_on_regression))
}

fn required<'a>(args: &'a [String], index: usize, flag: &str) -> Result<&'a str, String> {
    args.get(index)
        .map(String::as_str)
        .ok_or_else(|| format!("usage: {flag} <value>"))
}

const USAGE: &str = "\
usage: esuna eval --suite <dir> --runs <dir> --pricing <file> \
[--min-runs N] [--turn-tolerance N] [--json] [--fail-on-regression]";
