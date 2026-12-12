use esuna::{builtin_filters, present, render_body, run_filter_tests, Ctx};

fn filter(id: &str) -> esuna::Filter {
    builtin_filters()
        .into_iter()
        .find(|filter| filter.id == id)
        .unwrap_or_else(|| panic!("missing filter {id}"))
}

fn split_exit(text: &str) -> (String, i32) {
    match text.rsplit_once("\nEXIT:") {
        Some((body, code)) => (format!("{body}\n"), code.trim().parse().unwrap()),
        None => (text.to_string(), 0),
    }
}

fn body(id: &str, raw: &str, exit_code: i32, command: &str) -> String {
    render_body(&filter(id), raw, &Ctx::new(command, exit_code))
}

#[test]
fn inline_schema_fixtures_pass() {
    let failures = run_filter_tests(&builtin_filters());
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn cargo_test_failure_keeps_the_assertion() {
    let (raw, exit_code) = split_exit(include_str!("fixtures/cargo-test-fail.txt"));
    let out = body("cargo-test", &raw, exit_code, "cargo test");
    assert!(out.contains("assertion `left == right` failed"), "{out}");
    assert!(out.contains("src/lib.rs:4:14"), "{out}");
    assert!(out.contains("test result: FAILED"), "{out}");
    assert!(out.contains("error: test failed"), "{out}");
    assert!(!out.contains("Compiling"), "{out}");
    assert!(!out.contains("... ok"), "{out}");
    assert_eq!(exit_code, 101);
}

#[test]
fn cargo_test_success_keeps_counts() {
    let (raw, exit_code) = split_exit(include_str!("fixtures/cargo-test-ok.txt"));
    let out = body("cargo-test", &raw, exit_code, "cargo test");
    assert_eq!(
        out,
        "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\
         \n\
         test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n"
    );
    assert!(!out.contains("Compiling"));
}

#[test]
fn cargo_build_keeps_the_diagnostic() {
    let (raw, exit_code) = split_exit(include_str!("fixtures/cargo-build-fail.txt"));
    let out = body("compiler", &raw, exit_code, "cargo build");
    assert!(out.contains("error[E0308]: mismatched types"), "{out}");
    assert!(out.contains("src/main.rs:2:18"), "{out}");
    assert!(!out.contains("Compiling"), "{out}");
    assert!(!out.contains("For more information"), "{out}");
}

#[test]
fn go_failure_is_unchanged() {
    let (raw, exit_code) = split_exit(include_str!("fixtures/go-test.txt"));
    let out = body("go-test", &raw, exit_code, "go test");
    assert_eq!(out, raw);
    assert!(out.contains("x_test.go:4: want 2 got 1"));
}

#[test]
fn pytest_failure_keeps_file_line() {
    let (raw, exit_code) = split_exit(include_str!("fixtures/pytest.txt"));
    let out = body("pytest", &raw, exit_code, "pytest");
    assert!(out.contains("assert 1 == 2"), "{out}");
    assert!(out.contains("test_x.py:5: AssertionError"), "{out}");
    assert!(out.contains("FAILED test_x.py::test_bad"), "{out}");
    assert!(!out.contains("[100%]"), "{out}");
    assert!(!out.contains("=== FAILURES ==="), "{out}");
}

#[test]
fn pytest_success_drops_the_progress_line() {
    let raw = include_str!("fixtures/pytest-ok.txt");
    let out = body("pytest", raw, 0, "pytest");
    assert_eq!(out, "1 passed, 1 deselected in 0.00s\n");
}

#[test]
fn node_test_keeps_the_stack() {
    let (raw, exit_code) = split_exit(include_str!("fixtures/node-test.txt"));
    let out = body("node-test", &raw, exit_code, "node --test");
    assert!(out.contains("AssertionError [ERR_ASSERTION]"), "{out}");
    assert!(out.contains("t.test.mjs:4:28"), "{out}");
    assert!(out.contains("ℹ fail 1"), "{out}");
    assert!(!out.contains('✔'), "{out}");
}

#[test]
fn git_status_keeps_untracked_paths() {
    let raw = include_str!("fixtures/git-status.txt");
    let out = body("git-status", raw, 0, "git status");
    assert!(out.contains("modified:   a.txt"), "{out}");
    assert!(out.contains("b.txt"), "{out}");
    assert!(out.contains("Untracked files:"), "{out}");
    assert!(!out.contains("(use "), "{out}");
    assert!(!out.contains("no changes added"), "{out}");
}

#[test]
fn git_status_clean_is_one_line() {
    let raw = include_str!("fixtures/git-status-clean.txt");
    assert_eq!(
        body("git-status", raw, 0, "git status"),
        "git status: clean (master)\n"
    );
}

#[test]
fn git_log_keeps_subject_only() {
    let raw = include_str!("fixtures/git-log.txt");
    let out = body("git-log", raw, 0, "git log");
    assert!(
        out.contains("commit bae695c89721c04929582251517346c5c0b7635b"),
        "{out}"
    );
    assert!(out.contains("init subject"), "{out}");
    assert!(!out.contains("Author:"), "{out}");
    assert!(!out.contains("Co-authored-by"), "{out}");
}

#[test]
fn git_diff_strips_color_and_keeps_the_hunk() {
    let plain = include_str!("fixtures/git-diff.txt");
    let color = include_str!("fixtures/git-diff-color.txt");
    let out = body("git-diff", color, 0, "git diff");
    assert_eq!(out, plain);
    assert!(out.contains("+b"));
}

#[test]
fn rg_strips_color_and_keeps_every_match() {
    let plain = include_str!("fixtures/rg.txt");
    let color = include_str!("fixtures/rg-color.txt");
    assert_eq!(body("grep", color, 0, "rg --line-number alpha"), plain);
}

#[test]
fn lossy_output_points_at_the_original_bytes() {
    let (raw, exit_code) = split_exit(include_str!("fixtures/cargo-test-fail.txt"));
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = Ctx::new("cargo test", exit_code);
    ctx.history_db = Some(dir.path().join("esuna.db"));
    let shown = present(&filter("cargo-test"), &raw, &ctx, Some(dir.path()));
    let pointer = shown
        .text
        .lines()
        .find(|line| line.starts_with("raw: "))
        .expect("pointer");
    assert!(pointer.starts_with("raw: "), "{pointer}");
    assert!(
        pointer.contains(&format!("bytes={}", raw.len())),
        "{pointer}"
    );
    assert!(pointer.contains(&format!("exit={exit_code}")), "{pointer}");
    let path = pointer.split_whitespace().nth(1).unwrap();
    let archived =
        String::from_utf8(esuna::read_archive(std::path::Path::new(path)).unwrap()).unwrap();
    assert_eq!(archived, raw);
    assert!(archived.contains("Compiling"));
}
