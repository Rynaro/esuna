use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use esuna::{prune, read_archive, store_with, RecallPolicy};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, SystemTime};

fn policy() -> RecallPolicy {
    RecallPolicy {
        max_total_bytes: u64::MAX / 4,
        max_entry_bytes: u64::MAX / 4,
        ttl_days: 10_000,
        compress: false,
        redact: false,
    }
}

fn age(path: &Path, days: u64) {
    let when = SystemTime::now() - Duration::from_secs(days * 86_400);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

#[test]
fn oversize_entry_is_rejected_and_the_host_sees_raw() {
    let dir = tempfile::tempdir().unwrap();
    let tiny = RecallPolicy {
        max_entry_bytes: 4,
        ..policy()
    };
    assert!(store_with(dir.path(), "0123456789", &tiny).is_err());

    let root = tempfile::tempdir().unwrap();
    let raw = format!(
        "first archive line\n{}last archive line\n",
        "repeated archive fixture content\n".repeat(1_500)
    );
    fs::write(root.path().join("archive.txt"), &raw).unwrap();
    let run = |recall: &Path, max_entry_bytes: &str| {
        esuna(root.path())
            .args(["cat", "archive.txt"])
            .current_dir(root.path())
            .env("ESUNA_CONFIG", root.path().join("config.toml"))
            .env("ESUNA_RECALL_DIR", recall)
            .env("ESUNA_RECALL_MAX_BYTES", "1048576")
            .env("ESUNA_RECALL_MAX_ENTRY_BYTES", max_entry_bytes)
            .env("ESUNA_NO_PROJECT_FILTERS", "1")
            .env("ESUNA_HISTORY", "0")
            .env("ESUNA_COLLAPSE", "0")
            .env_remove("ESUNA_DISABLED")
            .output()
            .unwrap()
    };
    let control = tempfile::tempdir().unwrap();
    let compact = run(control.path(), "1048576");
    assert!(compact.status.success(), "{:?}", compact.stderr);
    assert!(compact.stdout.len() < raw.len());
    assert!(String::from_utf8_lossy(&compact.stdout).contains("raw: "));

    let recall = tempfile::tempdir().unwrap();
    let shown = run(recall.path(), "8");
    assert!(shown.status.success(), "{:?}", shown.stderr);
    assert_eq!(shown.stdout, raw.as_bytes());
    assert!(fs::read_dir(recall.path()).unwrap().next().is_none());
}

#[test]
fn prune_drops_the_oldest_until_under_the_cap() {
    let dir = tempfile::tempdir().unwrap();
    let wide = policy();
    let oldest = store_with(dir.path(), &"a".repeat(100), &wide).unwrap();
    let middle = store_with(dir.path(), &"b".repeat(100), &wide).unwrap();
    let newest = store_with(dir.path(), &"c".repeat(100), &wide).unwrap();
    age(&oldest.path, 3);
    age(&middle.path, 2);
    age(&newest.path, 1);
    let capped = RecallPolicy {
        max_total_bytes: 250,
        ..wide
    };
    prune(dir.path(), &capped).unwrap();
    assert!(!oldest.path.exists());
    assert!(middle.path.exists());
    assert!(newest.path.exists());
}

#[test]
fn ttl_deletes_expired_files_and_store_protects_the_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let wide = policy();
    fs::create_dir_all(dir.path().join("eval")).unwrap();
    fs::write(dir.path().join("eval/keep.raw"), vec![0_u8; 200]).unwrap();
    fs::write(dir.path().join(".dotfile"), b"keep").unwrap();
    fs::write(dir.path().join("expired.raw"), vec![0_u8; 80]).unwrap();
    age(dir.path().join("expired.raw").as_path(), 30);

    let stored = store_with(
        dir.path(),
        &"n".repeat(40),
        &RecallPolicy {
            ttl_days: 14,
            max_total_bytes: 10,
            ..wide
        },
    )
    .unwrap();
    assert!(stored.path.exists());
    assert!(!dir.path().join("expired.raw").exists());
    assert!(dir.path().join("eval/keep.raw").exists());
    assert!(dir.path().join(".dotfile").exists());
}

#[test]
fn automatic_prune_waits_ten_minutes() {
    let dir = tempfile::tempdir().unwrap();
    let wide = policy();
    let _ = store_with(dir.path(), "first", &wide).unwrap();
    fs::write(dir.path().join("expired.raw"), b"old").unwrap();
    age(dir.path().join("expired.raw").as_path(), 30);
    let _ = store_with(
        dir.path(),
        "second",
        &RecallPolicy {
            ttl_days: 14,
            ..wide
        },
    )
    .unwrap();
    assert!(dir.path().join("expired.raw").exists());

    age(dir.path().join(".last_prune").as_path(), 1);
    let _ = store_with(
        dir.path(),
        "third",
        &RecallPolicy {
            ttl_days: 14,
            ..wide
        },
    )
    .unwrap();
    assert!(!dir.path().join("expired.raw").exists());
}

#[test]
fn gzip_round_trip_legacy_raw_and_prefix_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let stored = store_with(
        dir.path(),
        "hello\n",
        &RecallPolicy {
            compress: true,
            redact: false,
            ..policy()
        },
    )
    .unwrap();
    assert!(stored.path.to_string_lossy().ends_with(".raw.gz"));
    assert_eq!(read_archive(&stored.path).unwrap(), b"hello\n");
    let hash = stored
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .split('.')
        .next()
        .unwrap()
        .to_string();
    let recalled = esuna(home.path())
        .args(["recall", &hash])
        .env("ESUNA_RECALL_DIR", dir.path())
        .output()
        .unwrap();
    assert_eq!(recalled.status.code(), Some(0));
    assert_eq!(recalled.stdout, b"hello\n");

    fs::write(dir.path().join("aaaaaaaa11111111aaaa.raw"), b"one").unwrap();
    fs::write(dir.path().join("aaaaaaaa22222222bbbb.raw"), b"two").unwrap();
    let ambiguous = esuna(home.path())
        .args(["recall", "aaaaaaaa"])
        .env("ESUNA_RECALL_DIR", dir.path())
        .output()
        .unwrap();
    assert_eq!(ambiguous.status.code(), Some(1));
    let err = String::from_utf8_lossy(&ambiguous.stderr);
    assert!(err.contains("ambiguous"), "{err}");
    assert!(err.contains("aaaaaaaa11111111aaaa"), "{err}");
    assert!(err.contains("aaaaaaaa22222222bbbb"), "{err}");

    let unique = esuna(home.path())
        .args(["recall", "aaaaaaaa2222"])
        .env("ESUNA_RECALL_DIR", dir.path())
        .output()
        .unwrap();
    assert_eq!(unique.stdout, b"two");

    let short = esuna(home.path())
        .args(["recall", "aaaaaaa"])
        .env("ESUNA_RECALL_DIR", dir.path())
        .output()
        .unwrap();
    assert_eq!(short.status.code(), Some(1));

    let listed = esuna(home.path())
        .args(["recall", "--list", "--json"])
        .env("ESUNA_RECALL_DIR", dir.path())
        .output()
        .unwrap();
    let value: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert!(value.as_array().unwrap().len() >= 2);
}

#[test]
fn config_file_is_overridden_by_env_and_ignored_when_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("old.raw"), b"old").unwrap();
    age(dir.path().join("old.raw").as_path(), 2);
    let config = home.path().join("config.toml");
    fs::write(&config, "[recall]\nttl_days = 0\n").unwrap();
    let pruned = esuna(home.path())
        .args(["recall", "--prune"])
        .env("ESUNA_RECALL_DIR", dir.path())
        .env("ESUNA_CONFIG", &config)
        .output()
        .unwrap();
    assert_eq!(pruned.status.code(), Some(0), "{:?}", pruned.stderr);
    assert!(!dir.path().join("old.raw").exists());

    fs::write(dir.path().join("kept.raw"), b"kept").unwrap();
    age(dir.path().join("kept.raw").as_path(), 2);
    let kept = esuna(home.path())
        .args(["recall", "--prune"])
        .env("ESUNA_RECALL_DIR", dir.path())
        .env("ESUNA_CONFIG", &config)
        .env("ESUNA_RECALL_TTL_DAYS", "10000")
        .output()
        .unwrap();
    assert_eq!(kept.status.code(), Some(0));
    assert!(dir.path().join("kept.raw").exists());

    fs::write(dir.path().join("still.raw"), b"still").unwrap();
    age(dir.path().join("still.raw").as_path(), 1);
    fs::write(&config, "this is [[[ not toml").unwrap();
    let ignored = esuna(home.path())
        .args(["recall", "--prune"])
        .env("ESUNA_RECALL_DIR", dir.path())
        .env("ESUNA_CONFIG", &config)
        .output()
        .unwrap();
    assert_eq!(ignored.status.code(), Some(0));
    assert!(dir.path().join("still.raw").exists());
}

fn esuna(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_esuna"));
    cmd.env("HOME", home)
        .env_remove("ESUNA_FILTERS")
        .env_remove("ESUNA_TRUST_FILE")
        .env_remove("ESUNA_RECALL_TTL_DAYS")
        .env_remove("ESUNA_RECALL_MAX_BYTES")
        .env_remove("ESUNA_RECALL_COMPRESS")
        .env_remove("ESUNA_RECALL_REDACT");
    cmd
}

struct LiteralArchive {
    root: tempfile::TempDir,
}

impl LiteralArchive {
    fn new(bytes: &[u8]) -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("abcdefabcdefabcd.raw"), bytes).unwrap();
        Self { root }
    }

    fn recall(&self, args: &[&str]) -> std::process::Output {
        self.recall_with_history("0", args)
    }

    fn recall_with_history(&self, enabled: &str, args: &[&str]) -> std::process::Output {
        self.command(enabled).args(args).output().unwrap()
    }

    fn command(&self, enabled: &str) -> Command {
        let root = self.root.path();
        let mut command = esuna(root);
        command
            .current_dir(root)
            .env("ESUNA_CONFIG", root.join("esuna.toml"))
            .env("ESUNA_DATA_DIR", root.join("data"))
            .env_remove("ESUNA_DB_PATH")
            .env("ESUNA_RECALL_DIR", root)
            .env("ESUNA_HISTORY", enabled)
            .arg("recall");
        command
    }
}

fn next_cursor(output: &std::process::Output) -> &str {
    assert_eq!(output.status.code(), Some(3));
    std::str::from_utf8(&output.stderr)
        .unwrap()
        .strip_prefix("--cursor ")
        .and_then(|value| value.strip_suffix('\n'))
        .filter(|value| {
            value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .expect("expected a shell-safe continuation cursor")
}

struct PageSession {
    child: Child,
    stdout: Receiver<Vec<u8>>,
    stderr: Receiver<Vec<u8>>,
}

impl PageSession {
    fn start(archive: &LiteralArchive, enabled: &str, args: &[&str]) -> Self {
        let mut child = archive
            .command(enabled)
            .args(args)
            .arg("--page-session")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = read_pipe_lines(child.stdout.take().unwrap());
        let stderr = read_pipe_lines(child.stderr.take().unwrap());
        Self {
            child,
            stdout,
            stderr,
        }
    }

    fn page(&self, expected: &std::process::Output) {
        for line in expected.stdout.split_inclusive(|byte| *byte == b'\n') {
            assert_eq!(
                self.stdout.recv_timeout(Duration::from_secs(10)).unwrap(),
                line
            );
        }
        for line in expected.stderr.split_inclusive(|byte| *byte == b'\n') {
            assert_eq!(
                self.stderr.recv_timeout(Duration::from_secs(10)).unwrap(),
                line
            );
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        self.child.stdin.as_mut().unwrap().write_all(bytes).unwrap();
    }

    fn close_input(&mut self) {
        drop(self.child.stdin.take());
    }

    fn finish(mut self, code: i32) {
        assert_eq!(
            self.stdout.recv_timeout(Duration::from_secs(10)),
            Err(RecvTimeoutError::Disconnected),
        );
        assert_eq!(
            self.stderr.recv_timeout(Duration::from_secs(10)),
            Err(RecvTimeoutError::Disconnected),
        );
        assert_eq!(self.child.wait().unwrap().code(), Some(code));
    }
}

impl Drop for PageSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_pipe_lines(read: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut reader = BufReader::new(read);
        loop {
            let mut line = Vec::new();
            if reader.read_until(b'\n', &mut line).unwrap() == 0 || send.send(line).is_err() {
                break;
            }
        }
    });
    receive
}

#[test]
fn literal_session_matches_standalone_pages_on_one_snapshot() {
    let line = format!("name=π tag=k {}\r\n", "q".repeat(69));
    let tail = line.trim_end_matches(['\r', '\n']);
    let text = format!("{line}skip\n{line}{line}{tail}");
    let archive = LiteralArchive::new(b"unused");
    let path = archive.root.path().join("2222222222222222.raw.gz");
    let pack = |contents: &str| {
        let mut writer = flate2::write::GzEncoder::new(
            fs::File::create(&path).unwrap(),
            flate2::Compression::default(),
        );
        writer.write_all(contents.as_bytes()).unwrap();
        writer.finish().unwrap();
    };
    pack(&text);
    let args = [
        "22222222",
        "--fixed-strings",
        "name=π",
        "--fixed-strings",
        "tag=k",
        "--max-bytes",
        "128",
    ];
    let standalone = |extra: &[&str]| {
        let mut options = args.to_vec();
        options.extend_from_slice(extra);
        archive.recall(&options)
    };
    let first = standalone(&["--page"]);
    let second = standalone(&["--cursor", next_cursor(&first)]);
    let third = standalone(&["--cursor", next_cursor(&second)]);
    let last = standalone(&["--cursor", next_cursor(&third)]);
    assert_eq!(last.status.code(), Some(0));
    assert_eq!(
        [&first, &second, &third, &last]
            .map(|page| page.stdout.as_slice())
            .concat(),
        format!("{line}{line}{line}{tail}").as_bytes(),
    );

    let mut session = PageSession::start(&archive, "1", &args);
    session.page(&first);
    assert_eq!(
        session.stdout.recv_timeout(Duration::from_millis(40)),
        Err(RecvTimeoutError::Timeout),
    );
    pack(&text.replace('q', "z"));
    let stale = standalone(&["--cursor", next_cursor(&first)]);
    assert_eq!(stale.status.code(), Some(1));
    assert!(stale.stdout.is_empty());
    session.write(b"\r\n");
    session.page(&second);
    session.write(b"\n");
    session.page(&third);
    session.write(b"\n");
    session.page(&last);
    session.finish(0);

    let db = rusqlite::Connection::open(archive.root.path().join("data/esuna.db")).unwrap();
    let count: usize = db
        .query_row("SELECT COUNT(*) FROM recalls", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 4);
}

#[test]
fn literal_session_eof_preserves_a_standalone_cursor() {
    let short = b"key first\n";
    let long = format!("key {}", "z".repeat(65));
    let archive = LiteralArchive::new(format!("key first\n{long}").as_bytes());
    let first = archive.recall(&[
        "abcdefab",
        "--fixed-strings",
        "key",
        "--max-bytes",
        "64",
        "--page",
    ]);
    assert_eq!(first.stdout, short);
    let mut session = PageSession::start(
        &archive,
        "1",
        &["abcdefab", "--fixed-strings", "key", "--max-bytes", "64"],
    );
    session.page(&first);
    session.close_input();
    session.finish(3);
    let resumed = archive.recall(&[
        "abcdefab",
        "--fixed-strings",
        "key",
        "--cursor",
        next_cursor(&first),
    ]);
    assert_eq!(resumed.status.code(), Some(0));
    assert_eq!(resumed.stdout, long.as_bytes());
    let db = rusqlite::Connection::open(archive.root.path().join("data/esuna.db")).unwrap();
    let count: usize = db
        .query_row("SELECT COUNT(*) FROM recalls", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn literal_session_stops_after_blocked_or_invalid_request() {
    let archive =
        LiteralArchive::new(format!("hit first\nhit {}\nhit last", "z".repeat(99)).as_bytes());
    let args = ["abcdefab", "--fixed-strings", "hit", "--max-bytes", "64"];
    let first = archive.recall(&[&args[..], &["--page"]].concat());
    let cursor = next_cursor(&first);
    let blocked = archive.recall(&[&args[..], &["--cursor", cursor]].concat());
    assert_eq!(blocked.status.code(), Some(3));
    assert!(blocked.stdout.is_empty());
    assert!(blocked.stderr.starts_with(b"--max-bytes "));
    let mut session = PageSession::start(&archive, "0", &args);
    session.page(&first);
    session.write(b"\n");
    session.page(&blocked);
    session.finish(3);
    let resumed = archive.recall(&["abcdefab", "--fixed-strings", "hit", "--cursor", cursor]);
    assert_eq!(resumed.status.code(), Some(0));
    assert_eq!(
        resumed.stdout,
        format!("hit {}\nhit last", "z".repeat(99)).as_bytes()
    );

    let mut session = PageSession::start(&archive, "0", &args);
    session.page(&first);
    session.write(b"x\n");
    assert_eq!(
        session
            .stderr
            .recv_timeout(Duration::from_secs(10))
            .unwrap(),
        b"esuna: expected a newline or EOF on --page-session stdin\n",
    );
    session.finish(1);
}

#[test]
fn literal_session_matches_single_page_and_no_hit_exits() {
    let archive = LiteralArchive::new(b"hit\n");
    for (term, cap, expected_code) in [("hit", "4", 0), ("missing", "4", 1), ("hit", "0", 3)] {
        let args = ["abcdefab", "--fixed-strings", term, "--max-bytes", cap];
        let page = archive.recall(&[&args[..], &["--page"]].concat());
        let session = PageSession::start(&archive, "0", &args);
        session.page(&page);
        session.finish(expected_code);
    }
    for args in [
        &["abcdefab"][..],
        &["abcdefab", "--fixed-strings", "hit", "--page"],
        &["abcdefab", "--fixed-strings", "hit", "--cursor", "bad"],
        &["--list", "--fixed-strings", "hit"],
        &["abcdefab", "--fixed-strings", "hit", "--grep", "hit"],
        &["abcdefab", "--fixed-strings", "hit", "--prune"],
    ] {
        let session = PageSession::start(&archive, "0", args);
        assert!(!session
            .stderr
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .is_empty());
        session.finish(1);
    }
}

#[test]
fn literal_pages_preserve_order_duplicates_and_line_endings() {
    let duplicate = format!("job=π tag=shared {}\r\n", "a".repeat(25));
    let tail = format!("last tag=shared\t{}", "b".repeat(26));
    let archive = LiteralArchive::new(
        format!("skip\n{duplicate}{duplicate}also skip\n{duplicate}{tail}").as_bytes(),
    );
    let mut received = Vec::new();
    let mut cursor = None;
    let mut pages = 0;
    loop {
        let mut args = vec![
            "abcdefab",
            "--max-bytes",
            "110",
            "--fixed-strings",
            "job=π",
            "--fixed-strings",
            "tag=shared",
        ];
        if let Some(token) = cursor.as_deref() {
            args.extend(["--cursor", token, "--fixed-strings", "job=π"]);
            args.swap(4, 6);
        } else {
            args.push("--page");
        }
        let output = archive.recall(&args);
        pages += 1;
        assert!(pages <= 4, "cursor must progress");
        assert!(!output.stdout.is_empty());
        assert!(output.stdout.len() + output.stderr.len() <= 110);
        received.extend_from_slice(&output.stdout);
        if output.status.success() {
            assert!(output.stderr.is_empty());
            break;
        }
        let token = next_cursor(&output);
        assert_ne!(cursor.as_deref(), Some(token));
        cursor = Some(token.to_owned());
    }
    assert_eq!(pages, 3);
    assert_eq!(
        received,
        format!("{}{tail}", duplicate.repeat(3)).as_bytes()
    );
}

#[test]
fn literal_page_uses_the_full_cap_when_every_match_fits() {
    let contents = "hit π\r\nlong unmatched line\nhit";
    let archive = LiteralArchive::new(contents.as_bytes());
    let expected = "hit π\r\nhit";
    for (term, cap, status, expected) in [
        ("hit", expected.len(), 0, expected.as_bytes()),
        ("missing", 0, 1, &b""[..]),
        ("hit", 0, 3, &b""[..]),
    ] {
        let output = archive.recall(&[
            "abcdefab",
            "--page",
            "--fixed-strings",
            term,
            "--max-bytes",
            &cap.to_string(),
        ]);
        assert_eq!(output.status.code(), Some(status));
        assert_eq!(output.stdout, expected);
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn literal_page_fits_two_109_byte_rows_and_its_cursor() {
    let line = format!("hit {}\n", "x".repeat(104));
    let archive = LiteralArchive::new(line.repeat(3).as_bytes());
    let first = archive.recall(&[
        "abcdefab",
        "--page",
        "--fixed-strings",
        "hit",
        "--max-bytes",
        "256",
    ]);
    assert_eq!(first.stdout, line.repeat(2).as_bytes());
    assert_eq!(first.stdout.len() + first.stderr.len(), 256);
    let token = next_cursor(&first);
    assert_eq!(token.len(), 28);
    let last = archive.recall(&[
        "abcdefab",
        "--cursor",
        token,
        "--fixed-strings",
        "hit",
        "--max-bytes",
        "256",
    ]);
    assert_eq!(last.status.code(), Some(0));
    assert_eq!(last.stdout, line.as_bytes());
    assert!(last.stderr.is_empty());
}

#[test]
fn literal_page_retries_an_oversized_match_at_the_same_cursor() {
    let first = b"hit first\n";
    let long = format!("hit {}\r\n", "x".repeat(280));
    let last = "hit last";
    let archive = LiteralArchive::new(format!("hit first\n{long}{last}").as_bytes());
    let initial = archive.recall(&[
        "abcdefab",
        "--page",
        "--fixed-strings",
        "hit",
        "--max-bytes",
        "128",
    ]);
    assert_eq!(initial.stdout, first);
    let token = next_cursor(&initial);
    let retry = |cap: &str| {
        archive.recall(&[
            "abcdefab",
            "--cursor",
            token,
            "--fixed-strings",
            "hit",
            "--max-bytes",
            cap,
        ])
    };
    let blocked = retry("128");
    assert_eq!(blocked.status.code(), Some(3));
    assert!(blocked.stdout.is_empty());
    let needed = std::str::from_utf8(&blocked.stderr)
        .unwrap()
        .strip_prefix("--max-bytes ")
        .unwrap()
        .trim_end();
    let final_page = retry(needed);
    assert_eq!(final_page.status.code(), Some(0));
    assert_eq!(final_page.stdout, format!("{long}{last}").as_bytes());
    assert!(final_page.stderr.is_empty());
}

#[test]
fn literal_cursor_binds_decoded_bytes_and_literals() {
    let contents = format!(
        "match {}\r\nignored\nmatch {}\nmatch EOF",
        "a".repeat(50),
        "b".repeat(140)
    );
    let archive = LiteralArchive::new(contents.as_bytes());
    let source = archive.root.path().join("abcdefabcdefabcd.raw");
    let source = source.to_str().unwrap();
    let first = archive.recall(&[
        source,
        "--page",
        "--fixed-strings",
        "match",
        "--max-bytes",
        "128",
    ]);
    let token = next_cursor(&first);
    for (supplied, term) in [("invalid", "match"), (token, "match EOF")] {
        let wrong = archive.recall(&[source, "--cursor", supplied, "--fixed-strings", term]);
        assert_eq!(wrong.status.code(), Some(1));
        assert!(wrong.stdout.is_empty() && !wrong.stderr.is_empty());
    }
    let decoded = URL_SAFE_NO_PAD.decode(token).unwrap();
    let boundary = contents.find("ignored\n").unwrap() as u32;
    for mutate in [1, boundary] {
        let mut raw = decoded.clone();
        raw[1..5].copy_from_slice(&mutate.to_be_bytes());
        let forged = URL_SAFE_NO_PAD.encode(raw);
        let bad_offset = archive.recall(&[source, "--cursor", &forged, "--fixed-strings", "match"]);
        assert_eq!(bad_offset.status.code(), Some(1));
        assert!(bad_offset.stdout.is_empty() && !bad_offset.stderr.is_empty());
    }
    fs::write(source, contents.replace("ignored", "changed")).unwrap();
    let stale = archive.recall(&[source, "--cursor", token, "--fixed-strings", "match"]);
    assert_eq!(stale.status.code(), Some(1));
    assert!(stale.stdout.is_empty() && !stale.stderr.is_empty());

    use std::io::Write;
    let gzip = archive.root.path().join("copy.raw.gz");
    let mut zip =
        flate2::write::GzEncoder::new(fs::File::create(&gzip).unwrap(), Default::default());
    zip.write_all(contents.as_bytes()).unwrap();
    zip.finish().unwrap();
    let resumed = archive.recall(&[
        gzip.to_str().unwrap(),
        "--cursor",
        token,
        "--fixed-strings",
        "match",
    ]);
    assert_eq!(resumed.status.code(), Some(0));
    let expected = contents.split_once("ignored\n").unwrap().1;
    assert_eq!(resumed.stdout, expected.as_bytes());
    assert!(resumed.stderr.is_empty());
}

#[test]
fn literal_page_rejects_other_modes_before_pruning() {
    let archive = LiteralArchive::new(b"hit\n");
    let path = archive.root.path().join("abcdefabcdefabcd.raw");
    age(&path, 20);
    for args in [
        &["abcdefab", "--page"][..],
        &["abcdefab", "--fixed-strings", "hit", "--page", "--page"],
        &["abcdefab", "--fixed-strings", "hit", "--cursor"],
        &[
            "abcdefab",
            "--fixed-strings",
            "hit",
            "--cursor",
            "bad",
            "--page",
        ],
        &["abcdefab", "--fixed-strings", "hit", "--page", "--prune"],
        &[
            "abcdefab",
            "--fixed-strings",
            "hit",
            "--page",
            "--lines",
            "1:1",
        ],
        &["--list", "--fixed-strings", "hit", "--page"],
        &["--list", "--json", "--fixed-strings", "hit", "--page"],
    ] {
        let output = archive.recall(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty() && !output.stderr.is_empty());
        assert!(path.is_file());
    }
}

#[test]
fn literal_page_validates_text_and_records_each_delivered_page() {
    for invalid in [&b"hit\n\0"[..], &b"hit\n\xff"[..]] {
        let archive = LiteralArchive::new(invalid);
        let output = archive.recall(&["abcdefab", "--page", "--fixed-strings", "hit"]);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty() && !output.stderr.is_empty());
    }
    let contents = format!("hit {}\nhit {}\n", "a".repeat(55), "b".repeat(70));
    let archive = LiteralArchive::new(contents.as_bytes());
    let initial = archive.recall_with_history(
        "1",
        &[
            "abcdefab",
            "--page",
            "--fixed-strings",
            "hit",
            "--max-bytes",
            "128",
        ],
    );
    let cursor = next_cursor(&initial);
    let blocked = archive.recall_with_history(
        "1",
        &[
            "abcdefab",
            "--cursor",
            cursor,
            "--fixed-strings",
            "hit",
            "--max-bytes",
            "0",
        ],
    );
    assert_eq!(blocked.status.code(), Some(3));
    assert!(blocked.stdout.is_empty() && blocked.stderr.is_empty());
    let final_page = archive.recall_with_history(
        "1",
        &["abcdefab", "--cursor", cursor, "--fixed-strings", "hit"],
    );
    assert_eq!(final_page.status.code(), Some(0));
    assert_eq!(
        [initial.stdout, final_page.stdout].concat(),
        contents.as_bytes()
    );
    let db = rusqlite::Connection::open(archive.root.path().join("data/esuna.db")).unwrap();
    let (count, via): (usize, String) = db
        .query_row("SELECT COUNT(*), MIN(via) FROM recalls", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!((count, via.as_str()), (2, "lines"));
}

#[test]
fn literal_recall_matches_full_lines_and_preserves_original_terminators() {
    let archive = LiteralArchive::new(
        "first -[probe]. é\r\nnear -pX e\nsecond -[probe]. and -[probe].\nlast -[probe]. π"
            .as_bytes(),
    );
    let output = archive.recall(&["abcdefab", "--fixed-strings", "-[probe]."]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        output.stdout,
        "first -[probe]. é\r\nsecond -[probe]. and -[probe].\nlast -[probe]. π".as_bytes()
    );
    assert!(output.stderr.is_empty());
    assert!(!archive.root.path().join("data").exists());

    let regex = archive.recall(&["abcdefab", "--grep", "missing"]);
    assert_eq!(regex.status.code(), Some(0));
    assert!(regex.stdout.is_empty());
    let literal = archive.recall(&["abcdefab", "--fixed-strings", "-[PROBE]."]);
    assert_eq!(literal.status.code(), Some(1));
    assert!(literal.stdout.is_empty() && literal.stderr.is_empty());
}

#[test]
fn literal_recall_keeps_smaller_later_hits_and_reports_omissions_within_budget() {
    let fitting = "hit π\r\n";
    let archive = LiteralArchive::new(
        format!("hit {}\nnot matching\r\n{fitting}", "x".repeat(4_000)).as_bytes(),
    );

    for cap in [0, fitting.len() - 1, fitting.len(), 128, 4000] {
        let output = archive.recall(&[
            "abcdefab",
            "--fixed-strings",
            "hit",
            "--max-bytes",
            &cap.to_string(),
        ]);
        assert_eq!(output.status.code(), Some(3), "cap {cap}");
        let expected = if cap >= fitting.len() { fitting } else { "" };
        assert_eq!(output.stdout, expected.as_bytes(), "cap {cap}");
        assert!(output.stdout.len() + output.stderr.len() <= cap);
        if cap >= 128 {
            let hint = String::from_utf8(output.stderr).unwrap();
            assert!(hint.contains("--lines 1:1"), "{hint}");
        } else {
            assert!(output.stderr.is_empty());
        }
    }

    let output = archive.recall(&["abcdefab", "--fixed-strings", "hit"]);
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stdout, fitting.as_bytes());
    assert!(output.stdout.len() + output.stderr.len() <= 4000);
}

#[test]
fn literal_recall_cap_counts_bytes_for_complete_results() {
    let archive = LiteralArchive::new("π\nπ".as_bytes());
    let exact = archive.recall(&["abcdefab", "--fixed-strings", "π", "--max-bytes", "5"]);
    assert_eq!(exact.status.code(), Some(0));
    assert_eq!(exact.stdout, "π\nπ".as_bytes());
    assert!(exact.stderr.is_empty());
    let short = archive.recall(&["abcdefab", "--fixed-strings", "π", "--max-bytes", "4"]);
    assert_eq!(short.status.code(), Some(3));
    assert_eq!(short.stdout, "π\n".as_bytes());
    assert!(short.stderr.is_empty());
    let no_hit = archive.recall(&["abcdefab", "--fixed-strings", "q", "--max-bytes", "0"]);
    assert_eq!(no_hit.status.code(), Some(1));
    assert!(no_hit.stdout.is_empty() && no_hit.stderr.is_empty());
}

#[test]
fn batched_literal_recall_returns_the_exact_ordered_union() {
    let archive = LiteralArchive::new(
        "first -[probe]. é\r\nnear -pX e\nsecond é\nsecond é\nlast \t--focus".as_bytes(),
    );
    let output = archive.recall(&[
        "--fixed-strings",
        "é",
        "abcdefab",
        "--fixed-strings",
        "-[probe].",
        "--fixed-strings",
        "é",
        "--fixed-strings",
        "--focus",
        "--fixed-strings",
        "\t",
        "--fixed-strings",
        "missing",
    ]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        output.stdout,
        "first -[probe]. é\r\nsecond é\nsecond é\nlast \t--focus".as_bytes(),
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn batched_literal_recall_prioritizes_later_keys_and_reports_the_earliest_omission() {
    let first = "id=common start\n";
    let rare = format!("id=rare é {}\r\n", "r".repeat(40));
    let last = "end id=last";
    let archive = LiteralArchive::new(
        format!("{first}id=common {}\nnoise\n{rare}{last}", "x".repeat(115)).as_bytes(),
    );
    let output = archive.recall(&[
        "abcdefab",
        "--fixed-strings",
        "id=last",
        "--fixed-strings",
        "id=common",
        "--fixed-strings",
        "id=rare",
        "--max-bytes",
        "180",
    ]);
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stdout, format!("{first}{rare}{last}").as_bytes());
    let hint = String::from_utf8(output.stderr).unwrap();
    assert!(hint.contains("--lines 2:2"), "{hint}");
    assert!(output.stdout.len() + hint.len() <= 180);
}

#[test]
fn batched_literal_recall_counts_all_overlapping_keys_on_a_retained_line() {
    let archive = LiteralArchive::new(b"ABC\nBC extra\nD\n");
    for absent in [&[][..], &["Q", "R", "S", "T", "U", "V", "W", "X"][..]] {
        let mut args = vec![
            "abcdefab",
            "--fixed-strings",
            "AB",
            "--fixed-strings",
            "BC",
            "--fixed-strings",
            "D",
            "--max-bytes",
            "13",
        ];
        for &literal in absent {
            args.extend(["--fixed-strings", literal]);
        }
        let output = archive.recall(&args);
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, b"ABC\nD\n");
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn batched_literal_recall_keeps_a_late_key_in_dense_overlapping_matches() {
    let frequent = format!("{}\n", "a".repeat(1000));
    let rare = "id=rare\n";
    let archive = LiteralArchive::new(format!("{}{rare}", frequent.repeat(256)).as_bytes());
    let overlaps: Vec<_> = (1..=512).map(|count| "a".repeat(count)).collect();
    for count in [12, 600] {
        let misses: Vec<_> = (0..count).map(|index| format!("absent-{index}")).collect();
        let mut args = vec!["abcdefab", "--fixed-strings", "id=rare"];
        for literal in misses.iter().chain(&overlaps) {
            args.extend(["--fixed-strings", literal.as_str()]);
        }
        let output = archive.recall(&args);
        assert_eq!(output.status.code(), Some(3), "{count} absent keys");
        assert_eq!(
            output.stdout,
            format!("{}{rare}", frequent.repeat(3)).as_bytes()
        );
        assert!(output.stdout.len() + output.stderr.len() <= 4000);
    }
}

#[test]
fn batched_literal_recall_can_represent_a_key_after_an_oversized_match() {
    let first_fit = "id=new\r\n";
    let last_fit = "id=old π";
    let archive = LiteralArchive::new(
        format!("id=old {}\n{first_fit}{last_fit}", "x".repeat(5000)).as_bytes(),
    );
    for (cap, expected) in [
        (0, "".to_string()),
        (first_fit.len(), first_fit.to_string()),
        (4000, format!("{first_fit}{last_fit}")),
    ] {
        let output = archive.recall(&[
            "abcdefab",
            "--fixed-strings",
            "id=old",
            "--fixed-strings",
            "id=new",
            "--max-bytes",
            &cap.to_string(),
        ]);
        assert_eq!(output.status.code(), Some(3), "cap {cap}");
        assert_eq!(output.stdout, expected.as_bytes(), "cap {cap}");
        assert!(output.stdout.len() + output.stderr.len() <= cap);
    }

    let no_hit = archive.recall(&[
        "abcdefab",
        "--fixed-strings",
        "ID=old",
        "--fixed-strings",
        "missing",
        "--max-bytes",
        &usize::MAX.to_string(),
    ]);
    assert_eq!(no_hit.status.code(), Some(1));
    assert!(no_hit.stdout.is_empty() && no_hit.stderr.is_empty());
}

#[test]
fn duplicate_literals_preserve_the_single_key_selection() {
    let archive = LiteralArchive::new(b"hit\nhit\nhit\n");
    let single = archive.recall(&["abcdefab", "--fixed-strings", "hit", "--max-bytes", "8"]);
    let duplicates = archive.recall(&[
        "abcdefab",
        "--fixed-strings",
        "hit",
        "--fixed-strings",
        "hit",
        "--max-bytes",
        "8",
    ]);
    assert_eq!(duplicates.status.code(), single.status.code());
    assert_eq!(duplicates.stdout, single.stdout);
    assert_eq!(duplicates.stderr, single.stderr);
}

#[test]
fn literal_recall_rejects_bad_flags_and_unsafe_text_without_emitting_matches() {
    let archive = LiteralArchive::new(b"key\n");
    for args in [
        &["abcdefab", "--fixed-strings", ""][..],
        &["abcdefab", "--fixed-strings", "key\n"],
        &["abcdefab", "--fixed-strings", "key\r"],
        &["abcdefab", "--fixed-strings"],
        &["abcdefab", "--fixed-strings", "key", "--fixed-strings"],
        &["abcdefab", "--fixed-strings", "key", "--fixed-strings", ""],
        &[
            "abcdefab",
            "--fixed-strings",
            "key",
            "--fixed-strings",
            "bad\rterm",
        ],
        &[
            "abcdefab",
            "--fixed-strings",
            "key",
            "--fixed-strings",
            "bad\nterm",
        ],
        &["abcdefab", "--fixed-strings", "key", "--grep", "key"],
        &["abcdefab", "--head", "1", "--fixed-strings", "key"],
        &["--list", "--fixed-strings", "key"],
        &["abcdefab", "--max-bytes", "100"],
        &["abcdefab", "--fixed-strings", "key", "--max-bytes", "-1"],
        &[
            "abcdefab",
            "--fixed-strings",
            "key",
            "--max-bytes",
            "1",
            "--max-bytes",
            "2",
        ],
    ] {
        let output = archive.recall(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
    }
    for bytes in [&b"key\n\xff"[..], &b"key\n\0"[..]] {
        let archive = LiteralArchive::new(bytes);
        for args in [
            &["abcdefab", "--fixed-strings", "key"][..],
            &[
                "abcdefab",
                "--fixed-strings",
                "key",
                "--fixed-strings",
                "missing",
            ],
        ] {
            let output = archive.recall(args);
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stdout.is_empty());
            assert!(!output.stderr.is_empty());
        }
    }
}

#[test]
fn literal_recall_records_history_only_when_it_delivers_lines() {
    let archive = LiteralArchive::new(b"priority key\nkey\n");
    for (term, cap, expected) in [("missing", "100", 1), ("key", "0", 3), ("key", "4", 3)] {
        let output = archive.recall_with_history(
            "1",
            &["abcdefab", "--fixed-strings", term, "--max-bytes", cap],
        );
        assert_eq!(output.status.code(), Some(expected));
    }
    for (terms, cap, expected) in [
        (["missing", "absent"], "100", 1),
        (["priority", "key"], "0", 3),
    ] {
        let output = archive.recall_with_history(
            "1",
            &[
                "abcdefab",
                "--fixed-strings",
                terms[0],
                "--fixed-strings",
                terms[1],
                "--max-bytes",
                cap,
            ],
        );
        assert_eq!(output.status.code(), Some(expected));
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }
    let batched = archive.recall_with_history(
        "1",
        &[
            "abcdefab",
            "--fixed-strings",
            "priority",
            "--fixed-strings",
            "key",
        ],
    );
    assert_eq!(batched.status.code(), Some(0));
    assert_eq!(batched.stdout, b"priority key\nkey\n");
    let db = rusqlite::Connection::open(archive.root.path().join("data/esuna.db")).unwrap();
    let (count, via): (usize, String) = db
        .query_row("SELECT COUNT(*), MIN(via) FROM recalls", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!((count, via.as_str()), (2, "lines"));
}

#[test]
fn literal_recall_reads_redacted_gzip_and_rejects_corrupt_archives() {
    let archive = LiteralArchive::new(b"");
    let root = archive.root.path();
    let stored = store_with(
        root,
        "password=samplepass\r\nstate=ready\n",
        &RecallPolicy {
            compress: true,
            redact: true,
            ..policy()
        },
    )
    .unwrap();
    assert!(stored.redacted > 0);
    let path = stored.path.to_str().unwrap();
    let hidden = archive.recall(&[path, "--fixed-strings", "samplepass"]);
    assert_eq!(hidden.status.code(), Some(1));
    assert!(hidden.stdout.is_empty() && hidden.stderr.is_empty());
    let redacted = archive.recall(&[path, "--fixed-strings", "[REDACTED:assignment]"]);
    assert_eq!(redacted.status.code(), Some(0));
    assert_eq!(redacted.stdout, b"password=[REDACTED:assignment]\r\n");
    assert!(redacted.stderr.is_empty());
    let batched = archive.recall(&[
        path,
        "--fixed-strings",
        "samplepass",
        "--fixed-strings",
        "[REDACTED:assignment]",
        "--fixed-strings",
        "state=ready",
    ]);
    assert_eq!(batched.status.code(), Some(0));
    assert_eq!(
        batched.stdout,
        b"password=[REDACTED:assignment]\r\nstate=ready\n"
    );
    assert!(batched.stderr.is_empty());

    let corrupt = root.join("broken.raw.gz");
    fs::write(&corrupt, b"not gzip").unwrap();
    let path = corrupt.to_str().unwrap();
    for args in [
        &[path, "--fixed-strings", "not"][..],
        &[path, "--fixed-strings", "not", "--fixed-strings", "gzip"],
    ] {
        let output = archive.recall(args);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty() && !output.stderr.is_empty());
    }
}
