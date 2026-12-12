//! Install fail-open host hooks. Esuna entries are those whose command contains
//! `esuna hook`. Every other entry is left in place.

use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

const PLUGIN: &str = include_str!("../hooks/opencode/esuna.ts");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Agent {
    Claude,
    Cursor,
    Codex,
    OpenCode,
}

impl Agent {
    fn all() -> &'static [Agent] {
        &[Agent::Claude, Agent::Cursor, Agent::Codex, Agent::OpenCode]
    }

    fn parse(text: &str) -> Result<Option<Self>, String> {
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

    fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Cursor => "cursor",
            Agent::Codex => "codex",
            Agent::OpenCode => "opencode",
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
    let mut printed = String::new();
    for agent in selected {
        let target = target_for(agent, scope, &root)?;
        if uninstall {
            apply_uninstall(&target, dry_run, &mut printed)?;
        } else {
            apply_install(&target, dry_run, &mut printed)?;
        }
    }
    print!("{printed}");
    Ok(0)
}

fn home_dir() -> Result<PathBuf, String> {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() => Ok(PathBuf::from(home)),
        _ => Err("HOME is not set".into()),
    }
}

fn target_for(agent: Agent, scope: Scope, root: &Path) -> Result<Target, String> {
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
    Ok(Target {
        agent,
        kind,
        path,
        display: rel,
    })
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

fn apply_install(target: &Target, dry_run: bool, printed: &mut String) -> Result<(), String> {
    let next = match target.kind {
        Kind::Plugin => plugin_body(&target.path)?,
        Kind::Json => {
            let current = read_optional(&target.path)?;
            let mut value = parse_object(&current, &target.display)?;
            install_json(target.agent, &mut value, !current.is_empty());
            render_json(&value)
        }
    };
    let current = read_optional(&target.path)?;
    if current == next.as_bytes() {
        return Ok(());
    }
    if dry_run {
        printed.push_str(&unified_diff(&target.display, &current, next.as_bytes()));
        return Ok(());
    }
    backup_once(&target.path)?;
    atomic_write(&target.path, next.as_bytes())
}

fn plugin_body(path: &Path) -> Result<String, String> {
    if path.is_file() {
        let current = fs::read_to_string(path).map_err(|err| err.to_string())?;
        if !current.contains("esuna hook") && current != PLUGIN {
            return Err(format!(
                "{} exists and is not an esuna plugin",
                path.display()
            ));
        }
    }
    Ok(PLUGIN.to_string())
}

fn apply_uninstall(target: &Target, dry_run: bool, printed: &mut String) -> Result<(), String> {
    if !target.path.is_file() {
        return Ok(());
    }
    let current = fs::read(&target.path).map_err(|err| err.to_string())?;
    let next = match target.kind {
        Kind::Plugin => {
            let text = String::from_utf8_lossy(&current);
            if !text.contains("esuna hook") {
                return Ok(());
            }
            restored_bytes(&target.path, &current, None)?
        }
        Kind::Json => {
            let mut value = parse_object(&current, &target.display)?;
            strip_tree(&mut value);
            restored_bytes(&target.path, &current, Some(&value))?
        }
    };
    if current == next {
        return Ok(());
    }
    if dry_run {
        printed.push_str(&unified_diff(&target.display, &current, &next));
        return Ok(());
    }
    if next.is_empty() {
        fs::remove_file(&target.path).map_err(|err| err.to_string())?;
        return Ok(());
    }
    atomic_write(&target.path, &next)
}

fn restored_bytes(
    path: &Path,
    current: &[u8],
    stripped: Option<&Value>,
) -> Result<Vec<u8>, String> {
    let bak = bak_path(path);
    if bak.is_file() {
        let original = fs::read(&bak).map_err(|err| err.to_string())?;
        if let Some(stripped) = stripped {
            if let Ok(bak_value) = serde_json::from_slice::<Value>(&original) {
                if &bak_value == stripped || bak_value == prune_empty(stripped) {
                    return Ok(original);
                }
            }
        } else if String::from_utf8_lossy(current).contains("esuna hook") {
            return Ok(original);
        }
    }
    if let Some(stripped) = stripped {
        if disposable(stripped) {
            return Ok(Vec::new());
        }
        return Ok(render_json(stripped).into_bytes());
    }
    Ok(Vec::new())
}

fn disposable(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    for (key, child) in obj {
        match key.as_str() {
            "version" => {}
            "hooks" => {
                if !hooks_empty(child) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn hooks_empty(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    obj.values().all(|child| match child {
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    })
}

fn install_json(agent: Agent, root: &mut Value, file_existed: bool) {
    let command = hook_command(agent);
    if json_has_hook(root, agent.name()) {
        return;
    }
    match agent {
        Agent::Cursor => install_cursor(root, &command, file_existed),
        Agent::Claude | Agent::Codex => install_matcher(root, "PreToolUse", &command),
        Agent::OpenCode => {}
    }
}

fn prune_empty(value: &Value) -> Value {
    let mut cloned = value.clone();
    if let Some(hooks) = cloned
        .get_mut("hooks")
        .and_then(|child| child.as_object_mut())
    {
        hooks.retain(|_, child| match child {
            Value::Array(items) => !items.is_empty(),
            _ => true,
        });
        if hooks.is_empty() {
            cloned.as_object_mut().expect("object").remove("hooks");
        }
    }
    cloned
}

fn install_matcher(root: &mut Value, event: &str, command: &str) {
    let hooks = object_mut(root).entry("hooks").or_insert_with(json_object);
    if !hooks.is_object() {
        *hooks = json_object();
    }
    let list = object_mut(hooks)
        .entry(event)
        .or_insert_with(|| Value::Array(Vec::new()));
    if !list.is_array() {
        *list = Value::Array(Vec::new());
    }
    if let Some(items) = list.as_array_mut() {
        items.push(serde_json::json!({
            "matcher": "Bash",
            "hooks": [{ "type": "command", "command": command }]
        }));
    }
}

fn install_cursor(root: &mut Value, command: &str, file_existed: bool) {
    let obj = object_mut(root);
    if !file_existed && !obj.contains_key("version") {
        obj.insert("version".to_string(), serde_json::json!(1));
    }
    let hooks = obj.entry("hooks").or_insert_with(json_object);
    if !hooks.is_object() {
        *hooks = json_object();
    }
    let list = object_mut(hooks)
        .entry("preToolUse")
        .or_insert_with(|| Value::Array(Vec::new()));
    if !list.is_array() {
        *list = Value::Array(Vec::new());
    }
    if let Some(items) = list.as_array_mut() {
        items.push(serde_json::json!({
            "command": command,
            "matcher": "Shell"
        }));
    }
}

fn json_has_hook(value: &Value, agent: &str) -> bool {
    let needle = format!("esuna hook {agent}");
    walk_strings(value, &needle)
}

fn walk_strings(value: &Value, needle: &str) -> bool {
    match value {
        Value::String(text) => text.contains(needle),
        Value::Array(items) => items.iter().any(|item| walk_strings(item, needle)),
        Value::Object(map) => map.values().any(|item| walk_strings(item, needle)),
        _ => false,
    }
}

fn strip_tree(value: &mut Value) {
    match value {
        Value::Array(items) => {
            items.retain(|item| !is_our_entry(item));
            for item in items.iter_mut() {
                if let Some(hooks) = item.get_mut("hooks").and_then(|child| child.as_array_mut()) {
                    hooks.retain(|hook| !is_our_entry(hook));
                }
                strip_tree(item);
            }
        }
        Value::Object(map) => {
            for child in map.values_mut() {
                strip_tree(child);
            }
        }
        _ => {}
    }
}

fn is_our_entry(value: &Value) -> bool {
    if let Some(command) = value.get("command").and_then(Value::as_str) {
        if command.contains("esuna hook") {
            return true;
        }
    }
    if let Some(hooks) = value.get("hooks").and_then(Value::as_array) {
        return !hooks.is_empty() && hooks.iter().all(is_our_entry);
    }
    false
}

fn parse_object(bytes: &[u8], display: &str) -> Result<Value, String> {
    if bytes.is_empty() {
        return Ok(json_object());
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|err| format!("{display}: {err}"))?;
    if !value.is_object() {
        return Err(format!("{display} is not a JSON object"));
    }
    Ok(value)
}

fn render_json(value: &Value) -> String {
    let mut text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string());
    text.push('\n');
    text
}

fn json_object() -> Value {
    Value::Object(Map::new())
}

fn object_mut(value: &mut Value) -> &mut Map<String, Value> {
    if !value.is_object() {
        *value = json_object();
    }
    value.as_object_mut().expect("object")
}

fn read_optional(path: &Path) -> Result<Vec<u8>, String> {
    if path.is_file() {
        fs::read(path).map_err(|err| err.to_string())
    } else {
        Ok(Vec::new())
    }
}

fn backup_once(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Ok(());
    }
    let bak = bak_path(path);
    if bak.exists() {
        return Ok(());
    }
    if let Some(parent) = bak.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    fs::copy(path, bak)
        .map(|_| ())
        .map_err(|err| err.to_string())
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
    let tmp = suffixed(path, ".esuna.tmp");
    fs::write(&tmp, bytes).map_err(|err| err.to_string())?;
    fs::rename(&tmp, path).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        err.to_string()
    })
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
