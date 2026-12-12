use esuna::budget::{apply, effective, Budget, DedupMode};
use esuna::eval::split_exit;
use esuna::{builtin_filters, present, render_body, Ctx};

fn filter(id: &str) -> esuna::Filter {
    builtin_filters()
        .into_iter()
        .find(|item| item.id == id)
        .unwrap_or_else(|| panic!("missing {id}"))
}

fn open_budget() -> Budget {
    Budget::default()
}

#[test]
fn empty_single_line_and_missing_newline_stay_put() {
    let budget = open_budget();
    assert_eq!(apply("", &budget, 0), "");
    assert_eq!(apply("only\n", &budget, 1), "only\n");
    assert_eq!(apply("only", &budget, 0), "only");
}

#[test]
fn crlf_and_lossy_utf8_are_unchanged_when_under_the_cap() {
    let budget = open_budget();
    assert_eq!(apply("a\r\nb\r\n", &budget, 0), "a\r\nb\r\n");
    let raw = String::from_utf8_lossy(b"hello\xff\nworld\n").into_owned();
    assert!(raw.contains('\u{FFFD}'));
    assert_eq!(apply(&raw, &budget, 1), raw);
}

#[test]
fn one_line_over_the_cap_inserts_a_single_marker() {
    let budget = Budget {
        max_lines: Some(2),
        head: Some(1),
        tail: Some(1),
        ..Budget::default()
    };
    assert_eq!(
        apply("a\nb\nc\n", &budget, 0),
        "a\n\u{2026} [1 lines omitted]\nc\n"
    );
}

#[test]
fn reserved_lines_and_context_survive_when_they_exceed_the_cap() {
    let budget = Budget {
        max_lines: Some(1),
        context: Some(1),
        head: Some(0),
        tail: Some(0),
        ..Budget::default()
    };
    let raw = "plain\nerror: boom\nplain2\n";
    assert_eq!(apply(raw, &budget, 1), raw);
}

#[test]
fn byte_cap_stops_a_non_reserved_line() {
    let budget = Budget {
        max_lines: Some(10),
        max_bytes: Some(1),
        head: Some(10),
        tail: Some(0),
        ..Budget::default()
    };
    assert_eq!(
        apply("ab\nxy\n", &budget, 0),
        "\u{2026} [2 lines omitted]\n"
    );
}

#[test]
fn consecutive_dedup_folds_a_run_and_stops_at_a_different_line() {
    let budget = Budget {
        dedup: Some(DedupMode::Consecutive),
        dedup_min: Some(3),
        ..Budget::default()
    };
    let line = "warning: unused variable: x";
    let raw = format!("{line}\n").repeat(40);
    assert_eq!(apply(&raw, &budget, 0), format!("{line}  (\u{00d7}40)\n"));

    let mut split = String::new();
    for _ in 0..3 {
        split.push_str("warning: unused variable: x\n");
    }
    split.push_str("other\n");
    for _ in 0..3 {
        split.push_str("warning: unused variable: x\n");
    }
    assert_eq!(
        apply(&split, &budget, 0),
        "warning: unused variable: x  (\u{00d7}3)\nother\nwarning: unused variable: x  (\u{00d7}3)\n"
    );
}

#[test]
fn global_dedup_folds_across_a_different_line() {
    let budget = Budget {
        dedup: Some(DedupMode::Global),
        dedup_min: Some(3),
        ..Budget::default()
    };
    assert_eq!(
        apply("a\nb\na\nb\na\nb\n", &budget, 0),
        "a  (\u{00d7}3)\nb  (\u{00d7}3)\n"
    );
}

#[test]
fn max_line_len_does_not_truncate_a_reserved_line() {
    let long = format!("{} src/a.rs:10:5", "a".repeat(2000));
    let raw = format!("{long}\n");
    let budget = Budget {
        max_lines: Some(1),
        max_line_len: Some(40),
        head: Some(0),
        tail: Some(0),
        ..Budget::default()
    };
    assert_eq!(apply(&raw, &budget, 1), raw);

    let plain = Budget {
        max_lines: Some(10),
        max_line_len: Some(4),
        head: Some(10),
        ..Budget::default()
    };
    assert_eq!(apply("abcdefghij\n", &plain, 0), "abcd\u{2026}[+6 chars]\n");
}

#[test]
fn a_failing_body_over_the_cap_keeps_every_error_line() {
    let budget = effective("compiler", None, 0).expect("compiler budget");
    assert_eq!(budget.max_lines, Some(400));
    let loosened = effective("compiler", None, 1).expect("loosened compiler budget");
    assert_eq!(loosened.max_lines, Some(800));
    assert_eq!(loosened.head, Some(120));
    assert_eq!(loosened.tail, Some(160));
    let mut raw = String::new();
    for index in 0..600 {
        raw.push_str(&format!("error: boom {index}\n"));
    }
    let out = apply(&raw, &budget, 1);
    assert_eq!(out.lines().count(), 600);
    assert!(!out.contains("omitted"));
}

#[test]
fn blank_separators_in_a_failure_are_not_folded() {
    let (raw, exit_code) = split_exit(include_str!("fixtures/cargo-test-fail.txt"));
    let out = render_body(
        &filter("cargo-test"),
        &raw,
        &Ctx::new("cargo test", exit_code),
    );
    assert!(!out.contains("(\u{00d7}"), "{out}");
    assert!(out.contains("\n\nfailures:\n"), "{out}");
}

#[test]
fn a_passing_run_of_ok_lines_still_shrinks() {
    let mut raw = String::new();
    for index in 0..5000 {
        raw.push_str(&format!("test mod::ok_{index} ... ok\n"));
    }
    raw.push_str(
        "test result: ok. 5000 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
    );
    let out = render_body(&filter("cargo-test"), &raw, &Ctx::new("cargo test", 0));
    assert!(out.contains("test result: ok"), "{out}");
    assert!(!out.contains("mod::ok_"), "{out}");
    assert!(out.lines().count() < 10, "{}", out.lines().count());
}

#[test]
fn small_diff_and_grep_fixtures_stay_byte_identical() {
    let plain = include_str!("fixtures/git-diff.txt");
    let color = include_str!("fixtures/git-diff-color.txt");
    assert_eq!(
        render_body(&filter("git-diff"), plain, &Ctx::new("git diff", 0)),
        plain
    );
    assert_eq!(
        render_body(&filter("git-diff"), color, &Ctx::new("git diff", 0)),
        plain
    );
    let rg = include_str!("fixtures/rg.txt");
    let rg_color = include_str!("fixtures/rg-color.txt");
    assert_eq!(
        render_body(&filter("grep"), rg_color, &Ctx::new("rg", 0)),
        rg
    );
}

#[test]
fn a_large_grep_listing_keeps_head_tail_and_a_pointer() {
    let (raw, exit_code) = split_exit(include_str!("fixtures/grep-large.txt"));
    assert_eq!(raw.lines().count(), 5000);
    let dir = tempfile::tempdir().unwrap();
    let shown = present(
        &filter("grep"),
        &raw,
        &Ctx::new("rg -n -H fn big.rs", exit_code),
        Some(dir.path()),
    );
    let body: Vec<&str> = shown
        .text
        .lines()
        .filter(|line| !line.starts_with("raw: "))
        .collect();
    assert!(
        body.iter().any(|line| line.contains("lines omitted")),
        "{body:?}"
    );
    assert!(body.len() <= 210, "{}", body.len());
    let lines: Vec<&str> = raw.lines().collect();
    for line in lines.iter().take(120) {
        assert!(body.contains(line), "missing head {line}");
    }
    for line in lines.iter().rev().take(40) {
        assert!(body.contains(line), "missing tail {line}");
    }
    let pointer = shown
        .text
        .lines()
        .rev()
        .find(|line| line.starts_with("raw: "))
        .expect("pointer");
    assert!(
        pointer.contains(&format!("bytes={}", raw.len())),
        "{pointer}"
    );
    assert!(
        pointer.contains(&format!("lines={}", raw.lines().count())),
        "{pointer}"
    );
}

#[test]
fn a_large_diff_keeps_headers_and_marks_omitted_hunks() {
    let (raw, exit_code) = split_exit(include_str!("fixtures/git-diff-large.txt"));
    let out = render_body(&filter("git-diff"), &raw, &Ctx::new("git diff", exit_code));
    for line in raw.lines() {
        if line.starts_with("diff --git") || line.starts_with("@@") {
            assert!(out.contains(line), "missing {line}");
        }
    }
    assert_eq!(out.matches("diff --git").count(), 3);
    assert!(out.contains("omitted in hunk"), "{out}");
    assert_ne!(out, raw);
}

#[test]
fn repeated_cargo_warnings_fold_globally() {
    let (raw, exit_code) = split_exit(include_str!("fixtures/cargo-build-repeat-warnings.txt"));
    let out = render_body(
        &filter("compiler"),
        &raw,
        &Ctx::new("cargo build", exit_code),
    );
    assert!(
        out.contains("warning: unused variable: `x`  (\u{00d7}"),
        "{out}"
    );
    assert!(out.lines().count() < raw.lines().count());
    assert!(!out.contains("Compiling"), "{out}");
}
