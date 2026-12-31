pub const MAX_LABEL_CHARS: usize = 64;

pub fn is_label(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= MAX_LABEL_CHARS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_has_something_to_read_and_fits() {
        for accepted in ["price", " a ", "precio en ñandúes", &"ñ".repeat(64)] {
            assert!(is_label(accepted), "{accepted:?}");
        }
        for refused in ["", "  ", &"a".repeat(65)] {
            assert!(!is_label(refused), "{refused:?}");
        }
    }
}
