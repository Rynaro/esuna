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
            assert!(command.starts_with("esuna "), "{command}");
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

    let cursor_in: serde_json::Value = serde_json::from_str(&fixture("cursor-shell.json")).unwrap();
    let cursor = hook("cursor", &fixture("cursor-shell.json"), home.path());
    assert_eq!(cursor["permission"], "ask");
    assert_ne!(cursor["permission"], "allow");
    differs_only_in_command(&cursor_in["tool_input"], &cursor["updated_input"]);

    let codex_in: serde_json::Value = serde_json::from_str(&fixture("codex-diff.json")).unwrap();
    let codex = hook("codex", &fixture("codex-diff.json"), home.path());
    assert_eq!(codex["hookSpecificOutput"]["permissionDecision"], "allow");
    differs_only_in_command(
        &codex_in["tool_input"],
        &codex["hookSpecificOutput"]["updatedInput"],
    );

    let open_in = serde_json::json!({"command": "rg pattern src"});
    let open = hook("opencode", &open_in.to_string(), home.path());
    differs_only_in_command(&open_in, &open);
}
