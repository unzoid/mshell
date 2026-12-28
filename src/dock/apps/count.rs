//! Unread counts that apps put at the start of their window title.

/// Reads a count such as the `3` in `(3) Discord`.
///
/// A count is one to three digits with no leading zero, followed by a space and a title of its own.
/// Four digits are a year, as in `(2024) Report`, and zero is no unread count at all.
pub fn count(title: &str) -> Option<u32> {
    let rest = title.trim_start().strip_prefix('(')?;
    let close = rest.find(')')?;
    let digits = &rest[..close];
    if digits.is_empty() || digits.len() > 3 || digits.starts_with('0') {
        return None;
    }
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let after = &rest[close + 1..];
    let tail = after.strip_prefix(' ')?.trim_start();
    if tail.is_empty() {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::count;

    #[test]
    fn reads_a_leading_count() {
        assert_eq!(count("(3) Discord"), Some(3));
        assert_eq!(count("(12) Slack"), Some(12));
        assert_eq!(count("(1) x"), Some(1));
        assert_eq!(count("(999) Big"), Some(999));
        assert_eq!(count(" (5) Padded"), Some(5));
    }

    #[test]
    fn leaves_years_and_other_text_alone() {
        assert_eq!(count("(2024) Report"), None);
        assert_eq!(count("(1000) Big"), None);
        assert_eq!(count("(0) Zero"), None);
        assert_eq!(count("(03) Leading zero"), None);
        assert_eq!(count("Discord (3)"), None);
        assert_eq!(count("Discord"), None);
        assert_eq!(count("(3)Discord"), None);
        assert_eq!(count("(3)"), None);
        assert_eq!(count("(3) "), None);
        assert_eq!(count("() Empty"), None);
        assert_eq!(count("(3a) Mixed"), None);
        assert_eq!(count("(３) Full width"), None);
        assert_eq!(count(""), None);
    }
}
