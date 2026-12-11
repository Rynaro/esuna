use std::process::Command;

fn esuna() -> Command {
    Command::new(env!("CARGO_BIN_EXE_esuna"))
}

fn output(args: &[&str]) -> std::process::Output {
    esuna().args(args).output().expect("spawn esuna")
}

#[test]
fn rewrite_wraps_a_chain_and_defers_a_pipe() {
    let wrapped = output(&["rewrite", "--", "cargo test && git status"]);
    assert_eq!(wrapped.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&wrapped.stdout).trim(),
        "esuna cargo test && esuna git status"
    );

    let piped = output(&["rewrite", "--", "cargo test | head"]);
    assert_eq!(piped.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&piped.stdout).trim(),
        "esuna --then 'head' cargo test"
    );

    let disabled = output(&["rewrite", "--", "ESUNA_DISABLED=1 cargo test"]);
    assert_eq!(disabled.status.code(), Some(1));

    let help_flag = output(&["rewrite", "--", "git diff --help"]);
    assert_eq!(
        String::from_utf8_lossy(&help_flag.stdout).trim(),
        "esuna git diff --help"
    );

    let prefixed = output(&["rewrite", "--", "env FOO=1 cargo test"]);
    assert_eq!(
        String::from_utf8_lossy(&prefixed.stdout).trim(),
        "env FOO=1 esuna cargo test"
    );
}

#[test]
fn claude_hook_updates_the_command_and_does_not_allow_it() {
    let mut child = esuna()
        .args(["hook", "claude"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"tool_name":"Bash","tool_input":{"command":"cargo test","other":1}}"#)
        .unwrap();
    let done = child.wait_with_output().unwrap();
    assert_eq!(done.status.code(), Some(0));
    let value: serde_json::Value = serde_json::from_slice(&done.stdout).unwrap();
    assert!(value["hookSpecificOutput"]
        .get("permissionDecision")
        .is_none());
    assert_eq!(
        value["hookSpecificOutput"]["updatedInput"]["command"],
        "esuna cargo test"
    );
    assert_eq!(value["hookSpecificOutput"]["updatedInput"]["other"], 1);
}

#[test]
fn cursor_codex_and_opencode_shapes() {
    let cursor = hook(
        "cursor",
        r#"{"tool_name":"Shell","tool_input":{"command":"git status"}}"#,
    );
    assert_eq!(cursor["permission"], "ask");
    assert_ne!(cursor["permission"], "allow");
    assert_eq!(cursor["updated_input"]["command"], "esuna git status");

    let codex = hook(
        "codex",
        r#"{"tool_name":"Bash","tool_input":{"command":"git diff"}}"#,
    );
    assert_eq!(codex["hookSpecificOutput"]["permissionDecision"], "allow");
    assert_eq!(
        codex["hookSpecificOutput"]["permissionDecisionReason"],
        "esuna rewrite of a read-only command; host approval still applies"
    );
    assert_eq!(
        codex["hookSpecificOutput"]["updatedInput"]["command"],
        "esuna git diff"
    );

    let open = hook("opencode", "");
    assert!(open.is_null());
}

#[test]
fn opencode_command_argument() {
    let done = output(&["hook", "opencode", "--", "rg pattern src"]);
    assert_eq!(done.status.code(), Some(0));
    let value: serde_json::Value = serde_json::from_slice(&done.stdout).unwrap();
    assert_eq!(value["command"], "esuna rg pattern src");
}

#[test]
fn recall_prints_the_archived_bytes() {
    let root = tempfile::tempdir().unwrap();
    let recall = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(root.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init"]);
    std::fs::write(root.path().join("a.txt"), "hello\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-m", "init"]);
    std::fs::write(root.path().join("a.txt"), "hello\nworld\n").unwrap();
    std::fs::write(root.path().join("b.txt"), "new\n").unwrap();
    let done = esuna()
        .args(["git", "status"])
        .current_dir(root.path())
        .env("ESUNA_RECALL_DIR", recall.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&done.stdout);
    assert!(stdout.contains("a.txt"), "{stdout}");
    let pointer = stdout
        .lines()
        .find(|line| line.starts_with("raw: "))
        .unwrap_or_else(|| panic!("missing recall pointer in {stdout}"));
    let name = std::path::Path::new(pointer.split_whitespace().nth(1).unwrap())
        .file_name()
        .unwrap()
        .to_string_lossy();
    let hash = name.split('.').next().unwrap();
    let recalled = esuna()
        .args(["recall", hash])
        .env("ESUNA_RECALL_DIR", recall.path())
        .output()
        .unwrap();
    assert_eq!(recalled.status.code(), Some(0));
    let original = String::from_utf8_lossy(&recalled.stdout);
    assert!(original.contains("a.txt"), "{original}");
    assert!(original.contains("(use "), "{original}");
    assert!(!original.lines().any(|line| line.starts_with("raw: ")));
}

fn hook(agent: &str, payload: &str) -> serde_json::Value {
    let home = tempfile::tempdir().unwrap();
    let mut child = esuna()
        .args(["hook", agent])
        .env("HOME", home.path())
        .env_remove("ESUNA_CODEX_AUTO_ALLOW")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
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
    if done.stdout.is_empty() {
        return serde_json::Value::Null;
    }
    serde_json::from_slice(&done.stdout)
        .unwrap_or_else(|err| panic!("{err}: {}", String::from_utf8_lossy(&done.stdout)))
}
