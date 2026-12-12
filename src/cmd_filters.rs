use crate::filters::{self, Filter, Severity};
use crate::strategies::{self, Ctx, Fidelity};
use crate::tokens::estimate_tokens;
use serde::Serialize;
use std::fs;
use std::io::Read;

pub fn cmd_filters(args: &[String]) -> Result<i32, String> {
    match args.first().map(String::as_str) {
        Some("test") => cmd_test(&args[1..]),
        Some("check") => cmd_check(&args[1..]),
        Some("list") => cmd_list(&args[1..]),
        Some("which") => cmd_which(&args[1..]),
        Some("run") => cmd_run(&args[1..]),
        _ => Err("usage: esuna filters <test|check|list|which|run>".into()),
    }
}

fn cmd_test(args: &[String]) -> Result<i32, String> {
    let mut builtin_only = false;
    let mut all = false;
    let mut files = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--" => {}
            "--builtin" => builtin_only = true,
            "--all" => all = true,
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => files.push(other.to_string()),
        }
    }
    if builtin_only && all {
        return Err("usage: esuna filters test [--builtin|--all] [<file>...]".into());
    }
    let filters = if !files.is_empty() {
        let mut parsed = Vec::new();
        for file in &files {
            let text = fs::read_to_string(file).map_err(|err| format!("{file}: {err}"))?;
            let mut filter = filters::parse_filter(&text)?;
            filter.source = file.clone();
            parsed.push(filter);
        }
        parsed
    } else if builtin_only {
        filters::builtin_filters()
    } else if all {
        filters::load_filters_all()
    } else {
        filters::load_filters()
    };
    report_tests(&filters)
}

fn report_tests(filters: &[Filter]) -> Result<i32, String> {
    let failures = filters::run_filter_tests(filters);
    if failures.is_empty() {
        println!("ok");
        Ok(0)
    } else {
        for failure in &failures {
            eprintln!("{failure}");
        }
        Ok(1)
    }
}

fn cmd_check(args: &[String]) -> Result<i32, String> {
    let files = positional(args)?;
    if files.is_empty() {
        return Err("usage: esuna filters check <file>...".into());
    }
    let mut failed = false;
    for file in files {
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(err) => {
                eprintln!("{file}:1:1: error: {err}");
                failed = true;
                continue;
            }
        };
        let strict = filters::is_builtin_text(&text);
        let (_, diagnostics) = filters::check_text(&text, strict);
        if diagnostics.is_empty() {
            continue;
        }
        for diagnostic in &diagnostics {
            eprintln!("{}", diagnostic.render(&file));
            if diagnostic.severity == Severity::Error {
                failed = true;
            }
        }
    }
    Ok(if failed { 1 } else { 0 })
}

fn cmd_list(args: &[String]) -> Result<i32, String> {
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--" => {}
            "--json" => json = true,
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => return Err(format!("unexpected argument {other}")),
        }
    }
    let filters = filters::load_filters();
    if json {
        let rows: Vec<ListRow> = filters.iter().map(ListRow::from).collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(|err| err.to_string())?
        );
        return Ok(0);
    }
    for filter in &filters {
        println!(
            "{}\t{}\t{}\t{}",
            filter.id,
            filter.origin.as_str(),
            filter.source,
            filter.stage_kinds().join(",")
        );
    }
    Ok(0)
}

#[derive(Serialize)]
struct ListRow {
    id: String,
    origin: String,
    file: String,
    #[serde(rename = "match")]
    match_pattern: String,
    stages: Vec<String>,
}

impl From<&Filter> for ListRow {
    fn from(filter: &Filter) -> Self {
        Self {
            id: filter.id.clone(),
            origin: filter.origin.as_str().to_string(),
            file: filter.source.clone(),
            match_pattern: filter.pattern.as_str().to_string(),
            stages: filter.stage_kinds(),
        }
    }
}

fn cmd_which(args: &[String]) -> Result<i32, String> {
    let command = crate::command_text(args);
    if command.is_empty() {
        return Err("usage: esuna filters which -- <command>".into());
    }
    match filters::load_filters()
        .iter()
        .find(|filter| filter.pattern.is_match(&command))
    {
        Some(filter) => {
            println!("{}", filter.id);
            Ok(0)
        }
        None => {
            println!("no filter");
            Ok(1)
        }
    }
}

fn cmd_run(args: &[String]) -> Result<i32, String> {
    let mut exit_code = 0i32;
    let mut command: Option<String> = None;
    let mut id: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {}
            "--exit" => {
                i += 1;
                let raw = args.get(i).ok_or("usage: --exit <code>")?;
                exit_code = raw.parse().map_err(|_| format!("bad exit code {raw}"))?;
            }
            "--command" => {
                i += 1;
                command = Some(args.get(i).ok_or("usage: --command <text>")?.clone());
            }
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => {
                if id.is_some() {
                    return Err(
                        "usage: esuna filters run <id> [--exit N] [--command <text>]".into(),
                    );
                }
                id = Some(other.to_string());
            }
        }
        i += 1;
    }
    let id = id.ok_or("usage: esuna filters run <id> [--exit N] [--command <text>]")?;
    let filters = filters::load_filters();
    let filter = filters
        .iter()
        .find(|filter| filter.id == id)
        .ok_or_else(|| format!("no filter {id}"))?;
    let command = command.unwrap_or_else(|| filter.tool.clone());
    let mut raw = String::new();
    std::io::stdin()
        .read_to_string(&mut raw)
        .map_err(|err| err.to_string())?;
    let ctx = Ctx::new(&command, exit_code);
    let (body, fidelity) = strategies::preview(filter, &raw, &ctx);
    let kind = if fidelity == Fidelity::Lossless || body == raw {
        "lossless"
    } else {
        "lossy"
    };
    print!("{body}");
    eprintln!(
        "bytes {}→{}, est_tokens {}→{}, {kind}",
        raw.len(),
        body.len(),
        estimate_tokens(&raw),
        estimate_tokens(&body)
    );
    eprintln!("est_tokens is ceil(bytes/4), not a provider bill");
    Ok(0)
}

fn positional(args: &[String]) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--" => {}
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => files.push(other.to_string()),
        }
    }
    Ok(files)
}
