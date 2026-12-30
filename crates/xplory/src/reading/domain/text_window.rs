use std::num::NonZeroUsize;

use crate::kernel::{DomainError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextWindow {
    offset: usize,
    limit: NonZeroUsize,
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
        if self.offset == 0 && total <= self.limit.get() {
            return (text, None);
        }
        let offset = self.offset.min(total);
        let returned = self.limit.get().min(total - offset);
        let end = offset + returned;
        let piece = text.chars().skip(offset).take(returned).collect();
        (
            piece,
            Some(TextCut {
                total,
                offset,
                returned,
                next: (end < total).then_some(end),
            }),
        )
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
}
