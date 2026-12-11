use crate::filters::{self, builtin_filters};
use crate::trust;
use serde::Serialize;
use std::collections::BTreeSet;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};

pub fn cmd_trust(args: &[String]) -> Result<i32, String> {
    let mut path: Option<&str> = None;
    let mut yes = false;
    let mut status = false;
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {}
            "--yes" => yes = true,
            "--status" => status = true,
            "--json" => json = true,
            "--path" => {
                i += 1;
                path = Some(
                    args.get(i)
                        .map(String::as_str)
                        .ok_or("usage: --path <dir>")?,
                );
            }
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => return Err(format!("unexpected argument {other}")),
        }
        i += 1;
    }
    if json && !status {
        return Err("usage: esuna trust --status [--json]".into());
    }
    let start = start_dir(path)?;
    if status {
        return print_status(&start, json);
    }
    approve(&start, yes)
}

pub fn cmd_untrust(args: &[String]) -> Result<i32, String> {
    let mut path: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {}
            "--path" => {
                i += 1;
                path = Some(
                    args.get(i)
                        .map(String::as_str)
                        .ok_or("usage: --path <dir>")?,
                );
            }
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => return Err(format!("unexpected argument {other}")),
        }
        i += 1;
    }
    let start = start_dir(path)?;
    if let Some(root) = trust::project_root(&start) {
        trust::forget(&root)?;
    }
    Ok(0)
}

fn start_dir(path: Option<&str>) -> Result<PathBuf, String> {
    match path {
        None => std::env::current_dir().map_err(|err| err.to_string()),
        Some(path) => {
            let path = PathBuf::from(path);
            if !path.exists() {
                return Err(format!("path not found: {}", path.display()));
            }
            Ok(path)
        }
    }
}

fn print_status(start: &Path, json: bool) -> Result<i32, String> {
    let root = trust::project_root(start);
    let files = root
        .as_ref()
        .map(|root| trust::inspect(root))
        .unwrap_or_default();
    let store = trust::load_store();
    let ok = files.iter().all(|file| {
        root.as_ref()
            .is_some_and(|root| store.label(root, file) == "trusted")
    });
    if json {
        let body = StatusJson {
            ok,
            root: root.as_ref().map(|path| path.display().to_string()),
            files: files
                .iter()
                .map(|file| StatusFile {
                    path: file.relative.clone(),
                    status: root
                        .as_ref()
                        .map(|root| store.label(root, file))
                        .unwrap_or("untrusted (new)")
                        .to_string(),
                    sha256: file.sha256.clone(),
                })
                .collect(),
        };
        println!(
            "{}",
            serde_json::to_string_pretty(&body).map_err(|err| err.to_string())?
        );
    } else if root.is_none() {
        println!("no project root");
    } else if files.is_empty() {
        println!("no project filter files");
    } else if let Some(root) = root.as_ref() {
        for file in &files {
            println!("{}  {}", file.relative, store.label(root, file));
        }
    }
    Ok(if ok { 0 } else { 1 })
}

fn approve(start: &Path, yes: bool) -> Result<i32, String> {
    let Some(root) = trust::project_root(start) else {
        println!("no project root");
        return Ok(0);
    };
    let files = trust::inspect(&root);
    if files.is_empty() {
        println!("no project filter files");
        return Ok(0);
    }
    let ids = builtin_ids();
    let mut approvable: Vec<(String, String)> = Vec::new();
    for file in &files {
        println!("{}  sha256={}", file.relative, file.sha256);
        if !file.contained {
            println!("  outside the project root; not trusted");
            continue;
        }
        match filters::parse_filter(&file.text) {
            Ok(filter) => {
                let shadow = if ids.contains(&filter.id) {
                    format!("  SHADOWS built-in id {}", filter.id)
                } else {
                    String::new()
                };
                println!(
                    "  id={}  match={}  strategy={}{shadow}",
                    filter.id,
                    filter.pattern.as_str(),
                    filter.strategy
                );
            }
            Err(_) => println!("  does not parse"),
        }
        approvable.push((file.relative.clone(), file.sha256.clone()));
    }
    if approvable.is_empty() {
        println!("no project filter files can be trusted");
        return Ok(1);
    }
    if !yes {
        if !io::stdin().is_terminal() {
            return Err("refusing to trust without a TTY; pass --yes".into());
        }
        let n = approvable.len();
        println!("Approve these {n} files? [y/N]");
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|err| err.to_string())?;
        if !matches!(line.trim(), "y" | "Y") {
            return Err("not approved".into());
        }
    }
    trust::approve(&root, &approvable)?;
    Ok(0)
}

fn builtin_ids() -> BTreeSet<String> {
    builtin_filters()
        .into_iter()
        .map(|filter| filter.id)
        .collect()
}

#[derive(Serialize)]
struct StatusJson {
    ok: bool,
    root: Option<String>,
    files: Vec<StatusFile>,
}

#[derive(Serialize)]
struct StatusFile {
    path: String,
    status: String,
    sha256: String,
}
