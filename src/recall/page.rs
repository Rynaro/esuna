use aho_corasick::AhoCorasick;
use sha2::{Digest, Sha256};
use std::cell::OnceCell;
use std::io::{self, Write};

const CURSOR_PREFIX: &str = "--cursor ";
const POSITION_DIGITS: usize = 16;
const TAG_BYTES: usize = 16;
const CONTINUATION_BYTES: usize =
    CURSOR_PREFIX.len() + "1..\n".len() + POSITION_DIGITS + 2 * TAG_BYTES;
const INVALID_CURSOR: &str = "invalid recall cursor";

pub(crate) enum Request<'a> {
    First,
    Resume(Cursor<'a>),
}

pub(crate) struct Cursor<'a> {
    offset: usize,
    token: &'a str,
}

impl<'a> Cursor<'a> {
    pub(crate) fn parse(token: &'a str) -> Result<Self, String> {
        let (position, tag) = token
            .strip_prefix("1.")
            .and_then(|tail| tail.split_once('.'))
            .ok_or(INVALID_CURSOR)?;
        if position.len() != POSITION_DIGITS
            || tag.len() != 2 * TAG_BYTES
            || !position
                .bytes()
                .chain(tag.bytes())
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(INVALID_CURSOR.into());
        }
        let offset = usize::from_str_radix(position, 16).map_err(|_| INVALID_CURSOR)?;
        Ok(Self { offset, token })
    }
}

pub(super) fn run(
    text: &str,
    literals: &mut [&str],
    cap: usize,
    request: Request<'_>,
) -> Result<(i32, bool), String> {
    literals.sort_unstable();
    let context = OnceCell::new();
    let token = |offset| {
        encode_cursor(
            context.get_or_init(|| cursor_context(text, literals)),
            offset,
        )
    };
    let start = match request {
        Request::First => 0,
        Request::Resume(cursor) => {
            let offset = cursor.offset;
            if offset == 0
                || offset >= text.len()
                || text.as_bytes()[offset - 1] != b'\n'
                || token(offset) != cursor.token
            {
                return Err("recall cursor does not match this archive and literal set".into());
            }
            offset
        }
    };
    let matcher = match &*literals {
        [_] => None,
        literals => Some(
            AhoCorasick::new(literals.iter().copied())
                .map_err(|_| "could not prepare --fixed-strings literals")?,
        ),
    };
    let matches = |line: &str| match &matcher {
        Some(matcher) => matcher.is_match(line),
        None => line.contains(literals[0]),
    };

    let remaining = &text[start..];
    let (until, next) = match select(remaining, cap, matches) {
        Selection::Empty => return Ok((1, false)),
        Selection::Complete => (remaining.len(), None),
        Selection::Partial(next) => (next, Some(token(start + next))),
        Selection::Blocked(needed) => {
            let hint = format!("--max-bytes {needed}\n");
            if hint.len() <= cap {
                io::stderr()
                    .lock()
                    .write_all(hint.as_bytes())
                    .map_err(|err| err.to_string())?;
            }
            return Ok((3, false));
        }
    };
    let mut stdout = io::stdout().lock();
    for line in remaining[..until]
        .split_inclusive('\n')
        .filter(|line| matches(line))
    {
        stdout
            .write_all(line.as_bytes())
            .map_err(|err| err.to_string())?;
    }
    stdout.flush().map_err(|err| err.to_string())?;
    drop(stdout);
    if let Some(next) = next {
        let continuation = format!("{CURSOR_PREFIX}{next}\n");
        debug_assert_eq!(continuation.len(), CONTINUATION_BYTES);
        io::stderr()
            .lock()
            .write_all(continuation.as_bytes())
            .map_err(|err| err.to_string())?;
        Ok((3, true))
    } else {
        Ok((0, true))
    }
}

enum Selection {
    Empty,
    Complete,
    Partial(usize),
    Blocked(usize),
}

fn select(text: &str, cap: usize, matches: impl Fn(&str) -> bool) -> Selection {
    let partial_cap = cap.saturating_sub(CONTINUATION_BYTES);
    let mut offset = 0;
    let mut matched_bytes = 0;
    let mut first_match_bytes = 0;
    let mut next = None;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        if !matches(line) {
            continue;
        }
        if matched_bytes == 0 {
            first_match_bytes = line.len();
        }
        matched_bytes += line.len();
        if matched_bytes > partial_cap {
            next.get_or_insert(start);
        }
        // A final page can use the full cap. Reserve cursor space only after
        // seeing a hit that proves this is a partial page.
        if matched_bytes > cap {
            return if first_match_bytes <= partial_cap {
                Selection::Partial(next.expect("a full page exceeds the partial cap"))
            } else {
                Selection::Blocked(first_match_bytes + CONTINUATION_BYTES)
            };
        }
    }
    if matched_bytes == 0 {
        Selection::Empty
    } else {
        Selection::Complete
    }
}

fn cursor_context(text: &str, literals: &[&str]) -> Sha256 {
    let mut digest = Sha256::new();
    digest.update(b"esuna-literal-recall-page-v1");
    digest.update((text.len() as u64).to_be_bytes());
    digest.update(text.as_bytes());
    digest.update((literals.len() as u64).to_be_bytes());
    for literal in literals {
        digest.update((literal.len() as u64).to_be_bytes());
        digest.update(literal.as_bytes());
    }
    digest
}

fn encode_cursor(context: &Sha256, offset: usize) -> String {
    let mut digest = context.clone();
    digest.update((offset as u64).to_be_bytes());
    let tag = super::hex_encode(&digest.finalize()[..TAG_BYTES]);
    format!("1.{offset:0POSITION_DIGITS$x}.{tag}")
}
