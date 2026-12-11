//! A live failing test, the edit that fixes it, the retest, and the diff.
//! Captures are the commands' own bytes. Provider usage stays unrecorded.

use std::io::Write;
use std::path::Path;
use std::process::Command;

fn esuna() -> Command {
    Command::new(env!("CARGO_BIN_EXE_esuna"))
}

fn git(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "esuna")
        .env("GIT_AUTHOR_EMAIL", "esuna@example.com")
        .env("GIT_COMMITTER_NAME", "esuna")
        .env("GIT_COMMITTER_EMAIL", "esuna@example.com")
        .output()
        .expect("git")
}

fn write_crate(dir: &Path, expected: i32) {
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"dogfood\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    let mut tests = String::new();
    for n in 0..24 {
        tests.push_str(&format!(
            "    #[test]\n    fn ok_{n}() {{ assert_eq!(add(1, 1), 2); }}\n"
        ));
    }
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("src/lib.rs"),
        format!(
            "pub fn add(a: i32, b: i32) -> i32 {{ a + b }}\n\
             \n\
             #[cfg(test)]\n\
             mod tests {{\n\
                 use super::*;\n\
             {tests}\
                 #[test]\n\
                 fn fail_case() {{ assert_eq!(add(1, 1), {expected}); }}\n\
             }}\n"
        ),
    )
    .unwrap();
}

fn run(dir: &Path, recall: &Path, argv: &[&str]) -> std::process::Output {
    esuna()
        .args(argv)
        .current_dir(dir)
        .env("ESUNA_RECALL_DIR", recall)
        .output()
        .expect("esuna")
}

#[test]
fn failing_test_edit_retest_and_diff_keep_the_hunk() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let recall = tempfile::tempdir().unwrap();
    write_crate(dir, 3);
    assert!(git(dir, &["init", "-b", "master"]).status.success());
    assert!(git(dir, &["add", "."]).status.success());
    assert!(git(dir, &["commit", "-m", "failing test"]).status.success());

    let raw = Command::new("cargo")
        .args(["test", "--offline", "--", "--test-threads=1"])
        .current_dir(dir)
        .output()
        .expect("cargo test");
    assert_eq!(raw.status.code(), Some(101));
    let raw_bytes = raw.stdout.len() + raw.stderr.len();

    let failed = run(
        dir,
        recall.path(),
        &["cargo", "test", "--offline", "--", "--test-threads=1"],
    );
    assert_eq!(failed.status.code(), Some(101));
    let shown = String::from_utf8_lossy(&failed.stdout).to_string()
        + &String::from_utf8_lossy(&failed.stderr);
    assert!(
        shown.contains("assertion `left == right` failed"),
        "{shown}"
    );
    assert!(shown.contains("panicked at src/lib.rs:"), "{shown}");
    assert!(
        shown.len() < raw_bytes,
        "filtered {shown_len} raw {raw_bytes}\n{shown}",
        shown_len = shown.len()
    );
    let hash = recall_hash(&shown);
    let recalled = esuna()
        .args(["recall", &hash])
        .env("ESUNA_RECALL_DIR", recall.path())
        .output()
        .unwrap();
    assert!(recalled.status.success());
    let original = String::from_utf8_lossy(&recalled.stdout);
    assert!(original.contains("... ok"), "{original}");

    write_crate(dir, 2);
    let passed = run(
        dir,
        recall.path(),
        &["cargo", "test", "--offline", "--", "--test-threads=1"],
    );
    assert_eq!(
        passed.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&passed.stderr)
    );
    let passed_text = String::from_utf8_lossy(&passed.stdout);
    assert!(
        passed_text.contains("test result: ok") || passed_text.contains("cargo test: ok"),
        "{passed_text}"
    );

    let diff = run(dir, recall.path(), &["git", "diff"]);
    assert!(diff.status.success());
    let diff_text = String::from_utf8_lossy(&diff.stdout);
    assert!(
        diff_text.contains("-                fn fail_case() { assert_eq!(add(1, 1), 3); }")
            || diff_text.contains("assert_eq!(add(1, 1), 3)"),
        "{diff_text}"
    );
    assert!(
        diff_text.contains("assert_eq!(add(1, 1), 2)"),
        "{diff_text}"
    );
    assert!(!diff_text.contains("raw: "), "{diff_text}");

    let colored = Command::new("git")
        .args(["diff"])
        .current_dir(dir)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "color.ui")
        .env("GIT_CONFIG_VALUE_0", "always")
        .output()
        .unwrap();
    let filtered_color = esuna()
        .args(["git", "diff"])
        .current_dir(dir)
        .env("ESUNA_RECALL_DIR", recall.path())
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "color.ui")
        .env("GIT_CONFIG_VALUE_0", "always")
        .output()
        .unwrap();
    assert!(
        colored.stdout.contains(&0x1b),
        "git diff produced no color to strip"
    );
    let shown_diff = String::from_utf8_lossy(&filtered_color.stdout);
    assert!(!shown_diff.contains('\u{1b}'), "{shown_diff}");
    assert!(
        shown_diff.contains("assert_eq!(add(1, 1), 3)"),
        "{shown_diff}"
    );
    assert!(
        shown_diff.contains("assert_eq!(add(1, 1), 2)"),
        "{shown_diff}"
    );

    let session = dir.join("session.json");
    let raw_out = String::from_utf8_lossy(&raw.stdout);
    let raw_err = String::from_utf8_lossy(&raw.stderr);
    let raw_diff = String::from_utf8_lossy(&colored.stdout);
    std::fs::write(
        &session,
        serde_json::json!({
            "name": "dogfood-loop",
            "calls": [
                {
                    "command": "cargo test --offline -- --test-threads=1",
                    "stdout": raw_out,
                    "stderr": raw_err,
                    "exit": 101
                },
                {
                    "command": "git diff",
                    "stdout": raw_diff,
                    "exit": 0
                }
            ]
        })
        .to_string(),
    )
    .unwrap();
    let report = esuna::eval::evaluate(
        &session,
        &esuna::builtin_filters(),
        recall.path(),
        None,
        None,
    )
    .unwrap();
    assert_eq!(report.name, "dogfood-loop");
    assert!(report.bytes_filtered < report.bytes_raw);
    assert!(report.violations.is_empty(), "{:?}", report.violations);
    assert_eq!(report.usage, esuna::eval::UsageVerdict::NotRecorded);
    assert_eq!(esuna::eval::report_status(&report), 0);
}

fn recall_hash(shown: &str) -> String {
    let line = shown
        .lines()
        .find(|line| line.starts_with("raw: "))
        .expect("recall pointer");
    let path = line.split_whitespace().nth(1).unwrap();
    let name = Path::new(path).file_name().unwrap().to_string_lossy();
    name.split('.').next().unwrap().to_string()
}

#[test]
fn cursor_hook_rewrites_when_the_binary_exists_and_fails_open_otherwise() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("hooks/cursor/esuna-rewrite.sh");
    let payload = r#"{"tool_name":"Shell","tool_input":{"command":"cargo test && git diff"}}"#;
    let mut child = Command::new(&script)
        .env("ESUNA_BIN", env!("CARGO_BIN_EXE_esuna"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.as_bytes())
        .unwrap();
    let rewritten = child.wait_with_output().unwrap();
    assert!(rewritten.status.success());
    let value: serde_json::Value = serde_json::from_slice(&rewritten.stdout).unwrap();
    assert_eq!(value["permission"], "ask");
    assert_eq!(
        value["updated_input"]["command"],
        "esuna cargo test && esuna git diff"
    );

    let mut missing = Command::new(&script);
    missing
        .env_remove("ESUNA_BIN")
        .env("PATH", "/usr/bin:/bin")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut child = missing.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.as_bytes())
        .unwrap();
    let open = child.wait_with_output().unwrap();
    assert!(open.status.success());
    assert!(open.stdout.is_empty());
}
