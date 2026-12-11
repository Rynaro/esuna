use crate::strategies::{render_body, Ctx};
use regex::Regex;
use serde::Deserialize;
use std::fs;
use std::path::Path;

pub struct Filter {
    pub id: String,
    pub pattern: Regex,
    pub strategy: String,
    pub tool: String,
    pub ok_line: Option<String>,
    pub drop: Vec<Regex>,
    pub keep: Vec<Regex>,
    pub filter_stderr: bool,
    pub tests: Vec<FilterTest>,
}

impl Filter {
    /// Stages that only strip ANSI (or a `lines` filter that drops nothing) may
    /// feed `grep`. Unknown and lossy strategies return false: a dropped line
    /// would make `grep` miss a match the shell would have found.
    pub fn pipe_lossless_only(&self) -> bool {
        match self.strategy.as_str() {
            "git-diff" | "grep" => true,
            "lines" => self.drop.is_empty() && self.keep.is_empty(),
            _ => false,
        }
    }
}

pub struct FilterTest {
    pub name: String,
    pub input: String,
    pub expected: String,
    pub exit_code: i32,
    pub command: String,
}

#[derive(Deserialize)]
struct FileDef {
    schema_version: u32,
    id: String,
    description: String,
    #[serde(rename = "match")]
    match_command: String,
    strategy: String,
    tool: String,
    #[serde(default)]
    ok_line: Option<String>,
    #[serde(default)]
    drop: Vec<String>,
    #[serde(default)]
    keep: Vec<String>,
    #[serde(default)]
    filter_stderr: Option<bool>,
    #[serde(default)]
    tests: Vec<TestDef>,
}

#[derive(Deserialize)]
struct TestDef {
    name: String,
    input: String,
    expected: String,
    #[serde(default = "default_exit")]
    exit: i32,
    #[serde(default)]
    command: Option<String>,
}

fn default_exit() -> i32 {
    0
}

const BUILTINS: &[&str] = &[
    include_str!("../filters/cargo-test.toml"),
    include_str!("../filters/go-test.toml"),
    include_str!("../filters/pytest.toml"),
    include_str!("../filters/node-test.toml"),
    include_str!("../filters/compiler.toml"),
    include_str!("../filters/linter.toml"),
    include_str!("../filters/git-status.toml"),
    include_str!("../filters/git-log.toml"),
    include_str!("../filters/git-diff.toml"),
    include_str!("../filters/pkg.toml"),
    include_str!("../filters/grep.toml"),
];

pub fn builtin_filters() -> Vec<Filter> {
    BUILTINS
        .iter()
        .filter_map(|text| parse_filter(text).ok())
        .collect()
}

pub fn load_filters() -> Vec<Filter> {
    let mut filters = builtin_filters();
    for text in user_sources() {
        let Ok(filter) = parse_filter(&text) else {
            eprintln!("esuna: skipped a filter file that did not parse");
            continue;
        };
        if let Some(existing) = filters.iter_mut().find(|item| item.id == filter.id) {
            *existing = filter;
        } else {
            filters.push(filter);
        }
    }
    filters
}

fn user_sources() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(path) = std::env::var("ESUNA_FILTERS") {
        push_path(&mut out, Path::new(&path));
    }
    push_path(&mut out, Path::new(".esuna/filters.toml"));
    if let Ok(entries) = fs::read_dir(".esuna/filters") {
        let mut files: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
        files.sort_by_key(|entry| entry.file_name());
        for entry in files {
            push_path(&mut out, &entry.path());
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        push_path(
            &mut out,
            &Path::new(&home).join(".config/esuna/filters.toml"),
        );
    }
    out
}

fn push_path(out: &mut Vec<String>, path: &Path) {
    if path.is_file() && path.extension().is_some_and(|ext| ext == "toml") {
        if let Ok(text) = fs::read_to_string(path) {
            out.push(text);
        }
    }
}

fn parse_filter(text: &str) -> Result<Filter, String> {
    let def: FileDef = toml::from_str(text).map_err(|err| err.to_string())?;
    if def.schema_version != 1 {
        return Err(format!("{}: unsupported schema", def.id));
    }
    if def.description.is_empty() {
        return Err(format!("{}: description is empty", def.id));
    }
    let pattern = Regex::new(&def.match_command).map_err(|err| err.to_string())?;
    let drop = compile_list(&def.drop)?;
    let keep = compile_list(&def.keep)?;
    let filter_stderr = def.filter_stderr.unwrap_or(!matches!(
        def.strategy.as_str(),
        "git-status" | "git-log" | "git-diff" | "grep"
    ));
    let tests = def
        .tests
        .into_iter()
        .map(|test| FilterTest {
            command: test.command.unwrap_or_else(|| def.tool.clone()),
            name: test.name,
            input: test.input,
            expected: test.expected,
            exit_code: test.exit,
        })
        .collect();
    Ok(Filter {
        id: def.id,
        pattern,
        strategy: def.strategy,
        tool: def.tool,
        ok_line: def.ok_line,
        drop,
        keep,
        filter_stderr,
        tests,
    })
}

fn compile_list(patterns: &[String]) -> Result<Vec<Regex>, String> {
    patterns
        .iter()
        .map(|pattern| Regex::new(pattern).map_err(|err| err.to_string()))
        .collect()
}

pub fn run_filter_tests(filters: &[Filter]) -> Vec<String> {
    let mut failures = Vec::new();
    for filter in filters {
        for test in &filter.tests {
            let ctx = Ctx::new(&test.command, test.exit_code);
            let got = render_body(filter, &test.input, &ctx);
            if got != test.expected {
                failures.push(format!(
                    "{} / {}: expected {expected:?} got {got:?}",
                    filter.id,
                    test.name,
                    expected = test.expected,
                ));
            }
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(strategy: &str, drop: &[&str], keep: &[&str]) -> Filter {
        Filter {
            id: "sample".into(),
            pattern: Regex::new(".").unwrap(),
            strategy: strategy.into(),
            tool: "sample".into(),
            ok_line: None,
            drop: drop.iter().map(|pat| Regex::new(pat).unwrap()).collect(),
            keep: keep.iter().map(|pat| Regex::new(pat).unwrap()).collect(),
            filter_stderr: false,
            tests: Vec::new(),
        }
    }

    #[test]
    fn pipe_lossless_follows_the_strategy_name() {
        let filters = builtin_filters();
        let by = |id: &str| filters.iter().find(|item| item.id == id).unwrap();
        assert!(by("git-diff").pipe_lossless_only());
        assert!(by("grep").pipe_lossless_only());
        assert!(!by("cargo-test").pipe_lossless_only());
        assert!(!by("git-status").pipe_lossless_only());
        assert!(filter("lines", &[], &[]).pipe_lossless_only());
        assert!(!filter("lines", &["^noise"], &[]).pipe_lossless_only());
        assert!(!filter("custom", &[], &[]).pipe_lossless_only());
    }
}
