use std::fs;
use std::path::Path;
use std::process::Command;

const SECRET: &str = "SECRET_ARG_123";

fn script() -> String {
    "import sys\nsys.stdout.write(''.join(['noise %d\\n' % i for i in range(200)] + ['kept result\\n']))\n".into()
}

fn run(dir: &Path, history: &str) -> std::process::Output {
    let filters = dir.join("noise.toml");
    if !filters.exists() {
        fs::write(
            &filters,
            r#"schema_version = 2
id = "py-noise"
description = "Drop noise lines from the history probe."
match = '^python3\b'
tool = "python3"

[[stage]]
kind = "drop"
patterns = ['^noise']

[[tests]]
name = "keeps the marker"
exit = 1
input = "noise\nerror: bad\n"
expected = "error: bad\n"
"#,
        )
        .unwrap();
    }
    Command::new(env!("CARGO_BIN_EXE_esuna"))
        .current_dir(dir)
        .env("HOME", dir)
        .env("ESUNA_DATA_DIR", dir.join("data"))
        .env("ESUNA_RECALL_DIR", dir.join("recall"))
        .env("ESUNA_FILTERS", &filters)
        .env("ESUNA_NO_PROJECT_FILTERS", "1")
        .env("ESUNA_TRUST_FILE", dir.join("trust.json"))
        .env("ESUNA_HISTORY", history)
        .args(["python3", "-c", &script(), SECRET])
        .output()
        .unwrap()
}

#[test]
fn bundled_sqlite_enables_fts5() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    let enabled: i32 = conn
        .query_row(
            "SELECT sqlite_compileoption_used('ENABLE_FTS5')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(enabled, 1);
}

#[test]
fn history_records_class_only_and_recall_moves_the_rate() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), "1");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("kept result"));
    assert!(!stdout.contains(SECRET));
    let hash = stdout
        .split(|ch: char| !ch.is_ascii_hexdigit())
        .find(|part| part.len() == 64)
        .unwrap()
        .to_string();

    let db = dir.path().join("data/esuna.db");
    assert!(db.is_file());
    let blob = fs::read(&db).unwrap();
    assert!(!blob
        .windows(SECRET.len())
        .any(|window| window == SECRET.as_bytes()));
    for extra in ["esuna.db-wal", "esuna.db-shm"] {
        let path = dir.path().join("data").join(extra);
        if path.is_file() {
            let bytes = fs::read(&path).unwrap();
            assert!(!bytes
                .windows(SECRET.len())
                .any(|window| window == SECRET.as_bytes()));
        }
    }
    let conn = rusqlite::Connection::open(&db).unwrap();
    let class: String = conn
        .query_row("SELECT cmd_class FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(class, "python3");
    drop(conn);

    let recalled = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("ESUNA_DATA_DIR", dir.path().join("data"))
        .env("ESUNA_RECALL_DIR", dir.path().join("recall"))
        .env("ESUNA_HISTORY", "1")
        .args(["recall", &hash])
        .output()
        .unwrap();
    assert_eq!(recalled.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&recalled.stdout).contains("noise 0"));

    let gain = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("ESUNA_DATA_DIR", dir.path().join("data"))
        .env("ESUNA_HISTORY", "1")
        .args(["gain", "--since", "7d", "--json"])
        .output()
        .unwrap();
    assert_eq!(
        gain.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&gain.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&gain.stdout).unwrap();
    assert!(value["note"]
        .as_str()
        .unwrap()
        .contains("not a provider bill"));
    assert!(value.get("percent").is_none());
    let runs = value["runs"].as_u64().unwrap();
    let lossy = value["lossy_runs"].as_u64().unwrap();
    let est_raw = value["est_raw"].as_u64().unwrap();
    let est_shown = value["est_shown"].as_u64().unwrap();
    let recalls = value["recalls"].as_u64().unwrap();
    let rows = value["rows"].as_array().unwrap();
    let sum = |key: &str| {
        rows.iter()
            .map(|row| row[key].as_u64().unwrap())
            .sum::<u64>()
    };
    assert_eq!(sum("runs"), runs);
    assert_eq!(sum("lossy_runs"), lossy);
    assert_eq!(sum("est_raw"), est_raw);
    assert_eq!(sum("est_shown"), est_shown);
    assert_eq!(sum("recalls"), recalls);
    assert!(lossy >= 1);
    assert!(recalls >= 1);
    assert_eq!(value["recall_rate"]["recalls"], recalls);
    assert_eq!(value["recall_rate"]["lossy_runs"], lossy);
    let row = rows.iter().find(|row| row["key"] == "py-noise").unwrap();
    assert!(row["recalls"].as_u64().unwrap() >= 1);
    assert!(row["lossy_runs"].as_u64().unwrap() >= 1);
}

#[test]
fn history_off_writes_no_database_and_a_corrupt_database_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let off = run(dir.path(), "0");
    assert_eq!(
        off.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&off.stderr)
    );
    assert!(!dir.path().join("data/esuna.db").exists());

    fs::create_dir_all(dir.path().join("data")).unwrap();
    fs::write(dir.path().join("data/esuna.db"), b"not a database").unwrap();
    let corrupt = run(dir.path(), "1");
    assert_eq!(corrupt.status.code(), off.status.code());
    assert_eq!(corrupt.stdout, off.stdout);
    let err = String::from_utf8_lossy(&corrupt.stderr);
    assert!(!err.to_lowercase().contains("sqlite"));
    assert!(!err.to_lowercase().contains("rusqlite"));
}

#[test]
fn clear_and_prune_drop_rows() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(run(dir.path(), "1").status.code(), Some(0));
    let db = dir.path().join("data/esuna.db");
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute("UPDATE runs SET ts = 0", []).unwrap();
        conn.execute("UPDATE recalls SET ts = 0", []).unwrap();
    }
    let pruned = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .env("ESUNA_DATA_DIR", dir.path().join("data"))
        .args(["history", "prune", "--older-than", "1d"])
        .output()
        .unwrap();
    assert_eq!(
        pruned.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&pruned.stderr)
    );
    let conn = rusqlite::Connection::open(&db).unwrap();
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 0);
    drop(conn);

    assert_eq!(run(dir.path(), "1").status.code(), Some(0));
    let cleared = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .env("ESUNA_DATA_DIR", dir.path().join("data"))
        .args(["history", "clear"])
        .output()
        .unwrap();
    assert_eq!(cleared.status.code(), Some(0));
    let conn = rusqlite::Connection::open(&db).unwrap();
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn hook_and_rewrite_do_not_open_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("history");
    let hook = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .env("ESUNA_DATA_DIR", &data)
        .env("ESUNA_HISTORY", "1")
        .args(["hook", "claude"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(hook.status.code(), Some(0));
    let rewrite = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .env("ESUNA_DATA_DIR", &data)
        .env("ESUNA_HISTORY", "1")
        .args(["rewrite", "--", "cargo test"])
        .output()
        .unwrap();
    assert_eq!(rewrite.status.code(), Some(3));
    assert!(!data.join("esuna.db").exists());
}
