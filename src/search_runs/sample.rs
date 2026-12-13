use super::{
    line_number, Filename, FocusMatcher, Row, BODY_BYTES, DISPLAY_BYTES, MAX_FIELDS, MIN_RUN,
};
use crate::budget::{self, Budget};
use std::collections::HashSet;

pub(super) fn render(
    text: &str,
    limits: &Budget,
    filename: Filename,
    preview_limit: usize,
    focus: Option<&FocusMatcher<'_>>,
) -> Option<String> {
    let max_lines = limits.max_lines.filter(|cap| *cap != 0)? as usize;
    let parts = budget::split(text);
    if parts.lines.len() <= max_lines && (focus.is_none() || text.len() <= DISPLAY_BYTES) {
        return None;
    }
    let max_bytes = limits
        .max_bytes
        .filter(|cap| *cap != 0)
        .map_or(BODY_BYTES, |cap| BODY_BYTES.min(cap as usize))
        .min(preview_limit);
    let max_line_bytes = limits.max_line_len.filter(|cap| *cap != 0).unwrap_or(300) as usize;
    let show_filename = match filename {
        Filename::Show => true,
        Filename::Hide => false,
        Filename::Auto { single_input } => {
            !single_input || line_number(parts.lines[0].split_once(':')?.0).is_none()
        }
    };
    let groups = groups(
        &parts.lines,
        show_filename,
        max_line_bytes,
        max_lines.min(max_bytes),
        focus.is_none(),
    )?;
    let multi_file = groups.len() > 1;
    let mut selection = Selection {
        focused: focus.is_some(),
        ..Selection::default()
    };
    let mut evidence = false;
    for (group_index, group) in groups.iter().enumerate() {
        let start = group.start;
        let end = groups
            .get(group_index + 1)
            .map_or(parts.lines.len(), |next| next.start);
        let lines = &parts.lines[start..end];
        let sparse = multi_file && lines.len() < MIN_RUN;
        let rows = || {
            lines
                .iter()
                .map(|line| SampleRow::parse(line, show_filename, max_line_bytes))
        };
        if let Some(matcher) = focus {
            for (offset, row) in rows().enumerate() {
                let row = row?;
                let matched = matcher.matches(row.payload);
                evidence |= matched;
                if matched
                    || offset == 0
                    || offset + 1 == lines.len()
                    || row.protected(lines[offset])
                {
                    selection.keep(start + offset, &parts, max_lines, max_bytes)?;
                }
            }
            continue;
        }
        let profile = group
            .shape
            .and_then(|shape| shape.candidate)
            .filter(|_| !sparse)
            .and_then(|pattern| {
                stable_fields(rows(), lines.len(), pattern).map(|fields| (pattern, fields))
            });
        if let Some((pattern, stable)) = profile {
            for (offset, row) in rows().enumerate() {
                let row = row?;
                let shape = Shape::parse(row.payload)?;
                let exceptional = row.protected(lines[offset])
                    || shape.pattern != pattern
                    || stable
                        .iter()
                        .zip(shape.values)
                        .any(|(value, field)| value.is_some_and(|value| value != field));
                evidence |= exceptional;
                if offset == 0 || offset + 1 == lines.len() || exceptional {
                    selection.keep(start + offset, &parts, max_lines, max_bytes)?;
                }
            }
        } else if multi_file {
            evidence |= sparse;
            for index in start..end {
                selection.keep(index, &parts, max_lines, max_bytes)?;
            }
        } else {
            return None;
        }
    }
    if !evidence {
        return None;
    }

    let Selection {
        indices: selected,
        bytes,
        rendered,
        focused,
    } = selection;
    let last = parts.lines.len() - 1;
    // Add adjacent original rows at each edge with the spare budget. Shrinking
    // an existing gap cannot increase the length of its omission marker.
    let extras = |range: &mut dyn Iterator<Item = usize>| {
        let mut spare = (max_bytes - bytes) / 2;
        range
            .take((max_lines - rendered) / 2)
            .take_while(|&index| {
                let Some(remaining) = spare.checked_sub(parts.lines[index].len() + parts.sep.len())
                else {
                    return false;
                };
                spare = remaining;
                true
            })
            .count()
    };
    let head = selected.windows(2).position(|pair| pair[1] - pair[0] > 1)?;
    let tail = selected
        .windows(2)
        .rposition(|pair| pair[1] - pair[0] > 1)?
        + 1;
    let first_gap = selected[head + 1] - selected[head] - 1;
    let last_gap = selected[tail] - selected[tail - 1] - 1;
    let shared = if head + 1 == tail { 2 } else { 1 };
    let head_edge = selected[head];
    let tail_edge = selected[tail];
    let leading = extras(&mut (head_edge + 1..=head_edge + first_gap / shared));
    let trailing = extras(&mut ((tail_edge - last_gap / shared)..tail_edge).rev());
    let mut body = String::new();
    let mut previous = None;
    for index in (0..=head_edge + leading)
        .chain(selected[head + 1..tail].iter().copied())
        .chain((tail_edge - trailing)..=last)
    {
        if let Some(prior) = previous {
            let gap = index - prior - 1;
            if gap > 0 {
                body.push_str(&omission_marker(gap, focused));
                body.push_str(parts.sep);
            }
        }
        body.push_str(parts.lines[index]);
        body.push_str(parts.sep);
        previous = Some(index);
    }
    if !parts.trailing {
        body.truncate(body.len() - parts.sep.len());
    }
    Some(body)
}

struct Group<'a> {
    start: usize,
    shape: Option<Majority<Pattern<'a>>>,
}

fn groups<'a>(
    lines: &[&'a str],
    show_filename: bool,
    max_line_bytes: usize,
    max_groups: usize,
    profile_shape: bool,
) -> Option<Vec<Group<'a>>> {
    let mut seen = HashSet::new();
    let mut groups: Vec<Group<'_>> = Vec::new();
    let mut previous: Option<SampleRow<'_>> = None;
    for (index, line) in lines.iter().enumerate() {
        let row = SampleRow::parse(line, show_filename, max_line_bytes)?;
        match previous {
            Some(prior) if prior.path == row.path => {
                if prior.number >= row.number {
                    return None;
                }
            }
            _ => {
                // Each group needs at least one retained row. Bound bookkeeping
                // by the display budget even before computing its exact cost.
                if groups.len() == max_groups || !seen.insert(row.path) {
                    return None;
                }
                groups.push(Group {
                    start: index,
                    shape: profile_shape.then(Majority::default),
                });
            }
        }
        // Keep one Boyer–Moore candidate per file while validating group order.
        let candidate = &mut groups.last_mut()?.shape;
        if let Some(majority) = candidate {
            if let Some(shape) = Shape::parse(row.payload) {
                majority.observe(shape.pattern);
            } else {
                *candidate = None;
            }
        }
        previous = Some(row);
    }
    Some(groups)
}

fn stable_fields<'a>(
    rows: impl Iterator<Item = Option<SampleRow<'a>>> + Clone,
    row_count: usize,
    pattern: Pattern<'a>,
) -> Option<[Option<&'a str>; MAX_FIELDS]> {
    let mut shape_count = 0;
    let mut spellings = [Majority::default(); MAX_FIELDS];
    for row in rows.clone() {
        let shape = Shape::parse(row?.payload)?;
        if shape.pattern == pattern {
            shape_count += 1;
            for (state, value) in spellings.iter_mut().zip(shape.values) {
                state.observe(value);
            }
        }
    }
    if shape_count < ninety_percent(row_count) {
        return None;
    }
    let mut counts = [0; MAX_FIELDS];
    for row in rows {
        let shape = Shape::parse(row?.payload)?;
        if shape.pattern == pattern {
            for (i, value) in shape.values.into_iter().enumerate() {
                counts[i] += usize::from(spellings[i].candidate == Some(value));
            }
        }
    }
    Some(std::array::from_fn(|i| {
        spellings[i]
            .candidate
            .filter(|_| counts[i] >= ninety_percent(shape_count))
    }))
}

#[derive(Default)]
struct Selection {
    indices: Vec<usize>,
    bytes: usize,
    rendered: usize,
    focused: bool,
}

impl Selection {
    fn keep(
        &mut self,
        index: usize,
        parts: &budget::Parts<'_>,
        max_lines: usize,
        max_bytes: usize,
    ) -> Option<()> {
        if let Some(&previous) = self.indices.last() {
            let gap = index - previous - 1;
            if gap > 0 {
                self.rendered += 1;
                self.bytes += omission_marker(gap, self.focused).len() + parts.sep.len();
            }
        }
        self.rendered += 1;
        self.bytes += parts.lines[index].len() + parts.sep.len();
        if self.rendered > max_lines || self.bytes > max_bytes {
            return None;
        }
        self.indices.push(index);
        Some(())
    }
}

fn omission_marker(omitted: usize, focused: bool) -> String {
    let preview = if focused { "focused preview" } else { "sample" };
    format!("… [{omitted} lines omitted from {preview}]")
}

fn ninety_percent(total: usize) -> usize {
    total - total / 10
}

#[derive(Clone, Copy, Default)]
struct Majority<T> {
    candidate: Option<T>,
    votes: usize,
}

impl<T: Copy + Eq> Majority<T> {
    fn observe(&mut self, value: T) {
        if self.votes == 0 {
            self.candidate = Some(value);
        }
        if self.candidate == Some(value) {
            self.votes += 1;
        } else {
            self.votes -= 1;
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Pattern<'a> {
    literals: [&'a str; MAX_FIELDS + 1],
    kinds: [FieldKind; MAX_FIELDS],
    fields: usize,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum FieldKind {
    #[default]
    Decimal,
    Hex(usize),
    Uuid,
}

struct Shape<'a> {
    pattern: Pattern<'a>,
    values: [&'a str; MAX_FIELDS],
}

impl<'a> Shape<'a> {
    fn parse(mut text: &'a str) -> Option<Self> {
        let mut shape = Self {
            pattern: Pattern::default(),
            values: [""; MAX_FIELDS],
        };
        for (i, literal) in shape.pattern.literals.iter_mut().enumerate() {
            let Some((prefix, value, suffix, kind)) = sample_field(text) else {
                *literal = text;
                return Some(shape);
            };
            *literal = prefix;
            *shape.values.get_mut(i)? = value;
            shape.pattern.kinds[i] = kind;
            shape.pattern.fields += 1;
            text = suffix;
        }
        None
    }
}

fn sample_field(text: &str) -> Option<(&str, &str, &str, FieldKind)> {
    let bytes = text.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'=' {
            if let Some((width, kind)) = opaque_id(text, index) {
                let start = index + 1;
                let end = start + width;
                return Some((&text[..start], &text[start..end], &text[end..], kind));
            }
        } else if byte.is_ascii_digit() {
            let width = bytes[index..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            let end = index + width;
            return Some((
                &text[..index],
                &text[index..end],
                &text[end..],
                FieldKind::Decimal,
            ));
        }
    }
    None
}

fn opaque_id(text: &str, assignment: usize) -> Option<(usize, FieldKind)> {
    let key_char = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-');
    let prefix = &text[..assignment];
    let key = prefix.rsplit(|ch| !key_char(ch)).next()?;
    if !matches!(key, "id" | "uuid") && !key.ends_with("_id") && !key.ends_with("-id") {
        return None;
    }
    let value = text[assignment + 1..].split(|ch| !key_char(ch)).next()?;
    let bytes = value.as_bytes();
    let hex = bytes.len() >= 16
        && bytes.iter().all(u8::is_ascii_hexdigit)
        && bytes.iter().any(u8::is_ascii_digit)
        && bytes.iter().any(u8::is_ascii_alphabetic);
    let uuid = bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        });
    if hex {
        Some((bytes.len(), FieldKind::Hex(bytes.len())))
    } else {
        uuid.then_some((bytes.len(), FieldKind::Uuid))
    }
}

#[derive(Clone, Copy)]
struct SampleRow<'a> {
    path: &'a str,
    number: u64,
    payload: &'a str,
}

impl<'a> SampleRow<'a> {
    fn parse(raw: &'a str, show_filename: bool, max_len: usize) -> Option<Self> {
        if !Row::valid_text(raw, max_len) {
            return None;
        }
        if !show_filename {
            let (number, payload) = raw.split_once(':')?;
            if payload.match_indices(':').any(|(index, _)| {
                let prefix = &payload[..index];
                line_number(prefix.rsplit(':').next().unwrap_or(prefix)).is_some()
            }) {
                return None;
            }
            return Some(Self {
                path: "",
                number: line_number(number)?,
                payload,
            });
        }
        let mut matches = raw.match_indices(':').filter_map(|(index, _)| {
            let (number, payload) = raw[index + 1..].split_once(':')?;
            Some((&raw[..index], line_number(number)?, payload))
        });
        let (path, number, payload) = matches.next()?;
        if path.is_empty()
            || path.starts_with('…')
            || line_number(path.split(':').next()?).is_some()
            || matches.next().is_some()
        {
            return None;
        }
        Some(Self {
            path,
            number,
            payload,
        })
    }

    fn protected(&self, raw: &str) -> bool {
        budget::is_error_class(raw) || budget::is_error_class(self.payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(lines: impl Iterator<Item = String>) -> Option<String> {
        let raw: String = lines.collect();
        let limits = budget::effective("grep", None, 0).unwrap();
        render(&raw, &limits, Filename::Show, BODY_BYTES, None)
    }

    #[test]
    fn field_shapes_distinguish_missing_numbers_and_restrict_opaque_grouping() {
        let same = |left, right| {
            Shape::parse(left).unwrap().pattern == Shape::parse(right).unwrap().pattern
        };
        assert!(!same("queue retry=123", "queue retry="));
        assert!(same(
            "request trace_id=1a63fac4290c6140 status=200",
            "request trace_id=926e40e423c4b56d status=503",
        ));
        assert!(!same(
            "request trace_id=1a63fac4290c6140 status=200",
            "request trace_id=926e40e423c4b56da status=200",
        ));
        assert!(same(
            "request uuid=bdd1d8c6-f32b-4925-907b-71bd9673bd00",
            "request uuid=2ebb66a8-137a-4824-8c42-0ea2ff29698d",
        ));
        assert!(!same("request result=abc12", "request result=def34"));
        assert!(!same(
            "request status=1a63fac4290c6140",
            "request status=926e40e423c4b56d",
        ));
    }

    #[test]
    fn varying_opaque_fields_do_not_hide_a_changed_literal_or_missing_field() {
        let raw: Vec<String> = (1..=850)
            .map(|i| {
                let id = format!("{:016x}", (i * 581341 + i * i) | 0xabc0100000000000_u64);
                let status = match i {
                    214 => "retry=2 archived",
                    607 => "retry=",
                    _ => "retry=2",
                };
                format!("server:west:{i}:request trace_id={id} {status}\r\n")
            })
            .collect();
        let shown = sample(raw.iter().cloned()).unwrap();
        assert!(shown.len() <= BODY_BYTES);
        assert!(shown.ends_with("\r\n"));
        for i in [0, 213, 606, 849] {
            assert!(shown.contains(&raw[i]));
        }
        assert!(!shown.contains(&raw[420]));
    }

    #[test]
    fn uncertain_or_unbounded_selection_falls_back() {
        assert!(
            sample((1..=400).map(|i| { format!("build.log:{i}:job={} status=200\n", i * i) }))
                .is_none()
        );
        assert!(sample((1..=400).map(|i| {
            let state = ["running", "pending", "queued"][i % 3];
            format!("build.log:{i}:job={} status={state}\n", i * i)
        }))
        .is_none());
        assert!(sample((1..=400).map(|i| {
            let state = if i % 10 == 0 {
                "error: ".to_owned() + &"x".repeat(151)
            } else {
                "ready".to_owned()
            };
            format!("build.log:{i}:job={} status={state}\n", i * i)
        }))
        .is_none());
        for path in ["volume:32:log", "10:log"] {
            assert!(
                sample((1..=400).map(|i| format!("{path}:{i}:job={} status=200\n", i * i)))
                    .is_none()
            );
        }
        assert!(sample((1..=400).map(|i| {
            let path = if i < 210 {
                "build-a.log"
            } else {
                "build-b.log"
            };
            format!("{path}:{i}:job={} status=200\n", i * i)
        }))
        .is_none());
        assert!(sample(
            (1..=400)
                .rev()
                .map(|i| format!("build.log:{i}:job={} status=200\n", i * i))
        )
        .is_none());
    }

    #[test]
    fn majority_threshold_is_at_least_nine_tenths() {
        fn listings(non_dominant: usize) -> impl Iterator<Item = String> {
            (1..=300).map(move |i| {
                let state = if i <= non_dominant { "rare" } else { "usual" };
                format!("log:{i}:job={} {state}\n", i * i)
            })
        }
        assert!(sample(listings(30)).is_some());
        assert!(sample(listings(31)).is_none());
    }

    #[test]
    fn small_file_is_evidence_even_without_large_file_changes() {
        let listing = |path, range: std::ops::RangeInclusive<usize>| {
            range.map(move |i| format!("{path}:{i}:job slot={} state=ready\n", i % 29))
        };
        let shown = sample(
            listing("alpha", 1..=450)
                .chain((1..=2).map(|i| format!("notes:{i}:task {i} acknowledged\n")))
                .chain(listing("omega", 1..=450)),
        )
        .unwrap();
        assert!(shown.contains("notes:1:task 1 acknowledged\nnotes:2:task 2 acknowledged\n"));
        assert!(shown.contains("alpha:450:job slot=15 state=ready\n"));
        assert!(shown.contains("omega:1:job slot=1 state=ready\n"));
    }

    #[test]
    fn multi_file_sample_rejects_unsafe_boundaries_and_overflow() {
        let leading = || (1..=400).map(|i| format!("alpha:{i}:job cost={} state=ready\n", i * i));
        for invalid in [
            vec!["beta:1:note\n", "alpha:401:reentered\n"],
            vec!["sparse:1:note\n", "beta:8:note\n", "beta:7:out of order\n"],
            vec!["sparse:1:note\n", "beta:123:part:6:ambiguous\n"],
        ] {
            assert!(sample(leading().chain(invalid.into_iter().map(str::to_owned))).is_none());
        }
        assert!(sample(
            leading()
                .chain((1..=31).map(|i| { format!("small-file-{i}:1:{}\n", "note ".repeat(25)) }))
        )
        .is_none());
        assert!(
            sample(leading().chain((1..=199).map(|i| format!("small-{i:02x}:1:x\n")))).is_none()
        );
    }

    #[test]
    fn affordable_heterogeneous_file_is_kept_in_full() {
        let leading = (1..=400).map(|i| {
            let level = if i == 195 { 31 } else { 16 };
            format!("alpha:{i}:job cost={} level={level}\n", i * i)
        });
        let mixed: Vec<_> = ["added", "updated", "removed"]
            .into_iter()
            .cycle()
            .take(15)
            .enumerate()
            .map(|(index, event)| format!("mixed:{}:job {event}\n", index + 1))
            .collect();
        let shown = sample(leading.chain(mixed.iter().cloned())).unwrap();
        assert!(shown.contains("alpha:195:job cost=38025 level=31\n"));
        assert!(shown.contains(&mixed.concat()));
    }
}
