use esuna::{
    apply, builtin_filters, parse_filter, present, read_archive, render_body, Ctx, Fidelity,
    PipeKind,
};

fn v2(body: &str) -> String {
    format!(
        "\
schema_version = 2
id = \"sample\"
description = \"sample filter\"
match = '^sample\\b'
tool = \"sample\"
{body}"
    )
}

fn must_err(toml: &str) -> String {
    match parse_filter(toml) {
        Err(err) => err,
        Ok(_) => panic!("expected a parse error"),
    }
}

fn applied(toml: &str, input: &str, exit_code: i32) -> (String, Fidelity) {
    let filter = parse_filter(toml).unwrap_or_else(|err| panic!("{err}"));
    let candidate = apply(&filter, input, &Ctx::new("sample", exit_code));
    (candidate.text, candidate.fidelity)
}

#[test]
fn each_stage_handles_empty_input_bare_lines_and_crlf() {
    let cases = [
        (
            "[[stage]]\nkind = \"strip_ansi\"\n",
            "\u{1b}[31mred\u{1b}[0m",
            "red",
        ),
        (
            "[[stage]]\nkind = \"replace\"\npattern = 'a+'\nwith = 'b'\n",
            "aaa",
            "b",
        ),
        (
            "[[stage]]\nkind = \"replace\"\npattern = 'a+'\nwith = 'b'\n",
            "aaa\r\nccc\r\n",
            "b\r\nccc\r\n",
        ),
        (
            "[[stage]]\nkind = \"drop\"\npatterns = ['^noise']\n",
            "noise\r\nkeep\r\n",
            "keep\r\n",
        ),
        (
            "[[stage]]\nkind = \"drop\"\npatterns = ['^noise']\n",
            "keep",
            "keep",
        ),
        (
            "[[stage]]\nkind = \"keep\"\npatterns = ['^keep']\n",
            "keep\r\ndrop\r\n",
            "keep\r\n",
        ),
        (
            "[[stage]]\nkind = \"dedup\"\nmode = \"consecutive\"\nmin = 3\n",
            "a\r\na\r\na\r\n",
            "a  (\u{00d7}3)\r\n",
        ),
        (
            "[[stage]]\nkind = \"budget\"\nmax_lines = 1\nhead = 1\ntail = 0\n",
            "a\nb\n",
            "a\n\u{2026} [1 lines omitted]\n",
        ),
        (
            "[[stage]]\nkind = \"strategy\"\nname = \"pkg\"\n",
            "npm timing\nadded 1 package",
            "added 1 package\n",
        ),
        (
            "[[stage]]\nkind = \"context_trim\"\n",
            "@@ -1 +1 @@\n a\n+b",
            "@@ -1 +1 @@\n a\n+b",
        ),
        ("[[stage]]\nkind = \"group_paths\"\n", "a/1", "a/1"),
    ];
    for (stage, input, expected) in cases {
        let toml = v2(stage);
        let empty = applied(&toml, "", 0).0;
        if stage.contains("strategy") {
            assert_eq!(empty, "sample: ok\n", "{stage}");
        } else {
            assert_eq!(empty, "", "{stage}");
        }
        assert_eq!(applied(&toml, input, 0).0, expected, "{stage} {input:?}");
    }
}

#[test]
fn short_circuit_stays_off_on_failure_unless_opted_in() {
    let stage = "\
[[stage]]
kind = \"short_circuit\"
when = 'ok (\\w+)'
unless = 'warn'
emit = \"done {0}\"
";
    let toml = v2(stage);
    assert_eq!(applied(&toml, "ok yes\n", 0).0, "done yes\n");
    assert_eq!(applied(&toml, "ok yes\n", 1).0, "ok yes\n");
    assert_eq!(applied(&toml, "ok yes\nwarn\n", 0).0, "ok yes\nwarn\n");

    let forced = "\
allow_failure_short_circuit = true
[[stage]]
kind = \"short_circuit\"
when = 'ok (\\w+)'
emit = \"done {0}\"
exit = 1
";
    assert_eq!(applied(&v2(forced), "ok yes\n", 1).0, "done yes\n");

    let blocked = "\
[[stage]]
kind = \"short_circuit\"
when = 'ok (\\w+)'
emit = \"done {0}\"
exit = 1
";
    assert_eq!(applied(&v2(blocked), "ok yes\n", 1).0, "ok yes\n");
}

#[test]
fn keep_and_drop_and_replace_cannot_remove_a_must_keep_line_on_failure() {
    let keep = v2("[[stage]]\nkind = \"keep\"\npatterns = ['^KEEP']\n");
    let kept = applied(&keep, "error: boom\nnoise\n", 1).0;
    assert!(kept.contains("error: boom"), "{kept}");
    assert!(!kept.contains("noise"), "{kept}");

    let drop = v2("[[stage]]\nkind = \"drop\"\npatterns = ['error']\n");
    let dropped = applied(&drop, "error: boom\nplain\n", 1).0;
    assert!(dropped.contains("error: boom"), "{dropped}");
    assert!(dropped.contains("plain"), "{dropped}");

    let replace = v2("[[stage]]\nkind = \"replace\"\npattern = 'error'\nwith = 'note'\n");
    assert_eq!(applied(&replace, "error: boom\n", 1).0, "error: boom\n");
    assert_eq!(applied(&replace, "error: boom\n", 0).0, "note: boom\n");
}

#[test]
fn fidelity_is_lossless_only_for_ansi_stripping() {
    let ansi = v2("[[stage]]\nkind = \"strip_ansi\"\n");
    let (text, fidelity) = applied(&ansi, "\u{1b}[31mred\u{1b}[0m\n", 0);
    assert_eq!(text, "red\n");
    assert_eq!(fidelity, Fidelity::Lossless);

    let drop = v2("[[stage]]\nkind = \"drop\"\npatterns = ['^noise']\n");
    let (text, fidelity) = applied(&drop, "noise\nkeep\n", 0);
    assert_eq!(text, "keep\n");
    assert_eq!(fidelity, Fidelity::Lossy);

    let (same, fidelity) = applied(&drop, "keep\n", 0);
    assert_eq!(same, "keep\n");
    assert_eq!(fidelity, Fidelity::Lossless);
}

#[test]
fn strip_ansi_only_filters_may_feed_a_pipe() {
    let only = parse_filter(&v2("[[stage]]\nkind = \"strip_ansi\"\n")).unwrap();
    assert!(only.pipe_lossless_only());
    assert!(only.stages.len() == 1);
    let both = parse_filter(&v2(
        "[[stage]]\nkind = \"strip_ansi\"\n[[stage]]\nkind = \"drop\"\npatterns = ['^x']\n",
    ))
    .unwrap();
    assert!(!both.pipe_lossless_only());
}

#[test]
fn unknown_stage_and_unknown_key_are_parse_errors() {
    let kinds = ["not-a-stage"];
    for kind in kinds {
        let err = must_err(&v2(&format!("[[stage]]\nkind = \"{kind}\"\n")));
        assert!(err.contains(kind), "{err}");
    }
    let err = must_err(&v2(
        "[[stage]]\nkind = \"drop\"\npatterns = ['^x']\nnope = true\n",
    ));
    assert!(err.contains("nope"), "{err}");
    let err = must_err(&v2(
        "strategy = \"pkg\"\n[[stage]]\nkind = \"strip_ansi\"\n",
    ));
    assert!(err.contains("strategy"), "{err}");
}

#[test]
fn schema_v1_stays_on_the_strategy_path() {
    let text = include_str!("../filters/cargo-test.toml");
    let filter = parse_filter(text).unwrap();
    assert!(filter.stages.is_empty());
    assert_eq!(filter.strategy, "rust-test");
    let input = "test passes ... ok\ntest fails ... FAILED\nthread 'fails' panicked at src/lib.rs:4:14:\nassertion `left == right` failed\n";
    assert_eq!(
        render_body(&filter, input, &Ctx::new("cargo test", 101)),
        "test fails ... FAILED\nthread 'fails' panicked at src/lib.rs:4:14:\nassertion `left == right` failed\n"
    );
}

#[test]
fn pkg_schema_2_matches_the_rust_pkg_path_on_its_fixture() {
    let v1 = "\
schema_version = 1
id = \"pkg\"
description = \"Drop package-install timing. Keep errors and the final summary.\"
match = '^(?:npm\\s+(?:install|ci|i)|pnpm\\s+(?:install|i)|yarn\\s+install|cargo\\s+fetch)\\b'
strategy = \"pkg\"
tool = \"npm install\"
";
    let old = parse_filter(v1).unwrap();
    let new = parse_filter(include_str!("../filters/pkg.toml")).unwrap();
    assert!(new.stages.len() >= 2);
    assert!(new.strategy.is_empty());
    let samples = [
        (
            "npm timing idealTree\nnpm error code E404\nadded 1 package\n",
            1,
        ),
        ("npm http fetch\nnpm notice created\nadded 2 packages\n", 0),
        ("reify: foo\nadded 1 package\n", 0),
    ];
    for (input, exit_code) in samples {
        let ctx = Ctx::new("npm install", exit_code);
        assert_eq!(
            render_body(&old, input, &ctx),
            render_body(&new, input, &ctx),
            "{input:?}"
        );
    }
}

#[test]
fn stage_limits_are_rejected() {
    let long = "a".repeat(2001);
    let err = must_err(&v2(&format!(
        "[[stage]]\nkind = \"drop\"\npatterns = ['{long}']\n"
    )));
    assert!(err.contains("2000"), "{err}");

    let mut patterns = String::new();
    for index in 0..65 {
        patterns.push_str(&format!("'^{index}', "));
    }
    let err = must_err(&v2(&format!(
        "[[stage]]\nkind = \"drop\"\npatterns = [{patterns}]\n"
    )));
    assert!(err.contains("64"), "{err}");

    let mut stages = String::new();
    for _ in 0..33 {
        stages.push_str("[[stage]]\nkind = \"strip_ansi\"\n");
    }
    let err = must_err(&v2(&stages));
    assert!(err.contains("32"), "{err}");
}

#[test]
fn builtins_never_allow_failure_short_circuit() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("filters");
    let mut seen = 0;
    for entry in std::fs::read_dir(&root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().map(|ext| ext == "toml") != Some(true) {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("allow_failure_short_circuit"),
            "{} sets allow_failure_short_circuit",
            path.display()
        );
        let filter = parse_filter(&text).unwrap();
        assert!(!filter.allow_failure_short_circuit);
        seen += 1;
    }
    assert!(seen >= 16);
}

#[test]
fn context_trim_keeps_short_diffs_and_protected_lines() {
    let stage = "[[stage]]\nkind = \"context_trim\"\nkeep_context = 1\nmin_lines = 4\n";
    let short = "diff --git a/a b/a\n@@ -1 +1 @@\n context\n+added\n";
    assert_eq!(applied(&v2(stage), short, 0).0, short);

    let mut long = String::from(
        "diff --git a/a b/a\nindex 1111111..2222222 100644\n--- a/a\n+++ b/a\n@@ -1,8 +1,9 @@\n",
    );
    for index in 0..6 {
        long.push_str(&format!(" far-{index}\n"));
    }
    long.push_str("+added\n-removed\n");
    for index in 0..4 {
        long.push_str(&format!(" after-{index}\n"));
    }
    long.push_str("\\ No newline at end of file\n");
    let (out, fidelity) = applied(&v2(stage), &long, 0);
    assert_eq!(fidelity, Fidelity::Lossy);
    assert!(
        out.contains(" far-5\n+added\n-removed\n after-0\n"),
        "{out}"
    );
    assert!(out.contains("\\ No newline at end of file"), "{out}");
    assert!(!out.contains("far-0"), "{out}");
    assert!(!out.contains("after-3"), "{out}");
    for line in long.lines() {
        let protected = line.starts_with("diff --git")
            || line.starts_with("index ")
            || line.starts_with("---")
            || line.starts_with("+++")
            || line.starts_with("@@")
            || line.starts_with('+')
            || line.starts_with('-')
            || line.starts_with("\\ No newline");
        if protected {
            assert!(out.lines().any(|item| item == line), "{line}");
        }
    }
    let crlf = "@@ -1 +1 @@\r\n far\r\n+x\r\n";
    assert_eq!(applied(&v2(stage), crlf, 0).0, crlf);
}

#[test]
fn context_trim_does_not_run_for_grep() {
    let toml = v2("[[stage]]\nkind = \"context_trim\"\nmin_lines = 1\nkeep_context = 0\n");
    let filter = parse_filter(&toml).unwrap();
    let raw = "@@ -1,4 +1,4 @@\n a\n b\n+c\n d\n";
    let ctx = Ctx::with_pipe("git diff", 0, PipeKind::Grep);
    assert_eq!(apply(&filter, raw, &ctx).text, raw);
    let trimmed = apply(&filter, raw, &Ctx::new("git diff", 0)).text;
    assert!(!trimmed.contains(" a\n"));
    assert!(trimmed.contains("+c\n"));
}

#[test]
fn group_paths_is_stable_and_needs_three() {
    let stage = v2("[[stage]]\nkind = \"group_paths\"\nmin_lines = 0\n");
    assert_eq!(
        applied(&stage, "a/1\na/2\nb/1\nb/2\nb/3\n", 0).0,
        "a/1\na/2\nb/ (3): 1, 2, 3\n"
    );
    assert_eq!(
        applied(&stage, "b/1\na/1\na/2\na/3\nb/2\n", 0).0,
        "b/1\na/ (3): 1, 2, 3\nb/2\n"
    );
    let crlf = "a/1\r\na/2\r\na/3\r\n";
    assert_eq!(applied(&stage, crlf, 0).0, "a/ (3): 1, 2, 3\r\n");
    let bare = "a/1\na/2\na/3";
    assert_eq!(applied(&stage, bare, 0).0, "a/ (3): 1, 2, 3");
    let under = v2("[[stage]]\nkind = \"group_paths\"\nmin_lines = 60\n");
    assert_eq!(applied(&under, bare, 0).0, bare);
    let diag = "find: ./x: Permission denied\n./src/a.rs\n./src/b.rs\n./src/c.rs\n";
    assert_eq!(
        applied(&stage, diag, 0).0,
        "find: ./x: Permission denied\n./src/ (3): a.rs, b.rs, c.rs\n"
    );
}

#[test]
fn a_two_thousand_line_diff_shrinks_and_keeps_hunk_headers() {
    let filter = builtin_filters()
        .into_iter()
        .find(|item| item.id == "git-diff")
        .unwrap();
    let mut raw = String::new();
    for name in ["a.txt", "b.txt"] {
        raw.push_str(&format!(
            "diff --git a/{name} b/{name}\nindex 1111111..2222222 100644\n--- a/{name}\n+++ b/{name}\n@@ -1,1000 +1,1001 @@\n"
        ));
        for index in 0..500 {
            raw.push_str(&format!(" before-{name}-{index}\n"));
        }
        raw.push_str("+changed\n");
        for index in 0..500 {
            raw.push_str(&format!(" after-{name}-{index}\n"));
        }
    }
    assert!(raw.lines().count() > 2000, "{}", raw.lines().count());
    let out = render_body(&filter, &raw, &Ctx::new("git diff", 0));
    assert!(out.len() < raw.len());
    for line in raw.lines() {
        if line.starts_with("diff --git") || line.starts_with("@@") {
            assert!(out.contains(line), "missing {line}");
        }
    }
    assert_eq!(out.matches("diff --git").count(), 2);
    assert!(out.contains("+changed"));
    assert!(!out.contains("before-a.txt-0"));
    assert!(out.contains("before-a.txt-499"));
    let small = "diff --git a/a b/a\n@@ -1 +1 @@\n+b\n";
    assert_eq!(render_body(&filter, small, &Ctx::new("git diff", 0)), small);
}

#[test]
fn find_groups_by_directory_and_archives_full_paths() {
    let filter = builtin_filters()
        .into_iter()
        .find(|item| item.id == "find")
        .unwrap();
    let mut raw = String::new();
    for index in 0..70 {
        raw.push_str(&format!("./src/file{index}.rs\n"));
    }
    raw.push_str("./lib.rs\n");
    let dir = tempfile::tempdir().unwrap();
    let shown = present(
        &filter,
        &raw,
        &Ctx::new("find . -name '*.rs'", 0),
        Some(dir.path()),
    );
    assert!(shown.text.contains("./src/ (70):"), "{}", shown.text);
    assert!(shown.text.contains("./lib.rs"), "{}", shown.text);
    assert!(!shown.text.contains("./src/file0.rs"), "{}", shown.text);
    let pointer = shown
        .text
        .lines()
        .find(|line| line.starts_with("raw: "))
        .expect("pointer");
    let path = pointer.split_whitespace().nth(1).expect("archive path");
    let archived = read_archive(std::path::Path::new(path)).unwrap();
    let text = String::from_utf8(archived).unwrap();
    assert!(text.contains("./src/file0.rs"));
    assert!(text.contains("./src/file69.rs"));
    assert!(text.contains("./lib.rs"));
}

#[test]
fn cat_keeps_files_through_1200_lines_and_then_caps() {
    let filter = builtin_filters()
        .into_iter()
        .find(|item| item.id == "cat")
        .unwrap();
    let mut small = String::new();
    for index in 0..1200 {
        small.push_str(&format!("line-{index}\n"));
    }
    assert_eq!(
        render_body(&filter, &small, &Ctx::new("cat file", 0)),
        small
    );
    let mut large = small.clone();
    for index in 1200..1300 {
        large.push_str(&format!("line-{index}\n"));
    }
    let dir = tempfile::tempdir().unwrap();
    let shown = present(&filter, &large, &Ctx::new("cat file", 0), Some(dir.path()));
    assert!(shown.text.contains("line-0\n"));
    assert!(shown.text.contains("line-399\n"));
    assert!(shown.text.contains("line-1100\n"));
    assert!(shown.text.contains("line-1299\n"));
    assert!(shown.text.contains("lines omitted"));
    assert!(shown.text.lines().any(|line| line.starts_with("raw: ")));
    assert!(shown.text.len() < large.len());
}

#[test]
fn repeated_runs_match() {
    let toml = v2("[[stage]]\nkind = \"dedup\"\nmode = \"global\"\nmin = 3\n");
    let input = "same\nother\nsame\nsame\n";
    assert_eq!(applied(&toml, input, 0).0, applied(&toml, input, 1).0);
}
