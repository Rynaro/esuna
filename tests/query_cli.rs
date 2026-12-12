use std::fs;
use std::path::Path;
use std::process::Command;

fn esuna(home: &Path, data: &Path, recall: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_esuna"));
    cmd.env("HOME", home)
        .env("ESUNA_DATA_DIR", data)
        .env("ESUNA_RECALL_DIR", recall)
        .env("ESUNA_TRUST_FILE", home.join("trust.json"))
        .env("ESUNA_NO_PROJECT_FILTERS", "1")
        .env("ESUNA_HISTORY", "1")
        .env_remove("ESUNA_FILTERS")
        .env_remove("ESUNA_CONFIG")
        .env_remove("ESUNA_RECALL_TTL_DAYS")
        .env_remove("ESUNA_RECALL_MAX_BYTES")
        .env_remove("ESUNA_RECALL_COMPRESS")
        .env_remove("ESUNA_RECALL_REDACT");
    cmd
}

fn filter(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("overflow.toml");
    fs::write(
        &path,
        r#"schema_version = 2
id = "overflow-log"
description = "Drop noise lines so the archive is lossy."
match = '^python3\b'
tool = "python3"

[[stage]]
kind = "drop"
patterns = ['^noise ']

[[tests]]
name = "keeps the marker"
exit = 1
input = "noise 1\nerror: bad\n"
expected = "error: bad\n"
"#,
    )
    .unwrap();
    path
}

fn index_sample(home: &Path, data: &Path, recall: &Path) -> String {
    let filters = filter(home);
    let script = "import sys\nsys.stdout.write(''.join(['noise %d\\n' % i for i in range(50)] + ['alpha line\\n', 'thread main panicked at src/q.rs:3:1:\\n', 'beta line\\n']))\n";
    let done = esuna(home, data, recall)
        .env("ESUNA_FILTERS", &filters)
        .args(["python3", "-c", script])
        .output()
        .unwrap();
    assert_eq!(
        done.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let stdout = String::from_utf8_lossy(&done.stdout);
    let hint = stdout
        .lines()
        .find(|line| line.starts_with("query: "))
        .unwrap_or_else(|| panic!("missing hint in {stdout}"));
    hint.split_whitespace().nth(3).unwrap().to_string()
}

#[test]
fn help_lists_query_and_recall_slices() {
    let done = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .arg("--help")
        .output()
        .unwrap();
    assert_eq!(done.status.code(), Some(0));
    let text = String::from_utf8_lossy(&done.stdout);
    assert!(
        text.contains("esuna query <hash|prefix> <terms...>"),
        "{text}"
    );
    assert!(text.contains("--lines A:B"), "{text}");
    assert!(text.contains("--head N"), "{text}");
    assert!(text.contains("--tail N"), "{text}");
    assert!(text.contains("--grep RE"), "{text}");
}

#[test]
fn unknown_hash_exits_1_and_zero_hits_say_no_matches() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let recall = home.path().join("recall");
    let missing = esuna(home.path(), &data, &recall)
        .args(["query", "0123456789abcdef", "missing"])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&missing.stderr).trim(),
        "no overflow index for 0123456789abcdef"
    );

    let hash8 = index_sample(home.path(), &data, &recall);
    let none = esuna(home.path(), &data, &recall)
        .args(["query", &hash8, "thistermdoesnotappear"])
        .output()
        .unwrap();
    assert_eq!(none.status.code(), Some(0), "{:?}", none.stderr);
    assert_eq!(String::from_utf8_lossy(&none.stdout).trim(), "no matches");

    let json = esuna(home.path(), &data, &recall)
        .args(["query", &hash8, "panicked", "--json", "--context", "0"])
        .output()
        .unwrap();
    assert_eq!(json.status.code(), Some(0), "{:?}", json.stderr);
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert!(value["hits"][0]["text"]
        .as_str()
        .unwrap()
        .contains("panicked at"));
    assert!(value["hits"][0]["line_start"].is_number());

    let conn = rusqlite::Connection::open(data.join("esuna.db")).unwrap();
    let vias: Vec<String> = conn
        .prepare("SELECT via FROM recalls ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    assert!(vias.iter().any(|via| via == "query"), "{vias:?}");
}

#[test]
fn ambiguous_prefix_exits_1() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let recall = home.path().join("recall");
    let hash8 = index_sample(home.path(), &data, &recall);
    let conn = rusqlite::Connection::open(data.join("esuna.db")).unwrap();
    let full: String = conn
        .query_row("SELECT hash FROM docs", [], |row| row.get(0))
        .unwrap();
    assert!(full.starts_with(&hash8), "{full} {hash8}");
    let mut other = full.clone();
    let tail = if full.as_bytes()[63] == b'0' {
        '1'
    } else {
        '0'
    };
    other.replace_range(63..64, &tail.to_string());
    conn.execute(
        "INSERT INTO docs (hash, ts, command_class, exit, bytes, lines) VALUES (?1, 1, 'other', 0, 1, 1)",
        [&other],
    )
    .unwrap();
    drop(conn);

    let ambiguous = esuna(home.path(), &data, &recall)
        .args(["query", &hash8, "panicked"])
        .output()
        .unwrap();
    assert_eq!(ambiguous.status.code(), Some(1));
    let err = String::from_utf8_lossy(&ambiguous.stderr);
    assert!(err.contains("ambiguous overflow prefix"), "{err}");
    assert!(err.contains(&full) && err.contains(&other), "{err}");

    let exact = esuna(home.path(), &data, &recall)
        .args(["query", &full, "panicked"])
        .output()
        .unwrap();
    assert_eq!(exact.status.code(), Some(0), "{:?}", exact.stderr);
    assert!(String::from_utf8_lossy(&exact.stdout).contains("panicked at"));
}

#[test]
fn recall_slices_the_archive_without_the_database() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let recall = home.path().join("recall");
    let hash8 = index_sample(home.path(), &data, &recall);
    let full = esuna(home.path(), &data, &recall)
        .args(["recall", &hash8])
        .output()
        .unwrap();
    assert_eq!(full.status.code(), Some(0));
    let text = String::from_utf8_lossy(&full.stdout);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    assert!(lines.len() > 5, "{}", lines.len());

    let head = esuna(home.path(), &data, &recall)
        .args(["recall", &hash8, "--head", "2"])
        .output()
        .unwrap();
    assert_eq!(head.status.code(), Some(0));
    assert_eq!(head.stdout, lines[..2].concat().as_bytes());

    let tail = esuna(home.path(), &data, &recall)
        .args(["recall", &hash8, "--tail", "1"])
        .output()
        .unwrap();
    assert_eq!(tail.status.code(), Some(0));
    assert_eq!(tail.stdout, lines[lines.len() - 1].as_bytes());

    let grep = esuna(home.path(), &data, &recall)
        .args(["recall", &hash8, "--grep", "panicked"])
        .output()
        .unwrap();
    assert_eq!(grep.status.code(), Some(0));
    let grepped = String::from_utf8_lossy(&grep.stdout);
    assert!(grepped.contains("panicked at"), "{grepped}");
    assert!(!grepped.contains("noise 0"), "{grepped}");

    let conn = rusqlite::Connection::open(data.join("esuna.db")).unwrap();
    let via: String = conn
        .query_row(
            "SELECT via FROM recalls ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(via, "lines");

    fs::remove_file(data.join("esuna.db")).unwrap();
    let still = esuna(home.path(), &data, &recall)
        .args(["recall", &hash8, "--head", "1"])
        .output()
        .unwrap();
    assert_eq!(still.status.code(), Some(0), "{:?}", still.stderr);
    assert_eq!(still.stdout, lines[0].as_bytes());
}
