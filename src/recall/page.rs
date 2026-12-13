use aho_corasick::AhoCorasick;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use sha2::{Digest, Sha256};
use std::cell::OnceCell;
use std::io::{self, Write};

const CURSOR_PREFIX: &str = "--cursor ";
const CURSOR_VERSION: u8 = 1;
const TAG_BYTES: usize = 16;
const INVALID_CURSOR: &str = "invalid recall cursor";

#[derive(Clone, Copy)]
enum OffsetWidth {
    Short,
    Long,
}

impl OffsetWidth {
    fn for_archive(archive_len: u64) -> Self {
        if u32::try_from(archive_len).is_ok() {
            Self::Short
        } else {
            Self::Long
        }
    }

    fn offset_bytes(self) -> usize {
        match self {
            Self::Short => 4,
            Self::Long => 8,
        }
    }

    fn token_bytes(self) -> usize {
        match self {
            Self::Short => 28,
            Self::Long => 34,
        }
    }

    fn continuation_bytes(self) -> usize {
        CURSOR_PREFIX.len() + self.token_bytes() + 1
    }
}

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
        let width = if token.len() == OffsetWidth::Short.token_bytes() {
            OffsetWidth::Short
        } else if token.len() == OffsetWidth::Long.token_bytes() {
            OffsetWidth::Long
        } else {
            return Err(INVALID_CURSOR.into());
        };
        let raw = URL_SAFE_NO_PAD.decode(token).map_err(|_| INVALID_CURSOR)?;
        let offset_bytes = width.offset_bytes();
        if raw.len() != 1 + offset_bytes + TAG_BYTES || raw[0] != CURSOR_VERSION {
            return Err(INVALID_CURSOR.into());
        }
        let mut offset = [0; 8];
        offset[8 - offset_bytes..].copy_from_slice(&raw[1..1 + offset_bytes]);
        let offset = usize::try_from(u64::from_be_bytes(offset)).map_err(|_| INVALID_CURSOR)?;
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
    let width = OffsetWidth::for_archive(text.len() as u64);
    let continuation_bytes = width.continuation_bytes();
    let context = OnceCell::new();
    let token = |offset: usize| {
        encode_cursor(
            context.get_or_init(|| cursor_context(text, literals)),
            offset as u64,
            width,
        )
    };
    let start = match request {
        Request::First => 0,
        Request::Resume(cursor) => {
            let offset = cursor.offset;
            if offset == 0
                || offset >= text.len()
                || text.as_bytes()[offset - 1] != b'\n'
                || cursor.token.len() != width.token_bytes()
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
    let (until, next) = match select(remaining, cap, continuation_bytes, matches) {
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
        debug_assert_eq!(continuation.len(), continuation_bytes);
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

fn select(
    text: &str,
    cap: usize,
    continuation_bytes: usize,
    matches: impl Fn(&str) -> bool,
) -> Selection {
    let partial_cap = cap.saturating_sub(continuation_bytes);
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
                Selection::Blocked(first_match_bytes + continuation_bytes)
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

fn encode_cursor(context: &Sha256, offset: u64, width: OffsetWidth) -> String {
    let mut raw = [0; 25];
    raw[0] = CURSOR_VERSION;
    let tag_start = match width {
        OffsetWidth::Short => {
            let offset = u32::try_from(offset).expect("continuation fits the decoded archive");
            raw[1..5].copy_from_slice(&offset.to_be_bytes());
            5
        }
        OffsetWidth::Long => {
            raw[1..9].copy_from_slice(&offset.to_be_bytes());
            9
        }
    };
    let mut digest = context.clone();
    digest.update(offset.to_be_bytes());
    let end = tag_start + TAG_BYTES;
    raw[tag_start..end].copy_from_slice(&digest.finalize()[..TAG_BYTES]);
    URL_SAFE_NO_PAD.encode(&raw[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_width_changes_for_archives_larger_than_u32() {
        let context = cursor_context("archive contents", &["key"]);
        for (archive_len, offset, encoded_len, continuation_len) in [
            (u64::from(u32::MAX), 14, 28, 38),
            (u64::from(u32::MAX) + 3, u64::from(u32::MAX) + 1, 34, 44),
        ] {
            let width = OffsetWidth::for_archive(archive_len);
            let token = encode_cursor(&context, offset, width);
            assert_eq!(token.len(), encoded_len);
            assert_eq!(width.continuation_bytes(), continuation_len);
            let raw = URL_SAFE_NO_PAD.decode(&token).unwrap();
            assert_eq!(raw[0], CURSOR_VERSION);
            assert_eq!(
                &raw[1..1 + width.offset_bytes()],
                &offset.to_be_bytes()[8 - width.offset_bytes()..]
            );
            if let Ok(offset) = usize::try_from(offset) {
                assert_eq!(Cursor::parse(&token).unwrap().offset, offset);
            }
        }
    }

    #[test]
    fn cursor_rejects_noncanonical_encoding_and_wrong_version() {
        let mut raw = [0; 25];
        raw[0] = CURSOR_VERSION + 1;
        assert!(Cursor::parse(&URL_SAFE_NO_PAD.encode(raw)).is_err());

        raw[0] = CURSOR_VERSION;
        let token = URL_SAFE_NO_PAD.encode(raw);
        assert!(token.ends_with('A'));
        let padded = format!("{token}==");
        let trailing_bits = format!("{}B", &token[..token.len() - 1]);
        assert!(Cursor::parse(&padded).is_err());
        assert!(Cursor::parse(&trailing_bits).is_err());
    }
}
