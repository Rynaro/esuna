/// Local backstop only. Not a provider bill.
pub fn estimate_tokens(text: &str) -> usize {
    estimate_token_len(text.len())
}

/// `ceil(bytes / 4)`. Same rule as [`estimate_tokens`]. Not a provider bill.
pub fn estimate_token_len(bytes: usize) -> usize {
    bytes.div_ceil(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ceil_of_bytes_over_four() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("a"), 1);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
    }
}
