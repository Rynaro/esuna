use regex::Regex;
use std::sync::LazyLock;

const MIN_GROUPS: usize = 3;
const RESULT_PREFIX: &str = "test result:";

static RUNNING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^running ([0-9]+) tests?$").unwrap());
static SUMMARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^test result: ok\. ([0-9]+) passed; 0 failed; ([0-9]+) ignored; ",
        r"([0-9]+) measured; ([0-9]+) filtered out; finished in ([0-9]+\.[0-9]{2}s)$"
    ))
    .unwrap()
});

pub fn permits_summary(command: &str) -> bool {
    command.split_ascii_whitespace().all(|arg| {
        let flag = arg.split_once('=').map_or(arg, |(flag, _)| flag);
        !matches!(
            flag,
            "--nocapture" | "--no-capture" | "--show-output" | "--format" | "-q" | "--quiet"
        )
    })
}

pub fn compact(raw: &str, lines: &[&str], line_cap: Option<u32>) -> Option<String> {
    if raw.matches(RESULT_PREFIX).nth(MIN_GROUPS - 1).is_none()
        || line_cap.is_some_and(|cap| cap != 0 && lines.len().saturating_add(2) > cap as usize)
    {
        return None;
    }
    let mut expected = None;
    let mut totals = [0u64; 4];
    let mut rows = Vec::new();
    for line in raw.lines() {
        if let Some(running) = RUNNING.captures(line) {
            if expected.replace(running[1].parse::<u64>().ok()?).is_some() {
                return None;
            }
        } else if line.trim_start().starts_with(RESULT_PREFIX) {
            let summary = SUMMARY.captures(line)?;
            let mut counts = [0u64; 4];
            for (index, count) in counts.iter_mut().enumerate() {
                *count = summary[index + 1].parse().ok()?;
                totals[index] = totals[index].checked_add(*count)?;
            }
            let [passed, ignored, measured, _] = counts;
            if expected.take()? != passed.checked_add(ignored)?.checked_add(measured)? {
                return None;
            }
            rows.push(format!(
                "  {}/{}/{}/{} {}\n",
                &summary[1], &summary[2], &summary[3], &summary[4], &summary[5]
            ));
        }
    }
    if expected.is_some() || rows.len() < MIN_GROUPS {
        return None;
    }

    let groups = rows.len();
    let [passed, ignored, measured, filtered] = totals;
    let heading = format!(
        "test result: ok. {groups} groups: {passed} passed; 0 failed; {ignored} ignored; {measured} measured; {filtered} filtered out\n  passed/ignored/measured/filtered   time\n"
    );
    // Leave diagnostics between their original groups. Emit the column labels once.
    let mut out = String::new();
    let mut rows = rows.iter().peekable();
    let mut first = true;
    for line in lines {
        if line.starts_with(RESULT_PREFIX) {
            if first {
                out.push_str(&heading);
                first = false;
            }
            out.push_str(rows.next()?);
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    rows.peek().is_none().then_some(out)
}
