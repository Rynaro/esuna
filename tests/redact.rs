use std::process::Command;

fn aws_key() -> String {
    format!("{}{}", concat!("AK", "IA"), "0123456789ABCDEF")
}

fn github_token() -> String {
    format!("{}{}", concat!("gh", "p_"), "a".repeat(36))
}

fn github_pat() -> String {
    format!("{}{}", concat!("github", "_pat_"), "b".repeat(22))
}

fn slack_token() -> String {
    format!("{}{}", concat!("xo", "xb-"), "C".repeat(10))
}

fn jwt() -> String {
    format!(
        "{}{}.{}.{}",
        concat!("ey", "J"),
        "A".repeat(10),
        "B".repeat(11),
        "C".repeat(11)
    )
}

fn bearer() -> String {
    format!("Bearer {}", "D".repeat(16))
}

fn private_key() -> String {
    format!(
        "{}\nMIIB\n{}",
        concat!("-----BEGIN ", "RSA PRIVATE KEY-----"),
        concat!("-----END ", "RSA PRIVATE KEY-----")
    )
}

fn url_with_password() -> String {
    format!("https://user:{}@example.com/a", "p".repeat(4))
}

fn assignment() -> String {
    format!("password={}", "s".repeat(6))
}

#[test]
fn each_kind_is_replaced_and_counted() {
    let cases = [
        (aws_key(), "aws-key"),
        (format!("{} extra", github_token()), "github-token"),
        (github_pat(), "github-token"),
        (slack_token(), "slack-token"),
        (jwt(), "jwt"),
        (bearer(), "bearer"),
        (private_key(), "private-key"),
        (url_with_password(), "url-credentials"),
        (assignment(), "assignment"),
    ];
    for (input, kind) in cases {
        let (out, n) = esuna::redact::redact(&input);
        assert!(n >= 1, "{kind} count {n} for {out}");
        assert!(
            out.contains(&format!("[REDACTED:{kind}]")),
            "{kind} missing in {out}"
        );
        assert!(!out.contains(&input), "{kind} left the original text");
    }
}

#[test]
fn partial_patterns_keep_the_surrounding_label() {
    let (bearer_out, _) = esuna::redact::redact(&bearer());
    assert!(bearer_out.starts_with("Bearer "));
    assert!(bearer_out.contains("[REDACTED:bearer]"));

    let (url_out, _) = esuna::redact::redact(&url_with_password());
    assert!(url_out.contains("://user:"));
    assert!(url_out.contains("@example.com"));

    let (assigned, n) = esuna::redact::redact(&format!("api_key={}", "z".repeat(8)));
    assert_eq!(n, 1);
    assert!(assigned.starts_with("api_key="));
    assert!(assigned.contains("[REDACTED:assignment]"));

    let (short, n) = esuna::redact::redact(&format!("password={}", "s".repeat(5)));
    assert_eq!(n, 0);
    assert!(!short.contains("[REDACTED"));
}

#[test]
fn archive_redacts_but_shown_output_does_not() {
    let home = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let recall = tempfile::tempdir().unwrap();
    let key = aws_key();
    let filter = home.path().join("keep.toml");
    std::fs::write(
        &filter,
        format!(
            "schema_version = 1\n\
             id = \"git-status\"\n\
             description = \"keep the secret line only\"\n\
             match = '^git\\s+status\\b'\n\
             strategy = \"lines\"\n\
             tool = \"git status\"\n\
             keep = ['{key}']\n"
        ),
    )
    .unwrap();
    git(root.path(), &["init", "-q"]);
    std::fs::write(root.path().join(&key), "x\n").unwrap();
    for n in 0..24 {
        std::fs::write(root.path().join(format!("pad{n}.txt")), "x\n").unwrap();
    }
    let shown = esuna(home.path())
        .args(["git", "status"])
        .current_dir(root.path())
        .env("ESUNA_FILTERS", &filter)
        .env("ESUNA_RECALL_DIR", recall.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&shown.stdout);
    assert!(stdout.contains(&key), "{stdout}");
    assert!(!stdout.contains("[REDACTED"), "{stdout}");
    assert!(stdout.contains("redacted="), "{stdout}");
    let pointer = stdout
        .lines()
        .find(|line| line.starts_with("raw: "))
        .expect("pointer");
    let path = pointer.split_whitespace().nth(1).unwrap();
    let name = std::path::Path::new(path)
        .file_name()
        .unwrap()
        .to_string_lossy();
    let hash = name.split('.').next().unwrap();
    let recalled = esuna(home.path())
        .args(["recall", hash])
        .env("ESUNA_RECALL_DIR", recall.path())
        .output()
        .unwrap();
    assert_eq!(recalled.status.code(), Some(0), "{:?}", recalled.stderr);
    let body = String::from_utf8_lossy(&recalled.stdout);
    assert!(!body.contains(&key), "{body}");
    assert!(body.contains("[REDACTED:aws-key]"), "{body}");
}

#[test]
fn redact_disabled_stores_the_secret() {
    let dir = tempfile::tempdir().unwrap();
    let key = aws_key();
    let raw = format!("token={key}\n");
    let policy = esuna::RecallPolicy {
        redact: false,
        compress: false,
        ..esuna::RecallPolicy::default()
    };
    let stored = esuna::store_with(dir.path(), &raw, &policy).unwrap();
    assert_eq!(stored.redacted, 0);
    assert!(!esuna::pointer(&stored, 0).contains("redacted"));
    let body = esuna::read_archive(&stored.path).unwrap();
    assert_eq!(body, raw.as_bytes());
}

fn esuna(home: &std::path::Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_esuna"));
    cmd.env("HOME", home)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("ESUNA_CONFIG")
        .env_remove("ESUNA_FILTERS")
        .env_remove("ESUNA_TRUST_FILE")
        .env_remove("ESUNA_RECALL_REDACT")
        .env_remove("ESUNA_RECALL_MAX_ENTRY_BYTES");
    cmd
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}
