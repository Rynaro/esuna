use crate::filters::Filter;

struct Segment<'a> {
    text: &'a str,
    op_after: &'a str,
    pipeline: bool,
}

/// `Some` when at least one segment was wrapped. `None` leaves the command untouched.
pub fn rewrite(command: &str, filters: &[Filter]) -> Option<String> {
    let segments = split(command)?;
    let mut changed = false;
    let mut out = String::new();
    for segment in segments {
        if let Some(wrapped) = wrap_segment(segment.text, segment.pipeline, filters) {
            changed = true;
            out.push_str(&wrapped);
        } else {
            out.push_str(segment.text);
        }
        out.push_str(segment.op_after);
    }
    changed.then_some(out)
}

fn split(command: &str) -> Option<Vec<Segment<'_>>> {
    let bytes = command.as_bytes();
    let mut segments = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut quote: Option<u8> = None;
    let mut pipeline = false;
    while i < bytes.len() {
        let c = bytes[i];
        if quote == Some(b'\'') {
            if c == b'\'' {
                quote = None;
            }
            i += 1;
            continue;
        }
        if quote == Some(b'"') {
            if c == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if c == b'"' {
                quote = None;
                i += 1;
                continue;
            }
            if is_substitution(bytes, i) {
                return None;
            }
            i += 1;
            continue;
        }
        match c {
            b'\'' | b'"' => {
                quote = Some(c);
                i += 1;
            }
            b'\\' if bytes.get(i + 1) == Some(&b'\n') => i += 2,
            b'\n' => return None,
            b'`' => return None,
            b'$' | b'<' | b'>' if refused_op(bytes, i) => return None,
            b'>' | b'<' if is_fd_dup(bytes, i) => i += fd_dup_len(bytes, i),
            b'|' if bytes.get(i + 1) == Some(&b'|') => {
                push(&mut segments, command, start, i, "", pipeline);
                start = i + 2;
                pipeline = false;
                i += 2;
            }
            b'|' => {
                pipeline = true;
                i += 1;
            }
            b'&' if bytes.get(i + 1) == Some(&b'&') => {
                push(&mut segments, command, start, i, "", pipeline);
                start = i + 2;
                pipeline = false;
                i += 2;
            }
            b';' => {
                push(&mut segments, command, start, i, "", pipeline);
                start = i + 1;
                pipeline = false;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if quote.is_some() {
        return None;
    }
    push(&mut segments, command, start, command.len(), "", pipeline);
    // Re-attach the exact operator text, which the loop stored as empty and
    // left in the following segment's leading characters. Operators stay in
    // place because segment slices cover the gaps: `start` begins immediately
    // after the operator, so the operator bytes are not in any slice yet.
    // Rebuild so operators are copied from the source.
    Some(stitch(command, &segments))
}

fn stitch<'a>(command: &'a str, parts: &[Segment<'a>]) -> Vec<Segment<'a>> {
    if parts.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<Segment<'a>> = Vec::with_capacity(parts.len());
    let mut cursor = 0;
    for (idx, part) in parts.iter().enumerate() {
        let start = part.text.as_ptr() as usize - command.as_ptr() as usize;
        let end = start + part.text.len();
        if idx > 0 {
            let op = &command[cursor..start];
            if let Some(prev) = out.last_mut() {
                prev.op_after = op;
            }
        }
        out.push(Segment {
            text: part.text,
            op_after: "",
            pipeline: part.pipeline,
        });
        cursor = end;
    }
    if let Some(last) = out.last_mut() {
        last.op_after = &command[cursor..];
    }
    out
}

fn push<'a>(
    segments: &mut Vec<Segment<'a>>,
    command: &'a str,
    start: usize,
    end: usize,
    op_after: &'a str,
    pipeline: bool,
) {
    segments.push(Segment {
        text: &command[start..end],
        op_after,
        pipeline,
    });
}

fn is_substitution(bytes: &[u8], i: usize) -> bool {
    (bytes[i] == b'$' && bytes.get(i + 1) == Some(&b'(')) || bytes[i] == b'`'
}

fn refused_op(bytes: &[u8], i: usize) -> bool {
    let c = bytes[i];
    if c == b'$' && bytes.get(i + 1) == Some(&b'(') {
        return true;
    }
    if c == b'<' && (bytes.get(i + 1) == Some(&b'<') || bytes.get(i + 1) == Some(&b'(')) {
        return true;
    }
    if c == b'>' && bytes.get(i + 1) == Some(&b'(') {
        return true;
    }
    if (c == b'>' || c == b'<') && !is_fd_dup(bytes, i) {
        return true;
    }
    false
}

fn is_fd_dup(bytes: &[u8], i: usize) -> bool {
    bytes.get(i + 1) == Some(&b'&') && matches!(bytes.get(i + 2), Some(b'-') | Some(b'0'..=b'9'))
}

fn fd_dup_len(bytes: &[u8], i: usize) -> usize {
    let mut n = 2;
    if bytes.get(i + 2).is_some_and(|c| c.is_ascii_digit()) {
        n = 3;
        while bytes.get(i + n).is_some_and(|c| c.is_ascii_digit()) {
            n += 1;
        }
    }
    n
}

fn wrap_segment(segment: &str, pipeline: bool, filters: &[Filter]) -> Option<String> {
    if pipeline || segment.trim().is_empty() {
        return None;
    }
    let words = words(segment);
    if words.is_empty() {
        return None;
    }
    let mut idx = 0;
    while idx < words.len() && is_assignment(&segment[words[idx].0..words[idx].1]) {
        let (name, value) = assignment(&segment[words[idx].0..words[idx].1])?;
        if name == "ESUNA_DISABLED" && (value == "1" || value == "true") {
            return None;
        }
        idx += 1;
    }
    if idx >= words.len() {
        return None;
    }
    if &segment[words[idx].0..words[idx].1] == "env" {
        idx += 1;
        idx = skip_env_args(segment, &words, idx)?;
    }
    if idx >= words.len() {
        return None;
    }
    let command = &segment[words[idx].0..];
    let token = &segment[words[idx].0..words[idx].1];
    if token == "esuna" {
        return None;
    }
    if !filters
        .iter()
        .any(|filter| filter.pattern.is_match(command.trim()))
    {
        return None;
    }
    let at = words[idx].0;
    Some(format!("{}esuna {}", &segment[..at], &segment[at..]))
}

fn skip_env_args(segment: &str, words: &[(usize, usize)], mut idx: usize) -> Option<usize> {
    while idx < words.len() {
        let word = &segment[words[idx].0..words[idx].1];
        if word == "--" {
            return Some(idx + 1);
        }
        if is_assignment(word) {
            idx += 1;
            continue;
        }
        if word == "-u" || word == "-C" {
            idx += 2;
            continue;
        }
        if word.starts_with("-u") || word == "-i" || word == "-0" || word == "-v" {
            idx += 1;
            continue;
        }
        if word.starts_with('-') {
            return None;
        }
        return Some(idx);
    }
    Some(idx)
}

fn words(segment: &str) -> Vec<(usize, usize)> {
    let bytes = segment.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        let mut quote: Option<u8> = None;
        while i < bytes.len() {
            let c = bytes[i];
            if let Some(q) = quote {
                if c == q {
                    quote = None;
                } else if q == b'"' && c == b'\\' {
                    i += 1;
                }
                i += 1;
                continue;
            }
            if c == b'\'' || c == b'"' {
                quote = Some(c);
                i += 1;
                continue;
            }
            if c.is_ascii_whitespace() {
                break;
            }
            i += 1;
        }
        out.push((start, i));
    }
    out
}

fn is_assignment(word: &str) -> bool {
    assignment(word).is_some()
}

fn assignment(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
    if name.is_empty()
        || !name
            .chars()
            .next()
            .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
    {
        return None;
    }
    if !name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric()) {
        return None;
    }
    Some((name, value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filters::builtin_filters;

    fn rw(command: &str) -> Option<String> {
        rewrite(command, &builtin_filters())
    }

    #[test]
    fn wraps_each_segment_and_leaves_operators() {
        assert_eq!(
            rw("cargo test && git status"),
            Some("esuna cargo test && esuna git status".into())
        );
        assert_eq!(
            rw("echo hi && cargo test"),
            Some("echo hi && esuna cargo test".into())
        );
        assert_eq!(
            rw("git status; git diff"),
            Some("esuna git status; esuna git diff".into())
        );
    }

    #[test]
    fn pipe_substitution_and_heredoc_stay() {
        assert_eq!(rw("cargo test | head"), None);
        assert_eq!(rw("echo $(cargo test)"), None);
        assert_eq!(rw("cargo test <<EOF"), None);
        assert_eq!(rw("cargo test > out.txt"), None);
    }

    #[test]
    fn fd_dup_and_env_prefixes_wrap() {
        assert_eq!(rw("cargo test 2>&1"), Some("esuna cargo test 2>&1".into()));
        assert_eq!(
            rw("FOO=1 cargo test"),
            Some("FOO=1 esuna cargo test".into())
        );
        assert_eq!(
            rw("env FOO=1 cargo test"),
            Some("env FOO=1 esuna cargo test".into())
        );
    }

    #[test]
    fn disabled_segment_is_not_wrapped() {
        assert_eq!(rw("ESUNA_DISABLED=1 cargo test"), None);
        assert_eq!(
            rw("ESUNA_DISABLED=1 cargo test && git status"),
            Some("ESUNA_DISABLED=1 cargo test && esuna git status".into())
        );
    }

    #[test]
    fn quoted_operator_is_not_a_separator() {
        assert_eq!(rw("echo \"cargo test && git status\""), None);
    }

    #[test]
    fn does_not_wrap_twice() {
        assert_eq!(rw("esuna cargo test"), None);
    }
}
