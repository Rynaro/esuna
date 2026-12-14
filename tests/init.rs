use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

fn esuna(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_esuna"));
    cmd.current_dir(dir)
        .env("HOME", dir)
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME");
    cmd
}

fn run(dir: &Path, args: &[&str], code: i32) -> Output {
    run_command(&mut esuna(dir), args, code)
}

fn run_command(command: &mut Command, args: &[&str], code: i32) -> Output {
    let result = command.args(args).output().unwrap();
    assert_eq!(
        result.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result
}

fn seed(dir: &Path, path: &str, contents: &[u8]) -> std::path::PathBuf {
    let path = dir.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, contents).unwrap();
    path
}

fn doctor(dir: &Path, code: i32) -> Value {
    let output = run(dir, &["doctor", "--json", "--check"], code);
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

const SEED: &str = r#"{
  "description": "keep me",
  "hooks": {
    "UserPromptSubmit": [
      {
        "hooks": [
          {
            "type": "command",
            "command": ".eidolons/harness/hooks/codex-UserPromptSubmit.sh"
          }
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "Bash",
        "hooks": [
          {
            "type": "command",
            "command": "echo esuna stays"
          }
        ]
      }
    ],
    "PostToolUse": []
  }
}
"#;

#[test]
fn dry_run_prints_four_diffs_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let out = esuna(dir.path())
        .args(["init", "--dry-run", "--agent", "all", "--project"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.matches("diff --git").count(), 4);
    assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[test]
fn init_is_idempotent_and_uninstall_restores_seed_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let codex = dir.path().join(".codex/hooks.json");
    fs::create_dir_all(codex.parent().unwrap()).unwrap();
    fs::write(&codex, SEED).unwrap();

    let first = esuna(dir.path())
        .args(["init", "--agent", "all", "--project", "--yes"])
        .output()
        .unwrap();
    assert_eq!(
        first.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let installed = fs::read(&codex).unwrap();
    let second = esuna(dir.path())
        .args(["init", "--agent", "all", "--project", "--yes"])
        .output()
        .unwrap();
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(fs::read(&codex).unwrap(), installed);

    let claude = fs::read(dir.path().join(".claude/settings.json")).unwrap();
    let cursor = fs::read(dir.path().join(".cursor/hooks.json")).unwrap();
    let plugin = fs::read(dir.path().join(".opencode/plugins/esuna.ts")).unwrap();
    let again = esuna(dir.path())
        .args(["init", "--agent", "all", "--project"])
        .output()
        .unwrap();
    assert_eq!(again.status.code(), Some(0));
    assert_eq!(
        fs::read(dir.path().join(".claude/settings.json")).unwrap(),
        claude
    );
    assert_eq!(
        fs::read(dir.path().join(".cursor/hooks.json")).unwrap(),
        cursor
    );
    assert_eq!(
        fs::read(dir.path().join(".opencode/plugins/esuna.ts")).unwrap(),
        plugin
    );

    let text = String::from_utf8(installed.clone()).unwrap();
    assert!(text.contains(".eidolons/harness/hooks/codex-UserPromptSubmit.sh"));
    assert!(text.contains("echo esuna stays"));
    assert!(text.contains("esuna hook codex"));
    assert!(text.contains("keep me"));
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        value["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"],
        ".eidolons/harness/hooks/codex-UserPromptSubmit.sh"
    );
    assert_eq!(
        value["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
        "echo esuna stays"
    );

    let claude_json: serde_json::Value = serde_json::from_slice(&claude).unwrap();
    let command = claude_json["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .to_string();
    let hooked = Command::new("sh")
        .arg("-c")
        .arg(&command)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert_eq!(
        hooked.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&hooked.stderr)
    );
    assert!(hooked.stdout.is_empty());

    let removed = esuna(dir.path())
        .args(["init", "--uninstall", "--agent", "codex", "--project"])
        .output()
        .unwrap();
    assert_eq!(
        removed.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&removed.stderr)
    );
    assert_eq!(fs::read(&codex).unwrap(), SEED.as_bytes());
    assert!(codex.with_file_name("hooks.json.esuna.bak").is_file());
}

#[test]
fn doctor_checks_actual_project_installs_for_all_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let report = doctor(root, 1);
    assert_eq!(report["schema"], "esuna.doctor.v1");
    assert_eq!(report["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(report["ready"], false);
    let hosts = report["hosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 4);
    assert!(hosts.iter().all(|host| host["status"] == "missing"));
    assert!(fs::read_dir(root).unwrap().next().is_none());

    run(root, &["init", "--project"], 0);
    let report = doctor(root, 0);
    assert_eq!(report["ready"], true);
    let paths = [
        ("claude", ".claude/settings.json"),
        ("cursor", ".cursor/hooks.json"),
        ("codex", ".codex/hooks.json"),
        ("opencode", ".opencode/plugins/esuna.ts"),
    ];
    for (host, (agent, relative)) in report["hosts"].as_array().unwrap().iter().zip(paths) {
        assert_eq!(host["agent"], agent);
        assert_eq!(host["status"], "installed");
        assert_eq!(host["project"]["status"], "installed");
        assert_eq!(
            host["project"]["path"],
            fs::canonicalize(root)
                .unwrap()
                .join(relative)
                .to_str()
                .unwrap()
        );
        assert_eq!(
            host["setup"],
            serde_json::json!(["esuna", "init", "--agent", agent, "--dry-run"])
        );
    }
    assert!(!root.join(".local/share/esuna").exists());
    run(root, &["init", "--uninstall", "--project"], 0);
    assert!(doctor(root, 1)["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .all(|host| host["status"] == "missing"));
}

#[test]
fn doctor_paths_follow_init_global_overrides_and_ignore_inactive_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cwd = root.join("work");
    let claude = root.join("user-claude");
    let codex = root.join("user-codex");
    fs::create_dir(&cwd).unwrap();
    let run = |args: &[&str]| {
        esuna(&cwd)
            .env("HOME", root)
            .env("CLAUDE_CONFIG_DIR", &claude)
            .env("CODEX_HOME", &codex)
            .args(args)
            .output()
            .unwrap()
    };
    let default = seed(root, ".claude/settings.json", b"invalid default file");
    let install = run(&["init", "--global"]);
    assert!(install.status.success(), "{:?}", install);
    assert!(claude.join("settings.json").is_file());
    assert!(codex.join("hooks.json").is_file());
    assert_eq!(fs::read(default).unwrap(), b"invalid default file");

    let checked = run(&["doctor", "--json", "--check", "--agent", "claude"]);
    assert!(checked.status.success(), "{:?}", checked);
    let text: Value = serde_json::from_slice(&checked.stdout).unwrap();
    let hosts = text["hosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0]["project"]["status"], "missing");
    assert_eq!(hosts[0]["global"]["status"], "installed");
    assert_eq!(
        hosts[0]["global"]["path"],
        claude.join("settings.json").to_str().unwrap()
    );
}

#[test]
fn malformed_later_configuration_prevents_every_install_write() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let claude = seed(root, ".claude/settings.json", b"{\"notes\":\"keep\"}\n");
    for bytes in [
        b"{".as_slice(),
        br#"{"hooks":"unknown-setting-secret"}"#,
        br#"{"hooks":{"PreToolUse":{"command":"unknown-setting-secret"}}}"#,
        br#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":null}]}}"#,
    ] {
        let codex = seed(root, ".codex/hooks.json", bytes);
        for args in [
            &["init"][..],
            &["init", "--dry-run"][..],
            &["init", "--uninstall"][..],
        ] {
            let result = run(root, args, 1);
            assert!(result.stdout.is_empty());
            assert_eq!(fs::read(&claude).unwrap(), b"{\"notes\":\"keep\"}\n");
            assert_eq!(fs::read(&codex).unwrap(), bytes);
            assert!(!claude.with_file_name("settings.json.esuna.bak").exists());
            assert!(!root.join(".cursor").exists());
            assert!(!root.join(".opencode").exists());
        }
        let result = run(root, &["doctor", "--json", "--agent=codex", "--check"], 1);
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(!text.contains("unknown-setting-secret"));
        let report: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(report["hosts"][0]["status"], "invalid");
    }
}

#[test]
fn unrelated_commands_and_foreign_plugin_do_not_count_as_installed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let foreign = br#"{
        "description":"esuna hook codex",
        "hooks":{"PostToolUse":[{"matcher":"Bash","hooks":[
            {"type":"command","command":"esuna hook codex"}]}],
            "PreToolUse":[{"matcher":"Bash","hooks":[
            {"type":"command","command":"echo esuna hook codex"}]}]}
    }"#;
    let codex = seed(root, ".codex/hooks.json", foreign);
    let plugin_contents = b"// esuna hook unrelated plugin\nexport default {}\n";
    let plugin = seed(root, ".opencode/plugins/esuna.ts", plugin_contents);
    let report = doctor(root, 1);
    assert_eq!(report["hosts"][2]["status"], "drifted");
    assert_eq!(report["hosts"][3]["status"], "drifted");

    run(root, &["init", "--uninstall"], 0);
    assert_eq!(fs::read(&codex).unwrap(), foreign);
    assert_eq!(fs::read(&plugin).unwrap(), plugin_contents);
    run(root, &["init"], 1);
    assert_eq!(fs::read(&codex).unwrap(), foreign);
    assert_eq!(fs::read(&plugin).unwrap(), plugin_contents);
    assert!(!root.join(".claude").exists());
    assert!(!root.join(".cursor").exists());

    run(root, &["init", "--agent", "codex"], 0);
    let result = run(
        root,
        &["doctor", "--json", "--agent", "codex", "--check"],
        0,
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["hosts"][0]["status"], "installed");
    run(root, &["init", "--uninstall", "--agent", "codex"], 0);
    assert_eq!(fs::read(&codex).unwrap(), foreign);
}

#[test]
fn cursor_missing_version_is_repaired_without_a_duplicate_hook() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let original = br#"{"hooks":{"preToolUse":[
        {"matcher":"Shell","command":"esuna hook cursor"}
    ],"postToolUse":[]}}"#;
    let cursor = seed(root, ".cursor/hooks.json", original);
    let result = run(
        root,
        &["doctor", "--agent", "cursor", "--json", "--check"],
        1,
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["hosts"][0]["status"], "drifted");
    run(root, &["init", "--agent", "cursor"], 0);
    let repaired: Value = serde_json::from_slice(&fs::read(&cursor).unwrap()).unwrap();
    assert_eq!(repaired["version"], 1);
    assert_eq!(repaired["hooks"]["preToolUse"].as_array().unwrap().len(), 1);
    assert_eq!(repaired["hooks"]["postToolUse"], serde_json::json!([]));
    run(root, &["doctor", "--agent", "cursor", "--check"], 0);
    run(root, &["init", "--agent", "cursor", "--uninstall"], 0);
    let removed: Value = serde_json::from_slice(&fs::read(&cursor).unwrap()).unwrap();
    assert!(removed["hooks"]["preToolUse"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(removed["hooks"]["postToolUse"], serde_json::json!([]));
    assert_eq!(
        fs::read(cursor.with_file_name("hooks.json.esuna.bak")).unwrap(),
        original
    );
}

// AC-CONFIG-01
#[test]
fn init_preserves_exact_unrelated_json_in_project_and_global_targets() {
    use serde::Deserialize;
    use serde_json::value::RawValue;
    use std::collections::BTreeMap;

    #[derive(Deserialize)]
    struct Unrelated<'a> {
        #[serde(borrow)]
        data: Vec<&'a RawValue>,
        #[serde(borrow)]
        hooks: BTreeMap<String, Vec<&'a RawValue>>,
    }

    let fixture = r#"{
        "data": [90071992547409931234567, 1.00000000000000001, -0, EXPONENT,
            {"$serde_json::private::Number":"5"}],
        "hooks": {"PreToolUse": [{"matcher":"Bash","hooks":[
            {"command":"foreign","type":"command","timeout":123456789012345678.123}
        ]}]}
    }"#;
    for (scope, exponent) in [("--project", "1.00e+2"), ("--global", "1.00e+999")] {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let home = dir.path().join("home");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&home).unwrap();
        let target = if scope == "--project" {
            &project
        } else {
            &home
        };
        let initial = fixture.replace("EXPONENT", exponent);
        let path = seed(target, ".claude/settings.json", initial.as_bytes());
        let invoke = |args: &[&str]| run_command(esuna(&project).env("HOME", &home), args, 0);
        let args = ["init", "--agent", "claude", scope];
        invoke(&[&args[..], &["--dry-run"]].concat());
        assert_eq!(fs::read(&path).unwrap(), initial.as_bytes());
        assert!(!path.with_file_name("settings.json.esuna.bak").exists());
        invoke(&args);
        let installed = fs::read(&path).unwrap();
        let settings: Unrelated<'_> = serde_json::from_slice(&installed).unwrap();
        assert_eq!(
            settings.data[..4]
                .iter()
                .map(|raw| raw.get())
                .collect::<Vec<_>>(),
            [
                "90071992547409931234567",
                "1.00000000000000001",
                "-0",
                exponent
            ]
        );
        let opaque: BTreeMap<String, String> =
            serde_json::from_str(settings.data[4].get()).unwrap();
        assert_eq!(opaque["$serde_json::private::Number"], "5");
        let first_hook = settings.hooks["PreToolUse"][0].get();
        assert!(first_hook.contains("123456789012345678.123"));
        assert!(first_hook.contains("\"foreign\""));
        assert_eq!(settings.hooks["PreToolUse"].len(), 2);
        invoke(&args);
        assert_eq!(fs::read(&path).unwrap(), installed);
        assert_eq!(
            fs::read(path.with_file_name("settings.json.esuna.bak")).unwrap(),
            initial.as_bytes()
        );
        let inactive = if scope == "--project" {
            &home
        } else {
            &project
        };
        assert!(!inactive.join(".claude").exists());
    }
}

// AC-CONFIG-02
#[cfg(unix)]
#[test]
fn duplicate_decoded_keys_in_later_config_reject_every_planned_change() {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;

    fn snapshot(dir: &Path) -> BTreeMap<std::path::PathBuf, (u32, Option<Vec<u8>>)> {
        let mut result = BTreeMap::new();
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let meta = entry.metadata().unwrap();
            let content = if meta.is_dir() {
                result.extend(snapshot(&path));
                None
            } else {
                Some(fs::read(&path).unwrap())
            };
            result.insert(path, (meta.permissions().mode(), content));
        }
        result
    }

    for operation in [
        &[][..],
        &["--dry-run"],
        &["--uninstall"],
        &["--uninstall", "--dry-run"],
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let claude = seed(root, ".claude/settings.json", b"{\"user\":1}\n");
        seed(root, ".cursor/hooks.json", b"{\"version\":1}\n");
        if operation.contains(&"--uninstall") {
            run(root, &["init", "--agent", "all"], 0);
        }
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o600)).unwrap();
        seed(
            root,
            ".codex/hooks.json",
            br#"{"unrelated":[{"path":1,"\u0070ath":2}]}"#,
        );
        let before = snapshot(root);
        let output = run(root, &[&["init", "--agent", "all"], operation].concat(), 1);
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("duplicate member"));
        assert_eq!(snapshot(root), before);
    }
}

// AC-CONFIG-02
#[test]
fn parser_reserved_object_key_is_rejected_before_any_setup_write() {
    let dir = tempfile::tempdir().unwrap();
    for original in [
        br#"{"opaque":{"$serde_json::private::RawValue":"3","z":true}}"#.as_slice(),
        br#"{"opaque":{"z":true,"\u0024serde_json::private::RawValue":"3"}}"#,
    ] {
        let path = seed(dir.path(), ".claude/settings.json", original);
        let result = run(dir.path(), &["init", "--agent", "claude"], 1);
        assert!(String::from_utf8_lossy(&result.stderr).contains("reserved by the settings parser"));
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(!path.with_file_name("settings.json.esuna.bak").exists());
    }
}

// AC-CONFIG-03 and AC-CONFIG-04
#[cfg(unix)]
#[test]
fn uninstall_restores_exact_original_or_keeps_later_precision_edits() {
    use serde_json::value::RawValue;
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;

    fn fields(text: &str) -> BTreeMap<String, &RawValue> {
        serde_json::from_str(text).unwrap()
    }

    let initial =
        b" {\n \"scale\" : 1.00000000000000001, \"audit\" : [90071992547409931234567]\n}\n";
    for mode in ["clean", "number-only", "number-and-hook", "invalid-backup"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = seed(root, ".claude/settings.json", initial);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        run(root, &["init", "--agent", "claude"], 0);
        let backup = path.with_file_name("settings.json.esuna.bak");
        let mut expected_backup = initial.to_vec();
        let mut later = fs::read_to_string(&path).unwrap();
        if mode.starts_with("number-") {
            // Both decimal tokens round to 1.0 as an f64.
            let current = fields(&later)["scale"].get();
            let field = format!("\"scale\": {current}");
            later = later.replacen(&field, "\"scale\": 1.00000000000000002", 1);
            assert_eq!(fields(&later)["scale"].get(), "1.00000000000000002");
        }
        if mode == "number-and-hook" {
            later = later.replacen(
                "\"PreToolUse\": [",
                "\"PreToolUse\": [{\"matcher\":\"Bash\",\"hooks\":[{\"type\":\"command\",\"command\":\"echo foreign\",\"rate\":9.00000000000000009}]},",
                1,
            );
        }
        if mode == "invalid-backup" {
            expected_backup =
                br#"{"scale":1.00000000000000001,"\u0073cale":1.00000000000000001,"audit":[90071992547409931234567]}"#
                    .to_vec();
            fs::write(&backup, &expected_backup).unwrap();
        }
        fs::write(&path, later).unwrap();
        run(root, &["init", "--uninstall", "--agent", "claude"], 0);
        let after = fs::read_to_string(&path).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), expected_backup, "{mode}");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        if mode == "clean" {
            assert_eq!(after.as_bytes(), initial);
        } else {
            assert!(!after.contains("esuna hook claude"), "{mode}");
            let after_fields = fields(&after);
            let audit: Vec<&RawValue> = serde_json::from_str(after_fields["audit"].get()).unwrap();
            assert_eq!(audit[0].get(), "90071992547409931234567", "{mode}");
            let decimal = if mode.starts_with("number-") {
                "1.00000000000000002"
            } else {
                "1.00000000000000001"
            };
            assert_eq!(after_fields["scale"].get(), decimal, "{mode}");
            assert!(!after.contains(r"\u0073cale"), "{mode}");
            if mode == "number-and-hook" {
                assert!(after.contains("echo foreign"));
                assert!(after.contains("9.00000000000000009"));
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn replacement_preserves_permissions_and_rejects_symlinks() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let claude = seed(root, ".claude/settings.json", b"{}");
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o400)).unwrap();
    let temporary = seed(root, ".claude/settings.json.esuna.tmp", b"other content");
    let target = root.join(".codex/hooks.json");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    let absent = root.join("never-created.json");
    symlink(&absent, &target).unwrap();
    run(root, &["init"], 1);
    assert_eq!(fs::read(&claude).unwrap(), b"{}");
    assert_eq!(fs::read_link(&target).unwrap(), absent);
    assert!(!absent.exists());
    assert!(!claude.with_file_name("settings.json.esuna.bak").exists());
    assert_eq!(doctor(root, 1)["hosts"][2]["status"], "unreadable");

    run(root, &["init", "--agent", "claude"], 0);
    assert_eq!(
        fs::metadata(&claude).unwrap().permissions().mode() & 0o777,
        0o400
    );
    assert_eq!(fs::read(&temporary).unwrap(), b"other content");
    run(root, &["init", "--uninstall", "--agent", "claude"], 0);
    assert_eq!(fs::read(&claude).unwrap(), b"{}");
    assert_eq!(
        fs::metadata(&claude).unwrap().permissions().mode() & 0o777,
        0o400
    );
}
