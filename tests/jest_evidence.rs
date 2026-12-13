use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Output};

fn eval(home: &Path, session: &Path, opt_in: bool) -> Output {
    Command::new(env!("CARGO_BIN_EXE_esuna"))
        .args(["eval", session.to_str().unwrap()])
        .env("HOME", home)
        .env("ESUNA_RECALL_DIR", home.join("recall"))
        .env("ESUNA_HISTORY", "0")
        .env("ESUNA_NO_PROJECT_FILTERS", "1")
        .env("ESUNA_CONFIG", home.join("config.toml"))
        .env("ESUNA_JEST_ASSERTIONS", if opt_in { "1" } else { "0" })
        .env_remove("ESUNA_FILTERS")
        .output()
        .unwrap()
}

fn fixture(depth: usize, held_out: bool) -> (String, Vec<Value>) {
    let mut stderr = String::new();
    let mut assertions = Vec::new();
    let cases = if held_out {
        [
            (
                "routing",
                "keeps the selected region",
                "warm coast",
                "cold shore",
                26,
            ),
            (
                "routing",
                "uses the active account",
                "bright sky",
                "dark sky",
                71,
            ),
        ]
    } else {
        [
            (
                "shipping",
                "retains delivery window",
                "monday dawn",
                "tuesday dusk",
                14,
            ),
            (
                "billing",
                "retains payment schedule",
                "friday noon",
                "sunday night",
                26,
            ),
        ]
    };
    for (i, (suite, name, expected, received, line)) in cases.into_iter().enumerate() {
        if !held_out || i == 0 {
            stderr.push_str(&format!("FAIL src/{suite}.test.js\n"));
        }
        let test = format!("  ● {suite} › {name}");
        let expected = format!("-   \"schedule\": \"{expected}\",");
        let received = format!("+   \"schedule\": \"{received}\",");
        let location = format!("      at Object.toEqual (src/{suite}.test.js:{line}:21)");
        stderr.push_str(&format!(
            "{test}\n\n    expect(received).toEqual(expected) // deep equality\n\n- Expected  - 1\n+ Received  + 1\n\n  Object {{\n"
        ));
        for row in 0..depth {
            stderr.push_str(&format!("    \"setting {row:02}\": \"unchanged value\",\n"));
        }
        stderr.push_str(&format!("{expected}\n{received}\n"));
        for row in depth..2 * depth {
            stderr.push_str(&format!("    \"setting {row:02}\": \"unchanged value\",\n"));
        }
        stderr.push_str(&format!("  }}\n\n{location}\n\n"));
        assertions.push(json!({
            "test": test,
            "expected": [expected],
            "received": [received],
            "location": location,
        }));
    }
    for row in 0..18 {
        stderr.push_str(&format!(" src/module{row:02}.js |   100 |   100 |\n"));
    }
    stderr.push_str(
        "Test Suites: 2 failed, 2 total\nTests:       2 failed, 2 total\nRan all test suites.\n",
    );
    (stderr, assertions)
}

fn session(
    home: &Path,
    stderr: &str,
    assertions: &[Value],
    max_bytes: usize,
    recover: bool,
) -> std::path::PathBuf {
    let session = home.join("assertions.json");
    std::fs::write(
        &session,
        json!({
            "name": "jest assertion evidence",
            "calls": [{
                "command": "jest",
                "stderr": stderr,
                "exit": 1,
                "assertion_evidence": {
                    "stream": "stderr",
                    "assertions": assertions,
                    "max_bytes": max_bytes,
                    "recover": recover,
                },
            }]
        })
        .to_string(),
    )
    .unwrap();
    session
}

#[test]
fn opt_in_retains_complete_assertions_without_recovery() {
    for (depth, held_out) in [(8, false), (19, true)] {
        let home = tempfile::tempdir().unwrap();
        let (stderr, assertions) = fixture(depth, held_out);
        let session = session(home.path(), &stderr, &assertions, 1024, false);
        let baseline = eval(home.path(), &session, false);
        let baseline_text = String::from_utf8(baseline.stdout).unwrap();
        assert_eq!(baseline.status.code(), Some(1), "{baseline_text}");
        assert!(baseline_text.contains(" first_view=0/2"), "{baseline_text}");
        let candidate = eval(home.path(), &session, true);
        let candidate_text = String::from_utf8(candidate.stdout).unwrap();
        assert!(candidate.status.success(), "{candidate_text}");
        assert!(
            candidate_text.contains(" first_view=2/2"),
            "{candidate_text}"
        );
        assert!(
            candidate_text.contains("recovery_calls=0"),
            "{candidate_text}"
        );
    }
}

#[test]
fn eval_checks_real_archive_and_rejects_cross_test_association() {
    let home = tempfile::tempdir().unwrap();
    let (stderr, mut assertions) = fixture(8, false);
    let replay = session(home.path(), &stderr, &assertions, 4096, true);
    let recovered = eval(home.path(), &replay, false);
    let output = String::from_utf8(recovered.stdout).unwrap();
    assert!(recovered.status.success(), "{output}");
    assert!(output.contains(" first_view=0/2"), "{output}");
    assert!(output.contains(" after_recovery=2/2"), "{output}");
    assert!(output.contains("recovery_calls=1"), "{output}");

    assertions[0]["received"] = assertions[1]["received"].clone();
    let replay = session(home.path(), &stderr, &assertions, 4096, true);
    let mismatch = eval(home.path(), &replay, true);
    let errors = String::from_utf8(mismatch.stderr).unwrap();
    assert_eq!(mismatch.status.code(), Some(1));
    assert!(errors.contains("does not match the original"), "{errors}");
}

#[test]
fn test_title_cannot_replace_location_or_bypass_cap() {
    let home = tempfile::tempdir().unwrap();
    let (stderr, mut assertions) = fixture(8, false);
    let replay = session(home.path(), &stderr, &assertions, 200, true);
    let capped = eval(home.path(), &replay, false);
    let output = String::from_utf8(capped.stdout).unwrap();
    assert_eq!(capped.status.code(), Some(1), "{output}");
    assert!(output.contains(" first_view=0/2"), "{output}");
    assert!(output.contains(" recovery_calls=0"), "{output}");

    assertions[0]["location"] = assertions[0]["test"].clone();
    let replay = session(home.path(), &stderr, &assertions, 4_096, true);
    let malformed = eval(home.path(), &replay, false);
    let errors = String::from_utf8(malformed.stderr).unwrap();
    assert_eq!(malformed.status.code(), Some(1), "{errors}");
    assert!(errors.contains("does not match the original"), "{errors}");
}

#[test]
fn assertion_evidence_rejects_a_line_shared_by_both_labels() {
    let home = tempfile::tempdir().unwrap();
    let (stderr, mut assertions) = fixture(8, false);
    assertions[0]["received"] = assertions[0]["expected"].clone();
    let replay = session(home.path(), &stderr, &assertions, 4096, false);
    let invalid = eval(home.path(), &replay, true);
    assert_eq!(invalid.status.code(), Some(1));
    let errors = String::from_utf8(invalid.stderr).unwrap();
    assert!(errors.contains("does not match the original"), "{errors}");
}

#[test]
fn built_in_filter_goldens_pass_with_jest_evidence_enabled() {
    let home = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .args(["filters", "test"])
        .env("HOME", home.path())
        .env("ESUNA_CONFIG", home.path().join("config.toml"))
        .env("ESUNA_NO_PROJECT_FILTERS", "1")
        .env("ESUNA_JEST_ASSERTIONS", "1")
        .env_remove("ESUNA_FILTERS")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
