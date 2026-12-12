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
    assert_eq!(
        text,
        format!(
            "\
session: {name}
calls: {calls}
bytes_raw: {bytes_raw}
bytes_filtered: {bytes_filtered}
est_tokens_raw: {est_raw}
est_tokens_filtered: {est_filtered}
recall_lines: {recall}
fidelity_violations: 0
provider: not recorded
note: est_tokens is ceil(bytes/4), not a provider bill
",
            name = report.name,
            calls = report.calls,
            bytes_raw = report.bytes_raw,
            bytes_filtered = report.bytes_filtered,
            est_raw = report.est_tokens_raw,
            est_filtered = report.est_tokens_filtered,
            recall = report.recall_lines,
        )
    );
}
