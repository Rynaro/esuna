//! FTS5 index of redacted recall archives. Best-effort: a locked or missing
//! database leaves the archive readable and omits the query hint.

use rusqlite::{params, Connection};
use std::cell::OnceCell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const OVERFLOW_MIN_BYTES: usize = 12_288;
const CHUNK_MAX: usize = 4096;
const KEEP_CAP: usize = 16 * 1024;
const RRF_K: f64 = 60.0;

pub struct DocMeta {
    pub command_class: String,
    pub exit: i32,
}

pub struct QueryArgs {
    pub id: String,
    pub terms: Vec<String>,
    pub limit: usize,
    pub context: usize,
    pub max_bytes: usize,
    pub regex: bool,
    pub fts: bool,
    pub json: bool,
}

pub struct QuerySuccess {
    pub hash: String,
    pub stdout: String,
    pub stderr: String,
    pub exit: i32,
}

struct RawLine {
    number: usize,
    text: String,
}

struct Chunk {
    line_start: usize,
    line_end: usize,
    text: String,
}

struct Hit {
    line_start: i64,
    line_end: i64,
    text: String,
    score: f64,
    focus: Vec<LineRange>,
    indexed: Option<(i64, Vec<Fts>)>,
}

type LineRange = (i64, i64);

// Distinct markers retain the offsets returned by SQLite. They are extended
// as needed so a chunk cannot contain the exact delimiters.
const HIGHLIGHT_START: &str = "\u{1e}esuna-start\u{1e}";
const HIGHLIGHT_END: &str = "\u{1e}esuna-end\u{1e}";

#[derive(Clone, Copy)]
enum Fts {
    Porter,
    Trigram,
}

pub fn hint(hash: &str) -> String {
    let n = hash.len().min(8);
    let hash8 = &hash[..n];
    format!("query: esuna query {hash8} \"<terms>\" | esuna recall {hash8} --lines A:B")
}

pub(crate) fn index(hash: &str, text: &str, meta: &DocMeta) -> Result<(), String> {
    if hash.is_empty() || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid recall hash".into());
    }
    if !crate::db::history_enabled() {
        return Err("history disabled".into());
    }
    let mut conn = crate::db::open().map_err(|_| "database unavailable".to_string())?;
    prepare(&conn)?;
    with_lock(|| index_with_retry(&mut conn, hash, text, meta))
}

pub(crate) fn is_indexed(hash: &str) -> bool {
    let Ok(Some(conn)) = crate::db::open_existing() else {
        return false;
    };
    let _ = prepare(&conn);
    conn.query_row("SELECT 1 FROM docs WHERE hash = ?1", params![hash], |_| {
        Ok(())
    })
    .is_ok()
}

pub(crate) fn delete_hash(hash: &str) -> Result<(), String> {
    if hash.is_empty() {
        return Ok(());
    }
    if !crate::db::history_enabled() {
        return Err("history disabled".into());
    }
    let Some(mut conn) =
        crate::db::open_existing().map_err(|_| "database unavailable".to_string())?
    else {
        return Ok(());
    };
    prepare(&conn)?;
    with_lock(|| {
        let tx = conn.transaction().map_err(|err| err.to_string())?;
        delete_on(&tx, hash)?;
        tx.commit().map_err(|err| err.to_string())
    })
}

pub(crate) fn query(args: &QueryArgs) -> Result<QuerySuccess, String> {
    let conn = match crate::db::open_existing() {
        Ok(Some(conn)) => conn,
        Ok(None) => return Err(format!("no overflow index for {}", args.id)),
        Err(()) => return Err("history database is unavailable".into()),
    };
    prepare(&conn)?;
    with_lock(|| {
        let hash = resolve(&conn, &args.id)?;
        let regex = query_regex(args)?;
        let hits = search(&conn, &hash, args, regex.as_ref())?;
        let archive = load_archive(&hash);
        Ok(render(
            &conn,
            hash,
            &hits,
            archive.as_deref(),
            args,
            regex.as_ref(),
        ))
    })
}

fn prepare(conn: &Connection) -> Result<(), String> {
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(|err| err.to_string())
}

fn with_lock<T>(body: impl FnOnce() -> T) -> T {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|err| err.into_inner());
    body()
}

fn index_with_retry(
    conn: &mut Connection,
    hash: &str,
    text: &str,
    meta: &DocMeta,
) -> Result<(), String> {
    let mut last = String::from("index failed");
    for attempt in 0..3 {
        match index_on(conn, hash, text, meta) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last = err;
                if attempt + 1 < 3 {
                    std::thread::sleep(Duration::from_millis(30));
                }
            }
        }
    }
    Err(last)
}

fn index_on(conn: &mut Connection, hash: &str, text: &str, meta: &DocMeta) -> Result<(), String> {
    let tx = conn.transaction().map_err(|err| err.to_string())?;
    delete_on(&tx, hash)?;
    let class = clean_class(&meta.command_class);
    tx.execute(
        "INSERT INTO docs (hash, ts, command_class, exit, bytes, lines) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            hash,
            now_secs(),
            class,
            meta.exit,
            as_i64(text.len()),
            as_i64(text.lines().count()),
        ],
    )
    .map_err(|err| err.to_string())?;
    for (seq, chunk) in chunk_document(text).into_iter().enumerate() {
        let body = chunk.text;
        tx.execute(
            "INSERT INTO chunks (hash, seq, line_start, line_end, text) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                hash,
                as_i64(seq),
                as_i64(chunk.line_start),
                as_i64(chunk.line_end),
                &body,
            ],
        )
        .map_err(|err| err.to_string())?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO chunks_porter(rowid, text) VALUES (?1, ?2)",
            params![id, &body],
        )
        .map_err(|err| err.to_string())?;
        tx.execute(
            "INSERT INTO chunks_tri(rowid, text) VALUES (?1, ?2)",
            params![id, &body],
        )
        .map_err(|err| err.to_string())?;
    }
    tx.commit().map_err(|err| err.to_string())
}

fn delete_on(conn: &Connection, hash: &str) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT id, text FROM chunks WHERE hash = ?1 ORDER BY id")
        .map_err(|err| err.to_string())?;
    let rows = stmt
        .query_map(params![hash], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|err| err.to_string())?;
    let mut found = Vec::new();
    for row in rows {
        found.push(row.map_err(|err| err.to_string())?);
    }
    drop(stmt);
    for (id, text) in found {
        conn.execute(
            "INSERT INTO chunks_porter(chunks_porter, rowid, text) VALUES ('delete', ?1, ?2)",
            params![id, &text],
        )
        .map_err(|err| err.to_string())?;
        conn.execute(
            "INSERT INTO chunks_tri(chunks_tri, rowid, text) VALUES ('delete', ?1, ?2)",
            params![id, &text],
        )
        .map_err(|err| err.to_string())?;
    }
    conn.execute("DELETE FROM chunks WHERE hash = ?1", params![hash])
        .map_err(|err| err.to_string())?;
    conn.execute("DELETE FROM docs WHERE hash = ?1", params![hash])
        .map_err(|err| err.to_string())?;
    Ok(())
}

fn chunk_document(text: &str) -> Vec<Chunk> {
    let lines = split_lines(text);
    if lines.is_empty() {
        return Vec::new();
    }
    let spans = protected_spans(&lines);
    let mut chunks = Vec::new();
    let mut buf: Vec<usize> = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let end = span_end_at(&spans, index).unwrap_or(index);
        let unit: Vec<usize> = (index..=end).collect();
        if !buf.is_empty() && join_len(&lines, &buf, &unit) > CHUNK_MAX {
            if let Some(cut) = preferred_cut(&lines, &buf, &spans) {
                let rest = buf.split_off(cut);
                push_chunk(&mut chunks, &lines, &buf);
                buf = rest;
            } else {
                push_chunk(&mut chunks, &lines, &buf);
                buf.clear();
            }
            if !buf.is_empty() && join_len(&lines, &buf, &unit) > CHUNK_MAX {
                push_chunk(&mut chunks, &lines, &buf);
                buf.clear();
            }
        }
        buf.extend(unit);
        index = end + 1;
        if buf_len(&lines, &buf) > CHUNK_MAX {
            push_chunk(&mut chunks, &lines, &buf);
            buf.clear();
        }
    }
    if !buf.is_empty() {
        push_chunk(&mut chunks, &lines, &buf);
    }
    chunks
}

fn split_lines(text: &str) -> Vec<RawLine> {
    text.lines()
        .enumerate()
        .map(|(index, line)| RawLine {
            number: index + 1,
            text: line.to_string(),
        })
        .collect()
}

fn protected_spans(lines: &[RawLine]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        if !crate::budget::is_must_keep(&lines[index].text) {
            index += 1;
            continue;
        }
        let mut end = index;
        let mut bytes = lines[index].text.len();
        let mut next = index + 1;
        while next < lines.len() {
            if lines[next].text.trim().is_empty() {
                break;
            }
            let extra = 1 + lines[next].text.len();
            if bytes + extra > KEEP_CAP {
                break;
            }
            bytes += extra;
            end = next;
            next += 1;
        }
        spans.push((index, end));
        index = end + 1;
    }
    spans
}

fn span_end_at(spans: &[(usize, usize)], index: usize) -> Option<usize> {
    spans
        .iter()
        .find(|(start, _)| *start == index)
        .map(|(_, end)| *end)
}

fn preferred_cut(lines: &[RawLine], buf: &[usize], spans: &[(usize, usize)]) -> Option<usize> {
    let mut best = None;
    for (offset, line_index) in buf.iter().enumerate() {
        let text = lines[*line_index].text.as_str();
        if text.trim().is_empty() {
            let cut = offset + 1;
            if cut < buf.len() && !cut_splits(buf, cut, spans) {
                best = Some(cut);
            }
        } else if offset > 0 && is_break_before(text) && !cut_splits(buf, offset, spans) {
            best = Some(offset);
        }
    }
    best
}

fn cut_splits(buf: &[usize], cut: usize, spans: &[(usize, usize)]) -> bool {
    if cut == 0 || cut >= buf.len() {
        return true;
    }
    let left = buf[cut - 1];
    let right = buf[cut];
    spans
        .iter()
        .any(|(start, end)| left >= *start && right <= *end)
}

fn is_break_before(line: &str) -> bool {
    line.starts_with("diff --git")
        || line.starts_with("@@")
        || is_rule(line)
        || is_running_tests(line)
}

fn is_rule(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 9 || !trimmed.starts_with("----") || !trimmed.ends_with("----") {
        return false;
    }
    !trimmed.trim_matches('-').trim().is_empty()
}

fn is_running_tests(line: &str) -> bool {
    let trimmed = line.trim();
    let Some(rest) = trimmed.strip_prefix("running ") else {
        return false;
    };
    let mut parts = rest.split(' ');
    let Some(count) = parts.next() else {
        return false;
    };
    !count.is_empty()
        && count.bytes().all(|byte| byte.is_ascii_digit())
        && parts.next() == Some("tests")
        && parts.next().is_none()
}

fn push_chunk(chunks: &mut Vec<Chunk>, lines: &[RawLine], buf: &[usize]) {
    if buf.is_empty() {
        return;
    }
    let text = buf
        .iter()
        .map(|index| lines[*index].text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    chunks.push(Chunk {
        line_start: lines[buf[0]].number,
        line_end: lines[*buf.last().expect("buf is non-empty")].number,
        text,
    });
}

fn buf_len(lines: &[RawLine], buf: &[usize]) -> usize {
    if buf.is_empty() {
        return 0;
    }
    let chars: usize = buf.iter().map(|index| lines[*index].text.len()).sum();
    chars + buf.len() - 1
}

fn join_len(lines: &[RawLine], left: &[usize], right: &[usize]) -> usize {
    let a = buf_len(lines, left);
    let b = buf_len(lines, right);
    if a == 0 || b == 0 {
        a + b
    } else {
        a + 1 + b
    }
}

fn resolve(conn: &Connection, id: &str) -> Result<String, String> {
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("no overflow index for {id}"));
    }
    match conn.query_row(
        "SELECT hash FROM docs WHERE hash = ?1",
        params![id],
        |row| row.get::<_, String>(0),
    ) {
        Ok(hash) => return Ok(hash),
        Err(rusqlite::Error::QueryReturnedNoRows) => {}
        Err(err) => return Err(err.to_string()),
    }
    if id.len() < 8 {
        return Err(format!("no overflow index for {id}"));
    }
    let pattern = format!("{id}%");
    let mut stmt = conn
        .prepare("SELECT hash FROM docs WHERE hash LIKE ?1 ORDER BY hash")
        .map_err(|err| err.to_string())?;
    let rows = stmt
        .query_map(params![pattern], |row| row.get::<_, String>(0))
        .map_err(|err| err.to_string())?;
    let mut matches = Vec::new();
    for row in rows {
        matches.push(row.map_err(|err| err.to_string())?);
    }
    match matches.len() {
        0 => Err(format!("no overflow index for {id}")),
        1 => Ok(matches.remove(0)),
        _ => {
            let mut msg = format!("ambiguous overflow prefix {id}");
            for hash in &matches {
                msg.push('\n');
                msg.push_str(hash);
            }
            Err(msg)
        }
    }
}

fn query_regex(args: &QueryArgs) -> Result<Option<regex::Regex>, String> {
    args.regex
        .then(|| regex::Regex::new(&args.terms.join(" ")))
        .transpose()
        .map_err(|err| format!("invalid regex: {err}"))
}

fn search(
    conn: &Connection,
    hash: &str,
    args: &QueryArgs,
    regex: Option<&regex::Regex>,
) -> Result<Vec<Hit>, String> {
    if let Some(regex) = regex {
        return scan_chunks(conn, hash, |_, text| regex.is_match(text).then(Vec::new));
    }
    let match_query = match_query(args);
    if match_query.trim().is_empty() {
        return Ok(Vec::new());
    }
    let cap = args.limit.saturating_mul(20).clamp(20, 500);
    let porter = ranked(conn, Fts::Porter, hash, &match_query, cap);
    let tri = ranked(conn, Fts::Trigram, hash, &match_query, cap);
    match (porter, tri) {
        (Ok(left), Ok(right)) => fuse(conn, left, right),
        (Ok(left), Err(_)) => fuse(conn, left, Vec::new()),
        (Err(_), Ok(right)) => fuse(conn, Vec::new(), right),
        (Err(err), Err(_)) if args.fts => Err(err),
        (Err(_), Err(_)) => literal_scan(conn, hash, &args.terms),
    }
}

fn match_query(args: &QueryArgs) -> String {
    if args.fts {
        args.terms.join(" ")
    } else {
        quote_terms(&args.terms)
    }
}

fn ranked(
    conn: &Connection,
    which: Fts,
    hash: &str,
    query: &str,
    cap: usize,
) -> Result<Vec<i64>, String> {
    let sql = match which {
        Fts::Porter => {
            "SELECT chunks.id
             FROM chunks_porter
             JOIN chunks ON chunks.id = chunks_porter.rowid
             WHERE chunks_porter MATCH ?1 AND chunks.hash = ?2
             ORDER BY bm25(chunks_porter)
             LIMIT ?3"
        }
        Fts::Trigram => {
            "SELECT chunks.id
             FROM chunks_tri
             JOIN chunks ON chunks.id = chunks_tri.rowid
             WHERE chunks_tri MATCH ?1 AND chunks.hash = ?2
             ORDER BY bm25(chunks_tri)
             LIMIT ?3"
        }
    };
    let mut stmt = conn.prepare(sql).map_err(|err| err.to_string())?;
    let rows = stmt
        .query_map(params![query, hash, as_i64(cap)], |row| row.get(0))
        .map_err(|err| err.to_string())?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(row.map_err(|err| err.to_string())?);
    }
    Ok(ids)
}

fn fuse(conn: &Connection, porter: Vec<i64>, tri: Vec<i64>) -> Result<Vec<Hit>, String> {
    let mut scores = BTreeMap::new();
    add_ranks(&mut scores, Fts::Porter, porter);
    add_ranks(&mut scores, Fts::Trigram, tri);
    let mut hits = Vec::new();
    for (id, (score, focus)) in scores {
        let (line_start, line_end, text) = load_chunk(conn, id)?;
        hits.push(Hit {
            line_start,
            line_end,
            text,
            score,
            focus: Vec::new(),
            indexed: Some((id, focus)),
        });
    }
    hits.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(left.line_start.cmp(&right.line_start))
            .then(left.line_end.cmp(&right.line_end))
    });
    dedup(&mut hits);
    Ok(hits)
}

fn add_ranks(scores: &mut BTreeMap<i64, (f64, Vec<Fts>)>, tokenizer: Fts, ranked: Vec<i64>) {
    for (index, id) in ranked.into_iter().enumerate() {
        let rank = (index + 1) as f64;
        let (score, focus) = scores.entry(id).or_default();
        *score += 1.0 / (RRF_K + rank);
        focus.push(tokenizer);
    }
}

fn load_chunk(conn: &Connection, id: i64) -> Result<(i64, i64, String), String> {
    conn.query_row(
        "SELECT line_start, line_end, text FROM chunks WHERE id = ?1",
        params![id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .map_err(|err| err.to_string())
}

fn literal_scan(conn: &Connection, hash: &str, terms: &[String]) -> Result<Vec<Hit>, String> {
    let patterns: Vec<_> = terms
        .iter()
        .filter(|term| !term.is_empty())
        .map(|term| {
            regex::RegexBuilder::new(&regex::escape(term))
                .case_insensitive(true)
                .build()
        })
        .collect::<Result<_, _>>()
        .map_err(|err| err.to_string())?;
    scan_chunks(conn, hash, |start, text| {
        let mut matches = Vec::new();
        for (group, pattern) in patterns.iter().enumerate() {
            let mut found = pattern.find_iter(text).peekable();
            found.peek()?;
            matches.extend(found.map(|m| (m.start(), m.end(), group)));
        }
        Some(focus_ranges(start, text, matches, patterns.len()))
    })
}

fn scan_chunks(
    conn: &Connection,
    hash: &str,
    focus: impl Fn(i64, &str) -> Option<Vec<LineRange>>,
) -> Result<Vec<Hit>, String> {
    let mut stmt = conn
        .prepare("SELECT line_start, line_end, text FROM chunks WHERE hash = ?1 ORDER BY seq")
        .map_err(|err| err.to_string())?;
    let rows = stmt
        .query_map(params![hash], |row| {
            Ok(Hit {
                line_start: row.get(0)?,
                line_end: row.get(1)?,
                text: row.get(2)?,
                score: 1.0,
                focus: Vec::new(),
                indexed: None,
            })
        })
        .map_err(|err| err.to_string())?;
    let mut hits = Vec::new();
    for row in rows {
        let mut hit = row.map_err(|err| err.to_string())?;
        if let Some(ranges) = focus(hit.line_start, &hit.text) {
            hit.focus = ranges;
            hits.push(hit);
        }
    }
    dedup(&mut hits);
    Ok(hits)
}

fn fts_anchors(
    start: i64,
    text: &str,
    highlighted: &str,
    open: &str,
    close: &str,
) -> Vec<LineRange> {
    let mut spans = Vec::new();
    let mut offset = 0;
    let mut rest = highlighted;
    while let Some((prefix, marked)) = rest.split_once(open) {
        let Some((matched, suffix)) = marked.split_once(close) else {
            return Vec::new();
        };
        offset += prefix.len();
        if text.get(offset..offset + matched.len()) != Some(matched) {
            return Vec::new();
        }
        spans.push((offset, offset + matched.len(), 0));
        offset += matched.len();
        rest = suffix;
    }
    focus_ranges(start, text, spans, 1)
}

fn regex_ranges<'a>(hit: &'a Hit, regex: &'a regex::Regex) -> impl Iterator<Item = LineRange> + 'a {
    let breaks: Vec<_> = hit
        .text
        .match_indices('\n')
        .map(|(start, _)| start)
        .collect();
    let mut offset = 0;
    std::iter::from_fn(move || {
        if offset > hit.text.len() {
            return None;
        }
        let matched = regex.find_at(&hit.text, offset)?;
        let first = breaks.partition_point(|&start| start < matched.start());
        let last_offset = matched.end().saturating_sub(1).max(matched.start());
        let last = breaks.partition_point(|&start| start < last_offset);
        offset = breaks.get(first).map_or(hit.text.len() + 1, |end| end + 1);
        Some((
            hit.line_start + as_i64(first),
            hit.line_start + as_i64(last),
        ))
    })
}

// Keep complete lines around matches. An adjacent run of spans can supply
// evidence for multiple terms that matched on different lines in one chunk.
fn focus_ranges(
    base: i64,
    text: &str,
    mut spans: Vec<(usize, usize, usize)>,
    groups: usize,
) -> Vec<LineRange> {
    if spans.is_empty() {
        return Vec::new();
    }
    let breaks: Vec<_> = text.match_indices('\n').map(|(start, _)| start).collect();
    let line = |offset| base + as_i64(breaks.partition_point(|&start| start < offset));
    spans.sort_unstable();
    let mut counts = vec![0; groups];
    let mut remaining = groups;
    let mut left = 0;
    let mut ends = VecDeque::<(usize, usize)>::new();
    let mut ranges = Vec::new();
    for (right, &(start, end, group)) in spans.iter().enumerate() {
        let end = end.saturating_sub(1).max(start);
        while ends.back().is_some_and(|&(_, previous)| previous <= end) {
            ends.pop_back();
        }
        ends.push_back((right, end));
        if counts[group] == 0 {
            remaining -= 1;
        }
        counts[group] += 1;
        if remaining != 0 {
            continue;
        }
        while counts[spans[left].2] > 1 {
            counts[spans[left].2] -= 1;
            left += 1;
        }
        while ends.front().is_some_and(|&(index, _)| index < left) {
            ends.pop_front();
        }
        let end = ends.front().expect("the current window is nonempty").1;
        ranges.push((line(spans[left].0), line(end)));
    }
    ranges.dedup();
    ranges
}

fn dedup(hits: &mut Vec<Hit>) {
    let mut kept = Vec::new();
    for hit in hits.drain(..) {
        let overlap = kept
            .iter()
            .any(|prev: &Hit| hit.line_start <= prev.line_end && prev.line_start <= hit.line_end);
        if !overlap {
            kept.push(hit);
        }
    }
    *hits = kept;
}

fn quote_terms(terms: &[String]) -> String {
    terms
        .iter()
        .filter(|term| !term.is_empty())
        .map(|term| quote_term(term))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_term(term: &str) -> String {
    let mut out = String::from("\"");
    for ch in term.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn load_archive(hash: &str) -> Option<String> {
    let dir = crate::recall::recall_dir();
    let path = crate::recall::resolve(&dir, hash).ok()?;
    let bytes = crate::recall::read_archive(&path).ok()?;
    String::from_utf8(bytes).ok()
}

fn render(
    conn: &Connection,
    hash: String,
    hits: &[Hit],
    archive: Option<&str>,
    args: &QueryArgs,
    regex: Option<&regex::Regex>,
) -> QuerySuccess {
    let lines: Vec<_> = archive.into_iter().flat_map(str::lines).collect();
    let preview = MatchPreview {
        conn,
        regex,
        connection: OnceCell::new(),
        query: match_query(args),
        single_phrase: args.terms.iter().filter(|term| !term.is_empty()).count() == 1
            && (!args.fts
                || args
                    .terms
                    .iter()
                    .all(|term| term.chars().all(|ch| ch.is_alphanumeric() || ch == '_'))),
    };
    let mut shown = Vec::new();
    for hit in hits {
        if shown.len() == args.limit {
            break;
        }
        if let Some(excerpt) = fit_hit(&hash, &shown, hit, &lines, hits.len(), args, &preview) {
            shown.push(excerpt);
        }
    }
    if !hits.is_empty() && shown.is_empty() && args.limit > 0 {
        return omitted_preview(hash, &hits[0], args, !lines.is_empty(), &preview);
    }

    let stdout = render_mode(&hash, &shown, hits.len() - shown.len(), args);
    if stdout.len() > args.max_bytes {
        return capped_error(hash, "query status exceeds --max-bytes\n", args.max_bytes);
    }
    QuerySuccess {
        hash,
        stdout,
        stderr: String::new(),
        exit: 0,
    }
}

fn fit_hit(
    hash: &str,
    shown: &[JsonHit],
    hit: &Hit,
    lines: &[&str],
    total: usize,
    args: &QueryArgs,
    preview: &MatchPreview<'_>,
) -> Option<JsonHit> {
    let mut ranges = hit.focus.clone();
    ranges.sort_unstable_by_key(|&(start, end)| (end - start, start));
    ranges.dedup();
    let omitted = total - shown.len() - 1;
    let make = |range, context| excerpt(lines, hit, range, context);
    let fits = |candidate: &JsonHit| {
        let hits = shown.iter().chain(std::iter::once(candidate));
        render_mode(hash, hits, omitted, args).len() <= args.max_bytes
    };

    let with_context = |range| {
        let context = args.context.min(args.max_bytes);
        let with_context = make(range, context);
        if fits(&with_context) {
            return Some(with_context);
        }
        let without_context = make(range, 0);
        if fits(&without_context) {
            // Both output formats grow monotonically as context is added.
            let mut best = without_context;
            let mut low = 0;
            let mut high = context;
            while high - low > 1 {
                let context = low + (high - low) / 2;
                let next = make(range, context);
                if fits(&next) {
                    low = context;
                    best = next;
                } else {
                    high = context;
                }
            }
            return Some(best);
        }
        None
    };

    // Keep full chunks when they fit. Otherwise keep whole matching lines and
    // spend any remaining budget on the requested context.
    if let Some(full) = with_context((hit.line_start, hit.line_end)) {
        return Some(full);
    }
    if let Some(regex) = preview.regex {
        return regex_ranges(hit, regex).find_map(with_context);
    }
    ranges.into_iter().find_map(with_context).or_else(|| {
        let (id, tokenizers) = hit.indexed.as_ref()?;
        tokenizers.iter().find_map(|&tokenizer| {
            let anchors = preview.anchors(hit, *id, tokenizer)?;
            preview
                .matching_range(tokenizer, &anchors, |range| make(range, 0), fits)
                .and_then(with_context)
        })
    })
}

struct MatchPreview<'a> {
    conn: &'a Connection,
    regex: Option<&'a regex::Regex>,
    connection: OnceCell<Option<Connection>>,
    query: String,
    single_phrase: bool,
}

impl MatchPreview<'_> {
    fn anchors(&self, hit: &Hit, id: i64, tokenizer: Fts) -> Option<Vec<LineRange>> {
        let sql = match tokenizer {
            Fts::Porter => {
                "SELECT highlight(chunks_porter, 0, ?3, ?4)
                            FROM chunks_porter WHERE rowid = ?1 AND chunks_porter MATCH ?2"
            }
            Fts::Trigram => {
                "SELECT highlight(chunks_tri, 0, ?3, ?4)
                             FROM chunks_tri WHERE rowid = ?1 AND chunks_tri MATCH ?2"
            }
        };
        // Grow the delimiters if this archive already contains their literal
        // bytes, so untrusted output cannot manufacture a highlighted span.
        let make_marker = |prefix: &str| {
            let mut marker = prefix.to_owned();
            while hit.text.contains(&marker) {
                marker.push('\u{1e}');
            }
            marker
        };
        let open = make_marker(HIGHLIGHT_START);
        let close = make_marker(HIGHLIGHT_END);
        let highlighted: String = self
            .conn
            .prepare_cached(sql)
            .ok()?
            .query_row(params![id, self.query, open, close], |row| row.get(0))
            .ok()?;
        Some(fts_anchors(
            hit.line_start,
            &hit.text,
            &highlighted,
            &open,
            &close,
        ))
    }

    fn matching_range(
        &self,
        tokenizer: Fts,
        anchors: &[LineRange],
        make: impl Fn(LineRange) -> JsonHit,
        fits: impl Fn(&JsonHit) -> bool,
    ) -> Option<LineRange> {
        for (index, &range) in anchors.iter().enumerate() {
            let first = make(range);
            if !fits(&first) {
                continue;
            }
            if self.single_phrase || self.matches(tokenizer, &first.text) {
                return Some(range);
            }

            // FTS expressions can combine phrases on multiple lines. Check
            // the original expression on the largest fitting run of anchors.
            // Each checked excerpt is bounded by the requested output cap.
            let neighbors = &anchors[index + 1..];
            let available = neighbors.partition_point(|&(_, end)| fits(&make((range.0, end))));
            if available > 0 {
                let combined = (range.0, neighbors[available - 1].1);
                if self.matches(tokenizer, &make(combined).text) {
                    return Some(combined);
                }
            }
        }
        None
    }

    fn matches(&self, tokenizer: Fts, text: &str) -> bool {
        let Some(conn) = self.connection.get_or_init(|| {
            let conn = Connection::open_in_memory().ok()?;
            conn.execute_batch(
                "CREATE VIRTUAL TABLE porter USING fts5(text, tokenize='porter unicode61');
                 CREATE VIRTUAL TABLE tri USING fts5(text, tokenize='trigram');",
            )
            .ok()?;
            Some(conn)
        }) else {
            return false;
        };
        let (insert, search) = match tokenizer {
            Fts::Porter => (
                "INSERT OR REPLACE INTO porter(rowid, text) VALUES (1, ?1)",
                "SELECT 1 FROM porter WHERE porter MATCH ?1",
            ),
            Fts::Trigram => (
                "INSERT OR REPLACE INTO tri(rowid, text) VALUES (1, ?1)",
                "SELECT 1 FROM tri WHERE tri MATCH ?1",
            ),
        };
        conn.prepare_cached(insert)
            .and_then(|mut sql| sql.execute([text]))
            .and_then(|_| {
                conn.prepare_cached(search)?
                    .query_row([&self.query], |_| Ok(()))
            })
            .is_ok()
    }
}

#[derive(serde::Serialize)]
struct JsonOut<'a> {
    hash: &'a str,
    omitted: usize,
    hits: Vec<&'a JsonHit>,
}

#[derive(serde::Serialize)]
struct JsonHit {
    line_start: i64,
    line_end: i64,
    score: String,
    text: String,
}

fn render_mode<'a>(
    hash: &'a str,
    hits: impl IntoIterator<Item = &'a JsonHit>,
    omitted: usize,
    args: &QueryArgs,
) -> String {
    if args.json {
        let body = JsonOut {
            hash,
            omitted,
            hits: hits.into_iter().collect(),
        };
        return format!(
            "{}\n",
            serde_json::to_string(&body).expect("JSON-safe fields")
        );
    }
    let mut body = String::new();
    for hit in hits {
        use std::fmt::Write;
        let _ = writeln!(
            body,
            "[L{}-{} \u{00b7} score {}]\n{}",
            hit.line_start, hit.line_end, hit.score, hit.text
        );
    }
    if omitted > 0 {
        let long = format!("\u{2026} [{omitted} more hits; raise --limit or --max-bytes]\n");
        let short = format!("[+{omitted} hits]\n");
        if let Some(note) = [long, short]
            .into_iter()
            .find(|note| body.len() + note.len() <= args.max_bytes)
        {
            body.push_str(&note);
        } else if body.is_empty() {
            // The caller will emit bounded failure status instead.
            return format!("[+{omitted} hits]\n");
        }
    }
    if body.is_empty() {
        body.push_str("no matches\n");
    }
    body
}

fn excerpt(lines: &[&str], hit: &Hit, (start, end): LineRange, context: usize) -> JsonHit {
    let start = usize::try_from(start).unwrap_or(1).max(1);
    let end = usize::try_from(end).unwrap_or(start).max(start);
    let (from, to, text) = if end <= lines.len() {
        let from = start.saturating_sub(context).max(1);
        let to = end.saturating_add(context).min(lines.len());
        (from, to, lines[from - 1..to].join("\n"))
    } else {
        let local: Vec<_> = hit.text.split('\n').collect();
        let base = usize::try_from(hit.line_start).unwrap_or(1).max(1);
        let from = start.saturating_sub(context).max(base);
        let last = base + local.len() - 1;
        let to = end.saturating_add(context).min(last);
        (from, to, local[from - base..=to - base].join("\n"))
    };
    JsonHit {
        line_start: as_i64(from),
        line_end: as_i64(to),
        score: format_score(hit.score),
        text,
    }
}

fn omitted_preview(
    hash: String,
    hit: &Hit,
    args: &QueryArgs,
    archive_available: bool,
    preview: &MatchPreview<'_>,
) -> QuerySuccess {
    let (start, end) = hit
        .focus
        .first()
        .copied()
        .or_else(|| {
            preview
                .regex
                .and_then(|regex| regex_ranges(hit, regex).next())
        })
        .or_else(|| {
            let (id, tokenizers) = hit.indexed.as_ref()?;
            tokenizers.iter().find_map(|&tokenizer| {
                let anchors = preview.anchors(hit, *id, tokenizer)?;
                Some((anchors.first()?.0, anchors.last()?.1))
            })
        })
        .unwrap_or((hit.line_start, hit.line_end));
    let note = if archive_available {
        format!(
            "match omitted; esuna recall {} --lines {start}:{end}\n",
            args.id
        )
    } else {
        "match omitted; raise --max-bytes\n".to_string()
    };
    capped_error(hash, &note, args.max_bytes)
}

fn capped_error(hash: String, note: &str, max: usize) -> QuerySuccess {
    let stderr = [note, "omitted\n", ""]
        .into_iter()
        .find(|line| line.len() <= max)
        .unwrap_or_default()
        .to_string();
    QuerySuccess {
        hash,
        stdout: String::new(),
        stderr,
        exit: 1,
    }
}

fn format_score(score: f64) -> String {
    format!("{score:.3}")
}

fn clean_class(class: &str) -> String {
    class
        .chars()
        .filter(|ch| *ch != '\n' && *ch != '\0')
        .take(128)
        .collect()
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn as_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> Connection {
        let conn = Connection::open_in_memory().expect("memory");
        crate::db::migrate(&conn).expect("schema");
        conn
    }

    fn meta() -> DocMeta {
        DocMeta {
            command_class: "cargo test".into(),
            exit: 1,
        }
    }

    fn hash64(seed: &str) -> String {
        let mut out = seed.to_string();
        while out.len() < 64 {
            out.push('a');
        }
        out.truncate(64);
        out
    }

    #[test]
    fn hint_uses_a_static_placeholder_and_hash8() {
        let hash = "0123456789abcdef".repeat(4);
        assert_eq!(
            hint(&hash),
            "query: esuna query 01234567 \"<terms>\" | esuna recall 01234567 --lines A:B"
        );
    }

    #[test]
    fn must_keep_block_under_16kib_is_one_chunk() {
        let mut block = String::from("error: MUSTKEEP-START handler failed\n");
        for index in 0..80 {
            block.push_str(&format!("keep {index:04} {}\n", "k".repeat(70)));
        }
        block.push_str("MUSTKEEP-END\n\nafter\n");
        let text = format!("before\n\n{block}");
        let chunks = chunk_document(&text);
        let holders: Vec<_> = chunks
            .iter()
            .filter(|chunk| chunk.text.contains("MUSTKEEP-START"))
            .collect();
        assert_eq!(holders.len(), 1, "{}", chunks.len());
        assert!(holders[0].text.contains("MUSTKEEP-END"));
        assert!(holders[0].text.len() > CHUNK_MAX);
        assert!(holders[0].text.len() <= KEEP_CAP);
        assert!(!chunks.iter().any(|chunk| {
            chunk.text.contains("MUSTKEEP-END") && !chunk.text.contains("MUSTKEEP-START")
        }));
    }

    #[test]
    fn diff_header_starts_a_chunk_when_the_buffer_overflows() {
        let mut text = String::new();
        for _ in 0..15 {
            text.push_str(&format!("{}\n", "n".repeat(200)));
        }
        text.push_str("diff --git a/a b/a\n");
        for _ in 0..10 {
            text.push_str(&format!("{}\n", "m".repeat(200)));
        }
        let chunks = chunk_document(&text);
        let diff = chunks
            .iter()
            .find(|chunk| chunk.text.contains("diff --git"))
            .expect("diff chunk");
        assert!(
            diff.text.starts_with("diff --git"),
            "{}",
            diff.text.lines().next().unwrap_or("")
        );
    }

    #[test]
    fn chunks_cover_the_fixture_in_order() {
        let text = include_str!("../tests/fixtures/overflow-large.txt");
        assert!(text.len() >= 200 * 1024, "{}", text.len());
        assert!(text.contains("2026-12-12"));
        let chunks = chunk_document(text);
        let original: Vec<_> = text.lines().collect();
        let mut previous = 0usize;
        for chunk in &chunks {
            assert_eq!(chunk.line_start, previous + 1);
            assert!(chunk.line_end >= chunk.line_start);
            assert!(chunk.line_end <= original.len());
            let expected = original[chunk.line_start - 1..chunk.line_end].join("\n");
            assert_eq!(chunk.text, expected);
            previous = chunk.line_end;
        }
        assert_eq!(previous, original.len());
        let holders: Vec<_> = chunks
            .iter()
            .filter(|chunk| chunk.text.contains("MUSTKEEP-START"))
            .collect();
        assert_eq!(holders.len(), 1);
        assert!(holders[0].text.contains("MUSTKEEP-END"));
        assert!(holders[0].text.len() > CHUNK_MAX);
    }

    #[test]
    fn query_finds_panicked_and_a_sha_and_rejects_bad_syntax_safely() {
        let mut conn = memory();
        let hash = hash64("cd");
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let text =
            format!("pad line\nthread 't' panicked at src/a.rs:1:1:\nboom\n\ncommit {sha}\n");
        index_on(&mut conn, &hash, &text, &meta()).expect("index");
        let args = QueryArgs {
            id: hash.clone(),
            terms: vec!["panicked".into()],
            limit: 5,
            context: 0,
            max_bytes: 4000,
            regex: false,
            fts: false,
            json: false,
        };
        let hits = search(&conn, &hash, &args, None).expect("search");
        assert!(
            hits.iter().any(|hit| hit.text.contains("panicked at")
                && hit.line_start <= 2
                && hit.line_end >= 2),
            "{:?}",
            hits.iter().map(|hit| hit.line_start).collect::<Vec<_>>()
        );
        let regex_args = QueryArgs {
            terms: vec![sha.into()],
            regex: true,
            ..args
        };
        let regex_hits = search(
            &conn,
            &hash,
            &regex_args,
            query_regex(&regex_args).unwrap().as_ref(),
        )
        .expect("regex");
        assert!(regex_hits.iter().any(|hit| hit.text.contains(sha)));
        let special = QueryArgs {
            id: hash.clone(),
            terms: vec![
                "aa\"bb".into(),
                "a*b".into(),
                "c:d".into(),
                "e-f".into(),
                "*".into(),
                ":".into(),
                "-".into(),
            ],
            limit: 5,
            context: 0,
            max_bytes: 4000,
            regex: false,
            fts: false,
            json: false,
        };
        let found = search(&conn, &hash, &special, None).expect("special terms");
        assert!(found.is_empty());
    }

    #[test]
    fn delete_removes_docs_chunks_and_fts_rows() {
        let mut conn = memory();
        let hash = hash64("ef");
        index_on(&mut conn, &hash, "panicked at somewhere\n", &meta()).expect("index");
        delete_on(&conn, &hash).expect("delete");
        for table in ["docs", "chunks", "chunks_porter", "chunks_tri"] {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap_or_else(|err| panic!("{table}: {err}"));
            assert_eq!(count, 0, "{table}");
        }
    }

    #[test]
    fn ambiguous_prefix_and_unknown_hash() {
        let mut conn = memory();
        let left = format!("{}{}", "a".repeat(56), "11111111");
        let right = format!("{}{}", "a".repeat(56), "22222222");
        index_on(&mut conn, &left, "left side\n", &meta()).expect("left");
        index_on(&mut conn, &right, "right side\n", &meta()).expect("right");
        let err = resolve(&conn, "aaaaaaaa").expect_err("ambiguous");
        assert!(
            err.starts_with("ambiguous overflow prefix aaaaaaaa"),
            "{err}"
        );
        assert!(err.contains(&left), "{err}");
        assert!(err.contains(&right), "{err}");
        assert_eq!(
            resolve(&conn, "bbbbbbbb").expect_err("missing"),
            "no overflow index for bbbbbbbb"
        );
        assert_eq!(resolve(&conn, &left).expect("exact"), left);
        assert_eq!(resolve(&conn, &left[..57]).expect("prefix"), left);
    }

    #[test]
    fn indexed_text_keeps_a_redacted_secret_out_of_hits() {
        let mut secret = String::new();
        for code in [0x41_u8, 0x4b, 0x49, 0x41] {
            secret.push(char::from(code));
        }
        secret.extend(std::iter::repeat('Z').take(16));
        let raw = format!("pad\nNEARBY {secret}\n");
        let (stored, count) = crate::redact::redact(&raw);
        assert!(count >= 1, "{stored}");
        assert!(!stored.contains(&secret));
        let mut conn = memory();
        let hash = hash64("11");
        index_on(&mut conn, &hash, &stored, &meta()).expect("index");
        let args = QueryArgs {
            id: hash.clone(),
            terms: vec!["NEARBY".into()],
            limit: 5,
            context: 0,
            max_bytes: 4000,
            regex: false,
            fts: false,
            json: false,
        };
        let hits = search(&conn, &hash, &args, None).expect("search");
        let blob = hits
            .iter()
            .map(|hit| hit.text.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(blob.contains("NEARBY"), "{blob}");
        assert!(!blob.contains(&secret), "{blob}");
        assert!(blob.contains("[REDACTED:"), "{blob}");
    }

    #[test]
    #[ignore = "overflow_bench"]
    fn overflow_bench() {
        let mut conn = memory();
        let line = "overflow bench line\n";
        let one_mb = line.repeat(1_000_000 / line.len());
        let started = std::time::Instant::now();
        index_on(&mut conn, &hash64("b1"), &one_mb, &meta()).expect("index 1mb");
        assert!(
            started.elapsed().as_millis() <= 150,
            "index {:?}",
            started.elapsed()
        );
        let ten = line.repeat(10_000_000 / line.len());
        index_on(&mut conn, &hash64("b2"), &ten, &meta()).expect("index 10mb");
        let args = QueryArgs {
            id: hash64("b2"),
            terms: vec!["overflow".into()],
            limit: 5,
            context: 0,
            max_bytes: 4000,
            regex: false,
            fts: false,
            json: false,
        };
        let mut samples = Vec::new();
        for _ in 0..5 {
            let started = std::time::Instant::now();
            let _ = search(&conn, &hash64("b2"), &args, None).expect("query");
            samples.push(started.elapsed());
        }
        samples.sort();
        let median = samples[samples.len() / 2];
        assert!(median.as_millis() <= 30, "query {median:?}");
    }
}
