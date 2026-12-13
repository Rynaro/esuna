use flate2::{write::GzEncoder, Compression};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use tempfile::tempdir;

fn run(root: &Path, args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .arg("records")
        .args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("ESUNA_DATA_DIR", root.join("data"))
        .env("ESUNA_RECALL_DIR", root)
        .env("ESUNA_HISTORY", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let send = stdin.write_all(input);
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    if output.status.success() {
        send.unwrap();
    }
    output
}

fn parse(output: &Output, status: i32, cap: usize) -> Value {
    assert_eq!(output.status.code(), Some(status), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert!(output.stdout.ends_with(b"\n"));
    assert!(output.stdout.len() <= cap, "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn selects_nested_json_rows_and_distinguishes_missing_from_null() {
    let work = tempdir().unwrap();
    let input = br#"{"items":[
        {"a/b":{"~x":null},"items":[42]},
        {"a/b":{},"items":[43]},
        {"a/b":{"~x":"null"},"items":[44]},
        {"a/b":{"~x":null},"items":[45],"extra":true},
        {"a/b":{"~x":null},"items":[46],"extra":false}
    ]}"#;
    let result = run(
        work.path(),
        &[
            "--at",
            "/items",
            "--where",
            "/a~1b/~0x",
            "null",
            "--select",
            "/a~1b/~0x",
            "--select",
            "/items/0",
            "--select",
            "/items/00",
            "--select",
            "/extra",
        ],
        input,
    );
    assert_eq!(
        parse(&result, 0, 4000),
        json!({
            "schema":"esuna.records.v1", "total":5, "matched":3, "offset":0,
            "returned":3, "omitted":0, "next_offset":null,
            "rows":[
                {"index":0,"fields":{"/a~1b/~0x":null,"/items/0":42}},
                {"index":3,"fields":{"/a~1b/~0x":null,"/items/0":45,"/extra":true}},
                {"index":4,"fields":{"/a~1b/~0x":null,"/items/0":46,"/extra":false}}
            ]
        })
    );
    let result = run(
        work.path(),
        &[
            "--at",
            "/items",
            "--where",
            "/items/0",
            "4.4e1",
            "--where",
            "/a~1b/~0x",
            "\"null\"",
        ],
        input,
    );
    assert_eq!(parse(&result, 0, 4000)["rows"][0]["index"], 2);
}

#[test]
fn jsonl_keeps_source_order_and_precise_numeric_tokens() {
    let work = tempdir().unwrap();
    let input = br#"
      {"number":1844674407370955161707,"meta":{"x":"\u0061","v":1.00}}
      {"number":"1844674407370955161707"}
      {"number":1844674407370955161708}
      {"number":1844674407370955161707.0,"meta":{"v":1e0,"x":"a"}}"#;
    let result = run(
        work.path(),
        &[
            "--format",
            "jsonl",
            "--where",
            "/number",
            "1844674407370955161707",
            "--where",
            "/meta",
            r#"{"x":"a","v":1}"#,
            "--select",
            "/number",
        ],
        input,
    );
    let report = parse(&result, 0, 4000);
    assert_eq!(report["total"], 4);
    assert_eq!(report["matched"], 2);
    assert_eq!(report["rows"][0]["index"], 0);
    assert_eq!(report["rows"][1]["index"], 3);
    let output = String::from_utf8(result.stdout).unwrap();
    assert!(output.contains(r#""/number":1844674407370955161707}"#));
    assert!(output.contains(r#""/number":1844674407370955161707.0}"#));
}

#[test]
fn advances_matching_offsets_and_preserves_whole_rows_at_every_cap() {
    let work = tempdir().unwrap();
    let row = "π".repeat(45);
    let input = serde_json::to_vec(&json!([row, null, row, 7, row])).unwrap();
    let mut reported_required = None;
    for cap in [0, 1, 80, 135, 165, 222, 240, 420, 500, 1000] {
        let result = run(work.path(), &["--max-bytes", &cap.to_string()], &input);
        assert!(result.stderr.is_empty() && result.stdout.len() <= cap);
        if result.stdout.is_empty() {
            assert_eq!(result.status.code(), Some(3));
            continue;
        }
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let returned = report["returned"].as_u64().unwrap();
        assert_eq!(report["omitted"].as_u64(), Some(5 - returned));
        assert_eq!(report["rows"].as_array().unwrap().len() as u64, returned);
        if returned < 5 {
            assert_eq!(report["next_offset"], returned);
            assert_eq!(result.status.code(), Some(3));
        } else {
            assert!(report["next_offset"].is_null());
            assert_eq!(result.status.code(), Some(0));
        }
        if let Some(hint) = report["required_bytes"].as_u64() {
            reported_required = Some(hint);
            let retry = run(work.path(), &["--max-bytes", &hint.to_string()], &input);
            let report: Value = serde_json::from_slice(&retry.stdout).unwrap();
            assert!(report["returned"].as_u64().unwrap() > 0);
            assert_eq!(report["rows"][0]["value"], row);
        }
    }
    assert!(reported_required.is_some());

    let mut offset = 0;
    let mut indices = Vec::new();
    loop {
        let result = run(
            work.path(),
            &[
                "--max-bytes",
                "245",
                "--offset",
                &offset.to_string(),
                "--where",
                "",
                &json!(row).to_string(),
            ],
            &input,
        );
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["matched"], 3);
        let rows = report["rows"].as_array().unwrap();
        assert!(!rows.is_empty());
        for record in rows {
            assert_eq!(record["value"], row);
            indices.push(record["index"].as_u64().unwrap());
        }
        if let Some(next) = report["next_offset"].as_u64() {
            assert_eq!(result.status.code(), Some(3));
            assert!(next > offset && next <= 3);
            offset = next;
        } else {
            assert_eq!(result.status.code(), Some(0));
            break;
        }
    }
    assert_eq!(indices, [0, 2, 4]);
}

#[test]
fn rejects_entire_invalid_input_even_when_an_earlier_page_would_fit() {
    let work = tempdir().unwrap();
    for (args, input, message) in [
        (
            &["--format", "jsonl", "--max-bytes", "0"][..],
            &b"{\"ok\":1}\n{\"broken\":"[..],
            "line 2",
        ),
        (&["--select", "/a~2"][..], &b"{}"[..], "escape"),
        (
            &["--at", "/items"][..],
            &b"{\"items\":null}"[..],
            "resolve to a JSON array",
        ),
        (
            &["--where", "", "nullx"][..],
            &b"null"[..],
            "invalid JSON value",
        ),
        (&[][..], &b"\"\xff\""[..], "UTF-8"),
        (&[][..], &br#""\ud800""#[..], "invalid JSON input"),
        (
            &["--select", "/key"][..],
            &br#"{"key":"first","\u006bey":"second"}"#[..],
            "duplicate member",
        ),
        (
            &["--select", "/key", "--max-bytes", "150"][..],
            &br#"[{"key":"first"},{"key":"second"},{"key":0,"\u006bey":1}]"#[..],
            "duplicate member",
        ),
        (
            &["--where", "/nested", r#"{"key":1,"key":2}"#][..],
            &br#"{"nested":{"key":1,"key":2}}"#[..],
            "duplicate member",
        ),
        (&["--archive", "abc", "-"][..], &b"{}"[..], "either a file"),
        (
            &["--format", "jsonl", "--at", ""][..],
            &b"[]"[..],
            "requires --format json",
        ),
    ] {
        let result = run(work.path(), args, input);
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(result.stdout.is_empty(), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(message),
            "{result:?}"
        );
    }
}

#[test]
fn opens_files_or_compressed_archives_without_history_side_effects() {
    let work = tempdir().unwrap();
    let source = b"{\"id\":\"a\"}\r\n{\"id\":\"b\"}";
    let filename = "0123456789abcdef.raw.gz";
    fs::write(work.path().join("records.jsonl"), source).unwrap();
    let path = work.path().join(filename);
    let mut gzip = GzEncoder::new(File::create(&path).unwrap(), Compression::default());
    gzip.write_all(b"{\"id\":\"a\"}\r\n").unwrap();
    let file = gzip.finish().unwrap();
    let mut gzip = GzEncoder::new(file, Compression::default());
    gzip.write_all(b"{\"id\":\"b\"}").unwrap();
    gzip.finish().unwrap();
    let before = fs::read(&path).unwrap();
    let file = run(work.path(), &["records.jsonl", "--format", "jsonl"], b"");
    let archive = run(
        work.path(),
        &["--archive", "01234567", "--format", "jsonl"],
        b"",
    );
    assert_eq!(parse(&file, 0, 4000), parse(&archive, 0, 4000));
    assert_eq!(before, fs::read(&path).unwrap());
    assert!(!work.path().join("data").exists());

    let mut malformed = before;
    malformed.extend_from_slice(b"corrupt trailing bytes");
    fs::write(&path, malformed).unwrap();
    let invalid = run(
        work.path(),
        &["--archive", "01234567", "--format", "jsonl"],
        b"",
    );
    assert_eq!(invalid.status.code(), Some(1));
    assert!(invalid.stdout.is_empty());
    assert!(!invalid.stderr.is_empty());
}

#[test]
fn rejects_input_past_the_decoded_size_limit() {
    let work = tempdir().unwrap();
    let path = work.path().join("0123456789abcdef.raw.gz");
    let mut gzip = GzEncoder::new(File::create(path).unwrap(), Compression::fast());
    let block = vec![b' '; 1024 * 1024];
    for _ in 0..16 {
        gzip.write_all(&block).unwrap();
    }
    let file = gzip.finish().unwrap();
    let mut gzip = GzEncoder::new(file, Compression::fast());
    for _ in 0..16 {
        gzip.write_all(&block).unwrap();
    }
    gzip.write_all(b"0").unwrap();
    gzip.finish().unwrap();
    let result = run(work.path(), &["--archive", "01234567"], b"");
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("32 MiB"));
}

#[test]
fn oversized_overlapping_fields_report_the_exact_retry_budget() {
    let work = tempdir().unwrap();
    let leaf = " escaped \" quote \\ slash \n and π ".repeat(512);
    let mut input = json!(leaf);
    let indices = 12;
    for _ in 0..indices {
        input = json!({"n":input});
    }
    let text = serde_json::to_vec_pretty(&input).unwrap();
    let paths: Vec<_> = (0..=indices).map(|depth| "/n".repeat(depth)).collect();
    let mut args: Vec<_> = paths.iter().flat_map(|path| ["--select", path]).collect();
    args.extend(["--max-bytes", "4000"]);
    let limited = run(work.path(), &args, &text);
    let truncated = parse(&limited, 3, 4000);
    assert_eq!(truncated["returned"], 0);
    assert_eq!(truncated["next_offset"], 0);
    assert_eq!(truncated["rows"], json!([]));

    let required = truncated["required_bytes"].as_u64().unwrap() as usize;
    assert!(required > text.len() * 10);
    args.pop();
    let exact = required.to_string();
    args.push(&exact);
    // Feed the large result through the normal pipe while the child writes it.
    let retry = run(work.path(), &args, &text);
    assert_eq!(retry.stdout.len(), required);
    let complete = parse(&retry, 0, required);
    assert_eq!(complete["rows"][0]["fields"][paths.last().unwrap()], leaf);
    assert_eq!(complete["rows"][0]["fields"][""], input);
}
