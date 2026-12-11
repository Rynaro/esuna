use crate::tokens::estimate_tokens;

/// Prefer `filtered` unless it costs more tokens than `raw`.
pub fn never_worse<'a>(raw: &'a str, filtered: &'a str) -> &'a str {
    if estimate_tokens(filtered) > estimate_tokens(raw) {
        raw
    } else {
        filtered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_shorter_form() {
        assert_eq!(never_worse("abcdefghi", "ab"), "ab");
        assert_eq!(never_worse("ab", "abcdefghi"), "ab");
    }
}
