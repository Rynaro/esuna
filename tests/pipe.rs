use std::io::Write;
use std::path::Path;
use std::process::Command;

use esuna::eval::split_exit;
use esuna::{builtin_filters, estimate_tokens, present, Ctx, PipeKind};

fn esuna() -> Command {
    Command::new(env!("CARGO_BIN_EXE_esuna"))
}

fn rewrite(command: &str) -> std::process::Output {
    esuna()
        .args(["rewrite", "--", command])
        .output()
        .expect("spawn esuna")
}

fn assert_rewritten(command: &str, expected: &str) {
    let out = rewrite(command);
    assert_eq!(
        out.status.code(),
        Some(3),
        "{command}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
}

fn assert_untouched(command: &str) {
    let out = rewrite(command);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{command} stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(out.stdout.is_empty(), "{command}");
}

#[cfg(unix)]
#[test]
fn automatic_pipelines_preserve_early_output_and_exit() {
    let output = Command::new("python3")
        .args([
            "-B",
            "tests/fixtures/early_pipeline.py",
            env!("CARGO_BIN_EXE_esuna"),
        ])
        .output()
        .expect("run bounded FIFO regression test");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn rewrite_accepts_simple_shapers_and_declines_the_rest() {
    assert_rewritten(
        "cargo test | tail -n 20",
        "esuna --then 'tail -n 20' cargo test",
    );
    assert_rewritten("git diff | tail -50", "esuna --then 'tail -50' git diff");
    assert_rewritten("rg foo | tail", "esuna --then 'tail' rg foo");
    assert_rewritten("git diff | grep foo", "esuna --then 'grep foo' git diff");
    assert_rewritten(
        "FOO=1 cargo test | tail",
        "FOO=1 esuna --then 'tail' cargo test",
    );

    assert_untouched("cargo test | grep ok");
    assert_untouched("cargo test | wc -l");
    assert_untouched("cargo test | tail -f");
    assert_untouched("cargo test | grep -q x");
    assert_untouched("a | b | c");
    assert_untouched("cargo test | tail && deploy");
    assert_untouched("cargo test | tail || x");
    assert_untouched("set -o pipefail; cargo test | tail");
    assert_untouched("esuna cargo test | head");
    assert_untouched("cargo test > out.txt");
    assert_untouched("cargo test <<EOF");
    assert_untouched("echo $(cargo test)");
}

#[test]
fn rewrite_keeps_early_exit_consumers_in_the_shell() {
    for command in [
        "git diff | head",
        "git diff | head -50",
        "git diff | head -n1",
        "git diff | head -c1",
        "git diff | 'head' '-n' '1'",
        "git diff | grep -m 1 match",
        "git diff | grep -m1 match",
        "git diff | grep match '-m1'",
        "git diff | grep -e match '-m' '1'",
    ] {
        assert_untouched(command);
    }
    assert_rewritten(
        "git status; cat event-feed | head -n 1",
        "esuna git status; cat event-feed | head -n 1",
    );
    assert_rewritten(
        "git diff | grep -e '-m1'",
        "esuna --then 'grep -e '\\''-m1'\\''' git diff",
    );
    assert_rewritten(
        "git diff | grep -e-m1",
        "esuna --then 'grep -e-m1' git diff",
    );
}

#[test]
fn hostile_then_strings_exit_2_and_do_not_run() {
    let dir = tempfile::tempdir().expect("tempdir");
    let canary = dir.path().join("canary");
    for shaper in ["tail -f", "sh -c x", "head; touch canary", "head $(x)"] {
        let out = esuna()
            .args(["--then", shaper, "esuna-must-not-run"])
            .current_dir(dir.path())
            .output()
            .expect("spawn esuna");
        assert_eq!(
            out.status.code(),
            Some(2),
            "{shaper}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("esuna: unsupported --then shaper"),
            "{shaper}: {err}"
        );
        assert!(out.stdout.is_empty(), "{shaper}");
    }
    assert!(!canary.exists(), "canary was created");
}

#[test]
fn quoting_round_trip_preserves_a_pattern_with_space_and_quote() {
    let command = r#"git diff | grep "it's here""#;
    let out = rewrite(command);
    assert_eq!(out.status.code(), Some(3));
    let rewritten = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert_eq!(rewritten, r#"esuna --then 'grep "it'\''s here"' git diff"#);
    let script =
        format!("set -- {rewritten}; shaper=$3; eval \"set -- $shaper\"; printf '%s\\0' \"$@\"");
    let parsed = Command::new("/bin/sh")
        .arg("-c")
        .arg(&script)
        .output()
        .expect("sh");
    assert!(
        parsed.status.success(),
        "{}",
        String::from_utf8_lossy(&parsed.stderr)
    );
    let argv: Vec<String> = parsed
        .stdout
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8(part.to_vec()).unwrap())
        .collect();
    assert_eq!(argv, vec!["grep".to_string(), "it's here".to_string()]);
}

#[test]
fn lossy_tail_keeps_the_tool_status_and_puts_the_pointer_on_stderr() {
    let root = tempfile::tempdir().expect("crate");
    let recall = tempfile::tempdir().expect("recall");
    write_failing_crate(root.path());
    let args = [
        "--then",
        "tail -5",
        "cargo",
        "test",
        "--offline",
        "--",
        "--test-threads=1",
    ];
    let failed = esuna()
        .args(args)
        .current_dir(root.path())
        .env("ESUNA_RECALL_DIR", recall.path())
        .env("CARGO_TERM_COLOR", "never")
        .output()
        .expect("esuna");
    assert_eq!(
        failed.status.code(),
        Some(101),
        "stderr={}",
        String::from_utf8_lossy(&failed.stderr)
    );
    let stdout = String::from_utf8_lossy(&failed.stdout);
    assert!(stdout.lines().count() <= 5, "{stdout}");
    assert!(!stdout.contains("raw: "), "{stdout}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        stderr.lines().any(|line| line.starts_with("raw: ")),
        "{stderr}"
    );

    let shell = esuna()
        .args(args)
        .current_dir(root.path())
        .env("ESUNA_RECALL_DIR", recall.path())
        .env("CARGO_TERM_COLOR", "never")
        .env("ESUNA_PIPE_STATUS", "shell")
        .output()
        .expect("esuna");
    assert_eq!(
        shell.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&shell.stderr)
    );
    assert!(String::from_utf8_lossy(&shell.stdout).lines().count() <= 5);
}

#[test]
fn lossless_head_does_not_emit_a_pointer() {
    let root = tempfile::tempdir().expect("repo");
    let recall = tempfile::tempdir().expect("recall");
    assert!(Command::new("git")
        .args(["init", "-b", "master"])
        .current_dir(root.path())
        .status()
        .expect("git")
        .success());
    let out = esuna()
        .args(["--then", "head", "git", "diff"])
        .current_dir(root.path())
        .env("ESUNA_RECALL_DIR", recall.path())
        .output()
        .expect("esuna");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!text.contains("raw: "), "{text}");
}

#[test]
fn present_is_never_worse_for_every_fixture_and_shaper() {
    let recall = tempfile::tempdir().expect("recall");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("fixtures")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    files.sort();
    let filters = builtin_filters();
    for file in files {
        let name = file.to_string_lossy();
        if !name.ends_with(".txt") {
            continue;
        }
        let (id, command) = fixture_case(&name);
        let filter = filters
            .iter()
            .find(|item| item.id == id)
            .unwrap_or_else(|| panic!("missing {id}"));
        let text = std::fs::read_to_string(dir.join(&*name)).expect("fixture");
        let (raw, exit_code) = split_exit(&text);
        for kind in [PipeKind::Head, PipeKind::Tail, PipeKind::Grep] {
            let ctx = Ctx::with_pipe(command, exit_code, kind);
            let shown = present(filter, &raw, &ctx, Some(recall.path()));
            let host = match &shown.pointer {
                Some(pointer) => {
                    assert!(
                        !shown.text.contains(pointer.as_str()),
                        "{name} {kind:?} kept the pointer in the body"
                    );
                    format!("{}{pointer}\n", shown.text)
                }
                None => shown.text.clone(),
            };
            assert!(
                estimate_tokens(&host) <= estimate_tokens(&raw),
                "{name} {kind:?} host {} raw {}",
                estimate_tokens(&host),
                estimate_tokens(&raw)
            );
            if name == "cargo-test-fail.txt" && matches!(kind, PipeKind::Head | PipeKind::Tail) {
                assert!(shown.pointer.is_some(), "{name}");
            }
            if name == "git-diff.txt" {
                assert!(shown.pointer.is_none(), "{name} {kind:?}");
            }
        }
    }
}

fn fixture_case(name: &str) -> (&'static str, &'static str) {
    match name {
        "cargo-test-fail.txt" | "cargo-test-ok.txt" | "overflow-large.txt" => {
            ("cargo-test", "cargo test")
        }
        "cargo-build-fail.txt" => ("compiler", "cargo build"),
        "go-build-fail.txt" => ("compiler", "go build"),
        "go-test.txt" => ("go-test", "go test"),
        "pytest.txt" | "pytest-ok.txt" => ("pytest", "pytest"),
        "node-test.txt" => ("node-test", "node --test"),
        "git-status.txt" | "git-status-clean.txt" => ("git-status", "git status"),
        "git-log.txt" => ("git-log", "git log"),
        "git-diff.txt" | "git-diff-color.txt" | "git-diff-large.txt" => ("git-diff", "git diff"),
        "rg.txt" | "rg-color.txt" | "grep-large.txt" => ("grep", "rg"),
        "cargo-build-repeat-warnings.txt" => ("compiler", "cargo build"),
        "cargo-nextest-fail.txt" | "cargo-nextest-ok.txt" => ("cargo-nextest", "cargo nextest run"),
        "rspec-fail.txt" | "rspec-ok.txt" => ("rspec", "rspec"),
        "rubocop-offenses.txt" | "rubocop-ok.txt" => ("rubocop", "rubocop"),
        "rails-test-fail.txt" | "rails-test-ok.txt" => ("rails-test", "bin/rails test"),
        "bundle-conflict.txt" | "bundle-ok.txt" => ("bundle", "bundle install"),
        "jest-fail.txt" | "jest-ok.txt" => ("jest", "jest"),
        "tsc-fail.txt" | "tsc-ok.txt" => ("tsc", "tsc"),
        "go-vet-fail.txt" | "go-vet-ok.txt" => ("go-vet", "go vet"),
        "npm-audit-fail.txt" | "npm-install-ok.txt" => ("pkg", "npm install"),
        "pytest-ra.txt" => ("pytest", "pytest -ra"),
        "docker-build-fail.txt" => ("docker-build", "docker build"),
        "docker-ps.txt" => ("docker-ps", "docker ps"),
        "docker-logs.txt" => ("docker-logs", "docker logs web"),
        "docker-compose-fail.txt" => ("docker-compose", "docker compose up"),
        "kubectl-get.txt" => ("kubectl-get", "kubectl get pods"),
        "kubectl-describe.txt" => ("kubectl-describe", "kubectl describe pod web"),
        "kubectl-logs.txt" => ("kubectl-logs", "kubectl logs web"),
        "kubectl-apply-fail.txt" => ("kubectl-apply", "kubectl apply -f web.yaml"),
        "terraform-plan.txt" => ("terraform-plan", "terraform plan"),
        "terraform-init.txt" => ("terraform-init", "terraform init"),
        "git-commit-ok.txt" | "git-commit-fail.txt" => ("git-write", "git commit -m subject"),
        "git-push-rejected.txt" => ("git-write", "git push origin main"),
        "ls-ok.txt" => ("ls", "ls -la"),
        "find-ok.txt" => ("find", "find . -name '*.rs'"),
        "tree-ok.txt" => ("tree", "tree"),
        "cat-fail.txt" => ("cat", "cat missing"),
        other => panic!("no pipe case for {other}"),
    }
}

fn write_failing_crate(dir: &Path) {
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"pipefail_demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    let mut tests = String::new();
    for n in 0..24 {
        tests.push_str(&format!(
            "    #[test]\n    fn ok_{n}() {{ assert_eq!(add(1, 1), 2); }}\n"
        ));
    }
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let mut file = std::fs::File::create(dir.join("src/lib.rs")).unwrap();
    write!(
        file,
        "pub fn add(a: i32, b: i32) -> i32 {{ a + b }}\n\
         \n\
         #[cfg(test)]\n\
         mod tests {{\n\
             use super::*;\n\
         {tests}\
             #[test]\n\
             fn fail_case() {{ assert_eq!(add(1, 1), 3); }}\n\
         }}\n"
    )
    .unwrap();
}
