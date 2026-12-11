//! Best-effort secret redaction for bytes written to the recall archive.
//! Shown command output is never passed through this module.

use regex::Regex;
use std::sync::LazyLock;

static AWS_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").unwrap());
static GITHUB_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bgh[pousr]_[A-Za-z0-9]{36,}\b").unwrap());
static GITHUB_PAT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bgithub_pat_[A-Za-z0-9_]{22,}\b").unwrap());
static SLACK_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bxox[abprs]-[A-Za-z0-9-]{10,}\b").unwrap());
static JWT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b").unwrap()
});
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(\bbearer\s+)[A-Za-z0-9._~+/=-]{16,}").unwrap());
static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----")
        .unwrap()
});
static URL_CREDENTIALS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(://[^/\s:@]+:)[^@\s/]{3,}(@)").unwrap());
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(password|passwd|secret|token|api[_-]?key|authorization)\b(\s*[:=]\s*)(\S{6,})",
    )
    .unwrap()
});

/// Replace secret-shaped substrings. The `usize` is the number of replacements.
pub fn redact(input: &str) -> (String, usize) {
    let mut count = 0;
    let mut text = mask(input, &AWS_KEY, "aws-key", &mut count);
    text = mask(&text, &GITHUB_TOKEN, "github-token", &mut count);
    text = mask(&text, &GITHUB_PAT, "github-token", &mut count);
    text = mask(&text, &SLACK_TOKEN, "slack-token", &mut count);
    text = mask(&text, &JWT, "jwt", &mut count);
    text = bearer(&text, &mut count);
    text = mask(&text, &PRIVATE_KEY, "private-key", &mut count);
    text = url_credentials(&text, &mut count);
    text = assignment(&text, &mut count);
    (text, count)
}

fn mask(text: &str, re: &Regex, kind: &str, count: &mut usize) -> String {
    re.replace_all(text, |_caps: &regex::Captures| {
        *count += 1;
        format!("[REDACTED:{kind}]")
    })
    .into_owned()
}

fn bearer(text: &str, count: &mut usize) -> String {
    BEARER
        .replace_all(text, |caps: &regex::Captures| {
            *count += 1;
            format!("{}[REDACTED:bearer]", &caps[1])
        })
        .into_owned()
}

fn url_credentials(text: &str, count: &mut usize) -> String {
    URL_CREDENTIALS
        .replace_all(text, |caps: &regex::Captures| {
            *count += 1;
            format!("{}[REDACTED:url-credentials]{}", &caps[1], &caps[2])
        })
        .into_owned()
}

fn assignment(text: &str, count: &mut usize) -> String {
    ASSIGNMENT
        .replace_all(text, |caps: &regex::Captures| {
            let value = caps.get(3).map(|m| m.as_str()).unwrap_or("");
            // An earlier rule already replaced this value; keep that kind.
            if value.contains("[REDACTED:") {
                return caps
                    .get(0)
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default();
            }
            *count += 1;
            format!("{}{}[REDACTED:assignment]", &caps[1], &caps[2])
        })
        .into_owned()
}
