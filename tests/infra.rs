use std::path::Path;

use esuna::eval::split_exit;
use esuna::{builtin_filters, render_body, Ctx};

fn body(id: &str, command: &str, raw: &str, exit_code: i32) -> String {
    let filters = builtin_filters();
    let filter = filters
        .iter()
        .find(|filter| filter.id == id)
        .unwrap_or_else(|| panic!("missing {id}"));
    render_body(filter, raw, &Ctx::new(command, exit_code))
}

fn fixture(name: &str) -> (String, i32) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    split_exit(&text)
}

#[test]
fn docker_build_failure_keeps_step_and_dockerfile_line() {
    let (raw, exit_code) = fixture("docker-build-fail.txt");
    assert_ne!(exit_code, 0);
    let shown = body("docker-build", "docker build", &raw, exit_code);
    assert!(shown.contains("#4 [3/3] RUN false"), "{shown}");
    assert!(shown.contains("Dockerfile:4"), "{shown}");
    assert!(shown.contains("ERROR: failed to solve"), "{shown}");
    assert!(!shown.contains("CACHED"), "{shown}");
}

#[test]
fn terraform_plan_keeps_every_resource_action_and_summary() {
    let (raw, exit_code) = fixture("terraform-plan.txt");
    assert!(raw.lines().count() >= 500, "{}", raw.lines().count());
    let shown = body("terraform-plan", "terraform plan", &raw, exit_code);
    let mut headers = 0;
    for line in raw.lines() {
        if line.contains("will be ")
            || line.contains("must be replaced")
            || line.starts_with("Plan:")
        {
            assert!(shown.contains(line), "missing {line}\n{shown}");
            if line.contains("will be ") || line.contains("must be replaced") {
                headers += 1;
            }
        }
    }
    assert!(headers >= 30, "{headers}");
    assert!(shown.contains("Plan:"), "{shown}");
    assert!(!shown.contains("Refreshing state"), "{shown}");
    assert!(!shown.contains("Read complete"), "{shown}");
}

#[test]
fn kubectl_describe_crashloop_keeps_last_state_exit_code_and_events() {
    let (raw, exit_code) = fixture("kubectl-describe.txt");
    let shown = body(
        "kubectl-describe",
        "kubectl describe pod web",
        &raw,
        exit_code,
    );
    assert!(shown.contains("Last State:"), "{shown}");
    assert!(shown.contains("Exit Code:"), "{shown}");
    assert!(shown.contains("Events:"), "{shown}");
    assert!(shown.contains("CrashLoopBackOff"), "{shown}");
    assert!(!shown.contains("label-01=web"), "{shown}");
}
