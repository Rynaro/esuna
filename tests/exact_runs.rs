use esuna::{
    builtin_filters, parse_filter, present, read_archive, render_body, rewrite, Ctx, Filter,
    PipeKind,
};
use std::process::Command;

fn builtin(id: &str) -> Filter {
    builtin_filters()
        .into_iter()
        .find(|filter| filter.id == id)
        .unwrap()
}

fn records() -> String {
    let mut lines = Vec::new();
    for id in 0..1600 {
        if id == 615 {
            lines.push("error: downstream write failed".to_string());
        }
        if id != 906 {
            lines.push(format!("packet {id:04} / channel 7 ready"));
        }
    }
    lines.join("\r\n")
}

// Expand the displayed grammar independently of the renderer.
fn expand(body: &str, sep: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in body.split(sep) {
        let Some(marker) = line
            .strip_prefix("… [esuna ")
            .and_then(|s| s.strip_suffix(']'))
        else {
            out.push(line.to_string());
            continue;
        };
        let (header, pattern) = marker.split_once(": ").unwrap();
        let count: usize = header
            .split_ascii_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let previous = out.last().unwrap().clone();
        if pattern == "repeat previous line" {
            out.resize(out.len() + count, previous);
            continue;
        }
        let (byte, values) = pattern
            .strip_prefix("decimal at byte offset ")
            .unwrap()
            .split_once(" = ")
            .unwrap();
        let start: usize = byte.parse().unwrap();
        let end = start
            + previous.as_bytes()[start..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
        let (range, width) = values
            .split_once(" zero-padded to ")
            .unwrap_or((values, "0"));
        let width: usize = width.parse().unwrap();
        let (from, to) = range.split_once("..=").unwrap();
        let range = from.parse::<u64>().unwrap()..=to.parse::<u64>().unwrap();
        assert_eq!(range.clone().count(), count);
        for number in range {
            out.push(format!(
                "{}{number:0width$}{}",
                &previous[..start],
                &previous[end..]
            ));
        }
    }
    out.join(sep)
}

#[test]
fn oversized_file_round_trips_with_padding_outliers_gaps_and_crlf() {
    let raw = records();
    let filter = builtin("cat");
    let body = render_body(&filter, &raw, &Ctx::new("bat capture.txt", 0));
    assert!(body.len() < raw.len() / 10);
    assert!(body.contains("zero-padded to 4"));
    for line in [
        "packet 0000 / channel 7 ready",
        "error: downstream write failed",
        "packet 0905 / channel 7 ready",
        "packet 0907 / channel 7 ready",
        "packet 1599 / channel 7 ready",
    ] {
        assert!(body.contains(line), "missing {line}");
    }
    assert_eq!(expand(&body, "\r\n"), raw);
}

fn patch() -> String {
    let mut raw = String::from(
        "diff --git a/queue b/queue\nindex 1234567..2345678 100644\n--- a/queue\n+++ b/queue\n@@ -1,303 +1,303 @@ processing queue\n begin\n",
    );
    for id in 0..300 {
        raw.push_str(&format!("-é worker-{id} deferred\n"));
    }
    raw.push_str("-error: stale endpoint\n+ERROR: permanent endpoint\n");
    for id in 0..300 {
        raw.push_str(&format!("+é worker-{id} scheduled\n"));
    }
    raw.push_str(
        " end\n@@ -500 +500,2 @@ output mode\n unchanged setting\n+write once\n\\ No newline at end of file\ndiff --git a/check b/check\n--- a/check\n+++ b/check\n@@ -1 +1,2 @@\n prior instruction\n+verify the new endpoint\n",
    );
    raw
}

#[test]
fn long_diff_round_trips_mixed_kinds_context_and_multiple_hunks() {
    let raw = patch();
    let body = render_body(&builtin("git-diff"), &raw, &Ctx::new("git diff", 0));
    assert!(body.len() < raw.len() / 10);
    assert!(body.contains("omitted in hunk"));
    assert!(body.contains("-error: stale endpoint\n+ERROR: permanent endpoint\n"));
    assert!(body.contains("\\ No newline at end of file\n"));
    assert_eq!(expand(&body, "\n"), raw);
}

#[test]
fn exact_run_paths_leave_small_failed_piped_custom_and_calibrated_outputs_alone() {
    let raw = records();
    let mut filter = builtin("cat");
    let custom = parse_filter(include_str!("../filters/cat.toml")).unwrap();
    let plain = Ctx::new("cat records", 0);
    let short = "measurement 9\nmeasurement 10\n".repeat(20);
    assert_eq!(render_body(&filter, &short, &plain), short);
    assert!(!render_body(&custom, &raw, &plain).contains("… [esuna "));
    let failed = Ctx::new("cat records", 1);
    assert_eq!(
        render_body(&filter, &raw, &failed),
        render_body(&custom, &raw, &failed)
    );
    for shaper in [PipeKind::Head, PipeKind::Tail, PipeKind::Grep] {
        let piped = Ctx::with_pipe("cat records", 0, shaper);
        assert_eq!(
            render_body(&filter, &raw, &piped),
            render_body(&custom, &raw, &piped)
        );
    }
    for level in [1, 2] {
        filter.loosen = level;
        assert!(!render_body(&filter, &raw, &plain).contains("… [esuna "));
    }

    let diff = builtin("git-diff");
    let custom = parse_filter(include_str!("../filters/git-diff.toml")).unwrap();
    let raw = patch();
    for shaper in [PipeKind::Head, PipeKind::Tail, PipeKind::Grep] {
        let piped = Ctx::with_pipe("git diff", 0, shaper);
        assert_eq!(
            render_body(&diff, &raw, &piped),
            render_body(&custom, &raw, &piped)
        );
    }
    let malformed = raw.replace("@@ -1,303 +1,303 @@", "@@ -1,303 +1,304 @@");
    assert_eq!(
        render_body(&diff, &malformed, &Ctx::new("git diff", 0)),
        render_body(&custom, &malformed, &Ctx::new("git diff", 0)),
    );
    assert!(
        !render_body(&diff, &raw, &Ctx::new("git diff --word-diff=porcelain", 0))
            .contains("… [esuna ")
    );
    assert!(rewrite("git diff | git apply --check", &[diff]).is_none());
}

#[test]
fn exact_repeats_archive_raw_output_and_search_an_omitted_line() {
    let raw = format!(
        "\x1b[31mfirst instruction\x1b[0m\n{}{}last instruction\n",
        "waiting for status from the same endpoint\n".repeat(750),
        (0..800)
            .map(|id| format!("operation {id} checked\n"))
            .collect::<String>(),
    );
    let filter = builtin("cat");
    let ctx = Ctx::new("cat report", 0);
    let body = render_body(&filter, &raw, &ctx);
    assert!(body.contains("repeat previous line"));
    assert!(body.contains("first instruction\n"));
    assert_eq!(
        expand(&body, "\n"),
        raw.replace("\x1b[31m", "").replace("\x1b[0m", "")
    );

    assert_eq!(present(&filter, &raw, &ctx, None).text, raw);
    let dir = tempfile::tempdir().unwrap();
    let shown = present(&filter, &raw, &ctx, Some(dir.path()));
    assert!(shown.text.contains("raw: "));
    assert!(!shown.text.contains("operation 513 checked"));
    let archive = shown.archived.unwrap();
    assert_eq!(read_archive(&archive).unwrap(), raw.as_bytes());
    let hash = shown
        .text
        .lines()
        .find_map(|line| line.strip_prefix("query: esuna query "))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let queried = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .env("ESUNA_RECALL_DIR", dir.path())
        .args(["query", hash, "--regex", "(?m)^operation 513 checked$"])
        .output()
        .unwrap();
    assert!(
        queried.status.success(),
        "{}",
        String::from_utf8_lossy(&queried.stderr)
    );
    assert!(String::from_utf8_lossy(&queried.stdout).contains("operation 513 checked"));
}
