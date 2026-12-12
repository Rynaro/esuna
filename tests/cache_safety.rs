//! Hook JSON may change the pending command and nothing else inside that object.

use std::io::Write;
use std::path::Path;
use std::process::Command;

fn esuna() -> Command {
    Command::new(env!("CARGO_BIN_EXE_esuna"))
}

fn hook(agent: &str, payload: &str, home: &Path) -> serde_json::Value {
    let mut child = esuna()
        .args(["hook", agent])
        .env("HOME", home)
        .env_remove("ESUNA_CODEX_AUTO_ALLOW")
        .env_remove("ESUNA_HOOK_DEBUG")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.as_bytes())
        .unwrap();
    let done = child.wait_with_output().unwrap();
    assert_eq!(
        done.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    assert!(
        done.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    serde_json::from_slice(&done.stdout).unwrap()
}

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/hooks")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

fn differs_only_in_command(input: &serde_json::Value, output: &serde_json::Value) {
    let input = input.as_object().unwrap();
    let output = output.as_object().unwrap();
    assert_eq!(input.len(), output.len());
    for (key, value) in input {
        let got = output.get(key).unwrap_or_else(|| panic!("missing {key}"));
        if key == "command" {
            assert_ne!(got, value);
            let command = got.as_str().unwrap();
            let body = match command.split_once(' ') {
                Some((prefix, rest)) if prefix.starts_with("ESUNA_SESSION=") => {
                    let id = prefix.trim_start_matches("ESUNA_SESSION=");
                    assert!(
                        !id.is_empty()
                            && id.len() <= 64
                            && id
                                .chars()
                                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'),
                        "{command}"
                    );
                    rest
                }
                _ => command,
            };
            assert!(body.starts_with("esuna "), "{command}");
        } else {
            assert_eq!(got, value, "{key}");
        }
    }
}

#[test]
fn hook_output_changes_only_the_command_field() {
    let home = tempfile::tempdir().unwrap();

    let claude_in: serde_json::Value = serde_json::from_str(&fixture("claude-bash.json")).unwrap();
    let claude = hook("claude", &fixture("claude-bash.json"), home.path());
    assert!(claude["hookSpecificOutput"]
        .get("permissionDecision")
        .is_none());
    differs_only_in_command(
        &claude_in["tool_input"],
        &claude["hookSpecificOutput"]["updatedInput"],
    );
    assert_eq!(
        claude["hookSpecificOutput"]["updatedInput"]["command"],
        "ESUNA_SESSION=fixture-claude esuna cargo test"
    );

    let cursor_in: serde_json::Value = serde_json::from_str(&fixture("cursor-shell.json")).unwrap();
    let cursor = hook("cursor", &fixture("cursor-shell.json"), home.path());
    assert_eq!(cursor["permission"], "ask");
    assert_ne!(cursor["permission"], "allow");
    differs_only_in_command(&cursor_in["tool_input"], &cursor["updated_input"]);
    assert_eq!(
        cursor["updated_input"]["command"],
        "ESUNA_SESSION=fixture-cursor esuna git status"
    );

    let codex_in: serde_json::Value = serde_json::from_str(&fixture("codex-diff.json")).unwrap();
    let codex = hook("codex", &fixture("codex-diff.json"), home.path());
    assert_eq!(codex["hookSpecificOutput"]["permissionDecision"], "allow");
    differs_only_in_command(
        &codex_in["tool_input"],
        &codex["hookSpecificOutput"]["updatedInput"],
    );
    assert_eq!(
        codex["hookSpecificOutput"]["updatedInput"]["command"],
        "esuna git diff"
    );

    let open_in = serde_json::json!({"command": "rg pattern src"});
    let open = hook("opencode", &open_in.to_string(), home.path());
    differs_only_in_command(&open_in, &open);
    assert_eq!(open["command"], "esuna rg pattern src");
}

#[test]
fn hostile_session_ids_leave_only_safe_characters() {
    let home = tempfile::tempdir().unwrap();
    let hostile = format!("$({} -rf ~)\n\"'", "rm");
    let claude = hook(
        "claude",
        &serde_json::json!({
            "tool_name": "Bash",
            "session_id": hostile,
            "tool_input": {"command": "cargo test", "description": "suite"}
        })
        .to_string(),
        home.path(),
    );
    assert_eq!(
        claude["hookSpecificOutput"]["updatedInput"]["command"],
        "ESUNA_SESSION=rm-rf esuna cargo test"
    );
    assert_eq!(
        claude["hookSpecificOutput"]["updatedInput"]["description"],
        "suite"
    );

    let codex = hook(
        "codex",
        &serde_json::json!({
            "tool_name": "Bash",
            "conversation_id": "codex-conv",
            "tool_input": {"command": "git diff"}
        })
        .to_string(),
        home.path(),
    );
    assert_eq!(
        codex["hookSpecificOutput"]["updatedInput"]["command"],
        "ESUNA_SESSION=codex-conv esuna git diff"
    );
}
