//! Hook permission contracts, real shell delegates, and fail-open.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn esuna() -> Command {
    Command::new(env!("CARGO_BIN_EXE_esuna"))
}

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_esuna")
}

struct Hook {
    home: PathBuf,
    cwd: PathBuf,
    auto_allow: Option<String>,
    debug: bool,
}

impl Hook {
    fn isolated() -> (tempfile::TempDir, tempfile::TempDir, Self) {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let hook = Self {
            home: home.path().to_path_buf(),
            cwd: cwd.path().to_path_buf(),
            auto_allow: None,
            debug: false,
        };
        (home, cwd, hook)
    }

    fn run(&self, agent: &str, payload: &str) -> Output {
        let mut cmd = esuna();
        cmd.args(["hook", agent])
            .current_dir(&self.cwd)
            .env("HOME", &self.home)
            .env_remove("ESUNA_FILTERS")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        match &self.auto_allow {
            Some(value) => {
                cmd.env("ESUNA_CODEX_AUTO_ALLOW", value);
            }
            None => {
                cmd.env_remove("ESUNA_CODEX_AUTO_ALLOW");
            }
        }
        if self.debug {
            cmd.env("ESUNA_HOOK_DEBUG", "1");
        } else {
            cmd.env_remove("ESUNA_HOOK_DEBUG");
        }
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn assert_empty_ok(output: &Output) {
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty(), "{}", stdout(output));
}

fn payload(command: &str) -> String {
    serde_json::json!({
        "tool_name": "Bash",
        "tool_input": {"command": command, "description": "fixture"}
    })
    .to_string()
}

#[test]
fn claude_round_trips_extra_keys_and_honors_deny() {
    let (_home, _cwd, hook) = Hook::isolated();
    let raw = hook.run("claude", &payload("cargo test"));
    assert_eq!(raw.status.code(), Some(0));
    let value: serde_json::Value = serde_json::from_slice(&raw.stdout).unwrap();
    assert!(value["hookSpecificOutput"]
        .get("permissionDecision")
        .is_none());
    assert_eq!(
        value["hookSpecificOutput"]["updatedInput"]["command"],
        "esuna cargo test"
    );
    assert_eq!(
        value["hookSpecificOutput"]["updatedInput"]["description"],
        "fixture"
    );

    let (_home, cwd, hook) = Hook::isolated();
    let claude = cwd.path().join(".claude");
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::write(
        claude.join("settings.local.json"),
        r#"{"permissions":{"deny":["Bash(git push:*)"]}}"#,
    )
    .unwrap();
    let hook = Hook {
        cwd: cwd.path().to_path_buf(),
        ..hook
    };
    assert_empty_ok(&hook.run("claude", &payload("git push && cargo test")));

    let listed = std::fs::read_dir(cwd.path()).unwrap().count();
    assert_eq!(listed, 1, "hook must not create files");
}

#[test]
fn cursor_asks_and_never_allows() {
    let (_home, _cwd, hook) = Hook::isolated();
    let raw = hook.run(
        "cursor",
        r#"{"tool_name":"Shell","tool_input":{"command":"git status","description":"tree"}}"#,
    );
    let value: serde_json::Value = serde_json::from_slice(&raw.stdout).unwrap();
    assert_eq!(value["permission"], "ask");
    assert_ne!(value["permission"], "allow");
    assert!(value.get("permissionDecision").is_none());
    assert_eq!(value["updated_input"]["command"], "esuna git status");
    assert_eq!(value["updated_input"]["description"], "tree");
}

#[test]
fn codex_allows_only_read_only_commands() {
    let (_home, _cwd, hook) = Hook::isolated();
    let allowed = hook.run("codex", &payload("git diff"));
    let value: serde_json::Value = serde_json::from_slice(&allowed.stdout).unwrap();
    assert_eq!(value["hookSpecificOutput"]["permissionDecision"], "allow");
    assert_eq!(
        value["hookSpecificOutput"]["permissionDecisionReason"],
        "esuna rewrite of a read-only command; host approval still applies"
    );
    assert_eq!(
        value["hookSpecificOutput"]["updatedInput"]["command"],
        "esuna git diff"
    );

    assert_empty_ok(&hook.run("codex", &payload("git push")));
    assert_empty_ok(&hook.run("codex", &payload("docker run alpine")));
    assert_empty_ok(&hook.run("codex", &payload("terraform apply")));
    assert_empty_ok(&hook.run("codex", &payload("npm install")));
    assert_empty_ok(&hook.run("codex", &payload("ruff check --fix")));
}

#[test]
fn codex_auto_allow_off_and_host_rules_emit_nothing() {
    let (_home, _cwd, hook) = Hook::isolated();
    let off = Hook {
        auto_allow: Some("0".into()),
        home: hook.home.clone(),
        cwd: hook.cwd.clone(),
        debug: false,
    };
    assert_empty_ok(&off.run("codex", &payload("cargo test")));

    let rules = hook.cwd.join(".codex/rules");
    std::fs::create_dir_all(&rules).unwrap();
    std::fs::write(
        rules.join("deny.rules"),
        "prefix_rule(pattern=[\"git\", \"status\"], decision=\"forbidden\")\n",
    )
    .unwrap();
    assert_empty_ok(&hook.run("codex", &payload("git status")));

    std::fs::write(
        rules.join("deny.rules"),
        "prefix_rule(pattern=[\"cargo\", \"test\"], decision=\"prompt\")\n",
    )
    .unwrap();
    assert_empty_ok(&hook.run("codex", &payload("cargo test")));
}

#[test]
fn ask_rule_still_rewrites_claude_without_a_verdict() {
    let (_home, cwd, hook) = Hook::isolated();
    std::fs::create_dir_all(cwd.path().join(".claude")).unwrap();
    std::fs::write(
        cwd.path().join(".claude/settings.json"),
        r#"{"permissions":{"ask":["Bash(cargo test *)"]}}"#,
    )
    .unwrap();
    let hook = Hook {
        cwd: cwd.path().to_path_buf(),
        ..hook
    };
    let raw = hook.run("claude", &payload("cargo test"));
    let value: serde_json::Value = serde_json::from_slice(&raw.stdout).unwrap();
    assert!(value["hookSpecificOutput"]
        .get("permissionDecision")
        .is_none());
    assert_eq!(
        value["hookSpecificOutput"]["updatedInput"]["command"],
        "esuna cargo test"
    );
}

#[test]
fn invalid_input_and_policy_fail_open() {
    let (_home, _cwd, hook) = Hook::isolated();
    assert_empty_ok(&hook.run("claude", "not-json"));

    let (_home, cwd, hook) = Hook::isolated();
    std::fs::create_dir_all(cwd.path().join(".claude")).unwrap();
    std::fs::write(cwd.path().join(".claude/settings.json"), "{").unwrap();
    let hook = Hook {
        cwd: cwd.path().to_path_buf(),
        ..hook
    };
    assert_empty_ok(&hook.run("claude", &payload("cargo test")));
}

#[test]
fn debug_line_is_one_json_object_and_off_by_default() {
    let (_home, _cwd, hook) = Hook::isolated();
    let quiet = hook.run("claude", &payload("cargo test"));
    assert!(
        quiet.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&quiet.stderr)
    );

    let debug = Hook {
        debug: true,
        home: hook.home.clone(),
        cwd: hook.cwd.clone(),
        auto_allow: None,
    };
    let noisy = debug.run("codex", &payload("git push"));
    assert_empty_ok(&noisy);
    let err = String::from_utf8_lossy(&noisy.stderr);
    let line = err.trim();
    assert_eq!(line.lines().count(), 1, "{err}");
    let value: serde_json::Value = serde_json::from_str(line).unwrap();
    assert_eq!(value["agent"], "codex");
    assert_eq!(value["emitted"], false);
}

#[test]
fn shell_hooks_rewrite_with_the_binary_and_fail_open_without_it() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    for agent in ["claude", "cursor", "codex"] {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("hooks")
            .join(agent)
            .join("esuna-rewrite.sh");
        let header = std::fs::read_to_string(&script).unwrap();
        assert!(
            header.lines().next().unwrap().contains("docs/HOOKS.md")
                || header.lines().nth(1).unwrap().contains("docs/HOOKS.md")
        );

        let command = if agent == "cursor" {
            "git status"
        } else {
            "git diff"
        };
        let body = serde_json::json!({
            "tool_name": if agent == "cursor" { "Shell" } else { "Bash" },
            "tool_input": {"command": command}
        })
        .to_string();
        let rewritten = run_script(
            &script,
            Some(Path::new(bin())),
            &body,
            home.path(),
            cwd.path(),
        );
        assert!(rewritten.status.success());
        let value: serde_json::Value = serde_json::from_slice(&rewritten.stdout).unwrap();
        let command_out = if agent == "cursor" {
            value["updated_input"]["command"]
                .as_str()
                .unwrap()
                .to_string()
        } else if agent == "codex" {
            assert_eq!(value["hookSpecificOutput"]["permissionDecision"], "allow");
            value["hookSpecificOutput"]["updatedInput"]["command"]
                .as_str()
                .unwrap()
                .to_string()
        } else {
            assert!(value["hookSpecificOutput"]
                .get("permissionDecision")
                .is_none());
            value["hookSpecificOutput"]["updatedInput"]["command"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert!(command_out.starts_with("esuna "), "{command_out}");

        let missing = run_script(&script, None, &body, home.path(), cwd.path());
        assert_eq!(missing.status.code(), Some(0));
        assert!(missing.stdout.is_empty(), "{}", stdout(&missing));
    }
}

fn run_script(script: &Path, bin: Option<&Path>, payload: &str, home: &Path, cwd: &Path) -> Output {
    let mut cmd = Command::new(script);
    cmd.current_dir(cwd)
        .env("HOME", home)
        .env_remove("ESUNA_CODEX_AUTO_ALLOW")
        .env_remove("ESUNA_HOOK_DEBUG")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(bin) = bin {
        cmd.env("ESUNA_BIN", bin);
    } else {
        cmd.env_remove("ESUNA_BIN");
        cmd.env("PATH", "/usr/bin:/bin");
    }
    let mut child = cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn opencode_honors_esuna_bin() {
    let source = include_str!("../hooks/opencode/esuna.ts");
    let bin_at = source.find("ESUNA_BIN").expect("ESUNA_BIN");
    let fallback = source.find("return \"esuna\"").expect("PATH fallback");
    assert!(bin_at < fallback);
    assert!(source.contains("X_OK"));
    assert!(source.contains("timeout: 2000"));
    assert!(source.contains("ESUNA_DISABLED === \"1\""));

    let node = Command::new("node").arg("--version").output();
    if node.map(|out| out.status.success()).unwrap_or(false) {
        run_opencode_node();
    }
}

fn run_opencode_node() {
    let node = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v node"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let node = node.trim();
    let dir = tempfile::tempdir().unwrap();
    let stub = dir.path().join("esuna-stub");
    std::fs::write(
        &stub,
        "#!/bin/sh\nprintf '%s\\n' '{\"command\":\"stubbed\"}'\n",
    )
    .unwrap();
    let plain = dir.path().join("not-executable");
    std::fs::write(&plain, "nope\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub, perms).unwrap();
    }
    let plugin = Path::new(env!("CARGO_MANIFEST_DIR")).join("hooks/opencode/esuna.ts");
    let url = serde_json::to_string(&format!("file://{}", plugin.display())).unwrap();
    let script = format!(
        r#"
import plugin, {{ esunaBin }} from {url}
const stub = process.env.STUB
const plain = process.env.PLAIN
if (esunaBin({{ ESUNA_BIN: stub }}) !== stub) process.exit(2)
if (esunaBin({{ ESUNA_BIN: plain }}) !== "esuna") process.exit(3)
if (esunaBin({{}}) !== "esuna") process.exit(4)
const output = {{ args: {{ command: "cargo test" }} }}
const hooks = await plugin.server()
await hooks["tool.execute.before"]({{ tool: "bash" }}, output)
process.stdout.write(output.args.command)
"#
    );
    let done = Command::new(node)
        .args([
            "--experimental-strip-types",
            "--input-type=module",
            "-e",
            &script,
        ])
        .env("ESUNA_BIN", &stub)
        .env("STUB", &stub)
        .env("PLAIN", &plain)
        .env_remove("ESUNA_DISABLED")
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&done.stdout), "stubbed");

    let node_only = dir.path().join("node-only");
    std::fs::create_dir(&node_only).unwrap();
    std::os::unix::fs::symlink(node, node_only.join("node")).unwrap();
    let missing = Command::new(node)
        .args([
            "--experimental-strip-types",
            "--input-type=module",
            "-e",
            &script,
        ])
        .env_remove("ESUNA_BIN")
        .env("STUB", &stub)
        .env("PLAIN", &plain)
        .env("PATH", &node_only)
        .env_remove("ESUNA_DISABLED")
        .output()
        .unwrap();
    assert!(
        missing.status.success(),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&missing.stdout), "cargo test");

    let disabled = Command::new(node)
        .args([
            "--experimental-strip-types",
            "--input-type=module",
            "-e",
            &script,
        ])
        .env("ESUNA_BIN", &stub)
        .env("STUB", &stub)
        .env("PLAIN", &plain)
        .env("ESUNA_DISABLED", "1")
        .output()
        .unwrap();
    assert!(
        disabled.status.success(),
        "{}",
        String::from_utf8_lossy(&disabled.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&disabled.stdout), "cargo test");
}
