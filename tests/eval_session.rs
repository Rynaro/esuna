use esuna::builtin_filters;
use std::path::Path;

#[test]
fn cargo_failure_session_shrinks_and_keeps_the_assertion() {
    let dir = tempfile::tempdir().unwrap();
    let report = esuna::eval::evaluate(
        Path::new("evals/sessions/cargo-failure.json"),
        &builtin_filters(),
        dir.path(),
        None,
        None,
    )
    .unwrap();
    assert_eq!(report.name, "cargo-failure");
    assert_eq!(report.calls, 2);
    assert!(report.bytes_filtered < report.bytes_raw, "{report:?}");
    assert!(report.recall_lines >= 1, "{report:?}");
    assert!(report.violations.is_empty(), "{report:?}");
    assert!(matches!(
        report.usage,
        esuna::eval::UsageVerdict::NotRecorded
    ));
    assert_eq!(esuna::eval::report_status(&report), 0);
    let text = esuna::eval::render_report(&report);
    assert!(text.contains("not a provider bill"), "{text}");
}
