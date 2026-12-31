use std::num::NonZeroUsize;

use serde::{Deserialize, Serialize};

use crate::kernel::{DomainError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextWindow {
    offset: usize,
    limit: NonZeroUsize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetainedText {
    text: String,
    total: usize,
}

pub struct TextCut {
    pub total: usize,
    pub offset: usize,
    pub returned: usize,
    pub next: Option<usize>,
}

impl TextWindow {
    pub fn new(option: &str, offset: usize, limit: usize) -> Result<Self> {
        let limit = NonZeroUsize::new(limit)
            .ok_or_else(|| DomainError::validation(option, "must be at least 1"))?;
        Ok(Self { offset, limit })
    }

    pub fn bounds(self) -> (usize, usize) {
        (self.offset, self.limit.get())
    }

    pub fn cut(self, text: String) -> (String, Option<TextCut>) {
        let total = text.chars().count();
        self.slice(text, total, total)
    }

    pub fn cut_retained(self, retained: RetainedText) -> (String, Option<TextCut>) {
        let kept = retained.chars();
        self.slice(retained.text, kept, retained.total)
    }

    fn slice(self, text: String, kept: usize, total: usize) -> (String, Option<TextCut>) {
        if self.offset == 0 && total <= self.limit.get().min(kept) {
            return (text, None);
        }
        let offset = self.offset.min(kept);
        let returned = self.limit.get().min(kept - offset);
        let end = offset + returned;
        let piece = text.chars().skip(offset).take(returned).collect();
        (
            piece,
            Some(TextCut {
                total,
                offset,
                returned,
                next: (end < kept).then_some(end),
            }),
        )
    }
}

impl RetainedText {
    pub fn prefix_of(text: &str, limit: NonZeroUsize) -> Self {
        Self {
            text: text.chars().take(limit.get()).collect(),
            total: text.chars().count(),
        }
    }

    pub fn chars(&self) -> usize {
        self.text.chars().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_counts_characters_and_never_advances_past_the_end() {
        assert!(TextWindow::new("max_chars", 0, 0).is_err());
        let text = "É🌿東";
        let (piece, note) = TextWindow::new("max_chars", 1, 1)
            .unwrap()
            .cut(text.to_owned());
        assert_eq!(piece, "🌿");
        assert_eq!(note.unwrap().next, Some(2));
        let (piece, note) = TextWindow::new("max_chars", usize::MAX, usize::MAX)
            .unwrap()
            .cut(text.to_owned());
        assert!(piece.is_empty());
        let note = note.unwrap();
        assert_eq!((note.offset, note.returned, note.next), (3, 0, None));
    }

    #[test]
    fn a_slice_of_a_prefix_tells_that_the_text_goes_on() {
        let kept = RetainedText::prefix_of("É🌿東京", NonZeroUsize::new(3).unwrap());
        let cut = |offset, limit| {
            TextWindow::new("max_chars", offset, limit)
                .unwrap()
                .cut_retained(kept.clone())
        };
        let (piece, note) = cut(0, usize::MAX);
        assert_eq!(piece, "É🌿東");
        let note = note.unwrap();
        assert_eq!((note.total, note.returned, note.next), (4, 3, None));
        let (piece, note) = cut(1, 1);
        assert_eq!(piece, "🌿");
        assert_eq!(note.unwrap().next, Some(2));
        let whole = RetainedText::prefix_of("É🌿", NonZeroUsize::new(3).unwrap());
        let (piece, note) = TextWindow::new("max_chars", 0, 9)
            .unwrap()
            .cut_retained(whole);
        assert_eq!(piece, "É🌿");
        assert!(note.is_none());
    }
}
