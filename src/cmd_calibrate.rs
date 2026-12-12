use crate::calibrate;

const USAGE: &str = "usage: esuna calibrate [--since 30d] [--min-runs 20] [--threshold 0.15] [--json] [--apply] [--reset]";

pub fn cmd_calibrate(args: &[String]) -> Result<i32, String> {
    let mut since = "30d".to_string();
    let mut min_runs = 20u64;
    let mut threshold = "0.15".to_string();
    let mut json = false;
    let mut apply = false;
    let mut reset = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--" => {}
            "--json" => json = true,
            "--apply" => apply = true,
            "--reset" => reset = true,
            "--since" => {
                index += 1;
                since = args.get(index).ok_or("usage: --since <Nd>")?.clone();
            }
            "--min-runs" => {
                index += 1;
                let value = args.get(index).ok_or("usage: --min-runs N")?;
                min_runs = parse_u64("--min-runs", value)?;
            }
            "--threshold" => {
                index += 1;
                threshold = args.get(index).ok_or("usage: --threshold <ratio>")?.clone();
            }
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => return Err(format!("unexpected argument {other}")),
        }
        index += 1;
    }
    if reset && apply {
        return Err(USAGE.into());
    }
    if reset {
        calibrate::reset()?;
        return Ok(0);
    }
    calibrate::parse_ratio(&threshold)?;
    crate::history::parse_window(&since)?;
    let mut report = calibrate::report(&since, min_runs, &threshold, !apply)?;
    if apply {
        calibrate::apply(&report)?;
        report.dry_run = false;
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|err| err.to_string())?
        );
    } else {
        print!("{}", calibrate::render_report(&report));
    }
    Ok(0)
}

pub fn cmd_doctor(args: &[String]) -> Result<i32, String> {
    for arg in args {
        if arg == "--" {
            continue;
        }
        if arg.starts_with('-') {
            return Err(format!("unknown flag {arg}"));
        }
        return Err(format!("unexpected argument {arg}"));
    }
    print!("{}", calibrate::render_doctor());
    Ok(0)
}

fn parse_u64(flag: &str, value: &str) -> Result<u64, String> {
    if value.is_empty()
        || value.starts_with('+')
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(format!("usage: {flag} N"));
    }
    value.parse().map_err(|_| format!("usage: {flag} N"))
}
