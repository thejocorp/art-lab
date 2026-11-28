//! Small text helpers for status lines and labels.

/// Cuts `s` to at most `max` characters, at a word boundary, and ends it with
/// an ellipsis. Text that fits is returned unchanged.
pub fn ellipsize(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(1).max(1);
    let head: String = s.chars().take(keep).collect();
    let next_is_space = s.chars().nth(keep).is_some_and(char::is_whitespace);
    // cut at the last space unless that leaves less than half of the room
    let cut = match head.rfind(char::is_whitespace) {
        Some(i) if !next_is_space && head[..i].chars().count() >= keep / 2 => &head[..i],
        _ => head.as_str(),
    };
    let cut = cut.trim_end_matches(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == ':');
    format!("{cut}…")
}

#[cfg(test)]
mod tests {
    use super::ellipsize;

    #[test]
    fn short_text_is_unchanged() {
        assert_eq!(ellipsize("a short line", 20), "a short line");
        assert_eq!(ellipsize("  padded  ", 20), "padded");
    }

    #[test]
    fn cuts_at_a_word_and_adds_the_ellipsis() {
        let s = "Square close-up portrait of G0ter's face, looking at the camera";
        let out = ellipsize(s, 30);
        assert_eq!(out, "Square close-up portrait of…");
        assert!(out.chars().count() <= 30);
    }

    #[test]
    fn long_words_are_cut_mid_word_rather_than_leaving_nothing() {
        assert_eq!(ellipsize("abcdefghijklmnopqrstuvwxyz", 10), "abcdefghi…");
        assert_eq!(ellipsize("ab cdefghijklmnopqrstuvwxyz", 10), "ab cdefgh…");
    }

    #[test]
    fn trailing_punctuation_goes() {
        assert_eq!(ellipsize("one, two, three, four", 11), "one, two…");
    }

    #[test]
    fn counts_characters_not_bytes() {
        assert_eq!(ellipsize("ééé ééé ééé", 8), "ééé ééé…");
    }
}
