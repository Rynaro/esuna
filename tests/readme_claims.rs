use std::fs;

#[test]
fn savings_language_stays_next_to_a_bill_note_or_recorded_n() {
    let readme = include_str!("../README.md");
    let lines: Vec<&str> = readme.lines().collect();
    let scenarios = scenario_anchors();
    let mut anchors = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if line.contains("not a provider bill")
            || scenarios
                .iter()
                .any(|(id, min_runs)| line_is_recorded(line, id, *min_runs))
        {
            anchors.push(index);
        }
    }
    assert!(
        lines
            .iter()
            .any(|line| line.contains("not a provider bill")),
        "README must keep the not-a-provider-bill note"
    );
    for (index, line) in lines.iter().enumerate() {
        if !is_claim(line) {
            continue;
        }
        let near = anchors.iter().any(|anchor| index.abs_diff(*anchor) <= 5);
        assert!(
            near,
            "line {} claims a saving without the bill note or a scenario whose n meets min_runs: {line}",
            index + 1
        );
    }
}

fn scenario_anchors() -> Vec<(String, u32)> {
    let mut found = Vec::new();
    for entry in fs::read_dir("evals/scenarios").unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        let id = json_string(&text, "id").unwrap_or_else(|| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("")
                .to_string()
        });
        let min_runs = json_u32(&text, "min_runs").unwrap_or(5);
        found.push((id, min_runs));
    }
    assert!(!found.is_empty(), "evals/scenarios is empty");
    found
}

fn line_is_recorded(line: &str, id: &str, min_runs: u32) -> bool {
    line.contains(id) && recorded_n(line).iter().any(|n| *n >= min_runs)
}

fn recorded_n(line: &str) -> Vec<u32> {
    let bytes = line.as_bytes();
    let mut values = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'n' || bytes[index] == b'N' {
            let mut cursor = index + 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor < bytes.len() && bytes[cursor] == b'=' {
                cursor += 1;
                while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
                let start = cursor;
                while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                    cursor += 1;
                }
                if cursor > start {
                    if let Ok(value) = line[start..cursor].parse() {
                        values.push(value);
                    }
                }
                index = cursor;
                continue;
            }
        }
        index += 1;
    }
    values
}

fn is_claim(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    contains_word(&lower, "saved")
        || contains_word(&lower, "reduction")
        || contains_word(&lower, "cheaper")
        || has_percent(&lower)
}

fn contains_word(line: &str, word: &str) -> bool {
    line.match_indices(word).any(|(index, _)| {
        let before = index == 0 || !line.as_bytes()[index - 1].is_ascii_alphanumeric();
        let after = index + word.len();
        before && (after >= line.len() || !line.as_bytes()[after].is_ascii_alphanumeric())
    })
}

fn has_percent(line: &str) -> bool {
    let bytes = line.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'%' {
            continue;
        }
        let mut cursor = index;
        while cursor > 0 && bytes[cursor - 1].is_ascii_whitespace() {
            cursor -= 1;
        }
        let mut saw_digit = false;
        while cursor > 0 && (bytes[cursor - 1].is_ascii_digit() || bytes[cursor - 1] == b'.') {
            if bytes[cursor - 1].is_ascii_digit() {
                saw_digit = true;
            }
            cursor -= 1;
        }
        if saw_digit {
            return true;
        }
    }
    false
}

fn json_string(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let rest = text.get(text.find(&needle)? + needle.len()..)?;
    let rest = rest.get(rest.find(':')? + 1..)?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn json_u32(text: &str, key: &str) -> Option<u32> {
    let needle = format!("\"{key}\"");
    let rest = text.get(text.find(&needle)? + needle.len()..)?;
    let rest = rest.get(rest.find(':')? + 1..)?.trim_start();
    let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}
