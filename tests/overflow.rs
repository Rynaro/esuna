use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime};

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
        .env_remove("ESUNA_RECALL_MAX_ENTRY_BYTES")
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
description = "Drop pad lines from the overflow fixture."
match = '^python3\b'
tool = "python3"

[[stage]]
kind = "drop"
patterns = ['^pad ', '^noise ']

[[tests]]
name = "keeps the marker"
exit = 1
input = "pad 0000 noise\nerror: bad\n"
expected = "error: bad\n"
"#,
    )
    .unwrap();
    path
}

fn aws_shaped() -> String {
    let mut secret = String::new();
    for code in [0x41_u8, 0x4b, 0x49, 0x41] {
        secret.push(char::from(code));
    }
    secret.extend(std::iter::repeat('Z').take(16));
    secret
}

fn line_range(text: &str) -> (usize, usize) {
    let line = text
        .lines()
        .find(|line| line.starts_with("[L"))
        .unwrap_or_else(|| panic!("missing hit header in {text}"));
    let rest = line.trim_start_matches("[L");
    let (start, rest) = rest
        .split_once('-')
        .unwrap_or_else(|| panic!("missing range in {line}"));
    let end = rest
        .split_once(' ')
        .map(|(end, _)| end)
        .unwrap_or_else(|| panic!("missing score in {line}"));
    (start.parse().expect("start"), end.parse().expect("end"))
}

fn take_lines(text: &str, start: usize, end: usize) -> String {
    let mut out = String::new();
    for (index, piece) in text.split_inclusive('\n').enumerate() {
        let number = index + 1;
        if number < start {
            continue;
        }
        if number > end {
            break;
        }
        out.push_str(piece);
    }
    out
}

#[test]
fn overflow_fixture_is_indexed_and_a_query_round_trips_the_panic_lines() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/overflow-large.txt");
    let raw = fs::read_to_string(&fixture).unwrap();
    assert!(raw.len() >= 200 * 1024, "{}", raw.len());
    assert_eq!(raw.matches("panicked at").count(), 1);
    assert!(raw.contains("2026-12-12"));
    assert!(raw.contains("MUSTKEEP-START") && raw.contains("MUSTKEEP-END"));
    assert!(raw.contains("0123456789abcdef0123456789abcdef01234567"));

    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let recall = home.path().join("recall");
    let filters = filter(home.path());
    let script = "import pathlib, sys\nsys.stdout.write(pathlib.Path(sys.argv[1]).read_text())\n";
    let done = esuna(home.path(), &data, &recall)
        .env("ESUNA_FILTERS", &filters)
        .args(["python3", "-c", script, fixture.to_str().unwrap()])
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
        .unwrap_or_else(|| panic!("missing query hint in {stdout}"));
    assert!(hint.contains("\"<terms>\""), "{hint}");
    assert!(hint.contains("--lines A:B"), "{hint}");
    let hash8 = hint.split_whitespace().nth(3).expect("hash8");
    assert_eq!(hash8.len(), 8, "{hint}");

    let queried = esuna(home.path(), &data, &recall)
        .args(["query", hash8, "panicked"])
        .output()
        .unwrap();
    assert_eq!(
        queried.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&queried.stderr)
    );
    let hits = String::from_utf8_lossy(&queried.stdout);
    assert!(hits.contains("panicked at"), "{hits}");
    let (start, end) = line_range(&hits);
    assert!(hits.contains(&format!("[L{start}-{end} ")), "{hits}");

    let archived = esuna(home.path(), &data, &recall)
        .args(["recall", hash8])
        .output()
        .unwrap();
    assert_eq!(archived.status.code(), Some(0));
    let stored = String::from_utf8_lossy(&archived.stdout);
    let expected = take_lines(&stored, start, end);
    assert!(expected.contains("panicked at"), "{expected}");
    let sliced = esuna(home.path(), &data, &recall)
        .args(["recall", hash8, "--lines", &format!("{start}:{end}")])
        .output()
        .unwrap();
    assert_eq!(sliced.status.code(), Some(0));
    assert_eq!(sliced.stdout, expected.as_bytes());

    let conn = rusqlite::Connection::open(data.join("esuna.db")).unwrap();
    let together: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM chunks WHERE text LIKE '%MUSTKEEP-START%' AND text LIKE '%MUSTKEEP-END%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(together, 1);
    let endings: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM chunks WHERE text LIKE '%MUSTKEEP-END%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(endings, 1);
    let via: String = conn
        .query_row(
            "SELECT via FROM recalls ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(via, "lines");
    drop(conn);

    let sha = "0123456789abcdef0123456789abcdef01234567";
    let by_regex = esuna(home.path(), &data, &recall)
        .args(["query", hash8, "--regex", sha])
        .output()
        .unwrap();
    assert_eq!(by_regex.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&by_regex.stdout).contains(sha));

    let special = esuna(home.path(), &data, &recall)
        .args([
            "query", hash8, "--", "aa\"bb", "a*b", "c:d", "e-f", "*", ":", "-",
        ])
        .output()
        .unwrap();
    assert_eq!(
        special.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&special.stderr)
    );
    let err = String::from_utf8_lossy(&special.stderr);
    assert!(!err.to_lowercase().contains("fts"), "{err}");
    assert!(!err.to_lowercase().contains("syntax"), "{err}");
}

#[test]
fn query_does_not_return_a_secret_that_was_redacted_before_index() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let recall = home.path().join("recall");
    let filters = filter(home.path());
    let secret = aws_shaped();
    let script = "import sys\nsys.stdout.write(''.join(['noise %d\\n' % i for i in range(40)] + ['NEARBY %s\\n' % sys.argv[1]]))\n";
    let done = esuna(home.path(), &data, &recall)
        .env("ESUNA_FILTERS", &filters)
        .args(["python3", "-c", script, &secret])
        .output()
        .unwrap();
    assert_eq!(done.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&done.stdout);
    let hint = stdout
        .lines()
        .find(|line| line.starts_with("query: "))
        .unwrap_or_else(|| panic!("missing query hint in {stdout}"));
    let hash8 = hint.split_whitespace().nth(3).unwrap();
    let queried = esuna(home.path(), &data, &recall)
        .args(["query", hash8, "NEARBY"])
        .output()
        .unwrap();
    assert_eq!(queried.status.code(), Some(0));
    let hits = String::from_utf8_lossy(&queried.stdout);
    assert!(hits.contains("NEARBY"), "{hits}");
    assert!(!hits.contains(&secret), "{hits}");
    assert!(hits.contains("[REDACTED:"), "{hits}");
}

#[test]
fn database_unavailable_omits_the_query_line_and_keeps_the_archive() {
    let home = tempfile::tempdir().unwrap();
    let recall = home.path().join("recall");
    let filters = filter(home.path());
    let blocker = home.path().join("not-a-dir");
    fs::write(&blocker, b"x").unwrap();
    let script = "import sys\nsys.stdout.write(''.join(['noise %d\\n' % i for i in range(30)] + ['kept marker\\n']))\n";
    let done = esuna(home.path(), &blocker.join("db"), &recall)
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
    assert!(stdout.contains("raw: "), "{stdout}");
    assert!(!stdout.contains("query: "), "{stdout}");
    assert!(!String::from_utf8_lossy(&done.stderr)
        .to_lowercase()
        .contains("sqlite"));
    let hash = stdout
        .split(|ch: char| !ch.is_ascii_hexdigit())
        .find(|part| part.len() == 64)
        .expect("hash")
        .to_string();
    let recalled = esuna(home.path(), &blocker.join("db"), &recall)
        .args(["recall", &hash])
        .output()
        .unwrap();
    assert_eq!(recalled.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&recalled.stdout).contains("noise 0"));

    let off = esuna(
        home.path(),
        &home.path().join("off"),
        &home.path().join("recall-off"),
    )
    .env("ESUNA_HISTORY", "0")
    .env("ESUNA_FILTERS", &filters)
    .args(["python3", "-c", script])
    .output()
    .unwrap();
    assert_eq!(off.status.code(), Some(0));
    let off_out = String::from_utf8_lossy(&off.stdout);
    assert!(off_out.contains("raw: "), "{off_out}");
    assert!(!off_out.contains("query: "), "{off_out}");
    assert!(!home.path().join("off").join("esuna.db").exists());
}

#[test]
fn prune_drops_overflow_rows_with_the_archive() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let recall = home.path().join("recall");
    let filters = filter(home.path());
    let script = "import sys\nsys.stdout.write(''.join(['noise %d\\n' % i for i in range(80)] + ['kept marker\\n']))\n";
    let done = esuna(home.path(), &data, &recall)
        .env("ESUNA_FILTERS", &filters)
        .args(["python3", "-c", script])
        .output()
        .unwrap();
    assert_eq!(done.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&done.stdout);
    assert!(stdout.contains("query: "), "{stdout}");
    let path = stdout
        .lines()
        .find(|line| line.starts_with("raw: "))
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(40 * 86_400))
        .unwrap();
    drop(file);
    let pruned = esuna(home.path(), &data, &recall)
        .env("ESUNA_RECALL_TTL_DAYS", "1")
        .args(["recall", "--prune"])
        .output()
        .unwrap();
    assert_eq!(pruned.status.code(), Some(0), "{:?}", pruned.stderr);
    assert!(!Path::new(path).exists());
    let conn = rusqlite::Connection::open(data.join("esuna.db")).unwrap();
    for table in ["docs", "chunks", "chunks_porter", "chunks_tri"] {
        let count: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap_or_else(|err| panic!("{table}: {err}"));
        assert_eq!(count, 0, "{table}");
    }
}
