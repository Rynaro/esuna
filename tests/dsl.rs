use esuna::{apply, parse_filter, render_body, Ctx, Fidelity};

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
    let kinds = ["context_trim", "group_paths", "not-a-stage"];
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
    assert!(seen >= 11);
}

#[test]
fn repeated_runs_match() {
    let toml = v2("[[stage]]\nkind = \"dedup\"\nmode = \"global\"\nmin = 3\n");
    let input = "same\nother\nsame\nsame\n";
    assert_eq!(applied(&toml, input, 0).0, applied(&toml, input, 1).0);
}
