use crate::calibrate;
use crate::init::Agent;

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
    const USAGE: &str =
        "usage: esuna doctor [--json] [--agent claude|cursor|codex|opencode|all] [--check]";
    let mut json = false;
    let mut check = false;
    let mut agent = None;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--" => {}
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(0);
            }
            "--json" => json = true,
            "--check" => check = true,
            "--agent" => agent = Agent::parse(args.next().ok_or(USAGE)?)?,
            arg if arg.starts_with("--agent=") => agent = Agent::parse(&arg["--agent=".len()..])?,
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => return Err(format!("unexpected argument {other}")),
        }
    }
    let cwd = std::env::current_dir().map_err(|err| err.to_string())?;
    let report = calibrate::doctor(&cwd, agent);
    if json {
        println!(
            "{}",
            serde_json::to_string(&report).map_err(|err| err.to_string())?
        );
    } else {
        print!("{}", calibrate::render_doctor(&report, &cwd));
    }
    Ok(i32::from(check && !report.ready))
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
