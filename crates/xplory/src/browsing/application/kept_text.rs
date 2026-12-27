#[derive(Debug, PartialEq, Eq)]
pub(super) struct KeptText {
    pub(super) text: String,
    pub(super) is_truncated: bool,
}

impl KeptText {
    pub(super) fn within(mut text: String, max_chars: usize) -> Self {
        let cut = text.char_indices().nth(max_chars).map(|(at, _)| at);
        if let Some(at) = cut {
            text.truncate(at);
        }
        Self {
            text,
            is_truncated: cut.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_longer_than_the_limit_is_cut_at_a_character_and_says_so() {
        let kept = KeptText::within("añb".to_owned(), 2);
        assert_eq!(kept.text, "añ");
        assert!(kept.is_truncated);
    }

    #[test]
    fn a_text_of_exactly_the_limit_is_whole() {
        let kept = KeptText::within("año".to_owned(), 3);
        assert_eq!(kept.text, "año");
        assert!(!kept.is_truncated);
    }
}
