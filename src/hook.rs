use crate::filters::Filter;
use crate::rewrite::rewrite;
use serde_json::{json, Value};

/// Host JSON to print, or `None` when the command stays untouched.
pub fn hook_response(
    agent: &str,
    stdin: &str,
    command_arg: &str,
    filters: &[Filter],
) -> Option<String> {
    let payload: Value = if stdin.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(stdin).ok()?
    };
    if !shell_tool(&payload) {
        return None;
    }
    let command = if command_arg.is_empty() {
        extract_command(&payload)?
    } else {
        command_arg.to_string()
    };
    let rewritten = rewrite(&command, filters)?;
    let body = match agent {
        "claude" => claude(&payload, &rewritten),
        "cursor" => cursor(&rewritten),
        "codex" => codex(&payload, &rewritten),
        "opencode" => json!({ "command": rewritten }),
        _ => return None,
    };
    serde_json::to_string(&body).ok()
}

fn shell_tool(payload: &Value) -> bool {
    let name = payload
        .get("tool_name")
        .or_else(|| payload.get("tool"))
        .and_then(Value::as_str);
    match name {
        None => true,
        Some(name) => matches!(name, "Bash" | "bash" | "shell" | "Shell" | "exec" | "Exec"),
    }
}

fn extract_command(payload: &Value) -> Option<String> {
    payload
        .pointer("/tool_input/command")
        .or_else(|| payload.pointer("/tool_input/cmd"))
        .or_else(|| payload.get("command"))
        .and_then(Value::as_str)
        .filter(|command| !command.is_empty())
        .map(str::to_string)
}

fn updated_input(payload: &Value, command: &str) -> Value {
    let mut input = payload
        .get("tool_input")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let Some(object) = input.as_object_mut() {
        object.insert("command".to_string(), json!(command));
    } else {
        input = json!({ "command": command });
    }
    input
}

fn claude(payload: &Value, command: &str) -> Value {
    json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": updated_input(payload, command)
        }
    })
}

fn cursor(command: &str) -> Value {
    json!({
        "continue": true,
        "permission": "ask",
        "updated_input": { "command": command }
    })
}

/// Codex applies `updatedInput` only when `permissionDecision` is `allow`.
/// That allow is the hook protocol, not an approval: Codex still runs its own
/// command checks on the wrapped argv.
fn codex(payload: &Value, command: &str) -> Value {
    json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "allow",
            "permissionDecisionReason": "esuna rewrite; host approval still applies",
            "updatedInput": updated_input(payload, command)
        }
    })
}
