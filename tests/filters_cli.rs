use esuna::{builtin_filters, render_body, Ctx};
use std::io::Write;
use std::process::{Command, Stdio};

fn esuna(home: &std::path::Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_esuna"));
    cmd.env("HOME", home)
        .env_remove("ESUNA_FILTERS")
        .env_remove("ESUNA_NO_PROJECT_FILTERS")
        .current_dir(home);
    cmd
}

#[test]
fn filter_alias_prints_ok() {
    let home = tempfile::tempdir().unwrap();
    let done = esuna(home.path())
        .args(["filter", "test"])
        .output()
        .unwrap();
    assert_eq!(
        done.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&done.stdout), "ok\n");
}

#[test]
fn check_reports_file_line_column_for_an_unknown_stage() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("bad.toml");
    std::fs::write(
        &path,
        "\
schema_version = 2
id = \"bad\"
description = \"bad filter\"
match = '^bad\\b'
tool = \"bad\"

[[stage]]
kind = \"context_trim\"
",
    )
    .unwrap();
    let done = esuna(home.path())
        .args(["filters", "check", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(done.status.code(), Some(1));
    let err = String::from_utf8_lossy(&done.stderr);
    assert!(
        err.contains("context_trim") && err.contains(".toml:"),
        "{err}"
    );
    assert!(
        err.lines().any(|line| {
            let mut parts = line.split(':');
            parts.next().is_some()
                && parts
                    .next()
                    .is_some_and(|line_no| line_no.parse::<u32>().is_ok())
                && parts.next().is_some_and(|col| col.parse::<u32>().is_ok())
        }),
        "{err}"
    );
}

#[test]
fn which_names_the_first_match() {
    let home = tempfile::tempdir().unwrap();
    let hit = esuna(home.path())
        .args(["filters", "which", "--", "git", "status"])
        .output()
        .unwrap();
    assert_eq!(hit.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&hit.stdout), "git-status\n");

    let miss = esuna(home.path())
        .args(["filters", "which", "--", "not-a-real-command"])
        .output()
        .unwrap();
    assert_eq!(miss.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&miss.stdout), "no filter\n");
}

#[test]
fn run_prints_the_rendered_body() {
    let home = tempfile::tempdir().unwrap();
    let raw = include_str!("fixtures/git-status.txt");
    let filter = builtin_filters()
        .into_iter()
        .find(|filter| filter.id == "git-status")
        .unwrap();
    let expected = render_body(&filter, raw, &Ctx::new("git status", 0));
    let mut child = esuna(home.path())
        .args(["filters", "run", "git-status"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(raw.as_bytes())
        .unwrap();
    let done = child.wait_with_output().unwrap();
    assert_eq!(done.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&done.stdout), expected);
    let err = String::from_utf8_lossy(&done.stderr);
    assert!(err.contains("bytes "), "{err}");
    assert!(err.contains("est_tokens "), "{err}");
    assert!(
        err.contains("est_tokens is ceil(bytes/4), not a provider bill"),
        "{err}"
    );
}

#[test]
fn list_json_includes_origin_and_stage_kinds() {
    let home = tempfile::tempdir().unwrap();
    let done = esuna(home.path())
        .args(["filters", "list", "--json"])
        .output()
        .unwrap();
    assert_eq!(
        done.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&done.stdout).unwrap();
    let git = rows.iter().find(|row| row["id"] == "git-status").unwrap();
    assert_eq!(git["origin"], "builtin");
    assert_eq!(git["file"], "filters/git-status.toml");
    let pkg = rows.iter().find(|row| row["id"] == "pkg").unwrap();
    assert_eq!(
        pkg["stages"],
        serde_json::json!(["drop", "replace", "short_circuit", "budget"])
    );
}
