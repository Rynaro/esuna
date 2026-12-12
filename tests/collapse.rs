//! Repeat-run collapse. Children get a private HOME and database.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Sandbox {
    home: tempfile::TempDir,
    cwd: tempfile::TempDir,
    bin: tempfile::TempDir,
    body: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let body = home.path().join("body.txt");
        let stub = bin.path().join("cargo");
        let script = format!("#!/bin/sh\ncat \"{}\"\nexit 101\n", body.display());
        fs::write(&stub, script).unwrap();
        let mut perms = fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stub, perms).unwrap();
        Self {
            home,
            cwd,
            bin,
            body,
        }
    }

    fn write_body(&self, text: &str) {
        fs::write(&self.body, text).unwrap();
    }

    fn run_in(&self, cwd: &Path, session: Option<&str>, args: &[&str]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_esuna"));
        cmd.args(args)
            .current_dir(cwd)
            .env("HOME", self.home.path())
            .env("ESUNA_DATA_DIR", self.home.path().join("data"))
            .env("ESUNA_RECALL_DIR", self.home.path().join("recall"))
            .env("ESUNA_TRUST_FILE", self.home.path().join("trust.json"))
            .env("ESUNA_NO_PROJECT_FILTERS", "1")
            .env(
                "PATH",
                format!("{}:/bin:/usr/bin", self.bin.path().display()),
            )
            .env_remove("ESUNA_COLLAPSE")
            .env_remove("ESUNA_CONFIG")
            .env_remove("ESUNA_FILTERS")
            .env_remove("ESUNA_HISTORY")
            .env_remove("ESUNA_COLLAPSE_WINDOW_SECS")
            .env_remove("ESUNA_DISABLED");
        match session {
            Some(id) => {
                cmd.env("ESUNA_SESSION", id);
            }
            None => {
                cmd.env_remove("ESUNA_SESSION");
            }
        }
        cmd.output().unwrap()
    }

    fn run(&self, session: Option<&str>, args: &[&str]) -> Output {
        self.run_in(self.cwd.path(), session, args)
    }
}

fn failing_body(last: &str) -> String {
    let mut out = String::from("test passes ... ok\n");
    out.push_str("test fails ... FAILED\n");
    out.push_str("thread 'fails' panicked at src/lib.rs:4:14:\n");
    out.push_str("assertion `left == right` failed\n");
    for index in 1..12 {
        out.push_str(&format!("note: detail {index}\n"));
    }
    out.push_str(last);
    out
}

fn text(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn assert_ran(output: &Output) {
    assert_eq!(
        output.status.code(),
        Some(101),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn last_lines(text: &str, count: usize) -> Vec<String> {
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let start = lines.len().saturating_sub(count);
    lines[start..].to_vec()
}

#[test]
fn the_same_session_collapses_and_one_changed_byte_does_not() {
    let sandbox = Sandbox::new();
    sandbox.write_body(&failing_body("note: detail 12\n"));
    let first = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert_ran(&first);
    let first_text = text(&first);
    assert!(!first_text.starts_with("esuna: identical"), "{first_text}");
    assert!(first_text.lines().count() > 5, "{first_text}");

    let second = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert_ran(&second);
    let second_text = text(&second);
    assert!(
        second_text.starts_with("esuna: identical to the previous run of this command (exit=101, "),
        "{second_text}"
    );
    assert!(second_text.contains("raw="), "{second_text}");
    assert!(
        second_text.contains("showing the last 5 lines\n"),
        "{second_text}"
    );
    let tail = last_lines(&first_text, 5);
    let shown: Vec<String> = second_text.lines().skip(1).map(str::to_string).collect();
    assert_eq!(shown, tail, "{second_text}");

    let third = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert_ran(&third);
    assert_eq!(text(&third), second_text);

    sandbox.write_body(&failing_body("note: detail 13\n"));
    let changed = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert_ran(&changed);
    let changed_text = text(&changed);
    assert!(
        !changed_text.starts_with("esuna: identical"),
        "{changed_text}"
    );
    assert!(changed_text.contains("note: detail 13"), "{changed_text}");
}

#[test]
fn different_session_cwd_or_args_do_not_collapse() {
    let sandbox = Sandbox::new();
    sandbox.write_body(&failing_body("note: detail 12\n"));
    let first = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert_ran(&first);
    let _second = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert!(text(&_second).starts_with("esuna: identical"));

    let other = sandbox.run(Some("beta"), &["cargo", "test"]);
    assert_ran(&other);
    assert!(
        !text(&other).starts_with("esuna: identical"),
        "{}",
        text(&other)
    );

    let args = sandbox.run(Some("alpha"), &["cargo", "test", "--lib"]);
    assert_ran(&args);
    assert!(
        !text(&args).starts_with("esuna: identical"),
        "{}",
        text(&args)
    );

    let elsewhere = tempfile::tempdir().unwrap();
    let moved = sandbox.run_in(elsewhere.path(), Some("alpha"), &["cargo", "test"]);
    assert_ran(&moved);
    assert!(
        !text(&moved).starts_with("esuna: identical"),
        "{}",
        text(&moved)
    );
}

#[test]
fn an_expired_window_or_collapse_off_keeps_the_full_body() {
    let sandbox = Sandbox::new();
    sandbox.write_body(&failing_body("note: detail 12\n"));
    let first = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert_ran(&first);
    let again = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert!(text(&again).starts_with("esuna: identical"));

    let db = sandbox.home.path().join("data/esuna.db");
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute("UPDATE last_run SET ts = 0", []).unwrap();
    }
    let expired = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert_ran(&expired);
    assert!(
        !text(&expired).starts_with("esuna: identical"),
        "{}",
        text(&expired)
    );

    let fresh = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert!(text(&fresh).starts_with("esuna: identical"));
    let mut off = Command::new(env!("CARGO_BIN_EXE_esuna"));
    off.args(["cargo", "test"])
        .current_dir(sandbox.cwd.path())
        .env("HOME", sandbox.home.path())
        .env("ESUNA_DATA_DIR", sandbox.home.path().join("data"))
        .env("ESUNA_RECALL_DIR", sandbox.home.path().join("recall"))
        .env("ESUNA_TRUST_FILE", sandbox.home.path().join("trust.json"))
        .env("ESUNA_NO_PROJECT_FILTERS", "1")
        .env("ESUNA_SESSION", "alpha")
        .env("ESUNA_COLLAPSE", "0")
        .env(
            "PATH",
            format!("{}:/bin:/usr/bin", sandbox.bin.path().display()),
        );
    let disabled = off.output().unwrap();
    assert_ran(&disabled);
    assert!(
        !text(&disabled).starts_with("esuna: identical"),
        "{}",
        text(&disabled)
    );
}

#[test]
fn marker_mode_prints_only_the_header() {
    let sandbox = Sandbox::new();
    sandbox.write_body(&failing_body("note: detail 12\n"));
    let config = sandbox.home.path().join(".config/esuna");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.toml"),
        "[collapse]\nmode = \"marker\"\n",
    )
    .unwrap();
    let first = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert_ran(&first);
    let second = sandbox.run(Some("alpha"), &["cargo", "test"]);
    assert_ran(&second);
    let shown = text(&second);
    assert_eq!(shown.lines().count(), 1, "{shown}");
    assert!(shown.starts_with("esuna: identical"), "{shown}");
    assert!(!shown.contains("note: detail"), "{shown}");
}

#[test]
fn an_unset_session_collapses_inside_the_window() {
    let sandbox = Sandbox::new();
    sandbox.write_body(&failing_body("note: detail 12\n"));
    let first = sandbox.run(None, &["cargo", "test"]);
    assert_ran(&first);
    let second = sandbox.run(None, &["cargo", "test"]);
    assert_ran(&second);
    assert!(
        text(&second).starts_with("esuna: identical"),
        "{}",
        text(&second)
    );
}
