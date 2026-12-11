use crate::filters::load_filters;
use crate::recall_dir;
use crate::strategies::{present, Ctx};
use std::io::{self, Write};
use std::process::{Command, ExitStatus, Stdio};

pub fn execute(argv: &[&str]) -> i32 {
    if argv.is_empty() {
        eprintln!("esuna: missing command");
        return 2;
    }
    let command = argv.join(" ");
    let filters = load_filters();
    let Some(filter) = filters
        .iter()
        .find(|filter| filter.pattern.is_match(&command))
    else {
        return passthrough(argv);
    };
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = match cmd.output() {
        Ok(output) => output,
        Err(err) => {
            eprintln!("[esuna: {err}]");
            return 127;
        }
    };
    let code = exit_code(output.status);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let dir = recall_dir();
    let ctx = Ctx {
        command: &command,
        exit_code: code,
    };
    let shown_out = present(filter, &stdout, &ctx, Some(&dir));
    let _ = write!(io::stdout(), "{}", shown_out.text);
    if filter.filter_stderr {
        let shown_err = present(filter, &stderr, &ctx, Some(&dir));
        let _ = write!(io::stderr(), "{}", shown_err.text);
    } else {
        let _ = io::stderr().write_all(&output.stderr);
    }
    code
}

fn passthrough(argv: &[&str]) -> i32 {
    match Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
    {
        Ok(status) => exit_code(status),
        Err(err) => {
            eprintln!("[esuna: {err}]");
            127
        }
    }
}

fn exit_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}
