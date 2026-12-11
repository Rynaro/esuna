use regex::Regex;
use std::sync::LazyLock;

static CSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").unwrap());

pub fn strip_ansi(text: &str) -> String {
    CSI.replace_all(text, "").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_color_and_bold() {
        assert_eq!(strip_ansi("\u{1b}[31merr\u{1b}[0m"), "err");
        assert_eq!(strip_ansi("\u{1b}[1mdiff\u{1b}[m"), "diff");
    }
}
