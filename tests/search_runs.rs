#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

struct SearchFixture(tempfile::TempDir);

impl SearchFixture {
    fn new(stdout: &str, extra: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let rg = dir.path().join("rg");
        fs::write(&rg, format!("#!/bin/sh\n/bin/cat matches\n{extra}\n")).unwrap();
        fs::set_permissions(&rg, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(dir.path().join("matches"), stdout).unwrap();
        Self(dir)
    }

    fn command(&self) -> Command {
        let dir = self.0.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_esuna"));
        command
            .current_dir(dir)
            .env(
                "PATH",
                std::env::join_paths([dir, "/bin".as_ref(), "/usr/bin".as_ref()]).unwrap(),
            )
            .env("HOME", dir)
            .env("ESUNA_CONFIG", dir.join("config.toml"))
            .env("ESUNA_RECALL_DIR", dir.join("recall"))
            .env("ESUNA_RECALL_MAX_BYTES", "1048576")
            .env("ESUNA_RECALL_MAX_ENTRY_BYTES", "1048576")
            .env("ESUNA_DATA_DIR", dir.join("data"))
            .env("ESUNA_HISTORY", "0")
            .env("ESUNA_NO_PROJECT_FILTERS", "1")
            .env_remove("ESUNA_DB_PATH")
            .env_remove("ESUNA_FILTERS")
            .env_remove("ESUNA_DISABLED")
            .env_remove("RIPGREP_CONFIG_PATH")
            .env_remove("ESUNA_SEARCH_RUNS");
        command
    }

    fn run(&self, enabled: bool, args: &[&str]) -> Output {
        let mut command = self.command();
        if enabled {
            command.env("ESUNA_SEARCH_RUNS", "1");
        }
        command.args(args).output().unwrap()
    }

    fn focus(&self, literal: &str, args: &[&str]) -> Command {
        self.focus_many(&[literal], args)
    }

    fn focus_many(&self, literals: &[&str], args: &[&str]) -> Command {
        let mut command = self.command();
        for literal in literals {
            command.args(["--focus", literal]);
        }
        command.arg("--").args(args);
        command
    }
}

fn numbered_rows() -> String {
    (1..=1200)
        .map(|row| {
            let status = if row == 603 { 503 } else { 200 };
            if row == 719 {
                format!("requests.log:{row}:error: worker timed out\n")
            } else {
                format!(
                    "requests.log:{row}:request #{row:04} status {status} attempt {}\n",
                    row + 70
                )
            }
        })
        .collect()
}

#[test]
fn focus_precedes_run_folding_and_recalls_the_broad_result() {
    let raw: String = (1..=1200)
        .map(|row| format!("requests.log:{row}:request ref={row:07} ready\r\n"))
        .collect();
    let fixture = SearchFixture::new(&raw, "printf '%s\\n' \"$@\" > invoked");
    let args = ["rg", "-nH", "request", "requests.log"];
    let ordinary = fixture.run(true, &args);
    let target = "requests.log:607:request ref=0000607 ready";
    assert!(!String::from_utf8(ordinary.stdout)
        .unwrap()
        .lines()
        .any(|row| row == target));

    let output = fixture
        .focus("ref=0000607", &args)
        .env("ESUNA_SEARCH_RUNS", "1")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(
        fs::read_to_string(fixture.0.path().join("invoked")).unwrap(),
        "-nH\nrequest\nrequests.log\n"
    );
    let shown = String::from_utf8(output.stdout).unwrap();
    assert!(shown.len() <= 4096, "{} bytes", shown.len());
    let (body, receipt) = shown.split_once("\r\nraw: ").unwrap();
    assert!(body.lines().any(|row| row == target));
    assert!(body.contains("requests.log:1:request ref=0000001 ready\r\n"));
    assert!(body.contains("requests.log:1200:request ref=0001200 ready"));
    let omitted = body
        .lines()
        .filter_map(|row| {
            row.strip_prefix("… [")?
                .strip_suffix(" lines omitted from focused preview]")?
                .parse::<usize>()
                .ok()
        })
        .sum::<usize>();
    assert!(omitted > 1000);
    assert_eq!(
        omitted
            + body
                .lines()
                .filter(|row| row.starts_with("requests.log:"))
                .count(),
        1200
    );
    let receipt = receipt.split_once(" bytes=").unwrap().0;
    let recalled = fixture
        .command()
        .args(["recall", receipt])
        .output()
        .unwrap();
    assert!(recalled.status.success());
    assert_eq!(recalled.stdout, raw.as_bytes());
}

#[test]
fn focus_is_literal_and_retains_every_hit_in_order() {
    let create_rows = |path, hit| {
        (1..=600).map(move |row| {
            let payload = if row == hit {
                "task token=-a.[é]* pending"
            } else if row == 455 {
                "error: task delayed"
            } else if row % 2 == 0 {
                "task completed cleanly"
            } else {
                "task pending review"
            };
            format!("{path}:{row}:{payload}\n")
        })
    };
    let raw: String = create_rows("first:west.log", 280)
        .chain(create_rows("second.log", 310))
        .collect();
    let fixture = SearchFixture::new(&raw, "");
    let output = fixture
        .focus(
            "-a.[é]*",
            &["rg", "-nH", "task", "first:west.log", "second.log"],
        )
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let shown = String::from_utf8(output.stdout).unwrap();
    let hits: Vec<_> = shown
        .lines()
        .filter(|row| row.contains("-a.[é]*"))
        .collect();
    assert_eq!(
        hits,
        [
            "first:west.log:280:task token=-a.[é]* pending",
            "second.log:310:task token=-a.[é]* pending",
        ]
    );
    assert!(shown.contains("first:west.log:455:error: task delayed\n"));
    assert!(shown.contains("second.log:455:error: task delayed\n"));
    assert!(shown.contains("lines omitted from focused preview"));
}

#[test]
fn repeated_focus_keeps_exact_hits_once_and_runs_the_broad_child_once() {
    let rows = |path, first, second| {
        (1..=600).map(move |row| {
            let payload = if row == first {
                "task ref=é.[A]+ waiting"
            } else if row == second {
                "task token=-- and mode=--focus"
            } else if row == 410 {
                "error: task delayed"
            } else {
                "task pending"
            };
            format!("{path}:{row}:{payload}\r\n")
        })
    };
    let raw: String = rows("east:west.log", 211, 0)
        .chain(rows("relay.log", 305, 299))
        .collect();
    let fixture = SearchFixture::new(&raw, "printf '%s\\n' run \"$@\" >> invoked");
    let args = ["rg", "-nH", "task", "east:west.log", "relay.log"];
    let literals = ["ref=é.[A]+", "[A]+", "ref=é.[A]+", "missing", "--"];
    let output = fixture.focus_many(&literals, &args).output().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(
        fs::read_to_string(fixture.0.path().join("invoked")).unwrap(),
        "run\n-nH\ntask\neast:west.log\nrelay.log\n"
    );
    assert!(output.stdout.len() <= 4096);
    let shown = String::from_utf8(output.stdout.clone()).unwrap();
    let hits: Vec<_> = shown
        .lines()
        .filter(|row| row.contains("[A]+") || row.contains("token=--"))
        .collect();
    assert_eq!(
        hits,
        [
            "east:west.log:211:task ref=é.[A]+ waiting",
            "relay.log:299:task token=-- and mode=--focus",
            "relay.log:305:task ref=é.[A]+ waiting",
        ]
    );
    assert!(shown.contains("east:west.log:410:error: task delayed\r\n"));
    assert!(shown.contains("relay.log:410:error: task delayed\r\n"));
    assert!(shown.contains("lines omitted from focused preview"));
    let (_, receipt) = shown.split_once("\r\nraw: ").unwrap();
    let (archive, _) = receipt.split_once(" bytes=").unwrap();
    let recalled = fixture
        .command()
        .args(["recall", archive])
        .output()
        .unwrap();
    assert!(recalled.status.success());
    assert_eq!(recalled.stdout, raw.as_bytes());

    let reordered = fixture
        .focus_many(&["--focus", "--", "missing", "[A]+", "ref=é.[A]+"], &args)
        .output()
        .unwrap();
    assert!(reordered.status.success());
    assert_eq!(reordered.stdout, output.stdout);

    let absent: Vec<_> = (0..512).map(|index| format!("absent-{index:04}")).collect();
    let large_batch: Vec<_> = absent.iter().map(String::as_str).chain(literals).collect();
    let many = fixture.focus_many(&large_batch, &args).output().unwrap();
    assert!(many.status.success());
    assert_eq!(many.stdout, output.stdout);
}

fn overfull_focus_rows() -> String {
    (1..=800)
        .map(|row| {
            let key = match row {
                251..=265 => "id=batch-east",
                511..=525 => "id=batch-west",
                _ => "id=ordinary",
            };
            format!("queue.log:{row}:task {key} {}\n", "ready ".repeat(16))
        })
        .collect()
}

#[test]
fn repeated_focus_falls_back_when_the_match_union_cannot_fit() {
    let raw = overfull_focus_rows();
    let fixture = SearchFixture::new(&raw, "");
    let args = ["rg", "-nH", "task", "queue.log"];
    for key in ["id=batch-east", "id=batch-west"] {
        let output = fixture.focus(key, &args).output().unwrap();
        assert!(output.status.success());
        let shown = String::from_utf8(output.stdout).unwrap();
        assert!(shown.contains("lines omitted from focused preview"));
        assert_eq!(shown.lines().filter(|row| row.contains(key)).count(), 15);
    }
    let ordinary = fixture.run(false, &args);
    for keys in [["id=batch-east", "id=batch-west"], ["queue.log", "501:"]] {
        let output = fixture.focus_many(&keys, &args).output().unwrap();
        assert_eq!(output.status.code(), ordinary.status.code());
        assert_eq!(output.stdout, ordinary.stdout);
        assert_eq!(output.stderr, ordinary.stderr);
    }
}

#[test]
fn batched_recall_recovers_the_overfull_focus_union_without_the_source() {
    let raw = overfull_focus_rows();
    let keys = ["id=batch-east", "id=batch-west"];
    let expected: String = raw
        .split_inclusive('\n')
        .filter(|line| keys.iter().any(|key| line.contains(key)))
        .collect();
    assert_eq!(expected.lines().count(), 30);
    assert!((3073..=4000).contains(&expected.len()));

    let fixture = SearchFixture::new(&raw, "printf '%s\\n' run >> invoked");
    let output = fixture
        .focus_many(&keys, &["rg", "-nH", "task", "queue.log"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let shown = String::from_utf8(output.stdout).unwrap();
    assert!(!shown.contains("lines omitted from focused preview"));
    assert!(!shown.contains("query: esuna query"));
    let receipt = shown
        .lines()
        .find_map(|line| line.strip_prefix("raw: "))
        .unwrap();
    let (archive, _) = receipt.split_once(" bytes=").unwrap();

    let dir = fixture.0.path();
    fs::remove_file(dir.join("matches")).unwrap();
    let recovered = fixture
        .command()
        .args([
            "recall",
            archive,
            "--fixed-strings",
            keys[0],
            "--fixed-strings",
            keys[1],
        ])
        .output()
        .unwrap();
    assert_eq!(recovered.status.code(), Some(0));
    assert_eq!(recovered.stdout, expected.as_bytes());
    assert!(recovered.stderr.is_empty());

    let mut pages = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut recall = fixture.command();
        recall.args([
            "recall",
            archive,
            "--fixed-strings",
            keys[0],
            "--fixed-strings",
            keys[1],
            "--max-bytes",
            "512",
        ]);
        if let Some(token) = cursor.as_deref() {
            recall.args(["--cursor", token]);
        } else {
            recall.arg("--page");
        }
        let page = recall.output().unwrap();
        assert!(!page.stdout.is_empty());
        assert!(page.stdout.len() + page.stderr.len() <= 512);
        pages.extend_from_slice(&page.stdout);
        assert!(expected.as_bytes().starts_with(&pages));
        if page.status.success() {
            assert!(page.stderr.is_empty());
            break;
        }
        assert_eq!(page.status.code(), Some(3));
        let next = std::str::from_utf8(&page.stderr)
            .unwrap()
            .strip_prefix("--cursor ")
            .and_then(|line| line.strip_suffix('\n'))
            .unwrap();
        assert_ne!(cursor.as_deref(), Some(next));
        cursor = Some(next.to_owned());
    }
    assert!(cursor.is_some());
    assert_eq!(pages, expected.as_bytes());
    assert_eq!(fs::read_to_string(dir.join("invoked")).unwrap(), "run\n");
}

#[test]
fn malformed_focus_does_not_start_the_child() {
    let fixture = SearchFixture::new("1:match\n", "touch invoked");
    for args in [
        vec!["--focus"],
        vec!["--focus", "", "--", "rg", "-n", "match"],
        vec!["--focus", "bad\nkey", "--", "rg", "-n", "match"],
        vec!["--focus", "bad\u{1b}key", "--", "rg", "-n", "match"],
        vec!["--focus", "match", "rg", "-n", "match"],
        vec!["--focus", "match", "--"],
        vec!["--focus", "match", "--", "cat", "matches"],
        vec!["--focus", "match", "--focus"],
        vec!["--focus", "match", "--focus", "", "--", "rg", "-n", "match"],
        vec![
            "--focus", "match", "--focus", "bad\tkey", "--", "rg", "-n", "match",
        ],
        vec!["--focus", "match", "--focus", "key", "rg", "-n", "match"],
    ] {
        let output = fixture.command().args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!fixture.0.path().join("invoked").exists());
    }
}

#[test]
fn focus_can_fit_byte_heavy_output_below_the_line_limit() {
    let raw: String = (1..=100)
        .map(|row| format!("1.log:{row}:request ref={row:04} {}\n", "ready ".repeat(25)))
        .collect();
    assert!(raw.len() > 4096);
    let fixture = SearchFixture::new(&raw, "");
    let path = fixture.0.path();
    fs::copy(path.join("rg"), path.join("grep")).unwrap();
    let args = ["grep", "-nH", "request", "1.log"];
    assert_eq!(fixture.run(false, &args).stdout, raw.as_bytes());
    let output = fixture.focus("ref=0050", &args).output().unwrap();
    assert!(output.status.success());
    let shown = String::from_utf8(output.stdout).unwrap();
    assert!(shown.len() <= 4096);
    assert!(shown.contains("lines omitted from focused preview"));
    let target = raw.lines().nth(49).unwrap();
    assert!(shown.lines().any(|row| row == target));
}

#[test]
fn focus_uses_the_established_preview_without_affordable_payload_hits() {
    let raw: String = (1..=900)
        .map(|row| format!("known.log:{row}:request ref={row:07} ready\n"))
        .collect();
    let fixture = SearchFixture::new(&raw, "");
    let args = ["rg", "-nH", "request", "known.log"];
    let ordinary = fixture.run(true, &args);
    for literal in ["known.log", "600:", "REF=", "request"] {
        let output = fixture
            .focus(literal, &args)
            .env("ESUNA_SEARCH_RUNS", "1")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), ordinary.status.code());
        assert_eq!(output.stdout, ordinary.stdout);
        assert_eq!(output.stderr, ordinary.stderr);
    }
    let disabled = fixture
        .focus("ref=0000600", &args)
        .env("ESUNA_DISABLED", "1")
        .output()
        .unwrap();
    assert!(disabled.status.success());
    assert_eq!(disabled.stdout, raw.as_bytes());
    let no_archive = fixture
        .focus("ref=0000600", &args)
        .env("ESUNA_RECALL_DIR", fixture.0.path().join("matches"))
        .output()
        .unwrap();
    assert!(no_archive.status.success());
    assert_eq!(no_archive.stdout, raw.as_bytes());
}

#[test]
fn focus_preserves_failed_and_unsupported_searches() {
    let raw = numbered_rows();
    for (fixture, args) in [
        (
            SearchFixture::new(&raw, "exit 2"),
            vec!["rg", "-nH", "request"],
        ),
        (
            SearchFixture::new(&raw, "printf warning >&2"),
            vec!["rg", "-nH", "request"],
        ),
        (
            SearchFixture::new(&raw, ""),
            vec!["rg", "--json", "-nH", "request"],
        ),
        (SearchFixture::new(&raw, ""), vec!["rg", "request"]),
        (
            SearchFixture::new("\0\x01", ""),
            vec!["rg", "-nH", "request"],
        ),
    ] {
        let ordinary = fixture.run(false, &args);
        let output = fixture.focus("status 503", &args).output().unwrap();
        assert_eq!(output.status.code(), ordinary.status.code());
        assert_eq!(output.stdout, ordinary.stdout);
        assert_eq!(output.stderr, ordinary.stderr);
    }
}

#[test]
fn focused_search_counts_runs_without_writing_repeat_summaries() {
    let raw: String = (1..=800)
        .map(|row| format!("notes.log:{row}:request ref={row:06} ready\n"))
        .collect();
    let fixture = SearchFixture::new(&raw, "");
    let args = ["rg", "-nH", "request", "notes.log"];
    for (key, row) in [("ref=000375", 375), ("ref=000529", 529)] {
        let output = fixture
            .focus(key, &args)
            .env("ESUNA_HISTORY", "1")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .any(|line| { line == format!("notes.log:{row}:request {key} ready") }));
    }
    let conn = rusqlite::Connection::open(fixture.0.path().join("data/esuna.db")).unwrap();
    let count = |query| {
        conn.query_row(query, [], |row| row.get::<_, u32>(0))
            .unwrap()
    };
    assert_eq!(
        count("SELECT COUNT(*) FROM runs WHERE cmd_class = 'rg request'"),
        2
    );
    assert_eq!(count("SELECT COUNT(*) FROM last_run"), 0);
}

#[test]
fn opt_in_keeps_exact_numeric_outlier_and_recall() {
    let raw = numbered_rows();
    let fixture = SearchFixture::new(&raw, "");
    let args = ["rg", "--color=never", "--with-filename", "-n", "request"];
    let unusual = "requests.log:603:request #0603 status 503 attempt 673";
    let legacy = fixture.run(false, &args);
    assert!(!String::from_utf8(legacy.stdout).unwrap().contains(unusual));

    let output = fixture.run(true, &args);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let shown = String::from_utf8(output.stdout).unwrap();
    assert!(shown.len() <= 4096, "{} bytes", shown.len());
    assert!(shown.lines().any(|line| line == unusual), "{shown}");
    assert!(shown.contains("requests.log:719:error: worker timed out"));
    let displayed_matches = shown
        .lines()
        .filter(|line| line.starts_with("requests.log:"))
        .count();
    let omitted_matches: usize = shown
        .lines()
        .filter_map(|line| {
            line.strip_prefix("… [")?
                .strip_suffix(" lines omitted from consecutive matches]")?
                .parse::<usize>()
                .ok()
        })
        .sum();
    assert!(omitted_matches > 1000);
    assert_eq!(displayed_matches + omitted_matches, raw.lines().count());
    assert!(shown.contains("requests.log:8:request #0008"));
    assert!(shown.contains("requests.log:1193:request #1193"));
    let receipt = shown
        .lines()
        .find_map(|line| line.strip_prefix("raw: "))
        .and_then(|line| line.split_once(" bytes="))
        .unwrap()
        .0;
    let recalled = fixture
        .command()
        .args(["recall", receipt])
        .output()
        .unwrap();
    assert!(recalled.status.success());
    assert_eq!(recalled.stdout, raw.as_bytes());
}

#[test]
fn opt_in_uses_existing_path_for_other_formats_statuses_and_pipes() {
    let raw = numbered_rows();
    for (fixture, args) in [
        (
            SearchFixture::new(&raw, ""),
            vec!["rg", "--json", "-n", "request"],
        ),
        (
            SearchFixture::new(&raw, ""),
            vec!["rg", "-C1", "-n", "request"],
        ),
        (
            SearchFixture::new(&raw, "exit 2"),
            vec!["rg", "-n", "request"],
        ),
        (
            SearchFixture::new(&raw, "printf warning >&2"),
            vec!["rg", "-n", "request"],
        ),
        (
            SearchFixture::new(&raw, ""),
            vec!["--then", "head -n 1", "rg", "-n", "request"],
        ),
        (
            SearchFixture::new("requests.log:1:request #0001\n", ""),
            vec!["rg", "-n", "request"],
        ),
    ] {
        let legacy = fixture.run(false, &args);
        let opted_in = fixture.run(true, &args);
        assert_eq!(legacy.status, opted_in.status, "{args:?}");
        assert_eq!(legacy.stderr, opted_in.stderr, "{args:?}");
        assert_eq!(legacy.stdout, opted_in.stdout, "{args:?}");
    }
}

#[test]
fn config_can_supply_output_flags_outside_the_explicit_argv() {
    let raw = (1..=600)
        .map(|i| format!("{i}:1:request {i:04}\n"))
        .collect::<String>();
    let fixture = SearchFixture::new(&raw, "");
    let config = fixture.0.path().join("ripgreprc");
    fs::write(&config, "--column\n").unwrap();
    let args = ["rg", "--no-filename", "-n", "request", "matches"];
    let legacy = fixture.run(false, &args);
    let output = fixture
        .command()
        .env("RIPGREP_CONFIG_PATH", config)
        .env("ESUNA_SEARCH_RUNS", "1")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(legacy.stdout, output.stdout);
}

#[test]
fn irregular_sample_keeps_exact_changes_and_balanced_edges() {
    let raw: String = (1..=1200)
        .map(|row| {
            let id = row * row % 65521;
            let status = if row == 605 { "503" } else { "200" };
            let event = match row {
                2 => "worker restarted",
                433 => "colisão detectada",
                810 => "error: disk full",
                _ => "still sending",
            };
            format!("logs:backup.log:{row}:request id={id:05} status={status} {event}\n")
        })
        .collect();
    let fixture = SearchFixture::new(&raw, "");
    let args = ["rg", "-nH", "request", "matches"];
    let sampled = fixture
        .command()
        .env("ESUNA_SEARCH_RUNS", "sample")
        .args(args)
        .output()
        .unwrap();
    assert!(sampled.status.success());
    assert!(sampled.stderr.is_empty());
    let shown = String::from_utf8(sampled.stdout).unwrap();
    assert!(shown.len() <= 4096);
    for row in [1, 2, 8, 433, 605, 810, 1193, 1200] {
        let expected = raw.lines().nth(row - 1).unwrap();
        assert!(shown.lines().any(|line| line == expected), "{expected}");
    }
    let omitted: usize = shown
        .lines()
        .filter_map(|line| {
            line.strip_prefix("… [")?
                .strip_suffix(" lines omitted from sample]")?
                .parse::<usize>()
                .ok()
        })
        .sum();
    assert!(omitted > 1000);
    assert_eq!(
        omitted
            + shown
                .lines()
                .filter(|line| line.starts_with("logs:backup.log:"))
                .count(),
        1200
    );
    let archive = shown
        .lines()
        .find_map(|line| line.strip_prefix("raw: "))
        .and_then(|line| line.split_once(" bytes="))
        .unwrap()
        .0;
    let recalled = fixture
        .command()
        .args(["recall", archive])
        .output()
        .unwrap();
    assert!(recalled.status.success());
    assert_eq!(recalled.stdout, raw.as_bytes());
    for enabled in [false, true] {
        let output = fixture.run(enabled, &args);
        assert!(!String::from_utf8(output.stdout)
            .unwrap()
            .contains("lines omitted from sample"));
    }
}

#[test]
fn irregular_multi_file_sample_keeps_small_file_changes_and_archive() {
    let mut raw = String::new();
    for row in 1..=650 {
        let status = if row == 418 { 409 } else { 200 };
        raw.push_str(&format!(
            "east:edge.log:{row}:task request={} status={status}\r\n",
            row * row % 701
        ));
    }
    let small = ["notes.log:16:task accepted", "notes.log:27:task ready"];
    for line in small {
        raw.push_str(line);
        raw.push_str("\r\n");
    }
    for row in 1..=560 {
        let state = if row == 277 {
            "error: retry requested"
        } else {
            "queued"
        };
        raw.push_str(&format!(
            "west.log:{row}:task size={} state={state}\r\n",
            row % 21
        ));
    }
    let fixture = SearchFixture::new(&raw, "");
    let args = [
        "rg",
        "-nH",
        "task",
        "east:edge.log",
        "notes.log",
        "west.log",
    ];
    let output = fixture
        .command()
        .env("ESUNA_SEARCH_RUNS", "sample")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let shown = String::from_utf8(output.stdout).unwrap();
    assert!(shown.len() <= 4096, "{} bytes", shown.len());
    let (body, receipt) = shown.split_once("\r\nraw: ").unwrap();
    let mut current = 0;
    for sentinel in [
        "east:edge.log:1:",
        "east:edge.log:418:",
        "east:edge.log:650:",
        small[0],
        small[1],
        "west.log:1:",
        "west.log:277:",
        "west.log:560:",
    ] {
        let line = raw.lines().find(|line| line.starts_with(sentinel)).unwrap();
        let position = body[current..]
            .find(line)
            .unwrap_or_else(|| panic!("missing {line}"));
        current += position + line.len();
    }
    assert!(body.contains("lines omitted from sample]\r\n"));
    let mut accounted = 0;
    for line in body.split("\r\n") {
        if let Some(count) = line
            .strip_prefix("… [")
            .and_then(|line| line.strip_suffix(" lines omitted from sample]"))
        {
            accounted += count.parse::<usize>().unwrap();
        } else if !line.is_empty() {
            assert!(raw.lines().any(|original| original == line), "{line}");
            accounted += 1;
        }
    }
    assert_eq!(accounted, raw.lines().count());
    let archive = receipt.split_once(" bytes=").unwrap().0;
    let recall = fixture
        .command()
        .args(["recall", archive])
        .output()
        .unwrap();
    assert!(recall.status.success());
    assert_eq!(recall.stdout, raw.as_bytes());
    for enabled in [false, true] {
        let shown = fixture.run(enabled, &args);
        assert!(!String::from_utf8(shown.stdout)
            .unwrap()
            .contains("lines omitted from sample"));
    }
}
