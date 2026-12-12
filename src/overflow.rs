//! FTS5 index of redacted recall archives. Best-effort: a locked or missing
//! database leaves the archive readable and omits the query hint.

use rusqlite::{params, Connection};
use std::collections::BTreeMap;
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
}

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
        let hits = search(&conn, &hash, args)?;
        let archive = load_archive(&hash);
        let stdout = render(&hash, &hits, archive.as_deref(), args);
        Ok(QuerySuccess { hash, stdout })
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

fn search(conn: &Connection, hash: &str, args: &QueryArgs) -> Result<Vec<Hit>, String> {
    if args.regex {
        return search_regex(conn, hash, &args.terms.join(" "));
    }
    let match_query = if args.fts {
        args.terms.join(" ")
    } else {
        quote_terms(&args.terms)
    };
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
    let mut scores: BTreeMap<i64, f64> = BTreeMap::new();
    add_ranks(&mut scores, &porter);
    add_ranks(&mut scores, &tri);
    let mut hits = Vec::new();
    for (id, score) in scores {
        let (line_start, line_end, text) = load_chunk(conn, id)?;
        hits.push(Hit {
            line_start,
            line_end,
            text,
            score,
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

fn add_ranks(scores: &mut BTreeMap<i64, f64>, ids: &[i64]) {
    for (index, id) in ids.iter().enumerate() {
        let rank = (index + 1) as f64;
        *scores.entry(*id).or_insert(0.0) += 1.0 / (RRF_K + rank);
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
            })
        })
        .map_err(|err| err.to_string())?;
    let mut hits = Vec::new();
    for row in rows {
        let hit = row.map_err(|err| err.to_string())?;
        if contains_all(&hit.text, terms) {
            hits.push(hit);
        }
    }
    dedup(&mut hits);
    Ok(hits)
}

fn contains_all(text: &str, terms: &[String]) -> bool {
    let lower = text.to_lowercase();
    terms
        .iter()
        .filter(|term| !term.is_empty())
        .all(|term| lower.contains(&term.to_lowercase()))
}

fn search_regex(conn: &Connection, hash: &str, pattern: &str) -> Result<Vec<Hit>, String> {
    let re = regex::Regex::new(pattern).map_err(|err| format!("invalid regex: {err}"))?;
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
            })
        })
        .map_err(|err| err.to_string())?;
    let mut hits = Vec::new();
    for row in rows {
        let hit = row.map_err(|err| err.to_string())?;
        if re.is_match(&hit.text) {
            hits.push(hit);
        }
    }
    dedup(&mut hits);
    Ok(hits)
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

fn render(hash: &str, hits: &[Hit], archive: Option<&str>, args: &QueryArgs) -> String {
    if hits.is_empty() {
        return "no matches\n".to_string();
    }
    if args.limit == 0 {
        let note = format!("\u{2026} [{} more hits; raise --limit]\n", hits.len());
        return fit_str(&note, args.max_bytes);
    }
    let total = hits.len();
    let capped = total.min(args.limit);
    let mut chosen = 0usize;
    for count in 1..=capped {
        let body = render_mode(hash, &hits[..count], archive, args, total - count);
        if body.len() <= args.max_bytes {
            chosen = count;
        } else {
            break;
        }
    }
    if chosen == 0 {
        return truncate_first(hash, &hits[0], archive, args, total.saturating_sub(1));
    }
    render_mode(hash, &hits[..chosen], archive, args, total - chosen)
}

fn render_mode(
    hash: &str,
    hits: &[Hit],
    archive: Option<&str>,
    args: &QueryArgs,
    omitted: usize,
) -> String {
    if args.json {
        render_json(hash, hits, archive, args.context, omitted)
    } else {
        render_text(hits, archive, args.context, omitted)
    }
}

fn render_text(hits: &[Hit], archive: Option<&str>, context: usize, omitted: usize) -> String {
    let mut blocks = Vec::new();
    for hit in hits {
        let body = excerpt(archive, hit, context);
        blocks.push(format!("{}\n{body}", header(hit)));
    }
    if omitted > 0 {
        blocks.push(format!("\u{2026} [{omitted} more hits; raise --limit]"));
    }
    finish(blocks.join("\n"))
}

#[derive(serde::Serialize)]
struct JsonOut<'a> {
    hash: &'a str,
    omitted: usize,
    hits: Vec<JsonHit>,
}

#[derive(serde::Serialize)]
struct JsonHit {
    line_start: i64,
    line_end: i64,
    score: String,
    text: String,
}

fn render_json(
    hash: &str,
    hits: &[Hit],
    archive: Option<&str>,
    context: usize,
    omitted: usize,
) -> String {
    let body = JsonOut {
        hash,
        omitted,
        hits: hits
            .iter()
            .map(|hit| JsonHit {
                line_start: hit.line_start,
                line_end: hit.line_end,
                score: format_score(hit.score),
                text: excerpt(archive, hit, context),
            })
            .collect(),
    };
    match serde_json::to_string(&body) {
        Ok(text) => finish(text),
        Err(_) => "no matches\n".to_string(),
    }
}

fn truncate_first(
    hash: &str,
    hit: &Hit,
    archive: Option<&str>,
    args: &QueryArgs,
    omitted: usize,
) -> String {
    if args.json {
        let mut text = excerpt(archive, hit, args.context);
        let mut body = render_json(hash, &[trimmed(hit, text.clone())], None, 0, omitted);
        while body.len() > args.max_bytes && !text.is_empty() {
            text.pop();
            while !text.is_empty() && !text.is_char_boundary(text.len()) {
                text.pop();
            }
            body = render_json(hash, &[trimmed(hit, text.clone())], None, 0, omitted);
        }
        return fit_str(&body, args.max_bytes);
    }
    let note = if omitted > 0 {
        format!("\n\u{2026} [{omitted} more hits; raise --limit]\n")
    } else {
        "\n".to_string()
    };
    let head = format!("{}\n", header(hit));
    let body = excerpt(archive, hit, args.context);
    if args.max_bytes == 0 {
        return String::new();
    }
    let reserve = if head.len() + note.len() <= args.max_bytes {
        note.len()
    } else {
        0
    };
    let room = args.max_bytes.saturating_sub(reserve);
    let mut out = fit_str(&format!("{head}{body}"), room);
    if reserve > 0 && out.len() + note.len() <= args.max_bytes {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        let extra = note.trim_start_matches('\n');
        if out.len() + extra.len() <= args.max_bytes {
            out.push_str(extra);
        }
    }
    fit_str(&out, args.max_bytes)
}

fn trimmed(hit: &Hit, text: String) -> Hit {
    Hit {
        line_start: hit.line_start,
        line_end: hit.line_end,
        text,
        score: hit.score,
    }
}

fn header(hit: &Hit) -> String {
    format!(
        "[L{}-{} \u{00b7} score {}]",
        hit.line_start,
        hit.line_end,
        format_score(hit.score)
    )
}

fn excerpt(archive: Option<&str>, hit: &Hit, context: usize) -> String {
    let Some(archive) = archive else {
        return hit.text.clone();
    };
    let start = usize::try_from(hit.line_start).unwrap_or(1).max(1);
    let end = usize::try_from(hit.line_end).unwrap_or(start).max(start);
    let from = start.saturating_sub(context).max(1);
    let lines: Vec<&str> = archive.lines().collect();
    if lines.is_empty() || from > lines.len() {
        return hit.text.clone();
    }
    let to = end.saturating_add(context).min(lines.len());
    if from > to {
        return hit.text.clone();
    }
    lines[from - 1..to].join("\n")
}

fn finish(text: String) -> String {
    if text.ends_with('\n') {
        text
    } else {
        format!("{text}\n")
    }
}

fn fit_str(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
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
        let hits = search(&conn, &hash, &args).expect("search");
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
        let regex_hits = search(&conn, &hash, &regex_args).expect("regex");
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
        let found = search(&conn, &hash, &special).expect("special terms");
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
        let hits = search(&conn, &hash, &args).expect("search");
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
            let _ = search(&conn, &hash64("b2"), &args).expect("query");
            samples.push(started.elapsed());
        }
        samples.sort();
        let median = samples[samples.len() / 2];
        assert!(median.as_millis() <= 30, "query {median:?}");
    }
}
