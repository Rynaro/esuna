use crate::history;
use crate::overflow::{self, QueryArgs};

pub fn cmd_query(args: &[String]) -> Result<i32, String> {
    let parsed = parse(args)?;
    match overflow::query(&parsed) {
        Ok(result) => {
            print!("{}", result.stdout);
            eprint!("{}", result.stderr);
            if result.exit == 0 {
                history::record_recall(&result.hash, "query");
            }
            Ok(result.exit)
        }
        Err(err)
            if err.starts_with("no overflow index for ")
                || err.starts_with("ambiguous overflow prefix ") =>
        {
            eprintln!("{err}");
            Ok(1)
        }
        Err(err) => Err(err),
    }
}

fn parse(args: &[String]) -> Result<QueryArgs, String> {
    let mut limit = 5usize;
    let mut context = 2usize;
    let mut max_bytes = 4000usize;
    let mut regex = false;
    let mut fts = false;
    let mut json = false;
    let mut positionals = Vec::new();
    let mut flags = true;
    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        if flags && arg == "--" {
            flags = false;
            index += 1;
            continue;
        }
        if flags && arg.starts_with('-') {
            match arg.as_str() {
                "--limit" => {
                    index += 1;
                    limit = parse_usize("--limit", args.get(index).ok_or("usage: --limit N")?)?;
                }
                "--context" => {
                    index += 1;
                    context =
                        parse_usize("--context", args.get(index).ok_or("usage: --context N")?)?;
                }
                "--max-bytes" => {
                    index += 1;
                    max_bytes = parse_usize(
                        "--max-bytes",
                        args.get(index).ok_or("usage: --max-bytes N")?,
                    )?;
                }
                "--regex" => regex = true,
                "--fts" => fts = true,
                "--json" => json = true,
                other => return Err(format!("unknown flag {other}")),
            }
            index += 1;
            continue;
        }
        positionals.push(arg.clone());
        index += 1;
    }
    if regex && fts {
        return Err("usage: esuna query <hash|prefix> <terms...> [--regex | --fts]".into());
    }
    let Some(id) = positionals.first() else {
        return Err("usage: esuna query <hash|prefix> <terms...>".into());
    };
    if positionals.len() < 2 {
        return Err("usage: esuna query <hash|prefix> <terms...>".into());
    }
    Ok(QueryArgs {
        id: id.clone(),
        terms: positionals[1..].to_vec(),
        limit,
        context,
        max_bytes,
        regex,
        fts,
        json,
    })
}

fn parse_usize(flag: &str, value: &str) -> Result<usize, String> {
    if value.is_empty()
        || value.starts_with('+')
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(format!("usage: {flag} N"));
    }
    value.parse().map_err(|_| format!("usage: {flag} N"))
}
