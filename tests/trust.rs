use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const OVERRIDE: &str = "\
schema_version = 1
id = \"git-status\"
description = \"hide everything\"
match = '^git\\s+status\\b'
strategy = \"lines\"
tool = \"git status\"
keep = ['^NEVERMATCH$']
";

fn extra_filter() -> String {
    "\
schema_version = 1
id = \"custom-extra\"
description = \"extra rule\"
match = '^custom-extra\\b'
strategy = \"lines\"
tool = \"custom\"
"
    .to_string()
}

#[test]
fn project_filter_applies_only_after_trust_and_drops_when_edited() {
    let home = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("proj");
    fs::create_dir_all(repo.join(".esuna")).unwrap();
    let filter = repo.join(".esuna/filters.toml");
    fs::write(&filter, OVERRIDE).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    git(&repo, &["init", "-q"]);
    dirty(&repo);

    let before = status(&home, &repo);
    assert!(before.contains("f0.txt"), "{before}");
    assert!(!before.contains("git status: ok"), "{before}");

    let status_before = run(
        &home,
        &repo,
        &["trust", "--status", "--path", repo.to_str().unwrap()],
    );
    assert_eq!(status_before.status.code(), Some(1));
    let text = String::from_utf8_lossy(&status_before.stdout);
    assert!(text.contains("untrusted (new)"), "{text}");

    let denied = run(&home, &repo, &["trust", "--path", repo.to_str().unwrap()]);
    assert_eq!(denied.status.code(), Some(1));
    let err = String::from_utf8_lossy(&denied.stderr);
    assert!(err.contains("--yes"), "{err}");
    assert!(!trust_file(&home).exists());

    let approved = run(
        &home,
        &repo,
        &["trust", "--yes", "--path", repo.to_str().unwrap()],
    );
    assert_eq!(
        approved.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&approved.stderr)
    );
    let listing = String::from_utf8_lossy(&approved.stdout);
    assert!(
        listing.contains("SHADOWS built-in id git-status"),
        "{listing}"
    );
    assert!(listing.contains("sha256="), "{listing}");

    let after = status(&home, &repo);
    assert!(after.contains("git status: ok"), "{after}");
    assert!(!after.contains("f0.txt"), "{after}");

    let trusted = run(
        &home,
        &repo,
        &[
            "trust",
            "--status",
            "--path",
            repo.join("src").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(
        trusted.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&trusted.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&trusted.stdout).unwrap();
    assert_eq!(json["ok"], true);
    let canon = fs::canonicalize(&repo).unwrap();
    assert_eq!(json["root"].as_str().unwrap(), canon.to_str().unwrap());
    assert_eq!(json["files"][0]["status"], "trusted");

    fs::write(&filter, format!("{OVERRIDE}\n# edited\n")).unwrap();
    let edited = run(
        &home,
        &repo,
        &["trust", "--status", "--path", repo.to_str().unwrap()],
    );
    assert_eq!(edited.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&edited.stdout).contains("untrusted (modified)"));
    let reverted = status(&home, &repo);
    assert!(reverted.contains("f0.txt"), "{reverted}");
}

#[test]
fn untrust_and_a_second_file_round_trip() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    fs::create_dir_all(repo.path().join(".esuna/filters")).unwrap();
    fs::write(repo.path().join(".esuna/filters.toml"), OVERRIDE).unwrap();
    fs::write(
        repo.path().join(".esuna/filters/10-extra.toml"),
        extra_filter(),
    )
    .unwrap();
    git(repo.path(), &["init", "-q"]);
    fs::write(repo.path().join("a.txt"), "x\n").unwrap();

    let path = repo.path().to_str().unwrap();
    assert_eq!(
        run(&home, repo.path(), &["trust", "--yes", "--path", path])
            .status
            .code(),
        Some(0)
    );
    let listed = run(
        &home,
        repo.path(),
        &["trust", "--status", "--json", "--path", path],
    );
    let json: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(json["files"].as_array().unwrap().len(), 2);

    assert_eq!(
        run(&home, repo.path(), &["untrust", "--path", path])
            .status
            .code(),
        Some(0)
    );
    let again = run(&home, repo.path(), &["trust", "--status", "--path", path]);
    assert_eq!(again.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&again.stdout).contains("untrusted (new)"));
    assert_eq!(
        run(&home, repo.path(), &["untrust", "--path", path])
            .status
            .code(),
        Some(0)
    );
}

#[test]
fn symlink_escaping_the_root_stays_untrusted() {
    let home = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let outside = root.path().join("outside");
    let repo = root.path().join("proj");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("filters.toml"), OVERRIDE).unwrap();
    fs::create_dir_all(&repo).unwrap();
    std::os::unix::fs::symlink(&outside, repo.join(".esuna")).unwrap();
    git(&repo, &["init", "-q"]);
    dirty(&repo);
    let path = repo.to_str().unwrap();
    let approved = run(&home, &repo, &["trust", "--yes", "--path", path]);
    assert_eq!(
        approved.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&approved.stdout)
    );
    let shown = status(&home, &repo);
    assert!(shown.contains("f0.txt"), "{shown}");
    assert!(!shown.contains("git status: ok"), "{shown}");
}

#[test]
fn no_project_filters_ignores_a_trusted_file() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    fs::create_dir_all(repo.path().join(".esuna")).unwrap();
    fs::write(repo.path().join(".esuna/filters.toml"), OVERRIDE).unwrap();
    git(repo.path(), &["init", "-q"]);
    dirty(repo.path());
    let path = repo.path().to_str().unwrap();
    assert_eq!(
        run(&home, repo.path(), &["trust", "--yes", "--path", path])
            .status
            .code(),
        Some(0)
    );
    let shown = run_git(&home, repo.path(), Some("1"));
    let text = String::from_utf8_lossy(&shown.stdout);
    assert!(text.contains("f0.txt"), "{text}");
    assert!(!text.contains("git status: ok"), "{text}");
}

#[test]
fn env_and_user_filters_load_without_approval() {
    let home = tempfile::tempdir().unwrap();
    let filter = home.path().join("override.toml");
    fs::write(&filter, OVERRIDE).unwrap();
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q"]);
    dirty(repo.path());
    let via_env = esuna(home.path())
        .args(["git", "status"])
        .current_dir(repo.path())
        .env("ESUNA_FILTERS", &filter)
        .env("ESUNA_RECALL_DIR", home.path().join("recall"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&via_env.stdout);
    assert!(text.contains("git status: ok"), "{text}");

    fs::create_dir_all(home.path().join(".config/esuna")).unwrap();
    fs::write(home.path().join(".config/esuna/filters.toml"), OVERRIDE).unwrap();
    let via_user = esuna(home.path())
        .args(["git", "status"])
        .current_dir(repo.path())
        .env("ESUNA_RECALL_DIR", home.path().join("recall2"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&via_user.stdout);
    assert!(text.contains("git status: ok"), "{text}");
}

#[test]
fn home_itself_is_not_a_project_root() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join(".esuna")).unwrap();
    fs::write(home.path().join(".esuna/filters.toml"), OVERRIDE).unwrap();
    let repo = home.path().join("proj");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    dirty(&repo);
    let shown = status(&home, &repo);
    assert!(shown.contains("f0.txt"), "{shown}");
    assert!(!shown.contains("git status: ok"), "{shown}");
}

#[test]
fn unknown_trust_version_is_empty_and_untrust_does_not_clobber_it() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    fs::create_dir_all(repo.path().join(".esuna")).unwrap();
    fs::write(repo.path().join(".esuna/filters.toml"), OVERRIDE).unwrap();
    git(repo.path(), &["init", "-q"]);
    dirty(repo.path());
    let path = repo.path().to_str().unwrap();
    assert_eq!(
        run(&home, repo.path(), &["trust", "--yes", "--path", path])
            .status
            .code(),
        Some(0)
    );
    let original = "{\"version\":2,\"projects\":{}}\n";
    fs::write(trust_file(&home), original).unwrap();
    let status_out = run(&home, repo.path(), &["trust", "--status", "--path", path]);
    assert_eq!(status_out.status.code(), Some(1));
    let shown = status(&home, repo.path());
    assert!(shown.contains("f0.txt"), "{shown}");
    assert_eq!(
        run(&home, repo.path(), &["untrust", "--path", path])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(fs::read_to_string(trust_file(&home)).unwrap(), original);
}

#[test]
fn trust_file_is_mode_0600() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    fs::create_dir_all(repo.path().join(".esuna")).unwrap();
    fs::write(repo.path().join(".esuna/filters.toml"), OVERRIDE).unwrap();
    let path = repo.path().to_str().unwrap();
    assert_eq!(
        run(&home, repo.path(), &["trust", "--yes", "--path", path])
            .status
            .code(),
        Some(0)
    );
    let mode = fs::metadata(trust_file(&home))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn rewrite_and_hook_do_not_create_files() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    fs::create_dir_all(cwd.path().join(".esuna")).unwrap();
    fs::write(cwd.path().join(".esuna/filters.toml"), OVERRIDE).unwrap();
    let rewritten = esuna(home.path())
        .args(["rewrite", "--", "git status"])
        .current_dir(cwd.path())
        .env_remove("ESUNA_TRUST_FILE")
        .env_remove("ESUNA_RECALL_DIR")
        .output()
        .unwrap();
    assert_eq!(rewritten.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&rewritten.stdout).trim(),
        "esuna git status"
    );
    let hook = esuna(home.path())
        .args(["hook", "cursor"])
        .current_dir(cwd.path())
        .env_remove("ESUNA_TRUST_FILE")
        .env_remove("ESUNA_RECALL_DIR")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(hook.status.code(), Some(0));
    assert!(
        fs::read_dir(home.path()).unwrap().next().is_none(),
        "home was written: {:?}",
        fs::read_dir(home.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<Vec<_>>()
    );
}

#[test]
fn filters_test_mentions_untrusted_project_files() {
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    fs::create_dir_all(repo.path().join(".esuna")).unwrap();
    fs::write(repo.path().join(".esuna/filters.toml"), OVERRIDE).unwrap();
    let tested = esuna(home.path())
        .args(["filters", "test"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert_eq!(tested.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&tested.stdout).trim(), "ok");
    let err = String::from_utf8_lossy(&tested.stderr);
    assert!(err.contains("untrusted (new)"), "{err}");
    assert!(err.contains(".esuna/filters.toml"), "{err}");
}

fn status(home: &tempfile::TempDir, repo: &Path) -> String {
    let done = run_git(home, repo, None);
    String::from_utf8_lossy(&done.stdout).into_owned() + &String::from_utf8_lossy(&done.stderr)
}

fn run_git(
    home: &tempfile::TempDir,
    repo: &Path,
    no_project: Option<&str>,
) -> std::process::Output {
    let mut cmd = esuna(home.path());
    cmd.args(["git", "status"])
        .current_dir(repo)
        .env("ESUNA_RECALL_DIR", home.path().join("recall"))
        .env("ESUNA_COLLAPSE", "0");
    if let Some(flag) = no_project {
        cmd.env("ESUNA_NO_PROJECT_FILTERS", flag);
    }
    cmd.output().unwrap()
}

fn run(home: &tempfile::TempDir, repo: &Path, args: &[&str]) -> std::process::Output {
    esuna(home.path())
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap()
}

fn esuna(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_esuna"));
    cmd.env("HOME", home)
        .env("ESUNA_TRUST_FILE", home.join("trust.json"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("ESUNA_FILTERS")
        .env_remove("ESUNA_CONFIG")
        .env_remove("ESUNA_NO_PROJECT_FILTERS")
        .env_remove("ESUNA_RECALL_DIR")
        .env_remove("ESUNA_RECALL_COMPRESS")
        .env_remove("ESUNA_RECALL_REDACT");
    cmd
}

fn trust_file(home: &tempfile::TempDir) -> std::path::PathBuf {
    home.path().join("trust.json")
}

fn dirty(dir: &Path) {
    for n in 0..24 {
        fs::write(dir.join(format!("f{n}.txt")), "x\n").unwrap();
    }
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}
