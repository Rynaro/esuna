//! Local history database. Opened lazily by `history` and collapse consult,
//! never by `hook` or `rewrite`.
//! A failed open, migration, or pragma turns history off for that call.

use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const USER_VERSION: i32 = 3;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS runs (
  id INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  cmd_class TEXT NOT NULL,
  filter_id TEXT,
  exit INTEGER,
  ms INTEGER,
  raw_bytes INTEGER,
  shown_bytes INTEGER,
  est_raw INTEGER,
  est_shown INTEGER,
  lossy INTEGER,
  recall_hash TEXT,
  project_hash TEXT,
  session TEXT,
  shown_hash TEXT
);
CREATE TABLE IF NOT EXISTS last_run (
  key TEXT PRIMARY KEY,
  ts INTEGER,
  shown_hash TEXT,
  raw_hash TEXT,
  exit INTEGER,
  summary_tail TEXT
);
CREATE TABLE IF NOT EXISTS recalls (
  id INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  recall_hash TEXT,
  via TEXT
);
CREATE INDEX IF NOT EXISTS runs_ts ON runs(ts);
CREATE INDEX IF NOT EXISTS runs_hash ON runs(recall_hash);
CREATE TABLE IF NOT EXISTS docs (
  hash TEXT PRIMARY KEY,
  ts INTEGER,
  command_class TEXT,
  exit INTEGER,
  bytes INTEGER,
  lines INTEGER
);
CREATE TABLE IF NOT EXISTS chunks (
  id INTEGER PRIMARY KEY,
  hash TEXT NOT NULL,
  seq INTEGER,
  line_start INTEGER,
  line_end INTEGER,
  text TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS chunks_hash ON chunks(hash, seq);
CREATE VIRTUAL TABLE IF NOT EXISTS chunks_porter USING fts5(
  text,
  content='chunks',
  content_rowid='id',
  tokenize='porter unicode61'
);
CREATE VIRTUAL TABLE IF NOT EXISTS chunks_tri USING fts5(
  text,
  content='chunks',
  content_rowid='id',
  tokenize='trigram'
);
";

pub fn history_enabled() -> bool {
    std::env::var("ESUNA_HISTORY").ok().as_deref() != Some("0")
}

/// `$ESUNA_DATA_DIR/esuna.db`, or `$HOME/.local/share/esuna/esuna.db`.
pub fn db_path() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("ESUNA_DATA_DIR") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir).join("esuna.db"));
        }
    }
    let home = std::env::var("HOME").ok()?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join(".local/share/esuna/esuna.db"))
}

/// Create the file when missing. `Err` means history is off for this call.
pub fn open() -> Result<Connection, ()> {
    if !history_enabled() {
        return Err(());
    }
    let path = db_path().ok_or(())?;
    open_path(&path)
}

/// Open an existing file. Missing file is `Ok(None)` and does not create one.
pub fn open_existing() -> Result<Option<Connection>, ()> {
    let path = match db_path() {
        Some(path) if path.is_file() => path,
        _ => return Ok(None),
    };
    open_existing_at(&path)
}

/// Open `path` when it is already a file. A missing path does not create one.
pub fn open_existing_at(path: &Path) -> Result<Option<Connection>, ()> {
    if !path.is_file() {
        return Ok(None);
    }
    open_path(path).map(Some)
}

fn open_path(path: &Path) -> Result<Connection, ()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|_| ())?;
        }
    }
    let conn = Connection::open(path).map_err(|_| ())?;
    conn.busy_timeout(Duration::from_millis(50))
        .map_err(|_| ())?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=50;")
        .map_err(|_| ())?;
    migrate(&conn)?;
    Ok(conn)
}

pub(crate) fn migrate(conn: &Connection) -> Result<(), ()> {
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|_| ())?;
    if version > USER_VERSION {
        return Err(());
    }
    if version < USER_VERSION {
        conn.execute_batch(SCHEMA).map_err(|_| ())?;
        ensure_run_columns(conn)?;
        conn.execute_batch(&format!("PRAGMA user_version = {USER_VERSION};"))
            .map_err(|_| ())?;
    }
    Ok(())
}

fn ensure_run_columns(conn: &Connection) -> Result<(), ()> {
    let names = {
        let mut stmt = conn.prepare("PRAGMA table_info(runs)").map_err(|_| ())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|_| ())?;
        let mut names = Vec::new();
        for row in rows {
            names.push(row.map_err(|_| ())?);
        }
        names
    };
    if !names.iter().any(|name| name == "session") {
        conn.execute("ALTER TABLE runs ADD COLUMN session TEXT", [])
            .map_err(|_| ())?;
    }
    if !names.iter().any(|name| name == "shown_hash") {
        conn.execute("ALTER TABLE runs ADD COLUMN shown_hash TEXT", [])
            .map_err(|_| ())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_sqlite_enables_fts5() {
        let conn = Connection::open_in_memory().expect("memory db");
        let enabled: i32 = conn
            .query_row(
                "SELECT sqlite_compileoption_used('ENABLE_FTS5')",
                [],
                |row| row.get(0),
            )
            .expect("compile option");
        assert_eq!(enabled, 1);
    }

    #[test]
    fn migration_from_zero_and_from_one_keeps_history_and_adds_overflow() {
        let fresh = Connection::open_in_memory().expect("memory");
        migrate(&fresh).expect("migrate empty");
        let version: i32 = fresh
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, USER_VERSION);
        fresh
            .execute(
                "INSERT INTO docs (hash, ts, command_class, exit, bytes, lines) VALUES ('abc', 1, 'git status', 0, 4, 1)",
                [],
            )
            .expect("docs insert");

        let upgraded = Connection::open_in_memory().expect("memory");
        upgraded
            .execute_batch(
                "
                CREATE TABLE runs (
                  id INTEGER PRIMARY KEY,
                  ts INTEGER NOT NULL,
                  cmd_class TEXT NOT NULL,
                  filter_id TEXT,
                  exit INTEGER,
                  ms INTEGER,
                  raw_bytes INTEGER,
                  shown_bytes INTEGER,
                  est_raw INTEGER,
                  est_shown INTEGER,
                  lossy INTEGER,
                  recall_hash TEXT,
                  project_hash TEXT
                );
                CREATE TABLE recalls (
                  id INTEGER PRIMARY KEY,
                  ts INTEGER NOT NULL,
                  recall_hash TEXT,
                  via TEXT
                );
                INSERT INTO runs (ts, cmd_class, recall_hash) VALUES (7, 'cargo test', 'deadbeef');
                INSERT INTO recalls (ts, recall_hash, via) VALUES (7, 'deadbeef', 'recall');
                PRAGMA user_version = 1;
                ",
            )
            .expect("v1 schema");
        migrate(&upgraded).expect("migrate v1");
        let version: i32 = upgraded
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, USER_VERSION);
        let class: String = upgraded
            .query_row("SELECT cmd_class FROM runs", [], |row| row.get(0))
            .expect("run");
        assert_eq!(class, "cargo test");
        let via: String = upgraded
            .query_row("SELECT via FROM recalls", [], |row| row.get(0))
            .expect("recall");
        assert_eq!(via, "recall");
        let docs: i64 = upgraded
            .query_row("SELECT COUNT(*) FROM docs", [], |row| row.get(0))
            .expect("docs");
        assert_eq!(docs, 0);
        let porter: i64 = upgraded
            .query_row("SELECT COUNT(*) FROM chunks_porter", [], |row| row.get(0))
            .expect("porter");
        assert_eq!(porter, 0);
        let session: Option<String> = upgraded
            .query_row("SELECT session FROM runs", [], |row| row.get(0))
            .expect("session");
        assert!(session.is_none());
        let last: i64 = upgraded
            .query_row("SELECT COUNT(*) FROM last_run", [], |row| row.get(0))
            .expect("last_run");
        assert_eq!(last, 0);
    }

    #[test]
    fn migration_from_two_keeps_overflow_and_adds_collapse_columns() {
        let conn = Connection::open_in_memory().expect("memory");
        conn.execute_batch(
            "
            CREATE TABLE runs (
              id INTEGER PRIMARY KEY,
              ts INTEGER NOT NULL,
              cmd_class TEXT NOT NULL,
              filter_id TEXT,
              exit INTEGER,
              ms INTEGER,
              raw_bytes INTEGER,
              shown_bytes INTEGER,
              est_raw INTEGER,
              est_shown INTEGER,
              lossy INTEGER,
              recall_hash TEXT,
              project_hash TEXT
            );
            CREATE TABLE docs (
              hash TEXT PRIMARY KEY,
              ts INTEGER,
              command_class TEXT,
              exit INTEGER,
              bytes INTEGER,
              lines INTEGER
            );
            INSERT INTO runs (ts, cmd_class) VALUES (9, 'git status');
            INSERT INTO docs (hash, ts, command_class, exit, bytes, lines)
              VALUES ('abc', 1, 'git status', 0, 4, 1);
            PRAGMA user_version = 2;
            ",
        )
        .expect("v2 schema");
        migrate(&conn).expect("migrate v2");
        let version: i32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, USER_VERSION);
        let class: String = conn
            .query_row("SELECT cmd_class FROM runs", [], |row| row.get(0))
            .expect("run");
        assert_eq!(class, "git status");
        let shown: Option<String> = conn
            .query_row("SELECT shown_hash FROM runs", [], |row| row.get(0))
            .expect("shown_hash");
        assert!(shown.is_none());
        let hash: String = conn
            .query_row("SELECT hash FROM docs", [], |row| row.get(0))
            .expect("docs");
        assert_eq!(hash, "abc");
        let last: i64 = conn
            .query_row("SELECT COUNT(*) FROM last_run", [], |row| row.get(0))
            .expect("last_run");
        assert_eq!(last, 0);
    }

    #[test]
    fn newer_user_version_fails_closed() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("esuna.db");
        let conn = Connection::open(&path).expect("create");
        conn.execute_batch("PRAGMA user_version = 4;")
            .expect("bump");
        drop(conn);
        assert!(open_path(&path).is_err());
    }
}
