use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn command(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_esuna"));
    cmd.current_dir(root)
        .env("ESUNA_DATA_DIR", root.join("history"))
        .env("ESUNA_RECALL_DIR", root)
        .env("ESUNA_CONFIG", root.join("missing.toml"))
        .env("ESUNA_HISTORY", "1")
        .arg("diagnostics");
    cmd
}

fn input(root: &Path, args: &[&str], bytes: &[u8]) -> Output {
    let mut child = command(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    child.wait_with_output().unwrap()
}

fn report(output: &Output, status: i32, cap: usize) -> Value {
    assert_eq!(
        output.status.code(),
        Some(status),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.len() + output.stderr.len() <= cap);
    assert!(output.stderr.is_empty());
    assert!(output.stdout.ends_with(b"\n"));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema"], "esuna.diagnostics.v1");
    report
}

#[test]
fn offline_cargo_keeps_real_compiler_error_and_producer_status() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname='diagnostics-sample'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/main.rs"),
        "fn main() { let _n: u32 = \"wrong\"; }\n",
    )
    .unwrap();

    let cargo = Command::new("cargo")
        .args([
            "check",
            "--offline",
            "--message-format=json",
            "--target-dir",
        ])
        .arg(dir.join("target"))
        .current_dir(dir)
        .output()
        .unwrap();
    assert_eq!(cargo.status.code(), Some(101));
    let out = input(dir, &["--format", "cargo", "-"], &cargo.stdout);
    let result = report(&out, 0, 4000);
    assert_eq!(result["format"], "cargo");
    assert_eq!(result["total"], 1);
    assert_eq!(result["build_success"], false);
    assert_eq!(
        result["diagnostics"],
        json!([{
            "severity": "error", "code": "E0308", "message": "mismatched types",
            "path": "src/main.rs", "line": 1, "column": 27, "count": 1,
        }])
    );
    assert!(!dir.join("history").exists());
}

#[test]
fn cargo_keeps_primary_span_and_prioritizes_errors() {
    let warning = json!({
        "reason": "compiler-message", "message": {
            "level": "warning", "code": null, "message": "unused value", "spans": [
                {"file_name": "aux.rs", "line_start": 1, "column_start": 2, "is_primary": false},
                {"file_name": "main.rs", "line_start": 5, "column_start": 7, "is_primary": true},
            ],
            "rendered": "rendered source excluded from this view",
        },
    });
    let error = json!({
        "reason": "compiler-message", "message": {
            "level": "error: internal compiler error", "code": null,
            "message": "compiler panic", "spans": [],
        },
    });
    let artifact = json!({"reason": "compiler-artifact", "filenames": ["ignored"]});
    let bytes = format!("{warning}\n\r\n{artifact}\r\n{error}\n{warning}");
    let temp = tempfile::tempdir().unwrap();
    let out = input(temp.path(), &["--format", "cargo"], bytes.as_bytes());
    let result = report(&out, 0, 4000);
    assert_eq!(result["total"], 3);
    assert_eq!(result["unique"], 2);
    assert_eq!(
        result["diagnostics"],
        json!([
            {
                "severity": "error", "code": null, "message": "compiler panic", "path": null,
                "line": null, "column": null, "count": 1,
            },
            {
                "severity": "warning", "code": null, "message": "unused value", "path": "main.rs",
                "line": 5, "column": 7, "count": 2,
            },
        ])
    );
}

#[test]
fn ruff_pages_unique_findings_and_keeps_distinct_locations() {
    let fixture = json!([
        {"filename":"é.py","message":"cat\" 🐈","code":"F401","location":{"row":1,"column":3}},
        {"filename":"é.py","message":"cat\" 🐈","code":"F401","location":{"row":1,"column":3}},
        {"filename":"é.py","message":"cat\" 🐈","code":"F401","location":{"row":2,"column":3}},
        {"filename":"b.py","message":"invalid syntax","code":null,"location":{"row":1,"column":1}},
    ]);
    let temp = tempfile::tempdir().unwrap();
    let data = serde_json::to_vec(&fixture).unwrap();
    let complete = report(&input(temp.path(), &["--format", "ruff"], &data), 0, 4000);
    let mut recovered = Vec::new();
    let cap = 275;
    for index in 0..3 {
        let out = input(
            temp.path(),
            &[
                "--format",
                "ruff",
                "--max-bytes",
                "275",
                "--offset",
                &index.to_string(),
            ],
            &data,
        );
        let result = report(&out, if index < 2 { 3 } else { 0 }, cap);
        assert_eq!(result["total"], 4);
        assert_eq!(result["unique"], 3);
        assert_eq!(result["offset"], index);
        assert_eq!(result["returned"], 1);
        assert_eq!(result["omitted"], 2 - index);
        assert_eq!(
            result["next_offset"],
            if index < 2 {
                json!(index + 1)
            } else {
                Value::Null
            }
        );
        recovered.extend(result["diagnostics"].as_array().unwrap().iter().cloned());
    }
    assert_eq!(complete["diagnostics"], json!(recovered));
    assert_eq!(recovered[0]["severity"], "finding");
    assert_eq!(recovered[0]["message"], "cat\" 🐈");
    assert_eq!(recovered[0]["path"], "é.py");
    assert_eq!(recovered[0]["count"], 2);
    assert_eq!(recovered[1]["line"], 2);
    assert_eq!(recovered[1]["count"], 1);
    assert_eq!(recovered[2]["code"], Value::Null);
}

#[test]
fn eslint_reads_gzip_archive_and_prioritizes_errors() {
    let fixture = json!([
        {
            "filePath": "first.js",
            "source": "ignored source",
            "messages": [
                {"severity":1,"ruleId":"no-unused-vars","message":"unused","line":5,"column":6},
                {"severity":2,"ruleId":null,"message":"parse failed","fatal":true},
            ],
            "suppressedMessages": [{"severity":2,"message":"ignored suppressed message"}],
        },
        {
            "filePath": "second.js",
            "messages": [{"severity":2,"ruleId":"no-undef","message":"unknown","line":2,"column":8}],
        }
    ]);
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.join("0123abcd12345678.raw.gz");
    let mut gzip = GzEncoder::new(fs::File::create(&path).unwrap(), Compression::default());
    gzip.write_all(&serde_json::to_vec(&fixture).unwrap())
        .unwrap();
    gzip.finish().unwrap();
    let archive_before = fs::read(&path).unwrap();
    let out = command(dir)
        .args(["--format", "eslint", "--archive", "0123abcd"])
        .output()
        .unwrap();
    let result = report(&out, 0, 4000);
    assert_eq!(result["total"], 3);
    assert_eq!(result["unique"], 3);
    let rows = result["diagnostics"].as_array().unwrap();
    assert_eq!(
        rows[0],
        json!({
            "severity":"error","code":null,"message":"parse failed","path":"first.js",
            "line":null,"column":null,"count":1,
        })
    );
    assert_eq!(rows[1]["path"], "second.js");
    assert_eq!(rows[1]["code"], "no-undef");
    assert_eq!(rows[2]["severity"], "warning");
    assert_eq!(rows[2]["line"], 5);
    assert_eq!(rows[2]["column"], 6);
    assert_eq!(archive_before, fs::read(&path).unwrap());
    assert!(!dir.join("history").exists());
}

#[test]
fn caps_keep_oversized_findings_whole_and_supply_retry_size() {
    let temp = tempfile::tempdir().unwrap();
    let bytes = serde_json::to_vec(&json!([{
        "filename":"check.py","message":"x".repeat(300),"code":"E001","location":{"row":1,"column":1}
    }]))
    .unwrap();
    let capped = input(
        temp.path(),
        &["--format", "ruff", "--max-bytes", "250"],
        &bytes,
    );
    let blocked = report(&capped, 3, 250);
    assert_eq!(blocked["diagnostics"], json!([]));
    assert_eq!(blocked["next_offset"], 0);
    let required = blocked["required_bytes"].as_u64().unwrap();
    let retry = input(
        temp.path(),
        &["--format", "ruff", "--max-bytes", &required.to_string()],
        &bytes,
    );
    assert_eq!(report(&retry, 0, required as usize)["returned"], 1);
    assert_eq!(retry.stdout.len(), required as usize);
    let tiny = input(
        temp.path(),
        &["--format", "ruff", "--max-bytes", "1"],
        &bytes,
    );
    assert_eq!(tiny.status.code(), Some(3));
    assert!(tiny.stdout.is_empty() && tiny.stderr.is_empty());
}

#[test]
fn malformed_or_wrong_shape_report_has_no_partial_output() {
    let temp = tempfile::tempdir().unwrap();
    for (format, data) in [
        (
            "cargo",
            r#"{"reason":"compiler-artifact"}
{"reason":"compiler-message","message":"secret bad payload"}"#,
        ),
        (
            "cargo",
            r#"{"reason":"compiler-message","message":{"level":"unexpected","code":null,"message":"secret bad payload","spans":[]}}"#,
        ),
        (
            "cargo",
            r#"{"reason":"unknown-report","message":"secret bad payload"}"#,
        ),
        (
            "cargo",
            r#"{"reason":"build-finished","success":"secret bad payload"}"#,
        ),
        (
            "ruff",
            r#"[{"filename":"check.py","location":{"row":1,"column":1},"message":"valid"},{"filename":null,"message":"secret bad payload"}]"#,
        ),
        (
            "eslint",
            r#"[{"filePath":"check.js","messages":[{"severity":2,"message":"valid"},{"severity":3,"message":"secret bad payload"}]}]"#,
        ),
    ] {
        let out = input(temp.path(), &["--format", format], data.as_bytes());
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains("secret bad payload"));
    }
    for (format, data) in [("cargo", ""), ("ruff", "[]"), ("eslint", "[]")] {
        let out = input(temp.path(), &["--format", format], data.as_bytes());
        let result = report(&out, 0, 4000);
        assert_eq!(result["total"], 0);
        assert_eq!(result["next_offset"], Value::Null);
        assert_eq!(result["diagnostics"], json!([]));
    }
}

#[test]
fn positional_json_arrays_cannot_stand_in_for_diagnostic_objects() {
    let temp = tempfile::tempdir().unwrap();
    for (format, data) in [
        ("cargo", r#"["build-finished",null,true]"#),
        (
            "cargo",
            r#"{"reason":"compiler-message","message":["error",null,"test",[]]}"#,
        ),
        (
            "cargo",
            r#"{"reason":"compiler-message","message":{"level":"error","code":["E0308"],"message":"test","spans":[]}}"#,
        ),
        (
            "cargo",
            r#"{"reason":"compiler-message","message":{"level":"error","code":null,"message":"test","spans":[["main.rs",1,2,true]]}}"#,
        ),
        ("ruff", r#"[["f.py",{"row":2,"column":3},"X1","hello"]]"#),
        (
            "ruff",
            r#"[{"filename":"f.py","location":[2,3],"code":"X1","message":"hello"}]"#,
        ),
        ("eslint", r#"[["file.js",[]]]"#),
        (
            "eslint",
            r#"[{"filePath":"file.js","messages":[[2,null,"test",null,null]]}]"#,
        ),
    ] {
        let out = input(temp.path(), &["--format", format], data.as_bytes());
        assert_eq!(out.status.code(), Some(1), "{format}: {data}");
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }
}

#[test]
fn ignored_fields_reject_malformed_json_strings_and_excessive_nesting() {
    let temp = tempfile::tempdir().unwrap();
    let cargo = b"{\"reason\":\"build-finished\",\"success\":true,\"unused\":\"\xff\"}";
    let ruff =
        br#"[{"filename":"file.py","location":{"row":1,"column":1},"message":"test","future":"\ud800"}]"#;
    let eslint = format!(
        r#"[{{"filePath":"file.js","messages":[],"ignored":{}0{}}}]"#,
        "[".repeat(128),
        "]".repeat(128)
    );
    for (format, data) in [
        ("cargo", cargo.as_slice()),
        ("ruff", ruff.as_slice()),
        ("eslint", eslint.as_bytes()),
    ] {
        let out = input(temp.path(), &["--format", format], data);
        assert_eq!(out.status.code(), Some(1), "{format}");
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }
}

#[test]
fn cargo_finish_metadata_reports_build_failure_even_without_findings() {
    let temp = tempfile::tempdir().unwrap();
    let data = br#"{"reason":"build-script-executed"}
{"reason":"build-finished","success":false}
"#;
    let out = input(temp.path(), &["--format", "cargo"], data);
    let result = report(&out, 0, 4000);
    assert_eq!(result["build_success"], false);
    assert_eq!(result["diagnostics"], json!([]));
}

#[test]
fn eslint_retries_one_whole_finding_with_shared_large_path() {
    let temp = tempfile::tempdir().unwrap();
    let path = "folder/".repeat(8000) + "file.js";
    let messages: Vec<_> = (1..=40)
        .map(|line| json!({"severity":2,"ruleId":"no-undef","message":"unknown","line":line,"column":4}))
        .collect();
    let data = serde_json::to_vec(&json!([
        {"filePath":path,"messages":messages},
        {"filePath":path,"messages":[messages[0]]},
    ]))
    .unwrap();
    let out = input(temp.path(), &["--format", "eslint"], &data);
    let result = report(&out, 3, 4000);
    assert_eq!(result["total"], 41);
    assert_eq!(result["unique"], 40);
    assert_eq!(result["next_offset"], 0);
    let required = result["required_bytes"].as_u64().unwrap();
    let out = input(
        temp.path(),
        &["--format", "eslint", "--max-bytes", &required.to_string()],
        &data,
    );
    let result = report(&out, 3, required as usize);
    assert_eq!(result["next_offset"], 1);
    assert_eq!(result["returned"], 1);
    assert_eq!(result["diagnostics"][0]["path"], path);
    assert_eq!(result["diagnostics"][0]["count"], 2);
}
