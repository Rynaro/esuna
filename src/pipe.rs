//! Eligible output shapers for a single pipe: `head`, `tail`, and `grep`.
//! Words must be literals after quote removal. Anything else is declined.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipeKind {
    Head,
    Tail,
    Grep,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Shaper {
    Head(Vec<String>),
    Tail(Vec<String>),
    Grep(Vec<String>),
}

impl Shaper {
    pub(crate) fn argv(&self) -> &[String] {
        match self {
            Shaper::Head(argv) | Shaper::Tail(argv) | Shaper::Grep(argv) => argv,
        }
    }

    pub(crate) fn kind(&self) -> PipeKind {
        match self {
            Shaper::Head(_) => PipeKind::Head,
            Shaper::Tail(_) => PipeKind::Tail,
            Shaper::Grep(_) => PipeKind::Grep,
        }
    }

    pub(crate) fn is_grep(&self) -> bool {
        matches!(self, Shaper::Grep(_))
    }
}

/// `None` when the text is not a supported shaper. Callers must not run it.
pub fn parse_shaper(input: &str) -> Option<Shaper> {
    parse_shaper_with(input, true)
}

/// Automatic rewrites buffer the producer to EOF before running the shaper.
/// Leave consumers with an early output limit in the original shell pipeline.
pub(crate) fn parse_rewrite_shaper(input: &str) -> Option<Shaper> {
    parse_shaper_with(input, false)
}

fn parse_shaper_with(input: &str, allow_early_exit: bool) -> Option<Shaper> {
    let words = literal_words(input)?;
    let name = words.first()?;
    match name.as_str() {
        "head" if allow_early_exit => parse_head_tail(&words).map(Shaper::Head),
        "tail" => parse_head_tail(&words).map(Shaper::Tail),
        "grep" => parse_grep(&words, allow_early_exit).map(Shaper::Grep),
        _ => None,
    }
}

fn parse_head_tail(words: &[String]) -> Option<Vec<String>> {
    let mut i = 1;
    while i < words.len() {
        let word = words[i].as_str();
        if word == "-n" || word == "-c" {
            let count = words.get(i + 1)?;
            if !is_digits(count) {
                return None;
            }
            i += 2;
            continue;
        }
        if let Some(rest) = word.strip_prefix("-n").filter(|rest| !rest.is_empty()) {
            if is_digits(rest) {
                i += 1;
                continue;
            }
            return None;
        }
        if let Some(rest) = word.strip_prefix("-c").filter(|rest| !rest.is_empty()) {
            if is_digits(rest) {
                i += 1;
                continue;
            }
            return None;
        }
        if let Some(rest) = word.strip_prefix('-') {
            if !rest.is_empty() && is_digits(rest) {
                i += 1;
                continue;
            }
        }
        return None;
    }
    Some(words.to_vec())
}

fn parse_grep(words: &[String], allow_early_exit: bool) -> Option<Vec<String>> {
    let mut i = 1;
    let mut patterns = 0usize;
    while i < words.len() {
        let word = words[i].as_str();
        if word == "--color=never" {
            i += 1;
            continue;
        }
        if word == "-e" {
            words.get(i + 1)?;
            patterns += 1;
            i += 2;
            continue;
        }
        if word.strip_prefix("-e").is_some_and(|rest| !rest.is_empty()) {
            patterns += 1;
            i += 1;
            continue;
        }
        if matches!(word, "-m" | "-A" | "-B" | "-C") {
            let count = words.get(i + 1)?;
            if (!allow_early_exit && word == "-m") || !is_digits(count) {
                return None;
            }
            i += 2;
            continue;
        }
        if let Some((flag, count)) = attached_count(word) {
            if (!allow_early_exit && flag == "-m") || !is_digits(count) {
                return None;
            }
            i += 1;
            continue;
        }
        if is_grep_cluster(word) {
            i += 1;
            continue;
        }
        if word.starts_with('-') {
            return None;
        }
        patterns += 1;
        i += 1;
    }
    (patterns == 1).then(|| words.to_vec())
}

fn attached_count(word: &str) -> Option<(&'static str, &str)> {
    for flag in ["-m", "-A", "-B", "-C"] {
        if let Some(rest) = word.strip_prefix(flag) {
            if !rest.is_empty() {
                return Some((flag, rest));
            }
        }
    }
    None
}

fn is_grep_cluster(word: &str) -> bool {
    let Some(flags) = word.strip_prefix('-') else {
        return false;
    };
    !flags.is_empty()
        && !flags.starts_with('-')
        && flags
            .chars()
            .all(|c| matches!(c, 'E' | 'F' | 'i' | 'v' | 'n' | 'c'))
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Shell words with quotes removed. Rejects expansions, globs, and redirections
/// so the shaper can be spawned as argv with no shell.
fn literal_words(input: &str) -> Option<Vec<String>> {
    if input.chars().any(|c| c == '$' || c == '`' || c == '~') {
        return None;
    }
    let mut words = Vec::new();
    let mut chars = input.chars().peekable();
    while chars.peek().is_some() {
        while chars.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        let mut word = String::new();
        let mut started = false;
        let mut quote: Option<char> = None;
        while let Some(c) = chars.peek().copied() {
            if let Some(q) = quote {
                chars.next();
                if c == q {
                    quote = None;
                    continue;
                }
                if q == '"' && c == '\\' {
                    let escaped = chars.next()?;
                    word.push(escaped);
                    continue;
                }
                word.push(c);
                continue;
            }
            if c.is_ascii_whitespace() {
                break;
            }
            chars.next();
            if c == '\'' || c == '"' {
                quote = Some(c);
                started = true;
                continue;
            }
            if c.is_ascii_control() || is_unquoted_meta(c) {
                return None;
            }
            word.push(c);
            started = true;
        }
        if quote.is_some() {
            return None;
        }
        if started {
            words.push(word);
        }
    }
    Some(words)
}

fn is_unquoted_meta(c: char) -> bool {
    matches!(
        c,
        '*' | '?' | '[' | '{' | '<' | '>' | ';' | '&' | '|' | '(' | ')' | '\\' | '\0'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_argv(input: &str, expected: &[&str]) {
        let parsed = parse_shaper(input).unwrap_or_else(|| panic!("parse {input}"));
        let got: Vec<&str> = parsed.argv().iter().map(String::as_str).collect();
        assert_eq!(got, expected, "{input}");
    }

    #[test]
    fn head_and_tail_accept_only_count_flags() {
        assert_argv("head", &["head"]);
        assert_argv("tail -n 20", &["tail", "-n", "20"]);
        assert_argv("tail -n20", &["tail", "-n20"]);
        assert_argv("head -50", &["head", "-50"]);
        assert_argv("head -c 10", &["head", "-c", "10"]);
        assert_argv("head -c10", &["head", "-c10"]);
        assert!(parse_shaper("tail -f").is_none());
        assert!(parse_shaper("tail -F").is_none());
        assert!(parse_shaper("tail --follow").is_none());
        assert!(parse_shaper("tail --pid 1").is_none());
        assert!(parse_shaper("tail +10").is_none());
        assert!(parse_shaper("tail -n +10").is_none());
        assert!(parse_shaper("head -n").is_none());
        assert!(parse_shaper("head file").is_none());
    }

    #[test]
    fn grep_keeps_one_literal_pattern() {
        assert_argv("grep -n foo", &["grep", "-n", "foo"]);
        assert_argv(
            "grep --color=never -E -e 'a b'",
            &["grep", "--color=never", "-E", "-e", "a b"],
        );
        assert_argv("grep 'foo bar'", &["grep", "foo bar"]);
        assert_argv("grep '*'", &["grep", "*"]);
        assert_argv("grep -m 1 foo", &["grep", "-m", "1", "foo"]);
        assert_argv("grep -m1 foo", &["grep", "-m1", "foo"]);
        assert!(parse_shaper("grep -q x").is_none());
        assert!(parse_shaper("grep -r x").is_none());
        assert!(parse_shaper("grep -l x").is_none());
        assert!(parse_shaper("grep -f x").is_none());
        assert!(parse_shaper("grep foo bar").is_none());
        assert!(parse_shaper("grep").is_none());
        assert!(parse_shaper("grep *").is_none());
        assert!(parse_shaper("grep --color=always foo").is_none());
    }

    #[test]
    fn hostile_strings_do_not_parse() {
        assert!(parse_shaper("wc -l").is_none());
        assert!(parse_shaper("sh -c x").is_none());
        assert!(parse_shaper("head; touch canary").is_none());
        assert!(parse_shaper("head $(x)").is_none());
        assert!(parse_shaper("head `x`").is_none());
        assert!(parse_shaper("head ~").is_none());
        assert!(parse_shaper("head > out").is_none());
        assert!(parse_shaper("less").is_none());
        assert!(parse_shaper("awk '{print}'").is_none());
    }
}
