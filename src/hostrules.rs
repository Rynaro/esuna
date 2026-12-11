//! Host permission files the hook must not override.
//!
//! Claude Code deny/ask rules and Codex `prefix_rule` files are read-only.
//! Cursor has no documented deny-rule file this hook can evaluate, so its
//! verdict stays [`HostVerdict::Unknown`].

use std::path::{Path, PathBuf};

use crate::rewrite::{command_pieces, invocation_argv};

/// Where project and user policy files are read from. Injectable in tests.
pub struct HostContext {
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
}

impl HostContext {
    pub fn from_env() -> Self {
        Self {
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            home: std::env::var_os("HOME").map(PathBuf::from),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostVerdict {
    Allow,
    Ask,
    Deny,
    Unknown,
}

impl HostVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
            Self::Unknown => "unknown",
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Allow => 1,
            Self::Ask => 2,
            Self::Deny => 3,
        }
    }

    fn stricter(self, other: Self) -> Self {
        if self.rank() >= other.rank() {
            self
        } else {
            other
        }
    }
}

/// Read-only command prefixes Codex may auto-allow. Not user-extensible.
/// An optional `cargo +toolchain` word is accepted in front of the cargo subcommand.
/// `ruff`, `eslint`, `golangci-lint`, `tsc`, `mypy`, and `cargo clippy` are excluded
/// when an argument is `--fix`, `--write`, or `-w` (`grep -w` / `rg -w` stay allowed).
pub const AUTO_ALLOW: &[&str] = &[
    "git status",
    "git diff",
    "git log",
    "git show",
    "rg",
    "grep",
    "cargo test",
    "cargo build",
    "cargo check",
    "cargo clippy",
    "go test",
    "go build",
    "pytest",
    "python -m pytest",
    "python3 -m pytest",
    "vitest",
    "node --test",
    "ruff",
    "eslint",
    "golangci-lint",
    "tsc",
    "mypy",
    "npm test",
    "pnpm test",
    "yarn test",
];

pub fn check(agent: &str, command: &str, host: &HostContext) -> Result<HostVerdict, String> {
    match agent {
        "claude" => claude_verdict(command, host),
        "codex" => codex_verdict(command, host),
        _ => Ok(HostVerdict::Unknown),
    }
}

pub fn is_auto_allow(argv: &[String]) -> bool {
    if argv.is_empty() || write_flag_blocks(argv) {
        return false;
    }
    AUTO_ALLOW.iter().any(|entry| prefix_matches(entry, argv))
}

/// `git push|commit|add`, any `docker` / `kubectl` / `terraform` invocation, and installs.
pub fn is_mutating(argv: &[String]) -> bool {
    if argv.is_empty() {
        return false;
    }
    match argv[0].as_str() {
        "docker" | "kubectl" | "terraform" => true,
        "git" => matches!(
            argv.get(1).map(String::as_str),
            Some("push" | "commit" | "add")
        ),
        "npm" | "pnpm" | "yarn" => matches!(
            argv.get(1).map(String::as_str),
            Some("install" | "i" | "ci" | "add")
        ),
        "pip" | "pip3" | "brew" | "apt" | "apt-get" => {
            argv.get(1).map(String::as_str) == Some("install")
        }
        "cargo" => cargo_subcommand(argv) == Some("install"),
        "go" => argv.get(1).map(String::as_str) == Some("install"),
        _ => false,
    }
}

/// True when any pipe-part of `segment` is mutating or cannot be parsed.
pub fn segment_blocks_auto_allow(segment: &str) -> bool {
    for part in pipe_parts(segment) {
        match invocation_argv(part) {
            Some(argv) if is_mutating(&argv) => return true,
            Some(_) => {}
            None => return true,
        }
    }
    false
}

fn claude_verdict(command: &str, host: &HostContext) -> Result<HostVerdict, String> {
    let mut deny = Vec::new();
    let mut ask = Vec::new();
    for path in claude_settings_paths(host) {
        if let Some(value) = read_json_file(&path)? {
            collect_bash_rules(&value, &mut deny, &mut ask)?;
        }
    }
    let commands = command_argvs(command);
    if rules_match(&deny, &commands) {
        return Ok(HostVerdict::Deny);
    }
    if rules_match(&ask, &commands) {
        return Ok(HostVerdict::Ask);
    }
    Ok(HostVerdict::Unknown)
}

fn claude_settings_paths(host: &HostContext) -> Vec<PathBuf> {
    let mut paths = vec![
        host.cwd.join(".claude/settings.local.json"),
        host.cwd.join(".claude/settings.json"),
    ];
    if let Some(home) = &host.home {
        paths.push(home.join(".claude/settings.json"));
    }
    paths
}

fn collect_bash_rules(
    value: &serde_json::Value,
    deny: &mut Vec<String>,
    ask: &mut Vec<String>,
) -> Result<(), String> {
    let Some(permissions) = value.get("permissions") else {
        return Ok(());
    };
    if !permissions.is_object() {
        return Err("policy-error".into());
    }
    push_rule_list(permissions.get("deny"), deny)?;
    push_rule_list(permissions.get("ask"), ask)?;
    Ok(())
}

fn push_rule_list(value: Option<&serde_json::Value>, out: &mut Vec<String>) -> Result<(), String> {
    let Some(value) = value else {
        return Ok(());
    };
    let Some(list) = value.as_array() else {
        return Err("policy-error".into());
    };
    for item in list {
        let Some(rule) = item.as_str() else {
            return Err("policy-error".into());
        };
        out.push(rule.to_string());
    }
    Ok(())
}

fn codex_verdict(command: &str, host: &HostContext) -> Result<HostVerdict, String> {
    let mut verdict = HostVerdict::Unknown;
    let commands = command_argvs(command);
    for dir in codex_rules_dirs(host) {
        for path in rule_files(&dir)? {
            let text = std::fs::read_to_string(&path).map_err(|_| "policy-error".to_string())?;
            let rules = parse_prefix_rules(&text)?;
            for argv in &commands {
                for rule in &rules {
                    if rule.matches(argv) {
                        verdict = verdict.stricter(rule.decision);
                    }
                }
            }
        }
    }
    Ok(verdict)
}

fn codex_rules_dirs(host: &HostContext) -> Vec<PathBuf> {
    let mut dirs = vec![host.cwd.join(".codex/rules")];
    if let Some(home) = &host.home {
        dirs.push(home.join(".codex/rules"));
    }
    dirs
}

fn rule_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let entries = std::fs::read_dir(dir).map_err(|_| "policy-error".to_string())?;
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| "policy-error".to_string())?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "rules") && path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn read_json_file(path: &Path) -> Result<Option<serde_json::Value>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path).map_err(|_| "policy-error".to_string())?;
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|_| "policy-error".to_string())
}

fn command_argvs(command: &str) -> Vec<Vec<String>> {
    let Some(pieces) = command_pieces(command) else {
        return vec![vec![command.trim().to_string()]];
    };
    let mut out = Vec::new();
    for piece in pieces {
        for part in pipe_parts(piece.text) {
            match invocation_argv(part) {
                Some(argv) if !argv.is_empty() => out.push(argv),
                _ => out.push(vec![part.trim().to_string()]),
            }
        }
    }
    out
}

fn pipe_parts(segment: &str) -> Vec<&str> {
    let bytes = segment.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let c = bytes[i];
        if let Some(q) = quote {
            if q == b'"' && c == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            b'\'' | b'"' => {
                quote = Some(c);
                i += 1;
            }
            b'|' => {
                parts.push(&segment[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    parts.push(&segment[start..]);
    parts
}

fn rules_match(rules: &[String], commands: &[Vec<String>]) -> bool {
    commands.iter().any(|argv| {
        let command = argv.join(" ");
        rules.iter().any(|rule| bash_rule_matches(rule, &command))
    })
}

fn bash_rule_matches(rule: &str, command: &str) -> bool {
    let rule = rule.trim();
    if rule == "Bash" || rule == "Bash(*)" {
        return true;
    }
    let Some(inner) = rule
        .strip_prefix("Bash(")
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return false;
    };
    if inner.is_empty() {
        return false;
    }
    let command = command.trim();
    if let Some(prefix) = trailing_wildcard_prefix(inner) {
        return command == prefix || command.starts_with(&format!("{prefix} "));
    }
    glob_match(inner, command)
}

/// `:*` at the end, or a single trailing ` *`, matches the bare prefix too.
/// `:*` is only special when it is the pattern's only wildcard.
fn trailing_wildcard_prefix(pattern: &str) -> Option<&str> {
    if let Some(prefix) = pattern.strip_suffix(":*") {
        if !prefix.contains('*') {
            return Some(prefix);
        }
    }
    if let Some(prefix) = pattern.strip_suffix(" *") {
        if !prefix.contains('*') {
            return Some(prefix);
        }
    }
    None
}

fn glob_match(pattern: &str, command: &str) -> bool {
    let mut regex = String::from("^");
    for ch in pattern.chars() {
        if ch == '*' {
            regex.push_str(".*");
        } else {
            regex.push_str(&regex::escape(&ch.to_string()));
        }
    }
    regex.push('$');
    regex::Regex::new(&regex)
        .map(|compiled| compiled.is_match(command))
        .unwrap_or(false)
}

fn write_flag_blocks(argv: &[String]) -> bool {
    let linter = match argv[0].as_str() {
        "ruff" | "eslint" | "golangci-lint" | "tsc" | "mypy" => true,
        "cargo" => cargo_subcommand(argv) == Some("clippy"),
        _ => false,
    };
    linter && argv.iter().any(|arg| is_write_flag(arg))
}

fn is_write_flag(arg: &str) -> bool {
    arg == "-w"
        || arg == "--fix"
        || arg == "--write"
        || arg.starts_with("--fix=")
        || arg.starts_with("--write=")
}

fn prefix_matches(entry: &str, argv: &[String]) -> bool {
    let want: Vec<&str> = entry.split_whitespace().collect();
    if want.is_empty() {
        return false;
    }
    let argv = cargo_toolchain_view(argv);
    argv.len() >= want.len()
        && argv
            .iter()
            .zip(&want)
            .all(|(got, expected)| got == expected)
}

fn cargo_toolchain_view(argv: &[String]) -> Vec<&str> {
    if argv.first().map(String::as_str) == Some("cargo")
        && argv
            .get(1)
            .is_some_and(|word| word.starts_with('+') && word.len() > 1)
    {
        let mut view = Vec::with_capacity(argv.len() - 1);
        view.push(argv[0].as_str());
        view.extend(argv.iter().skip(2).map(String::as_str));
        return view;
    }
    argv.iter().map(String::as_str).collect()
}

fn cargo_subcommand(argv: &[String]) -> Option<&str> {
    let view = cargo_toolchain_view(argv);
    view.get(1).copied()
}

struct PrefixRule {
    pattern: Vec<PatternToken>,
    decision: HostVerdict,
}

enum PatternToken {
    Literal(String),
    AnyOf(Vec<String>),
}

impl PrefixRule {
    fn matches(&self, argv: &[String]) -> bool {
        if self.pattern.is_empty() || self.pattern.len() > argv.len() {
            return false;
        }
        self.pattern
            .iter()
            .zip(argv)
            .all(|(token, arg)| token.matches(arg))
    }
}

impl PatternToken {
    fn matches(&self, arg: &str) -> bool {
        match self {
            Self::Literal(literal) => literal == arg,
            Self::AnyOf(options) => options.iter().any(|option| option == arg),
        }
    }
}

fn parse_prefix_rules(text: &str) -> Result<Vec<PrefixRule>, String> {
    let mut rules = Vec::new();
    let mut i = 0;
    while i < text.len() {
        skip_ws_and_comments(text, &mut i);
        if i >= text.len() {
            break;
        }
        if starts_with_ident(text, i, "load") && next_after_ident(text, i, "load") == Some('(') {
            return Err("policy-error".into());
        }
        if starts_with_ident(text, i, "prefix_rule") {
            i += "prefix_rule".len();
            skip_ws_and_comments(text, &mut i);
            if text[i..].starts_with('(') {
                i += 1;
                rules.push(parse_prefix_call(text, &mut i)?);
                continue;
            }
            return Err("policy-error".into());
        }
        if !skip_unparsed_token(text, &mut i) {
            return Err("policy-error".into());
        }
    }
    Ok(rules)
}

fn parse_prefix_call(text: &str, i: &mut usize) -> Result<PrefixRule, String> {
    let mut pattern = None;
    let mut decision = HostVerdict::Allow;
    loop {
        skip_ws_and_comments(text, i);
        if *i >= text.len() {
            return Err("policy-error".into());
        }
        if text[*i..].starts_with(')') {
            *i += 1;
            break;
        }
        if text[*i..].starts_with(',') {
            *i += 1;
            continue;
        }
        let key = parse_ident(text, i).ok_or("policy-error")?;
        skip_ws_and_comments(text, i);
        if !text[*i..].starts_with('=') {
            return Err("policy-error".into());
        }
        *i += 1;
        skip_ws_and_comments(text, i);
        match key.as_str() {
            "pattern" => pattern = Some(parse_pattern(text, i)?),
            "decision" => {
                let value = parse_quoted(text, i)?;
                decision = match value.as_str() {
                    "allow" => HostVerdict::Allow,
                    "prompt" => HostVerdict::Ask,
                    "forbidden" => HostVerdict::Deny,
                    _ => return Err("policy-error".into()),
                };
            }
            _ => skip_value(text, i)?,
        }
    }
    let pattern = pattern.ok_or("policy-error")?;
    if pattern.is_empty() {
        return Err("policy-error".into());
    }
    Ok(PrefixRule { pattern, decision })
}

fn parse_pattern(text: &str, i: &mut usize) -> Result<Vec<PatternToken>, String> {
    skip_ws_and_comments(text, i);
    if !text[*i..].starts_with('[') {
        return Err("policy-error".into());
    }
    *i += 1;
    let mut tokens = Vec::new();
    loop {
        skip_ws_and_comments(text, i);
        if *i >= text.len() {
            return Err("policy-error".into());
        }
        if text[*i..].starts_with(']') {
            *i += 1;
            break;
        }
        if text[*i..].starts_with(',') {
            *i += 1;
            continue;
        }
        if text[*i..].starts_with('[') {
            tokens.push(PatternToken::AnyOf(parse_string_list(text, i)?));
        } else if text[*i..].starts_with('"') || text[*i..].starts_with('\'') {
            tokens.push(PatternToken::Literal(parse_quoted(text, i)?));
        } else {
            return Err("policy-error".into());
        }
    }
    Ok(tokens)
}

fn parse_string_list(text: &str, i: &mut usize) -> Result<Vec<String>, String> {
    if !text[*i..].starts_with('[') {
        return Err("policy-error".into());
    }
    *i += 1;
    let mut items = Vec::new();
    loop {
        skip_ws_and_comments(text, i);
        if *i >= text.len() {
            return Err("policy-error".into());
        }
        if text[*i..].starts_with(']') {
            *i += 1;
            break;
        }
        if text[*i..].starts_with(',') {
            *i += 1;
            continue;
        }
        items.push(parse_quoted(text, i)?);
    }
    if items.is_empty() {
        return Err("policy-error".into());
    }
    Ok(items)
}

fn parse_quoted(text: &str, i: &mut usize) -> Result<String, String> {
    let bytes = text.as_bytes();
    if *i >= bytes.len() {
        return Err("policy-error".into());
    }
    let quote = bytes[*i];
    if quote != b'"' && quote != b'\'' {
        return Err("policy-error".into());
    }
    if text[*i..].starts_with("\"\"\"") || text[*i..].starts_with("'''") {
        return Err("policy-error".into());
    }
    *i += 1;
    let mut out = String::new();
    while *i < text.len() {
        let c = text[*i..].chars().next().unwrap();
        if c == quote as char {
            *i += c.len_utf8();
            return Ok(out);
        }
        if c == '\\' {
            *i += c.len_utf8();
            let Some(escaped) = text[*i..].chars().next() else {
                return Err("policy-error".into());
            };
            *i += escaped.len_utf8();
            out.push(match escaped {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                other => other,
            });
            continue;
        }
        out.push(c);
        *i += c.len_utf8();
    }
    Err("policy-error".into())
}

fn skip_value(text: &str, i: &mut usize) -> Result<(), String> {
    skip_ws_and_comments(text, i);
    if *i >= text.len() {
        return Err("policy-error".into());
    }
    let c = text[*i..].chars().next().unwrap();
    if c == '"' || c == '\'' {
        parse_quoted(text, i)?;
        return Ok(());
    }
    if c == '[' || c == '(' || c == '{' {
        let open = c;
        let close = match open {
            '[' => ']',
            '(' => ')',
            _ => '}',
        };
        return skip_bracketed(text, i, open, close);
    }
    if parse_ident(text, i).is_some() || starts_number(text, *i) {
        while *i < text.len() {
            let ch = text[*i..].chars().next().unwrap();
            if ch.is_whitespace() || ch == ',' || ch == ')' || ch == ']' || ch == '#' {
                break;
            }
            *i += ch.len_utf8();
        }
        return Ok(());
    }
    Err("policy-error".into())
}

fn skip_bracketed(text: &str, i: &mut usize, open: char, close: char) -> Result<(), String> {
    let mut depth = 0;
    while *i < text.len() {
        skip_ws_and_comments(text, i);
        if *i >= text.len() {
            break;
        }
        let c = text[*i..].chars().next().unwrap();
        if c == '"' || c == '\'' {
            parse_quoted(text, i)?;
            continue;
        }
        *i += c.len_utf8();
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Ok(());
            }
        }
    }
    Err("policy-error".into())
}

fn skip_ws_and_comments(text: &str, i: &mut usize) {
    loop {
        let rest = &text[*i..];
        let Some(c) = rest.chars().next() else {
            return;
        };
        if c.is_whitespace() {
            *i += c.len_utf8();
            continue;
        }
        if c == '#' {
            if let Some(newline) = rest.find('\n') {
                *i += newline + 1;
            } else {
                *i = text.len();
            }
            continue;
        }
        return;
    }
}

fn starts_number(text: &str, i: usize) -> bool {
    matches!(text[i..].chars().next(), Some(c) if c.is_ascii_digit() || c == '-')
}

fn starts_with_ident(text: &str, i: usize, ident: &str) -> bool {
    let rest = &text[i..];
    if !rest.starts_with(ident) {
        return false;
    }
    let before_ok = i == 0
        || text[..i]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_ascii_alphanumeric() && c != '_');
    let after = rest[ident.len()..].chars().next();
    let after_ok = match after {
        Some(c) => !c.is_ascii_alphanumeric() && c != '_',
        None => true,
    };
    before_ok && after_ok
}

fn next_after_ident(text: &str, i: usize, ident: &str) -> Option<char> {
    let mut j = i + ident.len();
    skip_ws_and_comments(text, &mut j);
    text[j..].chars().next()
}

fn parse_ident(text: &str, i: &mut usize) -> Option<String> {
    let rest = &text[*i..];
    let mut ident = String::new();
    for c in rest.chars() {
        if ident.is_empty() {
            if c == '_' || c.is_ascii_alphabetic() {
                ident.push(c);
            } else {
                return None;
            }
        } else if c == '_' || c.is_ascii_alphanumeric() {
            ident.push(c);
        } else {
            break;
        }
    }
    if ident.is_empty() {
        return None;
    }
    *i += ident.len();
    Some(ident)
}

fn skip_unparsed_token(text: &str, i: &mut usize) -> bool {
    let Some(c) = text[*i..].chars().next() else {
        return false;
    };
    if c == '"' || c == '\'' {
        return parse_quoted(text, i).is_ok();
    }
    *i += c.len_utf8();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(command: &str) -> Vec<String> {
        command.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn auto_allow_covers_the_const_and_rejects_writes() {
        for entry in AUTO_ALLOW {
            assert!(is_auto_allow(&argv(entry)), "{entry}");
        }
        assert!(is_auto_allow(&argv("cargo +nightly test --lib")));
        assert!(is_auto_allow(&argv("grep -w TODO src")));
        assert!(!is_auto_allow(&argv("ruff check --fix")));
        assert!(!is_auto_allow(&argv("eslint -w src")));
        assert!(!is_auto_allow(&argv("cargo clippy --fix")));
        assert!(!is_auto_allow(&argv("git push")));
        assert!(!is_auto_allow(&argv("npm install")));
        assert!(is_mutating(&argv("git commit -m x")));
        assert!(is_mutating(&argv("docker run alpine")));
        assert!(is_mutating(&argv("kubectl get pods")));
        assert!(is_mutating(&argv("terraform apply")));
        assert!(is_mutating(&argv("npm ci")));
        assert!(is_mutating(&argv("pnpm i")));
        assert!(!is_mutating(&argv("git status")));
    }

    #[test]
    fn bash_prefix_patterns_match_the_documented_shapes() {
        assert!(bash_rule_matches("Bash(git push:*)", "git push"));
        assert!(bash_rule_matches(
            "Bash(git push:*)",
            "git push origin main"
        ));
        assert!(!bash_rule_matches("Bash(git push:*)", "git status"));
        assert!(bash_rule_matches("Bash(git push *)", "git push"));
        assert!(bash_rule_matches("Bash(ls *)", "ls -la"));
        assert!(!bash_rule_matches("Bash(ls *)", "lsof"));
        assert!(bash_rule_matches("Bash(ls*)", "lsof"));
        assert!(bash_rule_matches("Bash(npm run build)", "npm run build"));
        assert!(!bash_rule_matches(
            "Bash(npm run build)",
            "npm run build --watch"
        ));
        assert!(bash_rule_matches("Bash", "git status"));
        assert!(!bash_rule_matches("Read(./.env)", "git status"));
    }

    #[test]
    fn prefix_rule_forbidden_beats_prompt() {
        let text = r#"
            # comment
            prefix_rule(pattern=["git", "status"], decision="forbidden")
            prefix_rule(pattern=["git", ["diff", "show"]], decision="prompt", justification="review")
            prefix_rule(pattern=["rg"], decision="allow")
        "#;
        let rules = parse_prefix_rules(text).unwrap();
        let status = argv("git status --short");
        let diff = argv("git diff");
        let rg = argv("rg pattern");
        assert!(rules
            .iter()
            .any(|rule| rule.matches(&status) && rule.decision == HostVerdict::Deny));
        assert!(rules
            .iter()
            .any(|rule| rule.matches(&diff) && rule.decision == HostVerdict::Ask));
        assert!(rules
            .iter()
            .any(|rule| rule.matches(&rg) && rule.decision == HostVerdict::Allow));
        assert!(!rules.iter().any(|rule| rule.matches(&argv("git log"))));
    }

    #[test]
    fn claude_deny_in_any_settings_file_blocks_a_segment() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join(".claude")).unwrap();
        std::fs::write(
            root.path().join(".claude/settings.local.json"),
            r#"{"permissions":{"deny":["Bash(git push:*)"],"ask":["Bash(cargo test:*)"]}}"#,
        )
        .unwrap();
        let host = HostContext {
            cwd: root.path().to_path_buf(),
            home: Some(home.path().to_path_buf()),
        };
        assert_eq!(
            check("claude", "git push && cargo test", &host).unwrap(),
            HostVerdict::Deny
        );
        assert_eq!(
            check("claude", "FOO=1 cargo test", &host).unwrap(),
            HostVerdict::Ask
        );
        assert_eq!(
            check("claude", "git status", &host).unwrap(),
            HostVerdict::Unknown
        );
        assert_eq!(
            check("cursor", "git push", &host).unwrap(),
            HostVerdict::Unknown
        );
    }

    #[test]
    fn unreadable_policy_is_an_error() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join(".claude")).unwrap();
        std::fs::write(root.path().join(".claude/settings.json"), "{not json").unwrap();
        let host = HostContext {
            cwd: root.path().to_path_buf(),
            home: None,
        };
        assert!(check("claude", "git status", &host).is_err());
    }
}
