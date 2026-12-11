use crate::budget::Budget;
use crate::strategies::{render_body, Ctx};
use regex::Regex;
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

pub struct Filter {
    pub id: String,
    pub pattern: Regex,
    pub strategy: String,
    pub tool: String,
    pub ok_line: Option<String>,
    pub drop: Vec<Regex>,
    pub keep: Vec<Regex>,
    pub filter_stderr: bool,
    pub budget: Option<Budget>,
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
    budget: Option<Budget>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Env,
    Project,
    User,
}

pub struct Source {
    pub origin: Origin,
    pub path: PathBuf,
    pub text: String,
}

pub fn load_filters() -> Vec<Filter> {
    let mut filters = builtin_filters();
    let found = sources();
    let store = if found.iter().any(|source| source.origin == Origin::Project) {
        Some(crate::trust::load_store())
    } else {
        None
    };
    let root = std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::trust::project_root(&cwd));
    for source in found {
        if source.origin == Origin::Project {
            let (Some(root), Some(store)) = (root.as_ref(), store.as_ref()) else {
                continue;
            };
            if !store.allows(root, &source.path, &source.text) {
                continue;
            }
        }
        let Ok(filter) = parse_filter(&source.text) else {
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

pub fn sources() -> Vec<Source> {
    let mut out = Vec::new();
    if let Ok(path) = std::env::var("ESUNA_FILTERS") {
        if !path.is_empty() {
            push_source(&mut out, Origin::Env, Path::new(&path));
        }
    }
    if std::env::var("ESUNA_NO_PROJECT_FILTERS").ok().as_deref() != Some("1") {
        if let Ok(cwd) = std::env::current_dir() {
            if let Some(root) = crate::trust::project_root(&cwd) {
                for path in crate::trust::project_filter_files(&root) {
                    push_source(&mut out, Origin::Project, &path);
                }
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            push_source(
                &mut out,
                Origin::User,
                &Path::new(&home).join(".config/esuna/filters.toml"),
            );
        }
    }
    out
}

fn push_source(out: &mut Vec<Source>, origin: Origin, path: &Path) {
    if path.is_file() && path.extension().is_some_and(|ext| ext == "toml") {
        if let Ok(text) = fs::read_to_string(path) {
            out.push(Source {
                origin,
                path: path.to_path_buf(),
                text,
            });
        }
    }
}

pub(crate) fn parse_filter(text: &str) -> Result<Filter, String> {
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
        budget: def.budget,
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
    note_untrusted_project_filters();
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

fn note_untrusted_project_filters() {
    if std::env::var("ESUNA_NO_PROJECT_FILTERS").ok().as_deref() == Some("1") {
        return;
    }
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let Some(root) = crate::trust::project_root(&cwd) else {
        return;
    };
    let files = crate::trust::inspect(&root);
    if files.is_empty() {
        return;
    }
    let store = crate::trust::load_store();
    for file in files {
        let label = store.label(&root, &file);
        if label != "trusted" {
            eprintln!("esuna: {label} {}", file.relative);
        }
    }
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
            budget: None,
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
