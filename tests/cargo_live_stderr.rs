#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new(script: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cargo = dir.path().join("cargo");
        fs::write(&cargo, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
        fs::set_permissions(&cargo, fs::Permissions::from_mode(0o700)).unwrap();
        Self(dir)
    }

    fn esuna(&self) -> Command {
        let dir = self.0.path();
        let path = std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_esuna"));
        cmd.current_dir(dir)
            .env("PATH", path)
            .env("HOME", dir)
            .env("ESUNA_CONFIG", dir.join("config.toml"))
            .env("ESUNA_DATA_DIR", dir.join("data"))
            .env("ESUNA_RECALL_DIR", dir.join("recall"))
            .env("ESUNA_RECALL_MAX_BYTES", "2097152")
            .env("ESUNA_RECALL_MAX_ENTRY_BYTES", "2097152")
            .env("ESUNA_RECALL_TTL_DAYS", "14")
            .env("ESUNA_NO_PROJECT_FILTERS", "1")
            .env("ESUNA_HISTORY", "1")
            .env("ESUNA_COLLAPSE", "0")
            .env("ESUNA_CARGO_LIVE_STDERR", "1")
            .env_remove("ESUNA_DB_PATH")
            .env_remove("ESUNA_FILTERS")
            .env_remove("ESUNA_DISABLED")
            .env_remove("ESUNA_PIPE_STATUS");
        cmd
    }

    fn assert_no_storage(&self) {
        assert!(!self.0.path().join("data/esuna.db").exists());
        assert!(!self.0.path().join("recall").exists());
    }
}

const NOISY_STDOUT: &str = r#"i=0
while [ "$i" -lt 160 ]; do
    printf 'test ordinary_%s ... ok\n' "$i"
    i=$((i + 1))
done
printf 'test result: ok. 160 passed\n'"#;

#[test]
fn stderr_arrives_before_exit_and_split_utf8_still_allows_stdout_compaction() {
    let fixture = Fixture::new(&format!(
        "printf 'warning: split \\342' >&2\nread ack\nprintf '\\230\\203\\n' >&2\n{NOISY_STDOUT}"
    ));
    let mut child = fixture
        .esuna()
        .args(["cargo", "+stable", "test"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let (ready, saw_stderr) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut prefix = [0; b"warning: split \xe2".len()];
        let result = stderr.read_exact(&mut prefix);
        ready.send(result.map(|()| prefix)).unwrap();
        let mut rest = Vec::new();
        stderr.read_to_end(&mut rest).unwrap();
        rest
    });
    // Release the child even when exercising a buffered implementation.
    let received = saw_stderr.recv_timeout(Duration::from_secs(5));
    child.stdin.take().unwrap().write_all(b"ack\n").unwrap();
    let output = child.wait_with_output().unwrap();
    let rest = reader.join().unwrap();
    assert_eq!(received.unwrap().unwrap(), *b"warning: split \xe2");
    assert_eq!(rest, b"\x98\x83\n");
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.starts_with("test result: ok. 160 passed\n"),
        "{stdout}"
    );
    assert!(!stdout.contains("ordinary_0"), "{stdout}");
    let pointer = stdout
        .lines()
        .find_map(|line| line.strip_prefix("raw: "))
        .unwrap();
    let path = pointer.split_once(" bytes=").unwrap().0;
    let archived = esuna::read_archive(std::path::Path::new(path)).unwrap();
    assert!(archived.starts_with(b"test ordinary_0 ... ok\n"));
    assert!(!archived
        .windows(b"warning:".len())
        .any(|bytes| bytes == b"warning:"));
}

#[test]
fn unsafe_bytes_on_either_stream_pass_through_once_without_storage() {
    for (script, stdout_tail, stderr, code) in [
        (
            "printf 'late \\377\\n' >&2; exit 23",
            &b""[..],
            &b"late \xff\n"[..],
            23,
        ),
        (
            "printf 'late \\000\\n'; kill -TERM $$",
            &b"late \0\n"[..],
            &b""[..],
            143,
        ),
        (
            "printf '\\342\\230' >&2; exit 8",
            &b""[..],
            &b"\xe2\x98"[..],
            8,
        ),
    ] {
        let fixture = Fixture::new(&format!("{NOISY_STDOUT}\n{script}"));
        let output = fixture.esuna().args(["cargo", "test"]).output().unwrap();
        let expected = format!(
            "{}test result: ok. 160 passed\n",
            (0..160)
                .map(|i| format!("test ordinary_{i} ... ok\n"))
                .collect::<String>()
        );
        assert_eq!(output.stdout, [expected.as_bytes(), stdout_tail].concat());
        assert_eq!(output.stderr, stderr);
        assert_eq!(output.status.code(), Some(code));
        fixture.assert_no_storage();
    }
}

#[test]
fn overflow_and_stderr_pressure_preserve_both_streams_and_status() {
    // The first line is compressible. It must still be emitted exactly once
    // when the following stdout exceeds the capture budget.
    let fixture = Fixture::new(
        r#"
printf 'test ordinary ... ok\n'
(head -c 1048577 /dev/zero | tr '\000' 's') &
head -c 131072 /dev/zero | tr '\000' 'e' >&2
wait
printf 'tail\n'
exit 23
"#,
    );
    let output = fixture.esuna().args(["cargo", "test"]).output().unwrap();
    assert_eq!(output.status.code(), Some(23));
    assert_eq!(output.stderr, vec![b'e'; 131072]);
    assert_eq!(
        output.stdout,
        [
            b"test ordinary ... ok\n".to_vec(),
            vec![b's'; 1048577],
            b"tail\n".to_vec()
        ]
        .concat()
    );
    fixture.assert_no_storage();
}

#[test]
fn unselected_execution_paths_keep_existing_stderr_behavior() {
    let fixture = Fixture::new("printf '   Compiling noisy package\\n%.0s' $(seq 1 60) >&2\nprintf 'warning: keep stderr\\n' >&2\nprintf 'head body\\nsecond line\\n'");
    let run = |args: &[&str], enabled: bool| {
        fixture
            .esuna()
            .args(args)
            .env("ESUNA_CARGO_LIVE_STDERR", if enabled { "1" } else { "0" })
            .output()
            .unwrap()
    };
    for args in [
        &["--then", "head -1", "cargo", "test"][..],
        &["cargo", "test-custom"][..],
    ] {
        let buffered = run(args, false);
        let enabled = run(args, true);
        assert_eq!(buffered.stdout, enabled.stdout, "{args:?}");
        assert_eq!(buffered.stderr, enabled.stderr, "{args:?}");
        assert_eq!(buffered.status, enabled.status, "{args:?}");
        assert!(!enabled.stderr.starts_with(b"   Compiling"), "{args:?}");
    }
    let custom = fixture.0.path().join("custom.toml");
    fs::write(
        &custom,
        r#"
schema_version = 2
id = "cargo-test"
description = "Custom command fixture."
match = '^cargo test\b'
tool = 'cargo test'
filter_stderr = true

[[stage]]
kind = 'drop'
patterns = ['^   Compiling']
"#,
    )
    .unwrap();
    let custom_output = fixture
        .esuna()
        .args(["cargo", "test"])
        .env("ESUNA_FILTERS", custom)
        .output()
        .unwrap();
    assert!(custom_output.status.success());
    assert!(custom_output.stderr.starts_with(b"warning: keep stderr\n"));

    let disabled = fixture
        .esuna()
        .args(["cargo", "test"])
        .env("ESUNA_DISABLED", "1")
        .output()
        .unwrap();
    assert!(disabled.status.success());
    assert!(disabled.stderr.starts_with(b"   Compiling"));
    assert_eq!(disabled.stdout, b"head body\nsecond line\n");
}
