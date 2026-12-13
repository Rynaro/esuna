use std::process::Command;

fn esuna() -> Command {
    Command::new(env!("CARGO_BIN_EXE_esuna"))
}

fn output(args: &[&str]) -> std::process::Output {
    esuna().args(args).output().expect("spawn esuna")
}

#[cfg(unix)]
#[test]
fn wrapped_command_preserves_binary_bytes_on_both_streams() {
    let home = tempfile::tempdir().unwrap();
    let filter = ansi_filter(home.path());
    for (script, stdout, stderr) in [
        (
            r"printf 'before\377after\n'; printf '\033[31mtext\033[0m\n' >&2; exit 7",
            &b"before\xffafter\n"[..],
            &b"\x1b[31mtext\x1b[0m\n"[..],
        ),
        (
            r"printf '\033[31mtext\033[0m\n'; printf 'before\377after\n' >&2; exit 7",
            &b"\x1b[31mtext\x1b[0m\n"[..],
            &b"before\xffafter\n"[..],
        ),
        (
            r"printf 'before\000after\033[31m\n'; printf 'before\000after\033[0m\n' >&2; exit 7",
            &b"before\0after\x1b[31m\n"[..],
            &b"before\0after\x1b[0m\n"[..],
        ),
    ] {
        let wrapped = isolated_execution(home.path(), &filter)
            .args(["sh", "-c", script])
            .output()
            .unwrap();
        assert_eq!(wrapped.status.code(), Some(7), "{script}");
        assert_eq!(wrapped.stdout, stdout, "{script}");
        assert_eq!(wrapped.stderr, stderr, "{script}");
    }
    assert!(!home.path().join("data/esuna.db").exists());
    assert!(!home.path().join("recall").exists());
}

#[cfg(unix)]
#[test]
fn disabled_bypass_avoids_filters_and_keeps_status() {
    let home = tempfile::tempdir().unwrap();
    let filter = ansi_filter(home.path());
    let child = [
        "sh",
        "-c",
        r"printf '\033[31mplain stdout\033[0m\n'; printf '\033[31mplain stderr\033[0m\n' >&2; kill -TERM $$",
    ];
    let disabled = isolated_execution(home.path(), &filter)
        .env("ESUNA_DISABLED", "1")
        .args(child)
        .output()
        .unwrap();
    assert_eq!(disabled.status.code(), Some(143), "{:?}", disabled.stderr);
    assert_eq!(disabled.stdout, b"\x1b[31mplain stdout\x1b[0m\n");
    assert_eq!(disabled.stderr, b"\x1b[31mplain stderr\x1b[0m\n");
    assert!(!home.path().join("data/esuna.db").exists());
    assert!(!home.path().join("recall").exists());

    let wrapped = isolated_execution(home.path(), &filter)
        .args(child)
        .output()
        .unwrap();
    assert_eq!(wrapped.status.code(), Some(143));
    assert_eq!(wrapped.stdout, b"plain stdout\n");
    assert_eq!(wrapped.stderr, b"plain stderr\n");
}

#[cfg(unix)]
#[test]
fn disabled_bypass_skips_archiving_lossy_text() {
    let home = tempfile::tempdir().unwrap();
    let filter = home.path().join("filter.toml");
    std::fs::write(
        &filter,
        r#"schema_version = 2
id = "archive-control"
description = "Drop repetitive lines and archive the original."
match = '^sh\b'
tool = "sh"

[[stage]]
kind = "drop"
patterns = ['^discard ']
"#,
    )
    .unwrap();
    let args = [
        "sh",
        "-c",
        "n=0; while [ \"$n\" -lt 100 ]; do printf 'discard sample payload %d\n' \"$n\"; n=$((n+1)); done; printf 'final evidence\n'",
    ];
    let native = Command::new(args[0]).args(&args[1..]).output().unwrap();
    let disabled = isolated_execution(home.path(), &filter)
        .env("ESUNA_DISABLED", "1")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(disabled.status.code(), native.status.code());
    assert_eq!(disabled.stdout, native.stdout);
    assert_eq!(disabled.stderr, native.stderr);
    assert!(!home.path().join("data/esuna.db").exists());
    assert!(!home.path().join("recall").exists());

    let filtered = isolated_execution(home.path(), &filter)
        .env("ESUNA_RECALL_MAX_ENTRY_BYTES", "32768")
        .env("ESUNA_RECALL_MAX_BYTES", "32768")
        .args(args)
        .output()
        .unwrap();
    assert!(filtered.status.success(), "{:?}", filtered.stderr);
    assert!(filtered.stdout.len() < native.stdout.len());
    assert!(String::from_utf8(filtered.stdout)
        .unwrap()
        .contains("raw: "));
    assert!(home.path().join("recall").exists());
}

#[cfg(unix)]
#[test]
fn disabled_rewrite_and_hook_leave_commands_unwrapped() {
    for (args, status) in [
        (&["rewrite", "--", "cat example.txt"][..], 1),
        (&["hook", "opencode", "--", "cat example.txt"][..], 0),
    ] {
        let result = esuna()
            .args(args)
            .env("ESUNA_DISABLED", "1")
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(status));
        assert!(result.stdout.is_empty(), "{:?}", result.stdout);
        assert!(result.stderr.is_empty(), "{:?}", result.stderr);
    }
}

#[cfg(unix)]
#[test]
fn pipeline_bypass_feeds_original_bytes_to_the_existing_shaper() {
    let home = tempfile::tempdir().unwrap();
    let filter = ansi_filter(home.path());
    for (disabled, script, expected) in [
        (
            "0",
            r"printf 'before\377after\nignored\n'",
            &b"before\xffafter\n"[..],
        ),
        (
            "1",
            r"printf '\033[31mfirst\033[0m\nignored\n'",
            &b"\x1b[31mfirst\x1b[0m\n"[..],
        ),
    ] {
        let result = isolated_execution(home.path(), &filter)
            .env("ESUNA_DISABLED", disabled)
            .env_remove("ESUNA_PIPE_STATUS")
            .args([
                "--then",
                "head -1",
                "sh",
                "-c",
                &format!("{script}; exit 7"),
            ])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(7));
        assert_eq!(result.stdout, expected);
        assert!(result.stderr.is_empty(), "{:?}", result.stderr);
    }
    assert!(!home.path().join("data/esuna.db").exists());
    assert!(!home.path().join("recall").exists());
}

#[cfg(unix)]
fn ansi_filter(home: &std::path::Path) -> std::path::PathBuf {
    let filter = home.join("filter.toml");
    std::fs::write(
        &filter,
        r#"schema_version = 2
id = "ansi-control"
description = "Strip ANSI from ordinary text."
match = '^sh\b'
tool = "sh"
filter_stderr = true

[[stage]]
kind = "strip_ansi"
"#,
    )
    .unwrap();
    filter
}

#[cfg(unix)]
fn isolated_execution(home: &std::path::Path, filters: &std::path::Path) -> Command {
    let mut command = esuna();
    command
        .current_dir(home)
        .env("HOME", home)
        .env("ESUNA_DATA_DIR", home.join("data"))
        .env("ESUNA_RECALL_DIR", home.join("recall"))
        .env("ESUNA_NO_PROJECT_FILTERS", "1")
        .env("ESUNA_HISTORY", "1")
        .env("ESUNA_FILTERS", filters)
        .env_remove("ESUNA_DISABLED");
    command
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
