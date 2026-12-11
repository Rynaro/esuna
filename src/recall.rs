use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct Recall {
    pub path: PathBuf,
    pub bytes: usize,
    pub lines: usize,
}

pub fn recall_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("ESUNA_RECALL_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/share/esuna/recall");
    }
    PathBuf::from(".esuna/recall")
}

pub fn store(dir: &Path, raw: &str) -> Result<Recall, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let digest = Sha256::digest(raw.as_bytes());
    let hash = hex_encode(&digest);
    let path = dir.join(format!("{hash}.raw"));
    if !path.exists() {
        let tmp = dir.join(format!(".{hash}.tmp"));
        {
            let mut file = fs::File::create(&tmp).map_err(|e| e.to_string())?;
            file.write_all(raw.as_bytes()).map_err(|e| e.to_string())?;
        }
        fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    }
    Ok(Recall {
        path,
        bytes: raw.len(),
        lines: raw.lines().count(),
    })
}

pub fn pointer(recall: &Recall, exit_code: i32) -> String {
    format!(
        "raw: {} bytes={} lines={} exit={exit_code}",
        recall.path.display(),
        recall.bytes,
        recall.lines
    )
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
