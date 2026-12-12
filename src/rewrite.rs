use crate::filters::Filter;
use crate::pipe::parse_shaper;

struct Segment<'a> {
    text: &'a str,
    op_after: &'a str,
    pipes: u8,
}

pub struct RewriteOpts {
    pub session: Option<String>,
}

/// `Some` when at least one segment was wrapped. `None` leaves the command untouched.
pub fn rewrite(command: &str, filters: &[Filter]) -> Option<String> {
    rewrite_with(command, filters, &RewriteOpts { session: None })
}

/// `rewrite` plus an optional session prefix on each wrapped segment.
pub fn rewrite_with(command: &str, filters: &[Filter], opts: &RewriteOpts) -> Option<String> {
    if command.contains("PIPESTATUS") || command.contains("pipestatus") {
        return None;
    }
    let segments = split(command)?;
    if pipefail_before_a_pipe(&segments) {
        return None;
    }
    let session = opts
        .session
        .as_deref()
        .and_then(crate::collapse::sanitize_session);
    let mut changed = false;
    let mut out = String::new();
    for segment in segments {
        if let Some(wrapped) = wrap_segment(
            segment.text,
            segment.pipes,
            segment.op_after,
            filters,
            session.as_deref(),
        ) {
            changed = true;
            out.push_str(&wrapped);
        } else {
            out.push_str(segment.text);
        }
        out.push_str(segment.op_after);
    }
    changed.then_some(out)
}

fn pipefail_before_a_pipe(segments: &[Segment<'_>]) -> bool {
    let mut armed = false;
    for segment in segments {
        if segment.pipes > 0 && armed {
            return true;
        }
        if is_pipefail(segment.text) {
            armed = true;
        }
    }
    false
}

fn is_pipefail(text: &str) -> bool {
    let words = words(text);
    if words.len() != 3 {
        return false;
    }
    let bare = |idx: usize| bare_word(&text[words[idx].0..words[idx].1]);
    bare(0) == "set" && bare(1) == "-o" && bare(2) == "pipefail"
}

fn bare_word(word: &str) -> &str {
    let bytes = word.as_bytes();
    if word.len() >= 2
        && ((bytes[0] == b'\'' && bytes[word.len() - 1] == b'\'')
            || (bytes[0] == b'"' && bytes[word.len() - 1] == b'"'))
    {
        return &word[1..word.len() - 1];
    }
    word
}

fn split(command: &str) -> Option<Vec<Segment<'_>>> {
    let bytes = command.as_bytes();
    let mut segments = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut quote: Option<u8> = None;
    let mut pipes = 0u8;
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
                push(&mut segments, command, start, i, "", pipes);
                start = i + 2;
                pipes = 0;
                i += 2;
            }
            b'|' => {
                pipes = pipes.saturating_add(1);
                i += 1;
            }
            b'&' if bytes.get(i + 1) == Some(&b'&') => {
                push(&mut segments, command, start, i, "", pipes);
                start = i + 2;
                pipes = 0;
                i += 2;
            }
            b';' => {
                push(&mut segments, command, start, i, "", pipes);
                start = i + 1;
                pipes = 0;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if quote.is_some() {
        return None;
    }
    push(&mut segments, command, start, command.len(), "", pipes);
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
            pipes: part.pipes,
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
    pipes: u8,
) {
    segments.push(Segment {
        text: &command[start..end],
        op_after,
        pipes,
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

fn wrap_segment(
    segment: &str,
    pipes: u8,
    op_after: &str,
    filters: &[Filter],
    session: Option<&str>,
) -> Option<String> {
    if segment.trim().is_empty() || pipes > 1 {
        return None;
    }
    if pipes == 1 {
        let op = op_after.trim_start();
        if op.starts_with("&&") || op.starts_with("||") {
            return None;
        }
        return wrap_pipeline(segment, filters, session);
    }
    wrap_plain(segment, filters, session)
}

fn session_prefix(session: Option<&str>) -> String {
    match session {
        Some(id) if !id.is_empty() => format!("ESUNA_SESSION={id} "),
        _ => String::new(),
    }
}

/// Keep leading whitespace in place so `&&` stays separated from the next segment.
fn prefix_session(prefix: &str, session: Option<&str>) -> String {
    let ws_end = prefix
        .find(|ch: char| !ch.is_ascii_whitespace())
        .unwrap_or(prefix.len());
    format!(
        "{}{}{}",
        &prefix[..ws_end],
        session_prefix(session),
        &prefix[ws_end..]
    )
}

fn wrap_plain(segment: &str, filters: &[Filter], session: Option<&str>) -> Option<String> {
    let at = command_at(segment)?;
    let command = &segment[at..];
    if stream_denied(command) {
        return None;
    }
    if !filters
        .iter()
        .any(|filter| filter.pattern.is_match(command.trim()))
    {
        return None;
    }
    Some(format!(
        "{}esuna {}",
        prefix_session(&segment[..at], session),
        command
    ))
}

fn wrap_pipeline(segment: &str, filters: &[Filter], session: Option<&str>) -> Option<String> {
    let pipe_at = unquoted_pipe(segment)?;
    let stage = segment[..pipe_at].trim_end();
    let shaper = segment[pipe_at + 1..].trim();
    if shaper.is_empty() {
        return None;
    }
    let parsed = parse_shaper(shaper)?;
    let at = command_at(stage)?;
    let command = &stage[at..];
    if stream_denied(command) {
        return None;
    }
    let filter = filters
        .iter()
        .find(|filter| filter.pattern.is_match(command.trim()))?;
    if parsed.is_grep() && !filter.pipe_lossless_only() {
        return None;
    }
    Some(format!(
        "{}esuna --then {} {}",
        prefix_session(&stage[..at], session),
        posix_single_quote(shaper),
        command
    ))
}

/// Execute buffers the child, so a follow or watch flag would never flush.
/// The check is the word itself (`-f`, `--follow`, `-w`, `--watch`).
fn stream_denied(command: &str) -> bool {
    words(command).into_iter().any(|(start, end)| {
        let word = bare_word(&command[start..end]);
        is_stream_flag(word)
    })
}

fn is_stream_flag(word: &str) -> bool {
    matches!(word, "-f" | "-w" | "--follow" | "--watch")
        || word.starts_with("--follow=")
        || word.starts_with("--watch=")
}

fn command_at(segment: &str) -> Option<usize> {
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
    let token = &segment[words[idx].0..words[idx].1];
    if token == "esuna" {
        return None;
    }
    Some(words[idx].0)
}

/// Index of the only unquoted `|`. `||` is not a pipe and must not appear here.
fn unquoted_pipe(segment: &str) -> Option<usize> {
    let bytes = segment.as_bytes();
    let mut quote: Option<u8> = None;
    let mut found = None;
    let mut i = 0;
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
            b'|' if bytes.get(i + 1) == Some(&b'|') => return None,
            b'|' => {
                if found.is_some() {
                    return None;
                }
                found = Some(i);
                i += 1;
            }
            _ => i += 1,
        }
    }
    found
}

fn posix_single_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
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

/// Quote-aware `&&` / `||` / `;` pieces of `command`, for host-rule checks.
pub(crate) struct CommandPiece<'a> {
    pub text: &'a str,
    pub pipeline: bool,
}

pub(crate) fn command_pieces(command: &str) -> Option<Vec<CommandPiece<'_>>> {
    Some(
        split(command)?
            .into_iter()
            .map(|segment| CommandPiece {
                text: segment.text,
                pipeline: segment.pipes > 0,
            })
            .collect(),
    )
}

/// Argv of `segment` after leading assignments and a simple `env` prefix.
/// `None` when an `env` flag is not one this rewriter understands.
pub(crate) fn invocation_argv(segment: &str) -> Option<Vec<String>> {
    let words = words(segment);
    let mut idx = 0;
    while idx < words.len() && is_assignment(&segment[words[idx].0..words[idx].1]) {
        idx += 1;
    }
    if idx < words.len() && &segment[words[idx].0..words[idx].1] == "env" {
        idx += 1;
        idx = skip_env_args(segment, &words, idx)?;
    }
    Some(
        words
            .get(idx..)?
            .iter()
            .map(|(start, end)| unquote(&segment[*start..*end]))
            .collect(),
    )
}

fn unquote(word: &str) -> String {
    let bytes = word.as_bytes();
    if bytes.len() >= 2 {
        let quote = bytes[0];
        if (quote == b'"' || quote == b'\'') && bytes[bytes.len() - 1] == quote {
            let inner = &word[1..word.len() - 1];
            if quote == b'"' {
                return unescape_double(inner);
            }
            return inner.to_string();
        }
    }
    word.to_string()
}

fn unescape_double(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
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
    fn substitution_heredoc_and_redirection_stay() {
        assert_eq!(rw("echo $(cargo test)"), None);
        assert_eq!(rw("cargo test <<EOF"), None);
        assert_eq!(rw("cargo test > out.txt"), None);
        assert_eq!(rw("cargo test <(echo)"), None);
        assert_eq!(rw("cargo test >(echo)"), None);
        assert_eq!(rw("cargo test `echo hi`"), None);
        assert_eq!(rw("cargo test\n"), None);
        assert_eq!(rw("cargo test | head > out.txt"), None);
    }

    #[test]
    fn simple_shapers_wrap_and_other_pipes_stay() {
        assert_eq!(
            rw("cargo test | head"),
            Some("esuna --then 'head' cargo test".into())
        );
        assert_eq!(
            rw("cargo test | tail -n 20"),
            Some("esuna --then 'tail -n 20' cargo test".into())
        );
        assert_eq!(
            rw("git diff | head -50"),
            Some("esuna --then 'head -50' git diff".into())
        );
        assert_eq!(
            rw("rg foo | head"),
            Some("esuna --then 'head' rg foo".into())
        );
        assert_eq!(
            rw("git diff | grep foo"),
            Some("esuna --then 'grep foo' git diff".into())
        );
        assert_eq!(
            rw("FOO=1 cargo test | head"),
            Some("FOO=1 esuna --then 'head' cargo test".into())
        );
        assert_eq!(
            rw(r#"git diff | grep "it's here""#),
            Some(r#"esuna --then 'grep "it'\''s here"' git diff"#.into())
        );
        assert_eq!(rw("cargo test | grep ok"), None);
        assert_eq!(rw("cargo test | wc -l"), None);
        assert_eq!(rw("cargo test | tail -f"), None);
        assert_eq!(rw("cargo test | grep -q x"), None);
        assert_eq!(rw("a | b | c"), None);
        assert_eq!(rw("cargo test | tail && deploy"), None);
        assert_eq!(rw("cargo test | tail || x"), None);
        assert_eq!(rw("set -o pipefail; cargo test | tail"), None);
        assert_eq!(rw("esuna cargo test | head"), None);
        assert_eq!(
            rw("cargo test | tail; set -o pipefail"),
            Some("esuna --then 'tail' cargo test; set -o pipefail".into())
        );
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

    #[test]
    fn streaming_denylist_leaves_follow_and_watch_unwrapped() {
        assert_eq!(rw("docker logs -f web"), None);
        assert_eq!(rw("docker logs --follow web"), None);
        assert_eq!(rw("docker logs --follow=true web"), None);
        assert_eq!(rw("kubectl logs -f web"), None);
        assert_eq!(rw("kubectl get pods -w"), None);
        assert_eq!(rw("kubectl get pods --watch"), None);
        assert_eq!(rw("kubectl get pods --watch=true"), None);
        assert_eq!(rw("docker logs -f web | head"), None);
        assert_eq!(rw("docker build -f Dockerfile ."), None);
        assert_eq!(rw("git diff -w"), None);
        assert_eq!(rw("docker logs web"), Some("esuna docker logs web".into()));
        assert_eq!(
            rw("kubectl logs web"),
            Some("esuna kubectl logs web".into())
        );
        assert_eq!(
            rw("kubectl get pods"),
            Some("esuna kubectl get pods".into())
        );
        assert_eq!(
            rw("docker build -t demo ."),
            Some("esuna docker build -t demo .".into())
        );
        assert_eq!(
            rw("docker logs web && kubectl get pods -w"),
            Some("esuna docker logs web && kubectl get pods -w".into())
        );
    }

    #[test]
    fn session_prefix_is_sanitized_on_each_wrapped_segment() {
        let filters = builtin_filters();
        let opts = RewriteOpts {
            session: Some("fixture-claude".into()),
        };
        assert_eq!(
            rewrite_with("cargo test && git status", &filters, &opts).as_deref(),
            Some(
                "ESUNA_SESSION=fixture-claude esuna cargo test && ESUNA_SESSION=fixture-claude esuna git status"
            )
        );
        let hostile = format!("$({} -rf ~)\n\"'", "rm");
        let opts = RewriteOpts {
            session: Some(hostile),
        };
        assert_eq!(
            rewrite_with("cargo test", &filters, &opts).as_deref(),
            Some("ESUNA_SESSION=rm-rf esuna cargo test")
        );
        let opts = RewriteOpts {
            session: Some("$$$".into()),
        };
        assert_eq!(
            rewrite_with("cargo test", &filters, &opts).as_deref(),
            Some("esuna cargo test")
        );
    }
}
