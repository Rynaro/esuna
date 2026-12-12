use std::process::{Command, Stdio};
use std::time::Instant;

#[ignore]
#[test]
fn hook_latency() {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("not-a-directory");
    std::fs::write(&blocked, b"x").unwrap();
    let mut samples = Vec::with_capacity(200);
    for _ in 0..200 {
        let started = Instant::now();
        let out = Command::new(env!("CARGO_BIN_EXE_esuna"))
            .args(["hook", "claude"])
            .env("ESUNA_DATA_DIR", &blocked)
            .env("ESUNA_HISTORY", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .unwrap();
        samples.push(started.elapsed());
        assert_eq!(out.status.code(), Some(0));
    }
    let rewrite = Command::new(env!("CARGO_BIN_EXE_esuna"))
        .args(["rewrite", "--", "cargo test"])
        .env("ESUNA_DATA_DIR", &blocked)
        .env("ESUNA_HISTORY", "1")
        .output()
        .unwrap();
    assert_eq!(rewrite.status.code(), Some(3));
    assert!(blocked.is_file());
    samples.sort();
    let p95 = samples[189];
    let ms = p95.as_secs_f64() * 1000.0;
    eprintln!("hook_latency p95_ms={ms:.3}");
    if ms >= 15.0 {
        eprintln!("hook_latency p95 is above the 15ms target");
    }
    assert!(ms < 50.0, "hook_latency p95 {ms:.3}ms exceeds 50ms");
}
