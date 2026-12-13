use esuna::{prune, read_archive, store_with, RecallPolicy};
use std::fs;
use std::path::Path;
use std::process::Command;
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
