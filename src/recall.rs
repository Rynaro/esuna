use crate::redact;
use flate2::write::GzEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub(crate) mod literal;
pub(crate) mod page;

const PRUNE_INTERVAL: Duration = Duration::from_secs(10 * 60);

pub struct Recall {
    pub path: PathBuf,
    pub bytes: usize,
    pub lines: usize,
    pub redacted: usize,
    /// True when the redacted archive was written to the overflow index.
    pub indexed: bool,
}

#[derive(Clone, Debug)]
pub struct RecallPolicy {
    pub max_total_bytes: u64,
    pub max_entry_bytes: u64,
    pub ttl_days: u64,
    pub compress: bool,
    pub redact: bool,
}

impl Default for RecallPolicy {
    fn default() -> Self {
        Self {
            max_total_bytes: 256 * 1024 * 1024,
            max_entry_bytes: 32 * 1024 * 1024,
            ttl_days: 14,
            compress: true,
            redact: true,
        }
    }
}

impl RecallPolicy {
    /// Resolved policy: built-in defaults, then the user config file, then `ESUNA_*`.
    pub fn from_env() -> Self {
        crate::config::load().recall
    }
}

pub struct ListedRecall {
    pub hash: String,
    pub bytes: u64,
    pub path: PathBuf,
}

pub fn recall_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("ESUNA_RECALL_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".local/share/esuna/recall");
        }
    }
    PathBuf::from(".esuna/recall")
}

pub fn store(dir: &Path, raw: &str) -> Result<Recall, String> {
    store_with(dir, raw, &RecallPolicy::from_env())
}

pub fn store_with(dir: &Path, raw: &str, policy: &RecallPolicy) -> Result<Recall, String> {
    store_inner(dir, raw, policy, None, |_| true)
}

/// Store `raw`, then index the redacted text when it is large or `shown` omitted lines.
/// Check `should_store` with the bare pointer metadata before writing either one.
pub(crate) fn store_shown(
    dir: &Path,
    raw: &str,
    shown: &str,
    command: &str,
    exit_code: i32,
    should_store: impl FnOnce(&Recall) -> bool,
) -> Result<Recall, String> {
    store_inner(
        dir,
        raw,
        &RecallPolicy::from_env(),
        Some(ShownIndex {
            shown,
            command,
            exit_code,
        }),
        should_store,
    )
}

struct ShownIndex<'a> {
    shown: &'a str,
    command: &'a str,
    exit_code: i32,
}

fn store_inner(
    dir: &Path,
    raw: &str,
    policy: &RecallPolicy,
    shown: Option<ShownIndex<'_>>,
    should_store: impl FnOnce(&Recall) -> bool,
) -> Result<Recall, String> {
    let (stored_text, redacted) = if policy.redact {
        redact::redact(raw)
    } else {
        (raw.to_string(), 0)
    };
    if stored_text.len() as u64 > policy.max_entry_bytes {
        return Err(format!(
            "recall entry is {} bytes; max is {}",
            stored_text.len(),
            policy.max_entry_bytes
        ));
    }
    let hash = sha256_hex(stored_text.as_bytes());
    let name = if policy.compress {
        format!("{hash}.raw.gz")
    } else {
        format!("{hash}.raw")
    };
    let mut receipt = Recall {
        path: dir.join(name),
        bytes: raw.len(),
        lines: raw.lines().count(),
        redacted,
        indexed: false,
    };
    if !should_store(&receipt) {
        return Err("recall pointer exceeds the display budget".into());
    }
    fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    let path = &receipt.path;
    if !path.exists() {
        let tmp = dir.join(format!(".{hash}.tmp"));
        if let Err(err) = write_atomic(&tmp, path, &stored_text, policy.compress) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
    }
    if prune_due(dir) {
        let _ = prune_keeping(dir, policy, Some(path));
    }
    let omitted = shown
        .as_ref()
        .is_some_and(|item| omitted_lines(raw, item.shown));
    let large = stored_text.len() >= crate::overflow::OVERFLOW_MIN_BYTES
        || raw.len() >= crate::overflow::OVERFLOW_MIN_BYTES;
    if large || omitted {
        let (command_class, exit) = match shown.as_ref() {
            Some(item) => (
                crate::history::classify_command(item.command),
                item.exit_code,
            ),
            None => (String::new(), 0),
        };
        let wrote = crate::overflow::index(
            &hash,
            &stored_text,
            &crate::overflow::DocMeta {
                command_class,
                exit,
            },
        );
        receipt.indexed = wrote.is_ok() || crate::overflow::is_indexed(&hash);
    }
    Ok(receipt)
}

fn omitted_lines(raw: &str, shown: &str) -> bool {
    if shown
        .lines()
        .any(|line| line.contains("lines omitted") || line.contains("omitted in hunk"))
    {
        return true;
    }
    shown.lines().count() < raw.lines().count()
}

pub fn prune(dir: &Path, policy: &RecallPolicy) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    prune_keeping(dir, policy, None)
}

/// Hash encoded in an archive file name (`<hash>.raw` or `<hash>.raw.gz`).
pub fn archive_hash(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let name = name.strip_suffix(".gz").unwrap_or(name);
    let name = name.strip_suffix(".raw")?;
    if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(name.to_string())
}

/// Remember which filter archived `hash`. The file is a dotfile so recall
/// prune does not treat it as an archive, and it stores the filter id only.
pub fn note_origin(dir: &Path, hash: &str, filter_id: &str) -> Result<(), String> {
    if !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        || hash.is_empty()
        || filter_id.is_empty()
        || filter_id.bytes().any(|byte| byte == b'\n' || byte == 0)
    {
        return Err("invalid recall origin".into());
    }
    let path = dir.join(format!(".{hash}.origin"));
    fs::write(path, filter_id).map_err(|err| err.to_string())
}

/// Filter id recorded for `hash` when the archive was stored.
pub fn originating_filter(dir: &Path, hash: &str) -> Option<String> {
    if !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) || hash.is_empty() {
        return None;
    }
    let text = fs::read_to_string(dir.join(format!(".{hash}.origin"))).ok()?;
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

pub fn pointer(recall: &Recall, exit_code: i32) -> String {
    let mut out = format!(
        "raw: {} bytes={} lines={} exit={exit_code}",
        recall.path.display(),
        recall.bytes,
        recall.lines
    );
    if recall.redacted >= 1 {
        out.push_str(&format!("  redacted={}", recall.redacted));
    }
    if recall.indexed {
        if let Some(hash) = archive_hash(&recall.path) {
            out.push('\n');
            out.push_str(&crate::overflow::hint(&hash));
        }
    }
    out
}

pub fn read_archive(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = fs::read(path).map_err(|err| err.to_string())?;
    if path.extension().is_some_and(|ext| ext == "gz") {
        let mut decoder = flate2::read::GzDecoder::new(&bytes[..]);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|err| err.to_string())?;
        Ok(out)
    } else {
        Ok(bytes)
    }
}

pub fn resolve(dir: &Path, id: &str) -> Result<PathBuf, String> {
    let direct = Path::new(id);
    if direct.is_file() {
        return Ok(direct.to_path_buf());
    }
    let query = id.split('.').next().unwrap_or(id);
    if query.is_empty() {
        return Err(format!("no recall file for {id}"));
    }
    let mut groups: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for (hash, path, _) in archive_files(dir) {
        groups.entry(hash).or_default().push(path);
    }
    if let Some(paths) = groups.get(query) {
        return Ok(prefer(paths));
    }
    if query.len() < 8 {
        return Err(format!("no recall file for {id}"));
    }
    let matches: Vec<(&String, &Vec<PathBuf>)> = groups
        .iter()
        .filter(|(hash, _)| hash.starts_with(query))
        .collect();
    match matches.len() {
        0 => Err(format!("no recall file for {id}")),
        1 => Ok(prefer(matches[0].1)),
        _ => {
            let mut lines = String::new();
            for (hash, _) in &matches {
                lines.push('\n');
                lines.push_str(hash);
            }
            Err(format!("ambiguous recall prefix {query}:{lines}"))
        }
    }
}

pub fn list_entries(dir: &Path) -> Vec<ListedRecall> {
    let mut rows: Vec<ListedRecall> = archive_files(dir)
        .into_iter()
        .map(|(hash, path, bytes)| ListedRecall { hash, bytes, path })
        .collect();
    rows.sort_by(|a, b| a.hash.cmp(&b.hash).then(a.path.cmp(&b.path)));
    rows
}

fn write_atomic(tmp: &Path, dest: &Path, text: &str, compress: bool) -> Result<(), String> {
    {
        let file = File::create(tmp).map_err(|err| err.to_string())?;
        if compress {
            let mut encoder = GzEncoder::new(file, Compression::new(6));
            encoder
                .write_all(text.as_bytes())
                .map_err(|err| err.to_string())?;
            encoder.finish().map_err(|err| err.to_string())?;
        } else {
            let mut file = file;
            file.write_all(text.as_bytes())
                .map_err(|err| err.to_string())?;
        }
    }
    fs::rename(tmp, dest).map_err(|err| err.to_string())
}

fn prune_due(dir: &Path) -> bool {
    let marker = dir.join(".last_prune");
    match fs::metadata(&marker).and_then(|meta| meta.modified()) {
        Ok(modified) => match modified.elapsed() {
            Ok(age) => age > PRUNE_INTERVAL,
            Err(_) => false,
        },
        Err(_) => true,
    }
}

fn prune_keeping(dir: &Path, policy: &RecallPolicy, keep: Option<&Path>) -> Result<(), String> {
    let ttl = Duration::from_secs(policy.ttl_days.saturating_mul(86_400));
    for item in list_managed(dir) {
        if is_kept(&item.path, keep) {
            continue;
        }
        let expired = item
            .modified
            .elapsed()
            .map(|age| age > ttl)
            .unwrap_or(false);
        if expired {
            discard_archive(dir, &item.path);
        }
    }
    let mut items = list_managed(dir);
    items.sort_by(|a, b| a.modified.cmp(&b.modified).then(a.path.cmp(&b.path)));
    let mut total: u64 = items.iter().map(|item| item.len).sum();
    for item in items {
        if total <= policy.max_total_bytes {
            break;
        }
        if is_kept(&item.path, keep) {
            continue;
        }
        if discard_archive(dir, &item.path) {
            total = total.saturating_sub(item.len);
        }
    }
    let _ = File::create(dir.join(".last_prune"));
    Ok(())
}

struct Managed {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
}

fn list_managed(dir: &Path) -> Vec<Managed> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.filter_map(|entry| entry.ok()) {
        if skip_name(&entry.file_name()) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        out.push(Managed {
            path,
            modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            len: meta.len(),
        });
    }
    out
}

fn archive_files(dir: &Path) -> Vec<(String, PathBuf, u64)> {
    list_managed(dir)
        .into_iter()
        .filter_map(|item| {
            let name = item.path.file_name()?.to_string_lossy();
            if !(name.ends_with(".raw") || name.ends_with(".raw.gz")) {
                return None;
            }
            let hash = name.split('.').next().unwrap_or("").to_string();
            if hash.is_empty() {
                return None;
            }
            Some((hash, item.path, item.len))
        })
        .collect()
}

fn skip_name(name: &std::ffi::OsStr) -> bool {
    let text = name.to_string_lossy();
    text.starts_with('.') || text == "eval"
}

fn is_kept(path: &Path, keep: Option<&Path>) -> bool {
    keep.is_some_and(|keep| path == keep)
}

fn discard_archive(dir: &Path, path: &Path) -> bool {
    let hash = archive_hash(path);
    if fs::remove_file(path).is_err() {
        return false;
    }
    if let Some(hash) = hash {
        if !archive_files(dir)
            .iter()
            .any(|(item_hash, _, _)| item_hash == &hash)
        {
            let _ = crate::overflow::delete_hash(&hash);
        }
    }
    true
}

fn prefer(paths: &[PathBuf]) -> PathBuf {
    paths
        .iter()
        .find(|path| path.extension().is_some_and(|ext| ext == "gz"))
        .cloned()
        .unwrap_or_else(|| paths[0].clone())
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(Sha256::digest(bytes).as_slice())
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}
