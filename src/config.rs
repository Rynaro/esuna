//! User-level configuration. Project directories cannot supply this file.

use crate::recall::RecallPolicy;
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Config {
    pub recall: RecallPolicy,
}

#[derive(Deserialize)]
struct FileConfig {
    #[serde(default)]
    recall: Option<RecallSection>,
}

#[derive(Deserialize, Default)]
struct RecallSection {
    max_total_bytes: Option<u64>,
    max_entry_bytes: Option<u64>,
    ttl_days: Option<u64>,
    compress: Option<bool>,
    redact: Option<bool>,
}

pub fn load() -> Config {
    let mut recall = RecallPolicy::default();
    if let Some(path) = config_path() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(file) = toml::from_str::<FileConfig>(&text) {
                if let Some(section) = file.recall {
                    overlay_section(&mut recall, &section);
                }
            }
        }
    }
    overlay_env(&mut recall);
    Config { recall }
}

fn overlay_section(policy: &mut RecallPolicy, section: &RecallSection) {
    if let Some(value) = section.max_total_bytes {
        policy.max_total_bytes = value;
    }
    if let Some(value) = section.max_entry_bytes {
        policy.max_entry_bytes = value;
    }
    if let Some(value) = section.ttl_days {
        policy.ttl_days = value;
    }
    if let Some(value) = section.compress {
        policy.compress = value;
    }
    if let Some(value) = section.redact {
        policy.redact = value;
    }
}

fn overlay_env(policy: &mut RecallPolicy) {
    if let Some(value) = env_u64("ESUNA_RECALL_MAX_BYTES") {
        policy.max_total_bytes = value;
    }
    if let Some(value) = env_u64("ESUNA_RECALL_MAX_ENTRY_BYTES") {
        policy.max_entry_bytes = value;
    }
    if let Some(value) = env_u64("ESUNA_RECALL_TTL_DAYS") {
        policy.ttl_days = value;
    }
    if let Some(value) = env_flag("ESUNA_RECALL_COMPRESS") {
        policy.compress = value;
    }
    if let Some(value) = env_flag("ESUNA_RECALL_REDACT") {
        policy.redact = value;
    }
}

fn env_u64(key: &str) -> Option<u64> {
    std::env::var(key).ok().and_then(|value| value.parse().ok())
}

fn env_flag(key: &str) -> Option<bool> {
    match std::env::var(key).ok()?.as_str() {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn config_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("ESUNA_CONFIG") {
        if !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    let home = std::env::var("HOME").ok()?;
    if home.is_empty() {
        return None;
    }
    Some(Path::new(&home).join(".config/esuna/config.toml"))
}
