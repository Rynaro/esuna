//! Calibration dry-run, apply, reset, and loosen. Children get a private HOME.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime};

use esuna::eval::split_exit;
use esuna::{builtin_filters, render_body, Ctx};

fn esuna() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_esuna"));
    cmd.env_remove("ESUNA_COLLAPSE")
        .env_remove("ESUNA_CONFIG")
        .env_remove("ESUNA_FILTERS")
        .env_remove("ESUNA_HISTORY")
        .env_remove("ESUNA_SESSION")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("ESUNA_DISABLED");
    cmd
}

fn isolate(cmd: &mut Command, home: &Path, cwd: &Path) {
    cmd.current_dir(cwd)
        .env("HOME", home)
        .env("ESUNA_DATA_DIR", home.join("data"))
        .env("ESUNA_RECALL_DIR", home.join("recall"))
        .env("ESUNA_TRUST_FILE", home.join("trust.json"))
        .env("ESUNA_NO_PROJECT_FILTERS", "1");
}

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
    let start = line.find(&marker).unwrap() + marker.len();
    let end = line[start..].find('"').unwrap() + start;
    line[start..end].to_string()
}

#[test]
fn calibrate_is_a_dry_run_until_apply_and_reset_deletes_the_file() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let db = data.join("esuna.db");
    rusqlite::Connection::open(&db).unwrap();
    let mut gain = esuna();
    isolate(&mut gain, home.path(), cwd.path());
    let gain = gain.args(["gain", "--since", "30d"]).output().unwrap();
    assert_eq!(
        gain.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&gain.stderr)
    );

    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        for index in 0..4 {
            conn.execute(
                "INSERT INTO runs (ts, cmd_class, filter_id, exit, ms, raw_bytes, shown_bytes, est_raw, est_shown, lossy, recall_hash, project_hash)
                 VALUES (?1, 'cargo test', 'cargo-test', 101, 1, 40, 16, 10, 4, 1, 'abc', 'proj')",
                [now - index],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO runs (ts, cmd_class, filter_id, exit, ms, raw_bytes, shown_bytes, est_raw, est_shown, lossy, recall_hash, project_hash)
                 VALUES (?1, 'git status', 'git-status', 0, 1, 20, 8, 8, 4, 1, NULL, 'proj')",
                [now - index],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO recalls (ts, recall_hash, via) VALUES (?1, 'abc', 'recall')",
            [now],
        )
        .unwrap();
    }

    let mut dry = esuna();
    isolate(&mut dry, home.path(), cwd.path());
    let dry = dry
        .args([
            "calibrate",
            "--since",
            "30d",
            "--min-runs",
            "4",
            "--threshold",
            "0.15",
        ])
        .output()
        .unwrap();
    assert_eq!(
        dry.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_text = String::from_utf8_lossy(&dry.stdout);
    assert!(dry_text.contains("not a provider bill"), "{dry_text}");
    assert!(dry_text.contains("mode: dry-run"), "{dry_text}");
    assert!(dry_text.contains("cargo-test"), "{dry_text}");
    assert!(dry_text.contains("recall_rate=1/4"), "{dry_text}");
    assert!(dry_text.contains("proposed=1"), "{dry_text}");
    let path = home.path().join(".config/esuna/calibration.toml");
    assert!(!path.exists());

    let mut apply = esuna();
    isolate(&mut apply, home.path(), cwd.path());
    let apply = apply
        .args([
            "calibrate",
            "--since",
            "30d",
            "--min-runs",
            "4",
            "--threshold",
            "0.15",
            "--apply",
        ])
        .output()
        .unwrap();
    assert_eq!(
        apply.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&apply.stderr)
    );
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# written by esuna calibrate; delete or run --reset to undo\n"));
    assert!(
        text.contains("[filters.cargo-test]\nloosen = 1\n"),
        "{text}"
    );
    assert!(!text.contains("git-status"), "{text}");
    assert!(!text.contains("loosen = 0"), "{text}");
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("loosen = ") {
            assert!(rest == "1" || rest == "2", "{line}");
        }
        if line.starts_with('[') {
            assert!(line.starts_with("[filters."), "{line}");
        }
    }

    let mut reset = esuna();
    isolate(&mut reset, home.path(), cwd.path());
    let reset = reset.args(["calibrate", "--reset"]).output().unwrap();
    assert_eq!(reset.status.code(), Some(0));
    assert!(!path.exists());
}

#[test]
fn doctor_succeeds_without_a_database_or_host_configs() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let mut cmd = esuna();
    isolate(&mut cmd, home.path(), cwd.path());
    let done = cmd.args(["doctor"]).output().unwrap();
    assert_eq!(
        done.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let text = String::from_utf8_lossy(&done.stdout);
    assert!(
        text.contains(concat!("esuna ", env!("CARGO_PKG_VERSION"))),
        "{text}"
    );
    assert!(text.contains("binary:"), "{text}");
    assert!(text.contains("claude: not installed"), "{text}");
    assert!(text.contains("cursor: not installed"), "{text}");
    assert!(text.contains("codex: not installed"), "{text}");
    assert!(text.contains("opencode: not installed"), "{text}");
    assert!(text.contains("project filters: none"), "{text}");
    assert!(text.contains("database: none"), "{text}");
    assert!(text.contains("calibration: none"), "{text}");
    assert!(text.contains("not a provider bill"), "{text}");
    assert!(!home.path().join("data/esuna.db").exists());
    assert!(!home.path().join(".config/esuna/calibration.toml").exists());
    assert!(!cwd.path().join(".claude").exists());
}

#[test]
fn loosened_filters_emit_at_least_as_many_lines_on_every_fixture() {
    let mut filters = builtin_filters();
    let rows = manifest();
    assert!(rows.len() >= 18, "{}", rows.len());
    for row in &rows {
        let filter = filters
            .iter_mut()
            .find(|item| item.id == row.filter)
            .unwrap_or_else(|| panic!("missing {}", row.filter));
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(&row.file);
        let file = fs::read_to_string(&path).unwrap();
        let (raw, exit_code) = split_exit(&file);
        let ctx = Ctx::new(&row.command, exit_code);
        filter.loosen = 0;
        let base = render_body(filter, &raw, &ctx).lines().count();
        filter.loosen = 1;
        let mid = render_body(filter, &raw, &ctx).lines().count();
        filter.loosen = 2;
        let wide = render_body(filter, &raw, &ctx).lines().count();
        assert!(mid >= base, "{} loosen 1 {mid} < {base}", row.file);
        assert!(wide >= base, "{} loosen 2 {wide} < {base}", row.file);
        filter.loosen = 0;
    }
}

#[test]
fn applied_loosen_two_keeps_lines_the_shipped_filter_drops() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let body = home.path().join("body.txt");
    let mut sample = String::new();
    for _ in 0..40 {
        sample.push_str("test passes ... ok\n");
    }
    sample.push_str("test fails ... FAILED\nthread 'fails' panicked at src/lib.rs:4:14:\nassertion `left == right` failed\n");
    fs::write(&body, sample).unwrap();
    let stub = bin.path().join("cargo");
    fs::write(
        &stub,
        format!("#!/bin/sh\ncat \"{}\"\nexit 101\n", body.display()),
    )
    .unwrap();
    let mut perms = fs::metadata(&stub).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&stub, perms).unwrap();
    let path = format!("{}:/bin:/usr/bin", bin.path().display());

    let mut tight = esuna();
    isolate(&mut tight, home.path(), cwd.path());
    let tight = tight
        .env("PATH", &path)
        .env("ESUNA_COLLAPSE", "0")
        .args(["cargo", "test"])
        .output()
        .unwrap();
    assert_eq!(tight.status.code(), Some(101));
    let tight_text = String::from_utf8_lossy(&tight.stdout);
    assert!(!tight_text.contains("test passes ... ok"), "{tight_text}");

    let config = home.path().join(".config/esuna");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("calibration.toml"),
        "# written by esuna calibrate; delete or run --reset to undo\n\n[filters.cargo-test]\nloosen = 2\n",
    )
    .unwrap();
    let mut loose = esuna();
    isolate(&mut loose, home.path(), cwd.path());
    let loose = loose
        .env("PATH", &path)
        .env("ESUNA_COLLAPSE", "0")
        .args(["cargo", "test"])
        .output()
        .unwrap();
    assert_eq!(loose.status.code(), Some(101));
    let loose_text = String::from_utf8_lossy(&loose.stdout);
    assert!(loose_text.contains("test passes ... ok"), "{loose_text}");
    assert!(
        loose_text.lines().count() >= tight_text.lines().count(),
        "loose {}\ntight {}",
        loose_text.lines().count(),
        tight_text.lines().count()
    );
}

#[test]
fn loosen_one_moves_to_two_only_from_recalls_since_the_file_was_written() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let db = data.join("esuna.db");
    rusqlite::Connection::open(&db).unwrap();
    let mut gain = esuna();
    isolate(&mut gain, home.path(), cwd.path());
    assert_eq!(
        gain.args(["gain", "--since", "30d"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(0)
    );
    let path = home.path().join(".config/esuna/calibration.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        "# written by esuna calibrate; delete or run --reset to undo\n\n[filters.cargo-test]\nloosen = 1\n",
    )
    .unwrap();
    let old = SystemTime::now() - Duration::from_secs(3 * 86_400);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        for index in 0..20 {
            conn.execute(
                "INSERT INTO runs (ts, cmd_class, filter_id, exit, est_raw, est_shown, lossy, recall_hash)
                 VALUES (?1, 'cargo test', 'cargo-test', 101, 10, 4, 1, 'old')",
                [now - 10 * 86_400 - index],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO recalls (ts, recall_hash, via) VALUES (?1, 'old', 'recall')",
            [now - 10 * 86_400],
        )
        .unwrap();
        for index in 0..4 {
            conn.execute(
                "INSERT INTO runs (ts, cmd_class, filter_id, exit, est_raw, est_shown, lossy, recall_hash)
                 VALUES (?1, 'cargo test', 'cargo-test', 101, 10, 4, 1, 'new')",
                [now - index],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO recalls (ts, recall_hash, via) VALUES (?1, 'new', 'recall')",
                [now - index],
            )
            .unwrap();
        }
    }
    let mut cmd = esuna();
    isolate(&mut cmd, home.path(), cwd.path());
    let done = cmd
        .args([
            "calibrate",
            "--since",
            "30d",
            "--min-runs",
            "20",
            "--threshold",
            "0.15",
        ])
        .output()
        .unwrap();
    assert_eq!(
        done.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let text = String::from_utf8_lossy(&done.stdout);
    assert!(text.contains("loosen=1"), "{text}");
    assert!(text.contains("proposed=2"), "{text}");
    assert!(
        !path.with_extension("toml").exists()
            || fs::read_to_string(&path).unwrap().contains("loosen = 1")
    );
}
