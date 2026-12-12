use std::fs;
use std::path::Path;
use std::process::Command;

fn esuna(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_esuna"));
    cmd.current_dir(dir).env("HOME", dir);
    cmd
}

const SEED: &str = r#"{
  "description": "keep me",
  "hooks": {
    "UserPromptSubmit": [
      {
        "hooks": [
          {
            "type": "command",
            "command": ".eidolons/harness/hooks/codex-UserPromptSubmit.sh"
          }
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "Bash",
        "hooks": [
          {
            "type": "command",
            "command": "echo esuna stays"
          }
        ]
      }
    ],
    "PostToolUse": []
  }
}
"#;

#[test]
fn dry_run_prints_four_diffs_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let out = esuna(dir.path())
        .args(["init", "--dry-run", "--agent", "all", "--project"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.matches("diff --git").count(), 4);
    assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[test]
fn init_is_idempotent_and_uninstall_restores_seed_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let codex = dir.path().join(".codex/hooks.json");
    fs::create_dir_all(codex.parent().unwrap()).unwrap();
    fs::write(&codex, SEED).unwrap();

    let first = esuna(dir.path())
        .args(["init", "--agent", "all", "--project", "--yes"])
        .output()
        .unwrap();
    assert_eq!(
        first.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let installed = fs::read(&codex).unwrap();
    let second = esuna(dir.path())
        .args(["init", "--agent", "all", "--project", "--yes"])
        .output()
        .unwrap();
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(fs::read(&codex).unwrap(), installed);

    let claude = fs::read(dir.path().join(".claude/settings.json")).unwrap();
    let cursor = fs::read(dir.path().join(".cursor/hooks.json")).unwrap();
    let plugin = fs::read(dir.path().join(".opencode/plugins/esuna.ts")).unwrap();
    let again = esuna(dir.path())
        .args(["init", "--agent", "all", "--project"])
        .output()
        .unwrap();
    assert_eq!(again.status.code(), Some(0));
    assert_eq!(
        fs::read(dir.path().join(".claude/settings.json")).unwrap(),
        claude
    );
    assert_eq!(
        fs::read(dir.path().join(".cursor/hooks.json")).unwrap(),
        cursor
    );
    assert_eq!(
        fs::read(dir.path().join(".opencode/plugins/esuna.ts")).unwrap(),
        plugin
    );

    let text = String::from_utf8(installed.clone()).unwrap();
    assert!(text.contains(".eidolons/harness/hooks/codex-UserPromptSubmit.sh"));
    assert!(text.contains("echo esuna stays"));
    assert!(text.contains("esuna hook codex"));
    assert!(text.contains("keep me"));
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        value["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"],
        ".eidolons/harness/hooks/codex-UserPromptSubmit.sh"
    );
    assert_eq!(
        value["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
        "echo esuna stays"
    );

    let claude_json: serde_json::Value = serde_json::from_slice(&claude).unwrap();
    let command = claude_json["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .to_string();
    let hooked = Command::new("sh")
        .arg("-c")
        .arg(&command)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert_eq!(
        hooked.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&hooked.stderr)
    );
    assert!(hooked.stdout.is_empty());

    let removed = esuna(dir.path())
        .args(["init", "--uninstall", "--agent", "codex", "--project"])
        .output()
        .unwrap();
    assert_eq!(
        removed.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&removed.stderr)
    );
    assert_eq!(fs::read(&codex).unwrap(), SEED.as_bytes());
    assert!(codex.with_file_name("hooks.json.esuna.bak").is_file());
}
