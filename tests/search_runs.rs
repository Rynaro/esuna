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
