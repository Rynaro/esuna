//! Install and inspect fail-open host hooks in each host's shell event.

mod json;

use json::Json;
use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const PLUGIN: &str = include_str!("../hooks/opencode/esuna.ts");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Agent {
    Claude,
    Cursor,
    Codex,
    OpenCode,
}

impl Agent {
    pub(crate) fn all() -> &'static [Agent] {
        &[Agent::Claude, Agent::Cursor, Agent::Codex, Agent::OpenCode]
    }

    pub(crate) fn parse(text: &str) -> Result<Option<Self>, String> {
        match text {
            "all" => Ok(None),
            "claude" => Ok(Some(Agent::Claude)),
            "cursor" => Ok(Some(Agent::Cursor)),
            "codex" => Ok(Some(Agent::Codex)),
            "opencode" => Ok(Some(Agent::OpenCode)),
            other => Err(format!(
                "unknown agent {other} (expected claude, cursor, codex, opencode, or all)"
            )),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Cursor => "cursor",
            Agent::Codex => "codex",
            Agent::OpenCode => "opencode",
        }
    }

    fn event(self) -> &'static str {
        match self {
            Agent::Cursor => "preToolUse",
            Agent::Claude | Agent::Codex => "PreToolUse",
            Agent::OpenCode => unreachable!("OpenCode uses a plugin"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Project,
    Global,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Json,
    Plugin,
}

struct Target {
    agent: Agent,
    kind: Kind,
    path: PathBuf,
    display: String,
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let mut agents: Option<Agent> = None;
    let mut scope = Scope::Project;
    let mut dry_run = false;
    let mut uninstall = false;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if let Some(name) = arg.strip_prefix("--agent=") {
            agents = Agent::parse(name)?;
            index += 1;
            continue;
        }
        match arg {
            "--" => {}
            "--dry-run" => dry_run = true,
            "--uninstall" => uninstall = true,
            "--yes" => {}
            "--global" => scope = Scope::Global,
            "--project" => scope = Scope::Project,
            "--agent" => {
                index += 1;
                let name = args
                    .get(index)
                    .ok_or("usage: --agent <claude|cursor|codex|opencode|all>")?;
                agents = Agent::parse(name)?;
            }
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => return Err(format!("unexpected argument {other}")),
        }
        index += 1;
    }
    let selected = match agents {
        Some(agent) => vec![agent],
        None => Agent::all().to_vec(),
    };
    let root = match scope {
        Scope::Project => std::env::current_dir().map_err(|err| err.to_string())?,
        Scope::Global => home_dir()?,
    };
    let mut changes = Vec::new();
    for agent in selected {
        let target = target_for(agent, scope, &root);
        if let Some(change) = plan_change(target, uninstall)? {
            changes.push(change);
        }
    }
    if dry_run {
        for change in changes {
            print!(
                "{}",
                unified_diff(
                    &change.target.display,
                    change.current.as_deref().unwrap_or_default(),
                    &change.next
                )
            );
        }
    } else {
        for change in changes {
            change.apply(uninstall)?;
        }
    }
    Ok(0)
}

fn home_dir() -> Result<PathBuf, String> {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() => Ok(PathBuf::from(home)),
        _ => Err("HOME is not set".into()),
    }
}

fn target_for(agent: Agent, scope: Scope, root: &Path) -> Target {
    let (rel, kind) = match (agent, scope) {
        (Agent::Claude, Scope::Project) => (".claude/settings.json".to_string(), Kind::Json),
        (Agent::Claude, Scope::Global) => (claude_global_rel(), Kind::Json),
        (Agent::Cursor, Scope::Project) | (Agent::Cursor, Scope::Global) => {
            (".cursor/hooks.json".to_string(), Kind::Json)
        }
        (Agent::Codex, Scope::Project) => (".codex/hooks.json".to_string(), Kind::Json),
        (Agent::Codex, Scope::Global) => (codex_global_rel(), Kind::Json),
        (Agent::OpenCode, Scope::Project) => {
            (".opencode/plugins/esuna.ts".to_string(), Kind::Plugin)
        }
        (Agent::OpenCode, Scope::Global) => (
            ".config/opencode/plugins/esuna.ts".to_string(),
            Kind::Plugin,
        ),
    };
    let path = if scope == Scope::Global && agent == Agent::Claude {
        claude_global_path(root)
    } else if scope == Scope::Global && agent == Agent::Codex {
        codex_global_path(root)
    } else {
        root.join(&rel)
    };
    Target {
        agent,
        kind,
        path,
        display: rel,
    }
}

fn claude_global_rel() -> String {
    if claude_config_dir().is_some() {
        "settings.json".to_string()
    } else {
        ".claude/settings.json".to_string()
    }
}

fn codex_global_rel() -> String {
    if codex_home().is_some() {
        "hooks.json".to_string()
    } else {
        ".codex/hooks.json".to_string()
    }
}

fn claude_global_path(home: &Path) -> PathBuf {
    match claude_config_dir() {
        Some(dir) => dir.join("settings.json"),
        None => home.join(".claude/settings.json"),
    }
}

fn codex_global_path(home: &Path) -> PathBuf {
    match codex_home() {
        Some(dir) => dir.join("hooks.json"),
        None => home.join(".codex/hooks.json"),
    }
}

fn claude_config_dir() -> Option<PathBuf> {
    nonempty_env("CLAUDE_CONFIG_DIR")
}

fn codex_home() -> Option<PathBuf> {
    nonempty_env("CODEX_HOME")
}

fn nonempty_env(key: &str) -> Option<PathBuf> {
    let value = std::env::var(key).ok()?;
    if value.is_empty() {
        None
    } else {
        Some(PathBuf::from(value))
    }
}

fn hook_command(agent: Agent) -> String {
    format!(
        "sh -c 'command -v esuna >/dev/null 2>&1 || exit 0; exec esuna hook {}'",
        agent.name()
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HookState {
    Installed,
    Missing,
    Drifted,
    Invalid,
    Unreadable,
    Unavailable,
}

impl HookState {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Missing => "not installed",
            Self::Drifted => "drifted",
            Self::Invalid => "invalid",
            Self::Unreadable => "unreadable",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Serialize)]
pub(crate) struct HookScope {
    pub path: Option<String>,
    pub status: HookState,
}

impl HookScope {
    fn inspect(target: Target) -> Self {
        let status = match read_optional(&target.path) {
            Ok(None) => HookState::Missing,
            Ok(Some(bytes)) => match target.kind {
                Kind::Plugin if bytes == PLUGIN.as_bytes() => HookState::Installed,
                Kind::Plugin if std::str::from_utf8(&bytes).is_err() => HookState::Invalid,
                Kind::Plugin => HookState::Drifted,
                Kind::Json => match parse_object(&bytes, &target.display) {
                    Ok(value) => {
                        let view = JsonHook::new(target.agent);
                        if view.validate(&value).is_err() {
                            HookState::Invalid
                        } else if view.configured(&value) {
                            HookState::Installed
                        } else {
                            HookState::Drifted
                        }
                    }
                    Err(_) => HookState::Invalid,
                },
            },
            Err(_) => HookState::Unreadable,
        };
        Self {
            path: Some(target.path.display().to_string()),
            status,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct HostStatus {
    pub agent: &'static str,
    pub status: HookState,
    pub project: HookScope,
    pub global: HookScope,
    setup: [&'static str; 5],
}

pub(crate) fn inspect_host(agent: Agent, cwd: &Path, home: Option<&Path>) -> HostStatus {
    let project = HookScope::inspect(target_for(agent, Scope::Project, cwd));
    let global = home
        .map(|root| HookScope::inspect(target_for(agent, Scope::Global, root)))
        .unwrap_or(HookScope {
            path: None,
            status: HookState::Unavailable,
        });
    let status = [
        HookState::Invalid,
        HookState::Unreadable,
        HookState::Installed,
        HookState::Drifted,
        HookState::Missing,
        HookState::Unavailable,
    ]
    .into_iter()
    .find(|state| *state == project.status || *state == global.status)
    .expect("all states covered");
    HostStatus {
        agent: agent.name(),
        status,
        project,
        global,
        setup: ["esuna", "init", "--agent", agent.name(), "--dry-run"],
    }
}

struct Change {
    target: Target,
    current: Option<Vec<u8>>,
    next: Vec<u8>,
}

impl Change {
    fn apply(&self, uninstall: bool) -> Result<(), String> {
        let path = &self.target.path;
        if read_setup_target(path)? != self.current {
            return Err(format!("{} changed during setup", path.display()));
        }
        if !uninstall {
            if let Some(original) = &self.current {
                backup_once(path, original)?;
            }
        }
        if self.next.is_empty() {
            fs::remove_file(path).map_err(|err| err.to_string())
        } else {
            atomic_write(path, &self.next)
        }
    }
}

fn plan_change(target: Target, uninstall: bool) -> Result<Option<Change>, String> {
    let current = read_setup_target(&target.path)?;
    if uninstall && current.is_none() {
        return Ok(None);
    }
    let next = match target.kind {
        Kind::Plugin => {
            if let Some(bytes) = current.as_deref() {
                if bytes != PLUGIN.as_bytes() {
                    if uninstall {
                        return Ok(None);
                    }
                    return Err(format!(
                        "{} contains a different plugin",
                        target.path.display()
                    ));
                }
                if !uninstall {
                    return Ok(None);
                }
                restored_bytes(&target.path, None)?
            } else {
                PLUGIN.as_bytes().to_vec()
            }
        }
        Kind::Json => {
            let mut value = match current.as_deref() {
                Some(bytes) => parse_object(bytes, &target.display)?,
                None => Json::object([]),
            };
            let view = JsonHook::new(target.agent);
            view.validate(&value)
                .map_err(|err| format!("{}: {err}", target.display))?;
            if uninstall {
                if !view.remove(&mut value) {
                    return Ok(None);
                }
                restored_bytes(&target.path, Some((&view, &value)))?
            } else {
                if view.configured(&value) {
                    return Ok(None);
                }
                view.install(&mut value);
                render_json(&value).map_err(|err| format!("{}: {err}", target.display))?
            }
        }
    };
    Ok(Some(Change {
        target,
        current,
        next,
    }))
}

fn restored_bytes(
    path: &Path,
    stripped: Option<(&JsonHook, &Json<'_>)>,
) -> Result<Vec<u8>, String> {
    let bak = bak_path(path);
    if fs::symlink_metadata(&bak).is_ok_and(|meta| meta.is_file()) {
        let original = fs::read(&bak).map_err(|err| err.to_string())?;
        if let Some((view, stripped)) = stripped {
            if let Ok(mut backup) = parse_object(&original, "backup") {
                if &backup == stripped {
                    return Ok(original);
                }
                // A backup that contains the managed hook is incompatible
                // with uninstall, even if stripping it yields the same data.
                if view.validate(&backup).is_ok() && !view.present(&backup) {
                    view.install(&mut backup);
                    view.remove(&mut backup);
                    if &backup == stripped {
                        return Ok(original);
                    }
                }
            }
        } else {
            return Ok(original);
        }
    }
    if let Some((view, stripped)) = stripped {
        if view.disposable(stripped) {
            return Ok(Vec::new());
        }
        return render_json(stripped).map_err(|err| format!("{}: {err}", path.display()));
    }
    Ok(Vec::new())
}

struct JsonHook {
    agent: Agent,
    command: String,
    direct_command: String,
}

impl JsonHook {
    fn new(agent: Agent) -> Self {
        Self {
            agent,
            command: hook_command(agent),
            direct_command: format!("esuna hook {}", agent.name()),
        }
    }

    fn event(&self) -> &'static str {
        self.agent.event()
    }

    fn validate(&self, root: &Json<'_>) -> Result<(), String> {
        if self.agent == Agent::Cursor
            && root.get("version").is_some_and(|version| !version.is_one())
        {
            return Err("expected Cursor hooks version 1".into());
        }
        let Some(hooks) = root.get("hooks") else {
            return Ok(());
        };
        if hooks.as_object().is_none() {
            return Err("expected a hooks object".into());
        }
        let Some(event) = hooks.get(self.event()) else {
            return Ok(());
        };
        let entries = event
            .as_array()
            .ok_or_else(|| format!("expected hooks.{} to be an array", self.event()))?;
        for entry in entries {
            if entry.as_object().is_none() {
                return Err(format!("expected an object in hooks.{}", self.event()));
            }
            if self.agent != Agent::Cursor
                && entry.get("hooks").is_some_and(|nested| {
                    !nested
                        .as_array()
                        .is_some_and(|items| items.iter().all(|item| item.as_object().is_some()))
                })
            {
                return Err(format!(
                    "expected a nested hook array in hooks.{}",
                    self.event()
                ));
            }
        }
        Ok(())
    }

    fn matches_command(&self, entry: &Json<'_>) -> bool {
        entry
            .get("command")
            .and_then(Json::as_str)
            .is_some_and(|command| command == self.command || command == self.direct_command)
    }

    fn matches_nested(&self, entry: &Json<'_>) -> bool {
        entry.get("type").and_then(Json::as_str) == Some("command") && self.matches_command(entry)
    }

    fn present(&self, root: &Json<'_>) -> bool {
        let Some(events) = root
            .get("hooks")
            .and_then(|hooks| hooks.get(self.event()))
            .and_then(Json::as_array)
        else {
            return false;
        };
        events.iter().any(|entry| {
            let matcher = entry.get("matcher").and_then(Json::as_str);
            if self.agent == Agent::Cursor {
                matcher == Some("Shell") && self.matches_command(entry)
            } else {
                matcher == Some("Bash")
                    && entry
                        .get("hooks")
                        .and_then(Json::as_array)
                        .is_some_and(|nested| nested.iter().any(|item| self.matches_nested(item)))
            }
        })
    }

    fn configured(&self, root: &Json<'_>) -> bool {
        (self.agent != Agent::Cursor || root.get("version").is_some()) && self.present(root)
    }

    fn install(&self, root: &mut Json<'_>) {
        let present = self.present(root);
        let root = root.as_object_mut().expect("validated object");
        let entry = if self.agent == Agent::Cursor {
            root.entry("version".into()).or_insert_with(Json::one);
            Json::object([
                ("matcher", Json::String("Shell".into())),
                ("command", Json::String(self.command.clone())),
            ])
        } else {
            Json::object([
                ("matcher", Json::String("Bash".into())),
                (
                    "hooks",
                    Json::Array(vec![Json::object([
                        ("type", Json::String("command".into())),
                        ("command", Json::String(self.command.clone())),
                    ])]),
                ),
            ])
        };
        if present {
            return;
        }
        let hooks = root
            .entry("hooks".into())
            .or_insert_with(|| Json::object([]))
            .as_object_mut()
            .expect("validated hooks object");
        hooks
            .entry(self.event().into())
            .or_insert_with(|| Json::Array(Vec::new()))
            .as_array_mut()
            .expect("validated event array")
            .push(entry);
    }

    fn remove(&self, root: &mut Json<'_>) -> bool {
        let Some(entries) = root
            .get_mut("hooks")
            .and_then(|hooks| hooks.get_mut(self.event()))
            .and_then(Json::as_array_mut)
        else {
            return false;
        };
        let mut removed = false;
        entries.retain_mut(|entry| {
            let matcher = entry.get("matcher").and_then(Json::as_str);
            if self.agent == Agent::Cursor {
                let ours = matcher == Some("Shell") && self.matches_command(entry);
                removed |= ours;
                return !ours;
            }
            if matcher != Some("Bash") {
                return true;
            }
            let Some(nested) = entry.get_mut("hooks").and_then(Json::as_array_mut) else {
                return true;
            };
            let before = nested.len();
            nested.retain(|item| !self.matches_nested(item));
            let ours = before != nested.len();
            let empty = nested.is_empty();
            removed |= ours;
            // Preserve a user-owned matcher with additional properties.
            !ours || !empty || entry.as_object().is_some_and(|group| group.len() > 2)
        });
        removed
    }

    fn disposable(&self, value: &Json<'_>) -> bool {
        value
            .as_object()
            .expect("validated object")
            .iter()
            .all(|(key, child)| match key.as_str() {
                "version" => self.agent == Agent::Cursor && child.is_one(),
                "hooks" => child
                    .as_object()
                    .expect("validated hooks object")
                    .iter()
                    .all(|(event, entries)| {
                        event == self.event() && entries.as_array().is_some_and(Vec::is_empty)
                    }),
                _ => false,
            })
    }
}

fn parse_object<'a>(bytes: &'a [u8], display: &str) -> Result<Json<'a>, String> {
    let value = Json::parse(bytes).map_err(|err| format!("{display}: {err}"))?;
    if value.as_object().is_none() {
        return Err(format!("{display} is not a JSON object"));
    }
    Ok(value)
}

fn render_json(value: &Json<'_>) -> serde_json::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn read_optional(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match fs::metadata(path) {
        Ok(meta) if !meta.is_file() => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "expected a regular file",
        )),
        Ok(_) => fs::read(path).map(Some),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // A dangling link is an unreadable configuration, not an absent one.
            match fs::symlink_metadata(path) {
                Ok(_) => Err(err),
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(err),
            }
        }
        Err(err) => Err(err),
    }
}

fn read_setup_target(path: &Path) -> Result<Option<Vec<u8>>, String> {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) {
        return Err(format!("{} is a symbolic link", path.display()));
    }
    read_optional(path).map_err(|err| format!("{}: {err}", path.display()))
}

fn backup_once(path: &Path, original: &[u8]) -> Result<(), String> {
    let bak = bak_path(path);
    let mut file = match open_protected(&bak) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
        Err(err) => return Err(err.to_string()),
    };
    file.write_all(original).map_err(|err| {
        let _ = fs::remove_file(bak);
        err.to_string()
    })
}

fn bak_path(path: &Path) -> PathBuf {
    suffixed(path, ".esuna.bak")
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
    }
    let perms = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Some(meta.permissions()),
        Ok(_) => return Err(format!("{} is not a regular file", path.display())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err.to_string()),
    };
    for attempt in 0..128 {
        let tmp = suffixed(
            path,
            &format!(".esuna.tmp.{}.{attempt}", std::process::id()),
        );
        let mut file = match open_protected(&tmp) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.to_string()),
        };
        let result = (|| {
            file.write_all(bytes)?;
            if let Some(perms) = perms {
                file.set_permissions(perms)?;
            }
            drop(file);
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        return result.map_err(|err| err.to_string());
    }
    Err(format!(
        "could not create temporary file for {}",
        path.display()
    ))
}

fn open_protected(path: &Path) -> io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| "esuna".into());
    name.push(suffix);
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

fn unified_diff(display: &str, old: &[u8], new: &[u8]) -> String {
    if old == new {
        return String::new();
    }
    let old_text = String::from_utf8_lossy(old);
    let new_text = String::from_utf8_lossy(new);
    let old_lines = split_lines(&old_text);
    let new_lines = split_lines(&new_text);
    let old_n = old_lines.len();
    let new_n = new_lines.len();
    let old_start = if old_n == 0 { 0 } else { 1 };
    let new_start = if new_n == 0 { 0 } else { 1 };
    let mut out = format!(
        "diff --git a/{display} b/{display}\n--- a/{display}\n+++ b/{display}\n@@ -{old_start},{old_n} +{new_start},{new_n} @@\n"
    );
    for line in old_lines {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in new_lines {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines
}
