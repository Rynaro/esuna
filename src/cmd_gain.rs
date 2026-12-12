use crate::history;

pub fn cmd_gain(args: &[String]) -> Result<i32, String> {
    let mut since = "7d".to_string();
    let mut by = "filter".to_string();
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--" => {}
            "--json" => json = true,
            "--since" => {
                index += 1;
                since = args
                    .get(index)
                    .ok_or("usage: --since <7d|30d|all>")?
                    .clone();
            }
            "--by" => {
                index += 1;
                by = args
                    .get(index)
                    .ok_or("usage: --by <filter|command|project>")?
                    .clone();
            }
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => return Err(format!("unexpected argument {other}")),
        }
        index += 1;
    }
    if since != "all" {
        history::parse_window(&since)?;
    }
    let report = history::gain(&since, &by)?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|err| err.to_string())?
        );
    } else {
        print!("{}", history::render_gain(&report));
    }
    Ok(0)
}
