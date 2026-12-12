pub fn cmd_history(args: &[String]) -> Result<i32, String> {
    match args.first().map(String::as_str) {
        Some("clear") => {
            reject_extra(&args[1..])?;
            crate::history::clear()?;
            Ok(0)
        }
        Some("prune") => {
            let mut older = None;
            let mut index = 1;
            while index < args.len() {
                match args[index].as_str() {
                    "--" => {}
                    "--older-than" => {
                        index += 1;
                        older = Some(
                            args.get(index)
                                .ok_or("usage: esuna history prune --older-than <Nd>")?,
                        );
                    }
                    other if other.starts_with('-') => {
                        return Err(format!("unknown flag {other}"));
                    }
                    other => return Err(format!("unexpected argument {other}")),
                }
                index += 1;
            }
            let older = older.ok_or("usage: esuna history prune --older-than <Nd>")?;
            crate::history::prune(older)?;
            Ok(0)
        }
        _ => Err("usage: esuna history <clear|prune --older-than <Nd>>".into()),
    }
}

fn reject_extra(args: &[String]) -> Result<(), String> {
    for arg in args {
        if arg == "--" {
            continue;
        }
        if arg.starts_with('-') {
            return Err(format!("unknown flag {arg}"));
        }
        return Err(format!("unexpected argument {arg}"));
    }
    Ok(())
}
