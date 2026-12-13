use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use esuna::budget::{is_error_class, is_must_keep};
use esuna::eval::{fidelity_violations, split_exit};
use esuna::{builtin_filters, estimate_tokens, present, Ctx};

struct Row {
    file: String,
    command: String,
    filter: String,
}

fn manifest() -> Vec<Row> {
    include_str!("fixtures/manifest.toml")
        .lines()
        .filter(|line| line.trim_start().starts_with("[[fixture]]"))
        .map(|line| Row {
            file: field(line, "file"),
            command: field(line, "command"),
            filter: field(line, "filter"),
        })
        .collect()
}

fn field(line: &str, key: &str) -> String {
    let marker = format!("{key} = \"");
    let start = line
        .find(&marker)
        .unwrap_or_else(|| panic!("missing {key} in {line}"))
        + marker.len();
    let end = line[start..]
        .find('"')
        .unwrap_or_else(|| panic!("unterminated {key} in {line}"))
        + start;
    line[start..end].to_string()
}

fn fixture_text(file: &str) -> (String, i32) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(file);
    let text = fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    split_exit(&text)
}

fn kept(shown: &str, line: &str) -> bool {
    if line.is_empty() {
        return true;
    }
    let has_pointer = shown.lines().any(|item| item.starts_with("raw: "));
    shown.lines().any(|item| {
        if item == line {
            return true;
        }
        if !has_pointer {
            return false;
        }
        let Some(rest) = item.strip_prefix(line) else {
            return false;
        };
        let Some(rest) = rest.strip_prefix("  (\u{00d7}") else {
            return false;
        };
        let Some(count) = rest.strip_suffix(')') else {
            return false;
        };
        !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit())
    })
}

#[test]
fn every_manifest_row_is_deterministic_never_worse_and_faithful() {
    // Overflow indexing uses the process-wide data directory. Run in a child
    // so the test can isolate it without changing the parallel harness's env.
    if std::env::var_os("ESUNA_INVARIANTS_CHILD").is_none() {
        let data = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "every_manifest_row_is_deterministic_never_worse_and_faithful",
            ])
            .env("ESUNA_INVARIANTS_CHILD", "1")
            .env("ESUNA_DATA_DIR", data.path())
            .env("ESUNA_HISTORY", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let rows = manifest();
    assert!(rows.len() >= 18, "{}", rows.len());
    let filters = builtin_filters();
    let dir = tempfile::tempdir().unwrap();
    for row in &rows {
        let filter = filters
            .iter()
            .find(|item| item.id == row.filter)
            .unwrap_or_else(|| panic!("missing filter {}", row.filter));
        let (raw, exit_code) = fixture_text(&row.file);
        let mut ctx = Ctx::new(&row.command, exit_code);
        ctx.history_db = Some(dir.path().join("esuna.db"));
        let first = present(filter, &raw, &ctx, Some(dir.path()));
        let second = present(filter, &raw, &ctx, Some(dir.path()));
        assert_eq!(
            first.text, second.text,
            "{}: identical raw bytes and identical local state",
            row.file
        );
        assert!(
            estimate_tokens(&first.text) <= estimate_tokens(&raw),
            "{} shown {} raw {}",
            row.file,
            estimate_tokens(&first.text),
            estimate_tokens(&raw)
        );
        let violations = fidelity_violations(&row.command, &raw, &first.text, exit_code);
        assert!(violations.is_empty(), "{}: {violations:?}", row.file);
        for line in raw.lines() {
            let required = if exit_code != 0 {
                is_must_keep(line)
            } else {
                is_error_class(line)
            };
            if required {
                assert!(kept(&first.text, line), "{} dropped {line}", row.file);
            }
        }
    }
}

#[test]
fn every_manifest_row_preserves_the_fixture_exit_code() {
    for row in manifest() {
        let (raw, exit_code) = fixture_text(&row.file);
        let dir = tempfile::tempdir().unwrap();
        let body = dir.path().join("body.txt");
        fs::write(&body, &raw).unwrap();
        let tool = row.command.split_whitespace().next().unwrap();
        let stub = dir.path().join(tool);
        let script =
            format!("#!/bin/sh\nset -e\n/bin/cat \"$ESUNA_FIXTURE_BODY\"\nexit {exit_code}\n");
        fs::write(&stub, script).unwrap();
        let mut perms = fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stub, perms).unwrap();
        let recall = tempfile::tempdir().unwrap();
        let args: Vec<&str> = row.command.split_whitespace().collect();
        let out = Command::new(env!("CARGO_BIN_EXE_esuna"))
            .args(&args)
            .env("PATH", dir.path())
            .env("ESUNA_FIXTURE_BODY", &body)
            .env("ESUNA_DATA_DIR", dir.path().join("data"))
            .env("ESUNA_RECALL_DIR", recall.path())
            .env("ESUNA_NO_PROJECT_FILTERS", "1")
            .output()
            .unwrap_or_else(|err| panic!("{}: {err}", row.file));
        assert_eq!(
            out.status.code(),
            Some(exit_code),
            "{} stderr={}",
            row.file,
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
