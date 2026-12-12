use crate::budget::{Budget, DedupMode};
use crate::dsl::{self, Stage};
use crate::strategies::{render_body, Ctx};
use regex::Regex;
use serde::Deserialize;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

const GREP_FILTER_SOURCE: &str = "filters/grep.toml";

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
    pub stages: Vec<Stage>,
    pub allow_failure_short_circuit: bool,
    pub origin: Origin,
    pub source: String,
    pub tests: Vec<FilterTest>,
    pub repeat_collapse: bool,
    pub loosen: u8,
}

pub(crate) fn repeat_collapse_default(id: &str) -> bool {
    matches!(
        id,
        "cargo-test"
            | "cargo-nextest"
            | "go-test"
            | "node-test"
            | "pytest"
            | "rspec"
            | "rails-test"
            | "jest"
            | "compiler"
            | "tsc"
            | "go-vet"
            | "rubocop"
            | "linter"
            | "git-status"
            | "pkg"
            | "bundle"
    )
}

fn stage_is_pipe_safe(stage: &Stage) -> bool {
    match stage {
        Stage::StripAnsi | Stage::ContextTrim { .. } => true,
        Stage::Strategy { name } => name == "git-diff" || name == "grep",
        _ => false,
    }
}

impl Filter {
    pub(crate) fn is_registered_builtin(&self, source: &str, id: &str) -> bool {
        // Standalone parsing also assigns Origin::Builtin, without a registered source.
        self.origin == Origin::Builtin && self.source == source && self.id == id
    }

    pub(crate) fn is_builtin_grep(&self) -> bool {
        self.is_registered_builtin(GREP_FILTER_SOURCE, "grep") && self.strategy == "grep"
    }

    /// Stages that only strip ANSI (or a `lines` filter that drops nothing) may
    /// feed `grep`. Unknown and lossy strategies return false: a dropped line
    /// would make `grep` miss a match the shell would have found.
    ///
    /// A schema 2 filter is lossless on a pipe only when every stage is
    /// `strip_ansi`, a `context_trim` (skipped for grep), or a `git-diff` /
    /// `grep` strategy (those strategies suppress their budget on grep).
    pub fn pipe_lossless_only(&self) -> bool {
        if !self.stages.is_empty() {
            return self.stages.iter().all(stage_is_pipe_safe);
        }
        match self.strategy.as_str() {
            "git-diff" | "grep" => true,
            "lines" => self.drop.is_empty() && self.keep.is_empty(),
            _ => false,
        }
    }

    pub fn stage_kinds(&self) -> Vec<String> {
        if self.stages.is_empty() {
            vec![self.strategy.clone()]
        } else {
            self.stages
                .iter()
                .map(|stage| stage.kind().to_string())
                .collect()
        }
    }
}

pub struct FilterTest {
    pub name: String,
    pub input: String,
    pub expected: Option<String>,
    pub expected_contains: Vec<String>,
    pub expected_absent: Vec<String>,
    pub exit_code: i32,
    pub command: String,
    pub max_lines: Option<u32>,
    pub max_est_tokens: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub column: usize,
    pub severity: Severity,
    pub message: String,
}

impl Diagnostic {
    pub fn render(&self, file: &str) -> String {
        format!(
            "{file}:{}:{}: {}: {}",
            self.line,
            self.column,
            self.severity.as_str(),
            self.message
        )
    }
}

#[derive(Deserialize)]
struct Probe {
    schema_version: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileV1 {
    schema_version: u32,
    id: Spanned<String>,
    description: Spanned<String>,
    #[serde(rename = "match")]
    match_command: Spanned<String>,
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
#[serde(deny_unknown_fields)]
struct FileV2 {
    schema_version: u32,
    id: Spanned<String>,
    description: Spanned<String>,
    #[serde(rename = "match")]
    match_command: Spanned<String>,
    tool: String,
    #[serde(default)]
    ok_line: Option<String>,
    #[serde(default)]
    filter_stderr: Option<bool>,
    #[serde(default)]
    allow_failure_short_circuit: bool,
    stage: Vec<Spanned<StageDef>>,
    #[serde(default)]
    tests: Vec<TestDef>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TestDef {
    name: Spanned<String>,
    input: String,
    #[serde(default)]
    expected: Option<String>,
    #[serde(default)]
    expected_contains: Vec<String>,
    #[serde(default)]
    expected_absent: Vec<String>,
    #[serde(default = "default_exit")]
    exit: i32,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    max_lines: Option<u32>,
    #[serde(default)]
    max_est_tokens: Option<u32>,
}

#[derive(Deserialize)]
#[serde(tag = "kind")]
enum StageDef {
    #[serde(rename = "strip_ansi")]
    StripAnsi(EmptyStage),
    #[serde(rename = "replace")]
    Replace(ReplaceStage),
    #[serde(rename = "drop")]
    Drop(PatternStage),
    #[serde(rename = "keep")]
    Keep(PatternStage),
    #[serde(rename = "dedup")]
    Dedup(DedupStage),
    #[serde(rename = "short_circuit")]
    ShortCircuit(ShortStage),
    #[serde(rename = "budget")]
    Budget(BudgetStage),
    #[serde(rename = "context_trim")]
    ContextTrim(ContextTrimStage),
    #[serde(rename = "group_paths")]
    GroupPaths(GroupPathsStage),
    #[serde(rename = "strategy")]
    Strategy(StrategyStage),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyStage {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplaceStage {
    pattern: String,
    #[serde(rename = "with")]
    replacement: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatternStage {
    patterns: Vec<String>,
    #[serde(default)]
    exit: Option<i32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DedupStage {
    mode: DedupMode,
    #[serde(default = "default_min")]
    min: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShortStage {
    when: String,
    #[serde(default)]
    unless: Option<String>,
    emit: String,
    #[serde(default = "default_exit")]
    exit: i32,
    #[serde(default)]
    command: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BudgetStage {
    #[serde(default)]
    max_lines: Option<u32>,
    #[serde(default)]
    max_bytes: Option<u32>,
    #[serde(default)]
    head: Option<u32>,
    #[serde(default)]
    tail: Option<u32>,
    #[serde(default)]
    context: Option<u32>,
    #[serde(default)]
    max_line_len: Option<u32>,
    #[serde(default)]
    dedup: Option<DedupMode>,
    #[serde(default)]
    dedup_min: Option<u32>,
    /// Leave inputs of at most this many lines unchanged.
    #[serde(default)]
    min_lines: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextTrimStage {
    #[serde(default = "default_keep_context")]
    keep_context: u32,
    #[serde(default = "default_context_min_lines")]
    min_lines: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupPathsStage {
    #[serde(default = "default_group_min_lines")]
    min_lines: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrategyStage {
    name: String,
}

fn default_exit() -> i32 {
    0
}

fn default_min() -> u32 {
    3
}

fn default_keep_context() -> u32 {
    1
}

fn default_context_min_lines() -> u32 {
    400
}

fn default_group_min_lines() -> u32 {
    60
}

const BUILTIN_IDS: &[&str] = &[
    // cargo-nextest must precede cargo-test (narrower match wins)
    "cargo-nextest",
    "cargo-test",
    "go-test",
    "pytest",
    "node-test",
    "compiler",
    "linter",
    "git-status",
    "git-log",
    "git-diff",
    "pkg",
    "grep",
    // --- 7c ---
    "rspec",
    "rubocop",
    "rails-test",
    "bundle",
    "jest",
    "go-vet",
    "tsc",
    // --- 7b ---
    "docker-build",
    "docker-ps",
    "docker-logs",
    "docker-compose",
    "kubectl-get",
    "kubectl-describe",
    "kubectl-logs",
    "kubectl-apply",
    "terraform-plan",
    "terraform-init",
    // --- 7a ---
    "git-write",
    "ls",
    "find",
    "tree",
    "cat",
];

const BUILTIN_SOURCES: &[(&str, &str)] = &[
    // cargo-nextest must precede cargo-test (narrower match wins)
    (
        "filters/cargo-nextest.toml",
        include_str!("../filters/cargo-nextest.toml"),
    ),
    (
        "filters/cargo-test.toml",
        include_str!("../filters/cargo-test.toml"),
    ),
    (
        "filters/go-test.toml",
        include_str!("../filters/go-test.toml"),
    ),
    (
        "filters/pytest.toml",
        include_str!("../filters/pytest.toml"),
    ),
    (
        "filters/node-test.toml",
        include_str!("../filters/node-test.toml"),
    ),
    (
        "filters/compiler.toml",
        include_str!("../filters/compiler.toml"),
    ),
    (
        "filters/linter.toml",
        include_str!("../filters/linter.toml"),
    ),
    (
        "filters/git-status.toml",
        include_str!("../filters/git-status.toml"),
    ),
    (
        "filters/git-log.toml",
        include_str!("../filters/git-log.toml"),
    ),
    (
        "filters/git-diff.toml",
        include_str!("../filters/git-diff.toml"),
    ),
    ("filters/pkg.toml", include_str!("../filters/pkg.toml")),
    (GREP_FILTER_SOURCE, include_str!("../filters/grep.toml")),
    // --- 7c ---
    ("filters/rspec.toml", include_str!("../filters/rspec.toml")),
    (
        "filters/rubocop.toml",
        include_str!("../filters/rubocop.toml"),
    ),
    (
        "filters/rails-test.toml",
        include_str!("../filters/rails-test.toml"),
    ),
    (
        "filters/bundle.toml",
        include_str!("../filters/bundle.toml"),
    ),
    ("filters/jest.toml", include_str!("../filters/jest.toml")),
    (
        "filters/go-vet.toml",
        include_str!("../filters/go-vet.toml"),
    ),
    ("filters/tsc.toml", include_str!("../filters/tsc.toml")),
    // --- 7b ---
    (
        "filters/docker-build.toml",
        include_str!("../filters/docker-build.toml"),
    ),
    (
        "filters/docker-ps.toml",
        include_str!("../filters/docker-ps.toml"),
    ),
    (
        "filters/docker-logs.toml",
        include_str!("../filters/docker-logs.toml"),
    ),
    (
        "filters/docker-compose.toml",
        include_str!("../filters/docker-compose.toml"),
    ),
    (
        "filters/kubectl-get.toml",
        include_str!("../filters/kubectl-get.toml"),
    ),
    (
        "filters/kubectl-describe.toml",
        include_str!("../filters/kubectl-describe.toml"),
    ),
    (
        "filters/kubectl-logs.toml",
        include_str!("../filters/kubectl-logs.toml"),
    ),
    (
        "filters/kubectl-apply.toml",
        include_str!("../filters/kubectl-apply.toml"),
    ),
    (
        "filters/terraform-plan.toml",
        include_str!("../filters/terraform-plan.toml"),
    ),
    (
        "filters/terraform-init.toml",
        include_str!("../filters/terraform-init.toml"),
    ),
    // --- 7a ---
    (
        "filters/git-write.toml",
        include_str!("../filters/git-write.toml"),
    ),
    ("filters/ls.toml", include_str!("../filters/ls.toml")),
    ("filters/find.toml", include_str!("../filters/find.toml")),
    ("filters/tree.toml", include_str!("../filters/tree.toml")),
    ("filters/cat.toml", include_str!("../filters/cat.toml")),
];

pub fn is_builtin_text(text: &str) -> bool {
    BUILTIN_SOURCES.iter().any(|(_, source)| *source == text)
}

pub fn builtin_filters() -> Vec<Filter> {
    BUILTIN_SOURCES
        .iter()
        .filter_map(|(name, text)| {
            let mut filter = parse_filter(text).ok()?;
            filter.origin = Origin::Builtin;
            filter.source = (*name).to_string();
            Some(filter)
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Builtin,
    Env,
    Project,
    User,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Builtin => "builtin",
            Origin::Env => "env",
            Origin::Project => "project",
            Origin::User => "user",
        }
    }
}

pub struct Source {
    pub origin: Origin,
    pub path: PathBuf,
    pub text: String,
}

pub fn load_filters() -> Vec<Filter> {
    load(false)
}

pub fn load_filters_all() -> Vec<Filter> {
    load(true)
}

fn load(include_untrusted: bool) -> Vec<Filter> {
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
            if !store.allows(root, &source.path, &source.text) && !include_untrusted {
                continue;
            }
        }
        let Ok(mut filter) = parse_filter(&source.text) else {
            eprintln!("esuna: skipped a filter file that did not parse");
            continue;
        };
        filter.origin = source.origin;
        filter.source = source.path.display().to_string();
        if let Some(existing) = filters.iter_mut().find(|item| item.id == filter.id) {
            *existing = filter;
        } else {
            filters.push(filter);
        }
    }
    let levels = crate::calibrate::read_levels();
    if !levels.is_empty() {
        for filter in &mut filters {
            if let Some(level) = levels.get(&filter.id) {
                filter.loosen = (*level).min(2);
            }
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

pub fn parse_filter(text: &str) -> Result<Filter, String> {
    let (filter, diagnostics) = check_text(text, false);
    if let Some(err) = diagnostics
        .iter()
        .find(|item| item.severity == Severity::Error)
    {
        return Err(format!("{}:{}: {}", err.line, err.column, err.message));
    }
    filter.ok_or_else(|| "filter did not parse".to_string())
}

/// Parse, compile, and lint. `strict` turns the author warnings into errors,
/// which is how built-in files are checked.
pub fn check_text(text: &str, strict: bool) -> (Option<Filter>, Vec<Diagnostic>) {
    let mut diagnostics = Vec::new();
    let probe: Probe = match toml::from_str(text) {
        Ok(probe) => probe,
        Err(err) => {
            diagnostics.push(from_toml(text, &err));
            return (None, diagnostics);
        }
    };
    match probe.schema_version {
        1 => check_v1(text, strict, &mut diagnostics),
        2 => check_v2(text, strict, &mut diagnostics),
        other => {
            diagnostics.push(at(
                text,
                0..0,
                Severity::Error,
                format!("unsupported schema_version {other}"),
            ));
            (None, diagnostics)
        }
    }
}

fn check_v1(
    text: &str,
    strict: bool,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Option<Filter>, Vec<Diagnostic>) {
    let def: FileV1 = match toml::from_str(text) {
        Ok(def) => def,
        Err(err) => {
            diagnostics.push(from_toml(text, &err));
            return (None, diagnostics.clone());
        }
    };
    if def.schema_version != 1 {
        diagnostics.push(at(
            text,
            0..0,
            Severity::Error,
            "schema_version does not match",
        ));
    }
    lint_header(
        text,
        strict,
        header_of(&def.id, &def.description, &def.match_command, &def.tests),
        diagnostics,
    );
    let pattern = match compile_one(
        text,
        def.match_command.get_ref(),
        def.match_command.span(),
        false,
        diagnostics,
    ) {
        Some(pattern) => pattern,
        None => return (None, diagnostics.clone()),
    };
    let drop = compile_many(text, &def.drop, diagnostics);
    let keep = compile_many(text, &def.keep, diagnostics);
    if diagnostics
        .iter()
        .any(|item| item.severity == Severity::Error)
    {
        return (None, diagnostics.clone());
    }
    let filter_stderr = def.filter_stderr.unwrap_or(!matches!(
        def.strategy.as_str(),
        "git-status" | "git-log" | "git-diff" | "grep"
    ));
    let tests = take_tests(&def.tool, def.tests);
    let id = def.id.into_inner();
    let repeat_collapse = repeat_collapse_default(&id);
    (
        Some(Filter {
            id,
            pattern,
            strategy: def.strategy,
            tool: def.tool,
            ok_line: def.ok_line,
            drop,
            keep,
            filter_stderr,
            budget: def.budget,
            stages: Vec::new(),
            allow_failure_short_circuit: false,
            origin: Origin::Builtin,
            source: String::new(),
            tests,
            repeat_collapse,
            loosen: 0,
        }),
        diagnostics.clone(),
    )
}

fn check_v2(
    text: &str,
    strict: bool,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Option<Filter>, Vec<Diagnostic>) {
    let def: FileV2 = match toml::from_str(text) {
        Ok(def) => def,
        Err(err) => {
            diagnostics.push(from_toml(text, &err));
            return (None, diagnostics.clone());
        }
    };
    if def.schema_version != 2 {
        diagnostics.push(at(
            text,
            0..0,
            Severity::Error,
            "schema_version does not match",
        ));
    }
    lint_header(
        text,
        strict,
        header_of(&def.id, &def.description, &def.match_command, &def.tests),
        diagnostics,
    );
    if def.stage.is_empty() {
        diagnostics.push(at(
            text,
            0..0,
            Severity::Error,
            "schema 2 requires at least one [[stage]]",
        ));
    }
    if def.stage.len() > dsl::MAX_STAGES {
        diagnostics.push(at(
            text,
            def.stage
                .get(dsl::MAX_STAGES)
                .map(|stage| stage.span())
                .unwrap_or(0..0),
            Severity::Error,
            format!("a filter can have at most {} stages", dsl::MAX_STAGES),
        ));
    }
    let pattern = match compile_one(
        text,
        def.match_command.get_ref(),
        def.match_command.span(),
        false,
        diagnostics,
    ) {
        Some(pattern) => pattern,
        None => return (None, diagnostics.clone()),
    };
    let mut stages = Vec::new();
    for stage in def.stage.iter().take(dsl::MAX_STAGES) {
        if let Some(compiled) = compile_stage(text, stage.get_ref(), diagnostics) {
            stages.push(compiled);
        }
    }
    if diagnostics
        .iter()
        .any(|item| item.severity == Severity::Error)
    {
        return (None, diagnostics.clone());
    }
    let tests = take_tests(&def.tool, def.tests);
    let id = def.id.into_inner();
    let repeat_collapse = repeat_collapse_default(&id);
    (
        Some(Filter {
            id,
            pattern,
            strategy: String::new(),
            tool: def.tool,
            ok_line: def.ok_line,
            drop: Vec::new(),
            keep: Vec::new(),
            filter_stderr: def.filter_stderr.unwrap_or(true),
            budget: None,
            stages,
            allow_failure_short_circuit: def.allow_failure_short_circuit,
            origin: Origin::Builtin,
            source: String::new(),
            tests,
            repeat_collapse,
            loosen: 0,
        }),
        diagnostics.clone(),
    )
}

struct Header<'a> {
    id: &'a str,
    id_span: Range<usize>,
    description: &'a str,
    description_span: Range<usize>,
    match_command: &'a str,
    match_span: Range<usize>,
    tests: &'a [TestDef],
}

fn header_of<'a>(
    id: &'a Spanned<String>,
    description: &'a Spanned<String>,
    match_command: &'a Spanned<String>,
    tests: &'a [TestDef],
) -> Header<'a> {
    Header {
        id: id.get_ref(),
        id_span: id.span(),
        description: description.get_ref(),
        description_span: description.span(),
        match_command: match_command.get_ref(),
        match_span: match_command.span(),
        tests,
    }
}

fn lint_header(text: &str, strict: bool, header: Header<'_>, diagnostics: &mut Vec<Diagnostic>) {
    let level = if strict {
        Severity::Error
    } else {
        Severity::Warning
    };
    if header.description.is_empty() {
        diagnostics.push(at(
            text,
            header.description_span,
            Severity::Error,
            "description is empty",
        ));
    }
    if !header.match_command.starts_with('^') {
        diagnostics.push(at(
            text,
            header.match_span,
            level,
            "match does not start with ^",
        ));
    }
    if header.tests.is_empty() {
        diagnostics.push(at(text, 0..0, level, "filter has no tests"));
    } else if !header.tests.iter().any(|test| test.exit != 0) {
        diagnostics.push(at(
            text,
            header.tests[0].name.span(),
            level,
            "filter has no failing-exit test",
        ));
    }
    if !strict && BUILTIN_IDS.contains(&header.id) {
        diagnostics.push(at(
            text,
            header.id_span,
            Severity::Warning,
            format!("id {} shadows a built-in filter", header.id),
        ));
    }
    let mut names = Vec::new();
    for test in header.tests {
        if names.iter().any(|name| name == test.name.get_ref()) {
            diagnostics.push(at(
                text,
                test.name.span(),
                Severity::Error,
                format!("duplicate test name {}", test.name.get_ref()),
            ));
        }
        names.push(test.name.get_ref().clone());
        if test.expected.is_none()
            && test.expected_contains.is_empty()
            && test.expected_absent.is_empty()
        {
            diagnostics.push(at(
                text,
                test.name.span(),
                Severity::Error,
                format!("test {} has no assertion", test.name.get_ref()),
            ));
        }
    }
}

fn compile_stage(text: &str, stage: &StageDef, diagnostics: &mut Vec<Diagnostic>) -> Option<Stage> {
    match stage {
        StageDef::StripAnsi(_) => Some(Stage::StripAnsi),
        StageDef::Replace(stage) => {
            let pattern = compile_one(
                text,
                &stage.pattern,
                locate(text, &stage.pattern),
                false,
                diagnostics,
            )?;
            Some(Stage::Replace {
                pattern,
                with: stage.replacement.clone(),
            })
        }
        StageDef::Drop(stage) => Some(Stage::Drop {
            patterns: compile_list(text, &stage.patterns, 0..0, diagnostics)?,
            exit: stage.exit,
        }),
        StageDef::Keep(stage) => Some(Stage::Keep {
            patterns: compile_list(text, &stage.patterns, 0..0, diagnostics)?,
            exit: stage.exit,
        }),
        StageDef::Dedup(stage) => Some(Stage::Dedup {
            mode: stage.mode,
            min: stage.min,
        }),
        StageDef::ShortCircuit(stage) => {
            let when = compile_one(
                text,
                &stage.when,
                locate(text, &stage.when),
                true,
                diagnostics,
            )?;
            let unless = match &stage.unless {
                Some(pattern) => Some(compile_one(
                    text,
                    pattern,
                    locate(text, pattern),
                    true,
                    diagnostics,
                )?),
                None => None,
            };
            let command = match &stage.command {
                Some(pattern) => Some(compile_one(
                    text,
                    pattern,
                    locate(text, pattern),
                    false,
                    diagnostics,
                )?),
                None => None,
            };
            Some(Stage::ShortCircuit {
                when,
                unless,
                emit: stage.emit.clone(),
                exit: stage.exit,
                command,
            })
        }
        StageDef::Budget(stage) => Some(Stage::Budget {
            limits: Budget {
                max_lines: stage.max_lines,
                max_bytes: stage.max_bytes,
                head: stage.head,
                tail: stage.tail,
                context: stage.context,
                max_line_len: stage.max_line_len,
                dedup: stage.dedup,
                dedup_min: stage.dedup_min,
            },
            min_lines: stage.min_lines,
        }),
        StageDef::ContextTrim(stage) => Some(Stage::ContextTrim {
            keep_context: stage.keep_context,
            min_lines: stage.min_lines,
        }),
        StageDef::GroupPaths(stage) => Some(Stage::GroupPaths {
            min_lines: stage.min_lines,
        }),
        StageDef::Strategy(stage) => {
            if stage.name.is_empty() {
                diagnostics.push(at(text, 0..0, Severity::Error, "strategy name is empty"));
                None
            } else {
                Some(Stage::Strategy {
                    name: stage.name.clone(),
                })
            }
        }
    }
}

fn compile_list(
    text: &str,
    patterns: &[String],
    overflow_at: Range<usize>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Vec<Regex>> {
    if patterns.len() > dsl::MAX_PATTERNS {
        diagnostics.push(at(
            text,
            overflow_at,
            Severity::Error,
            format!("a stage can have at most {} patterns", dsl::MAX_PATTERNS),
        ));
        return None;
    }
    let mut compiled = Vec::with_capacity(patterns.len());
    for pattern in patterns {
        compiled.push(compile_one(
            text,
            pattern,
            locate(text, pattern),
            false,
            diagnostics,
        )?);
    }
    Some(compiled)
}

fn compile_many(text: &str, patterns: &[String], diagnostics: &mut Vec<Diagnostic>) -> Vec<Regex> {
    compile_list(text, patterns, 0..0, diagnostics).unwrap_or_default()
}

fn compile_one(
    text: &str,
    pattern: &str,
    span: Range<usize>,
    multiline: bool,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Regex> {
    match dsl::compile_regex(pattern, multiline) {
        Ok(regex) => Some(regex),
        Err(err) => {
            diagnostics.push(at(text, span, Severity::Error, err));
            None
        }
    }
}

fn take_tests(tool: &str, tests: Vec<TestDef>) -> Vec<FilterTest> {
    tests
        .into_iter()
        .map(|test| FilterTest {
            command: test.command.unwrap_or_else(|| tool.to_string()),
            name: test.name.into_inner(),
            input: test.input,
            expected: test.expected,
            expected_contains: test.expected_contains,
            expected_absent: test.expected_absent,
            exit_code: test.exit,
            max_lines: test.max_lines,
            max_est_tokens: test.max_est_tokens,
        })
        .collect()
}

fn locate(text: &str, pattern: &str) -> Range<usize> {
    text.find(pattern)
        .map(|start| start..start + pattern.len())
        .unwrap_or(0..0)
}

fn from_toml(text: &str, err: &toml::de::Error) -> Diagnostic {
    at(
        text,
        err.span().unwrap_or(0..0),
        Severity::Error,
        err.message().to_string(),
    )
}

fn at(
    text: &str,
    span: Range<usize>,
    severity: Severity,
    message: impl Into<String>,
) -> Diagnostic {
    let (line, column) = position(text, span.start);
    Diagnostic {
        line,
        column,
        severity,
        message: message.into(),
    }
}

fn position(text: &str, offset: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut column = 1usize;
    for (index, ch) in text.char_indices() {
        if index >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line, column)
}

pub fn run_filter_tests(filters: &[Filter]) -> Vec<String> {
    note_untrusted_project_filters();
    let mut failures = Vec::new();
    for filter in filters {
        for test in &filter.tests {
            let ctx = Ctx::new(&test.command, test.exit_code);
            let got = render_body(filter, &test.input, &ctx);
            if let Some(expected) = &test.expected {
                if got != *expected {
                    failures.push(format!(
                        "{} / {}: expected {expected:?} got {got:?}",
                        filter.id, test.name
                    ));
                }
            } else if test.expected_contains.is_empty() && test.expected_absent.is_empty() {
                failures.push(format!("{} / {}: no assertion", filter.id, test.name));
            }
            for needle in &test.expected_contains {
                if !got.contains(needle) {
                    failures.push(format!("{} / {}: missing {needle:?}", filter.id, test.name));
                }
            }
            for needle in &test.expected_absent {
                if got.contains(needle) {
                    failures.push(format!(
                        "{} / {}: unexpected {needle:?}",
                        filter.id, test.name
                    ));
                }
            }
            if let Some(max) = test.max_lines {
                let count = got.lines().count();
                if count > max as usize {
                    failures.push(format!(
                        "{} / {}: {count} lines exceeds {max}",
                        filter.id, test.name
                    ));
                }
            }
            if let Some(max) = test.max_est_tokens {
                let estimate = crate::tokens::estimate_tokens(&got);
                if estimate > max as usize {
                    failures.push(format!(
                        "{} / {}: est_tokens {estimate} exceeds {max}",
                        filter.id, test.name
                    ));
                }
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
            eprintln!("esuna: skipped {label} {}", file.relative);
        }
    }
}

use toml::Spanned;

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
            stages: Vec::new(),
            allow_failure_short_circuit: false,
            origin: Origin::Builtin,
            source: String::new(),
            tests: Vec::new(),
            repeat_collapse: false,
            loosen: 0,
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
        assert!(!by("pkg").pipe_lossless_only());
    }

    #[test]
    fn repeat_collapse_defaults_follow_the_filter_id() {
        for id in [
            "cargo-test",
            "cargo-nextest",
            "go-test",
            "node-test",
            "pytest",
            "rspec",
            "rails-test",
            "jest",
            "compiler",
            "tsc",
            "go-vet",
            "rubocop",
            "linter",
            "git-status",
            "pkg",
            "bundle",
        ] {
            assert!(repeat_collapse_default(id), "{id}");
        }
        for id in [
            "git-log",
            "git-diff",
            "git-write",
            "docker-ps",
            "docker-logs",
            "docker-build",
            "docker-compose",
            "kubectl-get",
            "kubectl-logs",
            "kubectl-describe",
            "kubectl-apply",
            "terraform-plan",
            "terraform-init",
            "ls",
            "find",
            "tree",
            "cat",
            "grep",
        ] {
            assert!(!repeat_collapse_default(id), "{id}");
        }
        assert!(!repeat_collapse_default("custom-tool"));
        let filters = builtin_filters();
        let cargo = filters.iter().find(|item| item.id == "cargo-test").unwrap();
        assert!(cargo.repeat_collapse);
        assert_eq!(cargo.loosen, 0);
        let diff = filters.iter().find(|item| item.id == "git-diff").unwrap();
        assert!(!diff.repeat_collapse);
    }
}
