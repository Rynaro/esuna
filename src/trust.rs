//! Hash-pinned approval for repo-local `.esuna/` filters.
//! Missing, unreadable, or unknown-version stores are empty (fail closed).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub struct FilterFile {
    pub relative: String,
    pub sha256: String,
    pub contained: bool,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TrustFile {
    version: u32,
    projects: BTreeMap<String, ProjectTrust>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ProjectTrust {
    approved_at: u64,
    files: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct Store {
    inner: TrustFile,
}

enum RawStore {
    Missing,
    Bad,
    Ok(TrustFile),
}

impl Store {
    fn empty() -> Self {
        Self {
            inner: TrustFile {
                version: 1,
                projects: BTreeMap::new(),
            },
        }
    }

    pub fn allows(&self, root: &Path, path: &Path, text: &str) -> bool {
        let Some(rel) = contained_relative(root, path) else {
            return false;
        };
        let Some(root) = fs::canonicalize(root).ok() else {
            return false;
        };
        let hash = sha256_hex(text.as_bytes());
        self.inner
            .projects
            .get(&path_key(&root))
            .and_then(|project| project.files.get(&rel))
            .is_some_and(|saved| saved == &hash)
    }

    pub fn label(&self, root: &Path, file: &FilterFile) -> &'static str {
        if !file.contained {
            return "untrusted (new)";
        }
        let Ok(root) = fs::canonicalize(root) else {
            return "untrusted (new)";
        };
        let Some(project) = self.inner.projects.get(&path_key(&root)) else {
            return "untrusted (new)";
        };
        match project.files.get(&file.relative) {
            None => "untrusted (new)",
            Some(hash) if hash == &file.sha256 => "trusted",
            Some(_) => "untrusted (modified)",
        }
    }
}

pub fn load_store() -> Store {
    match read_raw() {
        RawStore::Ok(file) => Store { inner: file },
        RawStore::Missing | RawStore::Bad => Store::empty(),
    }
}

/// Nearest ancestor of `start` (inclusive) that contains `.esuna/`.
/// `$HOME` itself is never a project root.
pub fn project_root(start: &Path) -> Option<PathBuf> {
    let mut dir = fs::canonicalize(start).ok()?;
    let home = home_path();
    loop {
        if home.as_ref().is_some_and(|home| dir == *home) {
            return None;
        }
        if dir.join(".esuna").is_dir() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

pub fn project_filter_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let main = root.join(".esuna/filters.toml");
    if main.is_file() {
        out.push(main);
    }
    let dir = root.join(".esuna/filters");
    if let Ok(entries) = fs::read_dir(&dir) {
        let mut files: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
        files.sort_by_key(|entry| entry.file_name());
        for entry in files {
            let path = entry.path();
            if path.is_file() && path.extension().is_some_and(|ext| ext == "toml") {
                out.push(path);
            }
        }
    }
    out
}

pub fn inspect(root: &Path) -> Vec<FilterFile> {
    let mut out = Vec::new();
    for path in project_filter_files(root) {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let relative = relative_path(root, &path).unwrap_or_else(|| path.display().to_string());
        out.push(FilterFile {
            contained: contained_relative(root, &path).is_some(),
            sha256: sha256_hex(text.as_bytes()),
            relative,
            text,
        });
    }
    out
}

pub fn approve(root: &Path, files: &[(String, String)]) -> Result<(), String> {
    let root = fs::canonicalize(root).map_err(|err| err.to_string())?;
    let mut inner = match read_raw() {
        RawStore::Ok(file) => file,
        RawStore::Missing | RawStore::Bad => TrustFile {
            version: 1,
            projects: BTreeMap::new(),
        },
    };
    inner.version = 1;
    let mut mapped = BTreeMap::new();
    for (rel, hash) in files {
        mapped.insert(rel.clone(), hash.clone());
    }
    inner.projects.insert(
        path_key(&root),
        ProjectTrust {
            approved_at: now_secs(),
            files: mapped,
        },
    );
    write_store(&inner)
}

/// Remove the project entry. Unknown or missing stores are left untouched.
pub fn forget(root: &Path) -> Result<(), String> {
    let root = fs::canonicalize(root).map_err(|err| err.to_string())?;
    let RawStore::Ok(mut inner) = read_raw() else {
        return Ok(());
    };
    inner.projects.remove(&path_key(&root));
    inner.version = 1;
    write_store(&inner)
}

fn read_raw() -> RawStore {
    let Some(path) = trust_path() else {
        return RawStore::Missing;
    };
    let Ok(text) = fs::read_to_string(&path) else {
        return RawStore::Missing;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return RawStore::Bad;
    };
    let Some(version) = value.get("version").and_then(|v| v.as_u64()) else {
        return RawStore::Bad;
    };
    if version != 1 {
        return RawStore::Bad;
    }
    match serde_json::from_value::<TrustFile>(value) {
        Ok(file) => RawStore::Ok(file),
        Err(_) => RawStore::Bad,
    }
}

fn write_store(file: &TrustFile) -> Result<(), String> {
    let path = trust_path().ok_or_else(|| "trust file path is not set".to_string())?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
    }
    let tmp = tmp_sibling(&path);
    let mut body = serde_json::to_vec_pretty(file).map_err(|err| err.to_string())?;
    body.push(b'\n');
    {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut handle = opts.open(&tmp).map_err(|err| err.to_string())?;
        handle.write_all(&body).map_err(|err| err.to_string())?;
        handle.sync_all().map_err(|err| err.to_string())?;
    }
    fs::rename(&tmp, &path).map_err(|err| err.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

fn trust_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("ESUNA_TRUST_FILE") {
        if !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    let home = std::env::var("HOME").ok()?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join(".config/esuna/trust.json"))
}

fn home_path() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    if home.is_empty() {
        return None;
    }
    Some(fs::canonicalize(&home).unwrap_or_else(|_| PathBuf::from(home)))
}

fn contained_relative(root: &Path, path: &Path) -> Option<String> {
    let root = fs::canonicalize(root).ok()?;
    let file = fs::canonicalize(path).ok()?;
    // A `.esuna` symlink (or a filter file) whose real path leaves the root
    // is untrusted even when the lexical path looks local.
    if !file.starts_with(&root) {
        return None;
    }
    relative_path(&root, path)
}

fn relative_path(root: &Path, path: &Path) -> Option<String> {
    let root = if root.is_absolute() {
        root.to_path_buf()
    } else {
        fs::canonicalize(root).ok()?
    };
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let rel = candidate.strip_prefix(&root).ok()?;
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            _ => return None,
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn tmp_sibling(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default();
    let mut tmp = std::ffi::OsString::from(".");
    tmp.push(name);
    tmp.push(".tmp");
    path.with_file_name(tmp)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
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
