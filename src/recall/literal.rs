use aho_corasick::AhoCorasick;
use std::collections::HashSet;
use std::io::{self, Write};
use std::path::Path;

const DEFAULT_MAX_BYTES: usize = 4000;

pub(crate) fn run(
    path: &Path,
    bytes: &[u8],
    mut literals: Vec<&str>,
    max_bytes: Option<usize>,
    page: Option<super::page::Request<'_>>,
) -> Result<i32, String> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| "literal recall requires a UTF-8 text archive")?;
    if text.contains('\0') {
        return Err("literal recall requires a text archive without NUL bytes".into());
    }
    if literals.len() > 1 {
        let mut seen = HashSet::new();
        literals.retain(|literal| seen.insert(*literal));
    }

    let max_bytes = max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
    if let Some(page) = page {
        let (status, delivered) = super::page::run(text, &mut literals, max_bytes, page)?;
        if delivered {
            record_delivery(path);
        }
        return Ok(status);
    }
    let mut budget = OutputBudget {
        remaining: max_bytes,
        first_omitted: None,
    };
    {
        let mut stdout = io::stdout().lock();
        match literals.as_slice() {
            [literal] => write_matching(&mut stdout, text, &mut budget, |line| {
                line.contains(literal)
            }),
            literals => {
                let matcher = AhoCorasick::new(literals)
                    .map_err(|_| "could not prepare --fixed-strings literals")?;
                if text.len() <= max_bytes {
                    write_matching(&mut stdout, text, &mut budget, |line| {
                        matcher.is_match(line)
                    })
                } else {
                    write_batch(&mut stdout, text, literals, &matcher, &mut budget)
                }
            }
        }
        .and_then(|()| stdout.flush())
        .map_err(|err| err.to_string())?;
    }
    if let Some(row) = budget.first_omitted {
        let guidance = format!("esuna: matching lines omitted. Use --lines {row}:{row} to read the first omitted archive line.\n");
        let short = "esuna: matching lines omitted\n";
        let hint = [guidance.as_str(), short]
            .into_iter()
            .find(|hint| hint.len() <= budget.remaining);
        if let Some(hint) = hint {
            io::stderr()
                .lock()
                .write_all(hint.as_bytes())
                .map_err(|err| err.to_string())?;
        }
    }
    let delivered = budget.remaining < max_bytes;
    if delivered {
        record_delivery(path);
    }
    Ok(if budget.first_omitted.is_some() {
        3
    } else if delivered {
        0
    } else {
        1
    })
}

fn record_delivery(path: &Path) {
    if let Some(hash) = super::archive_hash(path) {
        crate::history::record_recall(&hash, "lines");
    }
}

struct OutputBudget {
    remaining: usize,
    first_omitted: Option<usize>,
}

impl OutputBudget {
    fn omit(&mut self, number: usize) {
        self.first_omitted = Some(
            self.first_omitted
                .map_or(number, |earlier| earlier.min(number)),
        );
    }
}

fn write_matching(
    out: &mut impl Write,
    text: &str,
    budget: &mut OutputBudget,
    matches: impl Fn(&str) -> bool,
) -> io::Result<()> {
    for (index, line) in text.split_inclusive('\n').enumerate() {
        if !matches(line) {
            continue;
        }
        if line.len() > budget.remaining {
            budget.omit(index + 1);
            continue;
        }
        out.write_all(line.as_bytes())?;
        budget.remaining -= line.len();
    }
    Ok(())
}

struct Line<'a> {
    number: usize,
    text: &'a str,
}

struct Coverage<'a> {
    literals: Vec<&'a str>,
    seen: Vec<bool>,
    remaining: usize,
    reduced_matcher: Option<AhoCorasick>,
    active_literal_bytes: usize,
    redundant_matches: usize,
}

impl<'a> Coverage<'a> {
    const DIRECT_MATCH_LIMIT: usize = 8;

    fn new(literals: &[&'a str]) -> Self {
        Self {
            literals: literals.to_vec(),
            seen: vec![false; literals.len()],
            remaining: literals.len(),
            reduced_matcher: None,
            active_literal_bytes: literals.iter().map(|literal| literal.len()).sum(),
            redundant_matches: 0,
        }
    }

    fn claim(&mut self, line: &str, full_matcher: &AhoCorasick) -> io::Result<bool> {
        let before = self.remaining;
        if self.literals.len() <= Self::DIRECT_MATCH_LIMIT {
            self.literals.retain(|literal| !line.contains(literal));
            self.remaining = self.literals.len();
            return Ok(self.remaining < before);
        }

        let matcher = self.reduced_matcher.as_ref().unwrap_or(full_matcher);
        for occurrence in matcher.find_overlapping_iter(line) {
            let seen = &mut self.seen[occurrence.pattern().as_usize()];
            if *seen {
                self.redundant_matches = self.redundant_matches.saturating_add(1);
            } else {
                *seen = true;
                self.remaining -= 1;
                if self.remaining == 0 {
                    break;
                }
            }
        }
        // Compact after a large drop in pending terms, or once enough discarded matches
        // have accumulated to justify rebuilding even when most terms are still pending.
        if self.remaining <= self.literals.len() / 2
            || self.remaining <= Self::DIRECT_MATCH_LIMIT
            || self.redundant_matches >= self.active_literal_bytes
        {
            let mut seen = self.seen.iter();
            self.literals.retain(|_| seen.next() == Some(&false));
            self.seen.truncate(self.remaining);
            self.seen.fill(false);
            self.active_literal_bytes = self.literals.iter().map(|literal| literal.len()).sum();
            self.redundant_matches = 0;
            self.reduced_matcher = if self.remaining > Self::DIRECT_MATCH_LIMIT {
                Some(AhoCorasick::new(&self.literals).map_err(io::Error::other)?)
            } else {
                None
            };
        }
        Ok(self.remaining < before)
    }
}

fn write_batch(
    out: &mut impl Write,
    text: &str,
    literals: &[&str],
    matcher: &AhoCorasick,
    budget: &mut OutputBudget,
) -> io::Result<()> {
    let mut representatives = Vec::<Line<'_>>::new();
    let mut extras = Vec::<Line<'_>>::new();
    let mut representative_remaining = budget.remaining;
    let mut coverage = Coverage::new(literals);

    for (index, line) in text.split_inclusive('\n').enumerate() {
        // Overlapping keys on one affordable row can all be represented by it.
        let reserve = coverage.remaining > 0
            && line.len() <= representative_remaining
            && coverage.claim(line, matcher)?;
        if !reserve && !matcher.is_match(line) {
            continue;
        }

        let selected = Line {
            number: index + 1,
            text: line,
        };
        if reserve {
            // Only the extra rows may be evicted to make room for a new key.
            while line.len() > budget.remaining {
                let extra = extras.pop().expect("reserved line fits without extra rows");
                budget.remaining += extra.text.len();
                budget.omit(extra.number);
            }
            representative_remaining -= line.len();
            budget.remaining -= line.len();
            representatives.push(selected);
        } else if line.len() <= budget.remaining {
            budget.remaining -= line.len();
            extras.push(selected);
        } else {
            budget.omit(selected.number);
        }
    }

    let mut extras = extras.into_iter().peekable();
    for representative in representatives {
        while let Some(extra) = extras.next_if(|extra| extra.number < representative.number) {
            out.write_all(extra.text.as_bytes())?;
        }
        out.write_all(representative.text.as_bytes())?;
    }
    for extra in extras {
        out.write_all(extra.text.as_bytes())?;
    }
    Ok(())
}
