//! Local history database. Opened lazily by `history`, never by `hook` or `rewrite`.
//! A failed open, migration, or pragma turns history off for that call.

use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const USER_VERSION: i32 = 1;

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
  project_hash TEXT
);
CREATE TABLE IF NOT EXISTS recalls (
  id INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  recall_hash TEXT,
  via TEXT
);
CREATE INDEX IF NOT EXISTS runs_ts ON runs(ts);
CREATE INDEX IF NOT EXISTS runs_hash ON runs(recall_hash);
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
    open_path(&path).map(Some)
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

fn migrate(conn: &Connection) -> Result<(), ()> {
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|_| ())?;
    if version > USER_VERSION {
        return Err(());
    }
    if version < USER_VERSION {
        conn.execute_batch(SCHEMA).map_err(|_| ())?;
        conn.execute_batch(&format!("PRAGMA user_version = {USER_VERSION};"))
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
}
