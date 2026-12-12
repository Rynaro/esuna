use std::fs;
use std::process::Command;

fn discover(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_esuna"))
        .args(args)
        .env("ESUNA_NO_PROJECT_FILTERS", "1")
        .output()
        .unwrap()
}

#[test]
fn lists_unmatched_classes_and_skips_malformed_lines() {
    let claude = "tests/fixtures/sessions/claude-sample.jsonl";
    let out = discover(&[
        "discover",
        "--from",
        "claude",
        "--path",
        claude,
        "--since",
        "all",
        "--min-bytes",
        "1",
        "--json",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let rows = value["commands"].as_array().unwrap();
    let helm = rows
        .iter()
        .find(|row| row["class"] == "helm upgrade")
        .unwrap();
    assert_eq!(helm["calls"], 2);
    assert_eq!(helm["total_bytes"], 124);
    assert_eq!(helm["est_tokens"], 32);
    assert_eq!(helm["p95_bytes"], 62);
    assert_eq!(helm["example"], "helm upgrade …");
    assert!(rows.iter().all(|row| row["class"] != "cargo test"));
    assert!(rows.iter().all(|row| row["class"] != "docker build"));
    assert!(rows
        .iter()
        .all(|row| !row["class"].as_str().unwrap().starts_with("echo")));
    assert!(value["note"]
        .as_str()
        .unwrap()
        .contains("not a provider bill"));

    let codex = discover(&[
        "discover",
        "--from",
        "codex",
        "--path",
        "tests/fixtures/sessions/codex-sample.jsonl",
        "--since",
        "all",
        "--min-bytes",
        "1",
        "--json",
    ]);
    assert_eq!(
        codex.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&codex.stderr)
    );
    let codex_json: serde_json::Value = serde_json::from_slice(&codex.stdout).unwrap();
    let codex_helm = codex_json["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["class"] == "helm upgrade")
        .unwrap();
    assert_eq!(codex_helm["calls"], 2);

    let hidden = discover(&[
        "discover",
        "--path",
        "tests/fixtures/sessions",
        "--since",
        "all",
        "--min-bytes",
        "4096",
        "--json",
    ]);
    assert_eq!(hidden.status.code(), Some(0));
    let hidden_json: serde_json::Value = serde_json::from_slice(&hidden.stdout).unwrap();
    assert!(hidden_json["commands"].as_array().unwrap().is_empty());

    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("changed.jsonl");
    fs::write(&bad, "{\"type\":\"not-a-session\"}\n").unwrap();
    let warn = discover(&[
        "discover",
        "--from",
        "claude",
        "--path",
        bad.to_str().unwrap(),
        "--since",
        "all",
        "--min-bytes",
        "1",
    ]);
    assert_eq!(warn.status.code(), Some(0));
    let err = String::from_utf8_lossy(&warn.stderr);
    assert!(err.contains("0 commands parsed"));
    assert!(err.contains("format changed?"));
}
