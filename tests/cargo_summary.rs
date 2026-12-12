use esuna::{
    builtin_filters, parse_filter, present, read_archive, render_body, Ctx, Filter, PipeKind,
};

fn filter() -> Filter {
    builtin_filters()
        .into_iter()
        .find(|f| f.id == "cargo-test")
        .unwrap()
}

fn raw_output() -> String {
    concat!(
        "   Compiling parser v0.2.0\n",
        "warning: deprecated route\n",
        "\nrunning 1 test\n",
        "test read_tokens ... ok\n\n",
        "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 13 filtered out; finished in 0.03s\n",
        "\nrunning 2 tests\n",
        "test parser::multibyte ... ignored, unsupported platform\n",
        "test parse_name ... ok\n\n",
        "test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 3 filtered out; finished in 0.12s\n",
        "\nrunning 1 test\n",
        "test tokenize ... bench: 10 ns/iter\n\n",
        "test result: ok. 0 passed; 0 failed; 0 ignored; 1 measured; 0 filtered out; finished in 10.04s\n",
        "note: later diagnostic\n"
    ).to_string()
}

#[test]
fn canonical_success_groups_keep_counts_time_order_and_diagnostics() {
    let raw = raw_output();
    let ctx = Ctx::new("cargo test --offline", 0);
    let filter = filter();
    let legacy = parse_filter(include_str!("../filters/cargo-test.toml")).unwrap();
    let body = render_body(&filter, &raw, &ctx);
    let expected = concat!(
        "warning: deprecated route\n\n",
        "test result: ok. 3 groups: 2 passed; 0 failed; 1 ignored; 1 measured; 16 filtered out\n",
        "  passed/ignored/measured/filtered   time\n",
        "  1/0/0/13 0.03s\n\n",
        "test parser::multibyte ... ignored, unsupported platform\n\n",
        "  1/1/0/3 0.12s\n\n",
        "test tokenize ... bench: 10 ns/iter\n\n",
        "  0/0/1/0 10.04s\n",
        "note: later diagnostic\n"
    );
    assert_eq!(body, expected);
    assert!(body.len() < render_body(&legacy, &raw, &ctx).len());
    let archive = tempfile::tempdir().unwrap();
    let shown = present(&filter, &raw, &ctx, Some(archive.path()));
    assert!(shown.text.starts_with(expected));
    assert_eq!(
        read_archive(shown.archived.as_deref().unwrap()).unwrap(),
        raw.as_bytes()
    );
}

#[test]
fn small_unrecognized_outputs_and_unsafe_contexts_keep_the_existing_preview() {
    let raw = raw_output();
    let mut filter = filter();
    let mut legacy = parse_filter(include_str!("../filters/cargo-test.toml")).unwrap();
    let ctx = Ctx::new("cargo test", 0);
    let short = raw
        .split("\nrunning 1 test\n")
        .take(2)
        .collect::<Vec<_>>()
        .join("\nrunning 1 test\n");
    for ordinary in [
        short,
        raw.replace("0 ignored; 1 measured", "0 ignored; 1 timing"),
        raw.replace("running 2 tests", "running 3 tests"),
        raw.replace("ok. 0 passed; 0 failed", "ok. 0 passed; 1 failed"),
        raw.replace("note: later diagnostic", "test result: custom: 3 reran"),
    ] {
        assert_eq!(
            render_body(&filter, &ordinary, &ctx),
            render_body(&legacy, &ordinary, &ctx)
        );
    }
    for unsafe_ctx in [
        Ctx::with_pipe("cargo test", 0, PipeKind::Head),
        Ctx::with_pipe("cargo test", 0, PipeKind::Tail),
        Ctx::with_pipe("cargo test", 0, PipeKind::Grep),
        Ctx::new("cargo test", 101),
        Ctx::new("cargo test -- --nocapture", 0),
        Ctx::new("cargo test -- --show-output", 0),
        Ctx::new("cargo test -- --format=json", 0),
    ] {
        assert_eq!(
            render_body(&filter, &raw, &unsafe_ctx),
            render_body(&legacy, &raw, &unsafe_ctx)
        );
    }
    for loosen in [1, 2] {
        filter.loosen = loosen;
        legacy.loosen = loosen;
        assert_eq!(
            render_body(&filter, &raw, &ctx),
            render_body(&legacy, &raw, &ctx)
        );
    }
}
