const MAX_PLACEHOLDER_TEXT: usize = 80;

pub fn is_loading_text(text: &str, is_busy: bool) -> bool {
    is_short(text) && (is_busy || is_message(text))
}

pub fn may_be_loading(text: &str, is_busy: bool) -> bool {
    is_short(text)
        && (is_busy
            || is_message(text)
            || text.trim_end().ends_with("...")
            || text.trim_end().ends_with('…')
            || text
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("loading the "))
}

fn is_short(text: &str) -> bool {
    text.chars().nth(MAX_PLACEHOLDER_TEXT).is_none()
}

fn is_message(text: &str) -> bool {
    let phrase = text.trim().trim_end_matches(['.', '…', '!', ' ']);
    [
        "loading",
        "please wait",
        "cargando",
        "loading, please wait",
        "loading please wait",
    ]
    .iter()
    .any(|message| phrase.eq_ignore_ascii_case(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loading_message_is_not_just_the_first_word_of_a_headline() {
        for text in [
            "Loading",
            "LOADING...",
            "Cargando …",
            "Please wait!",
            "Loading, please wait…",
        ] {
            assert!(is_loading_text(text, false), "{text}");
        }
        for text in [
            "Loading dock hours",
            "Loading and unloading",
            "Loading capacity: 500 kg",
            "Loading instructions...",
            "Please wait here",
            "A headline…",
            "...",
        ] {
            assert!(!is_loading_text(text, false), "{text}");
        }
        assert!(is_loading_text("One moment", true));
        assert!(!is_loading_text(&"x".repeat(81), true));
    }
}
