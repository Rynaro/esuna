use esuna::budget::{apply, effective, is_error_class, is_must_keep, Budget, DedupMode};
use esuna::eval::split_exit;
use esuna::{builtin_filters, estimate_tokens, present, render_body, Ctx};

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
fn minitest_timing_is_optional_and_assertion_failures_stay_protected() {
    let timing = "Finished in 0.01s, 3.0 runs/s, 3.0 assertions/s.";
    assert!(!is_error_class(timing));
    let failure = "assertion failed: expected \"Ada\", got \"Bob\".";
    assert!(is_error_class(failure));
    assert!(is_must_keep(failure));
    assert!(is_must_keep(
        "3 runs, 3 assertions, 0 failures, 0 errors, 0 skips"
    ));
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

fn short_grep_listing(count: usize) -> String {
    (1..=count)
        .map(|row| {
            format!(
                "a.rs:{row}:{}\n",
                if row == 130 { "target" } else { "match" }
            )
        })
        .collect()
}

#[test]
fn default_grep_preserves_every_match_at_or_under_the_line_cap() {
    let filter = filter("grep");
    let ctx = Ctx::new("rg -n match", 0);
    for count in [180, 200] {
        let raw = short_grep_listing(count);
        assert_eq!(render_body(&filter, &raw, &ctx), raw);
    }
}

#[test]
fn default_grep_skips_marginal_trimming_and_keeps_ansi_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let raw = short_grep_listing(201);
    // Removing color alone saves more than the minimum, but it is lossless.
    let colored = raw.replace("match", "\x1b[1;38;5;228mmatch\x1b[0m");
    let filter = filter("grep");
    let ctx = Ctx::new("rg -n match", 0);
    assert!(render_body(&filter, &raw, &ctx).contains("[41 lines omitted]"));
    let shown = present(&filter, &colored, &ctx, Some(dir.path()));
    assert!(shown.text.contains("a.rs:130:target"));
    assert_eq!(shown.text, raw);
    assert!(shown.archived.is_none());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn default_grep_does_not_archive_when_a_pointer_would_erase_the_required_savings() {
    let dir = tempfile::tempdir().unwrap();
    let payload = "m".repeat(38);
    let raw: String = (1..=201)
        .map(|row| format!("a.rs:{row:03}:{payload}\n"))
        .collect();
    let filter = filter("grep");
    let ctx = Ctx::new("rg -n match", 0);
    let body = render_body(&filter, &raw, &ctx);
    assert!(body.contains("[41 lines omitted]"));
    let baseline = estimate_tokens(&raw);
    let saving = baseline - estimate_tokens(&body);
    assert!(saving >= 250 && saving >= baseline.div_ceil(5));

    let shown = present(&filter, &raw, &ctx, Some(dir.path()));
    assert_eq!(shown.text, raw);
    assert!(shown.archived.is_none());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn default_grep_obeys_the_active_caps_and_preserves_reserved_lines() {
    let mut filter = filter("grep");
    let ctx = Ctx::new("rg -n match", 0);
    filter.loosen = 1;
    let raw = short_grep_listing(350);
    assert_eq!(render_body(&filter, &raw, &ctx), raw);

    let limits = filter.budget.as_mut().unwrap();
    limits.max_bytes = Some(5);
    let reserved = format!("error: {}\n", "e".repeat(400));
    let raw = format!("abcd\n{}\n{reserved}", "b".repeat(50));
    let text = render_body(&filter, &raw, &ctx);
    assert_eq!(text, format!("abcd\n… [1 lines omitted]\n{reserved}"));
}

#[test]
fn default_grep_still_applies_the_per_line_cap_and_dedup_under_the_line_cap() {
    let filter = filter("grep");
    let ctx = Ctx::new("rg -n match", 0);
    let long = "a".repeat(400);
    let raw = format!("{long}\n{}", "other match\n".repeat(3));
    let text = render_body(&filter, &raw, &ctx);
    assert_eq!(
        text,
        format!("{}…[+100 chars]\nother match  (×3)\n", "a".repeat(300))
    );
}

#[test]
fn a_custom_grep_filter_preserves_its_explicit_head_and_tail_budget() {
    let filter = esuna::parse_filter(
        r#"
schema_version = 1
id = "grep"
description = "Use explicit head and tail"
match = '^rg\b'
strategy = "grep"
tool = "rg"
[budget]
max_lines = 200
head = 3
tail = 2
"#,
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    // Choose a tiny enough raw input for the custom output to miss the default
    // savings floor, while leaving enough space for its recall pointer.
    let raw = short_grep_listing(70);
    let shown = present(&filter, &raw, &Ctx::new("rg -n match", 0), Some(dir.path()));
    assert!(shown.text.contains("[65 lines omitted]"));
    assert!(shown.archived.is_some());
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
    let archived = esuna::read_archive(&shown.archived.expect("archive")).unwrap();
    assert_eq!(archived, raw.as_bytes());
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
