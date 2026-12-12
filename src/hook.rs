use crate::filters::Filter;
use crate::hostrules::{self, HostContext, HostVerdict};
use crate::rewrite::{command_pieces, invocation_argv, rewrite, rewrite_with, RewriteOpts};
use serde_json::{json, Value};

const CODEX_ALLOW_REASON: &str =
    "esuna rewrite of a read-only command; host approval still applies";

/// Host JSON to print, or `None` when the command stays untouched.
pub fn hook_response(
    agent: &str,
    stdin: &str,
    command_arg: &str,
    filters: &[Filter],
) -> Option<String> {
    hook_response_with(agent, stdin, command_arg, filters, &HostContext::from_env())
}

/// Same as [`hook_response`], with an explicit cwd and home for policy files.
pub fn hook_response_with(
    agent: &str,
    stdin: &str,
    command_arg: &str,
    filters: &[Filter],
    host: &HostContext,
) -> Option<String> {
    let decision = decide(agent, stdin, command_arg, filters, host);
    debug(agent, &decision);
    decision.body
}

struct Decision {
    verdict: &'static str,
    reason: &'static str,
    body: Option<String>,
}

fn decide(
    agent: &str,
    stdin: &str,
    command_arg: &str,
    filters: &[Filter],
    host: &HostContext,
) -> Decision {
    let silent = |verdict: &'static str, reason: &'static str| Decision {
        verdict,
        reason,
        body: None,
    };
    if !matches!(agent, "claude" | "cursor" | "codex" | "opencode") {
        return silent("unknown", "unknown-agent");
    }
    let payload: Value = if stdin.trim().is_empty() {
        Value::Null
    } else {
        match serde_json::from_str(stdin) {
            Ok(value) => value,
            Err(_) => return silent("unknown", "bad-input"),
        }
    };
    if !shell_tool(&payload) {
        return silent("unknown", "not-shell");
    }
    let command = if command_arg.is_empty() {
        match extract_command(&payload) {
            Some(command) => command,
            None => return silent("unknown", "no-command"),
        }
    } else {
        command_arg.to_string()
    };
    let verdict = match hostrules::check(agent, &command, host) {
        Ok(verdict) => verdict,
        Err(_) => return silent("unknown", "policy-error"),
    };
    if verdict == HostVerdict::Deny {
        return silent(verdict.as_str(), "deny");
    }
    let opts = RewriteOpts {
        session: payload_session(agent, &payload),
    };
    let Some(rewritten) = rewrite_with(&command, filters, &opts) else {
        return silent(verdict.as_str(), "no-rewrite");
    };
    if agent == "codex" && !codex_may_allow(&command, filters, verdict) {
        let reason = if std::env::var("ESUNA_CODEX_AUTO_ALLOW").ok().as_deref() == Some("0") {
            "auto-allow-off"
        } else if verdict == HostVerdict::Ask {
            "ask"
        } else {
            "not-auto-allow"
        };
        return silent(verdict.as_str(), reason);
    }
    let body = match agent {
        "claude" => claude(&payload, &rewritten),
        "cursor" => cursor(&payload, &rewritten),
        "codex" => codex(&payload, &rewritten),
        "opencode" => json!({ "command": rewritten }),
        _ => return silent("unknown", "unknown-agent"),
    };
    match serde_json::to_string(&body) {
        Ok(text) => Decision {
            verdict: verdict.as_str(),
            reason: "rewrite",
            body: Some(text),
        },
        Err(_) => silent(verdict.as_str(), "bad-output"),
    }
}

fn codex_may_allow(command: &str, filters: &[Filter], verdict: HostVerdict) -> bool {
    if std::env::var("ESUNA_CODEX_AUTO_ALLOW").ok().as_deref() == Some("0") {
        return false;
    }
    if matches!(verdict, HostVerdict::Deny | HostVerdict::Ask) {
        return false;
    }
    let Some(pieces) = command_pieces(command) else {
        return false;
    };
    let mut wrapped = false;
    for piece in pieces {
        if hostrules::segment_blocks_auto_allow(piece.text) {
            return false;
        }
        if piece.pipeline {
            continue;
        }
        if rewrite(piece.text, filters).is_none() {
            continue;
        }
        wrapped = true;
        let Some(argv) = invocation_argv(piece.text) else {
            return false;
        };
        if !hostrules::is_auto_allow(&argv) {
            return false;
        }
    }
    wrapped
}

fn debug(agent: &str, decision: &Decision) {
    if std::env::var("ESUNA_HOOK_DEBUG").ok().as_deref() != Some("1") {
        return;
    }
    let line = json!({
        "agent": agent,
        "verdict": decision.verdict,
        "reason": decision.reason,
        "emitted": decision.body.is_some(),
    });
    eprintln!("{line}");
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

fn payload_session(agent: &str, payload: &Value) -> Option<String> {
    let raw = match agent {
        "claude" => json_str(payload, "session_id"),
        "cursor" => json_str(payload, "conversation_id"),
        "codex" | "opencode" => {
            json_str(payload, "session_id").or_else(|| json_str(payload, "conversation_id"))
        }
        _ => None,
    }?;
    Some(raw.to_string())
}

fn json_str<'a>(payload: &'a Value, key: &str) -> Option<&'a str> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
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

/// `permission` is not optional in the preToolUse output schema. `"ask"` is
/// accepted and is not `"allow"`. See docs/HOOKS.md.
fn cursor(payload: &Value, command: &str) -> Value {
    json!({
        "continue": true,
        "permission": "ask",
        "updated_input": updated_input(payload, command)
    })
}

/// Codex applies `updatedInput` only together with `permissionDecision: "allow"`.
fn codex(payload: &Value, command: &str) -> Value {
    json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "allow",
            "permissionDecisionReason": CODEX_ALLOW_REASON,
            "updatedInput": updated_input(payload, command)
        }
    })
}
