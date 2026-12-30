const MAX_PLACEHOLDER_TEXT: usize = 80;
const MAX_LOADING_MESSAGE: usize = 40;
const LOADING_WORDS: [&str; 3] = ["loading", "please wait", "cargando"];
const LOADING_PHRASES: [&str; 2] = ["loading, please wait", "loading please wait"];

pub fn is_loading_text(text: &str, is_busy: bool) -> bool {
    is_short(text) && (is_busy || is_message(text))
}

pub fn may_be_loading(text: &str, is_busy: bool) -> bool {
    is_short(text)
        && (is_busy || is_message(text) || trails_off(text) || starts_with_a_loading_word(text))
}

fn is_short(text: &str) -> bool {
    text.chars().nth(MAX_PLACEHOLDER_TEXT).is_none()
}

fn is_message(text: &str) -> bool {
    let phrase = text.trim().trim_end_matches(['.', '…', '!', ' ']);
    let is_whole_message = LOADING_WORDS
        .iter()
        .chain(&LOADING_PHRASES)
        .any(|message| phrase.eq_ignore_ascii_case(message));
    let names_what_is_loading = trails_off(text)
        && starts_with_a_loading_word(text)
        && text.trim().chars().count() <= MAX_LOADING_MESSAGE;
    is_whole_message || names_what_is_loading
}

fn trails_off(text: &str) -> bool {
    let text = text.trim_end();
    text.ends_with("...") || text.ends_with('…')
}

fn starts_with_a_loading_word(text: &str) -> bool {
    let text = text.trim_start().to_ascii_lowercase();
    LOADING_WORDS.iter().any(|word| {
        text.strip_prefix(word)
            .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
    })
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
            "Loading price...",
            "Loading price…",
            "  Cargando el precio...  ",
            "Please wait while we check the stock...",
        ] {
            assert!(is_loading_text(text, false), "{text}");
        }
        for text in [
            "Loading dock hours",
            "Loading and unloading",
            "Loading capacity: 500 kg",
            "Loading dock closed for repairs until the end of March...",
            "Loadings...",
            "Please wait here",
            "A headline…",
            "...",
        ] {
            assert!(!is_loading_text(text, false), "{text}");
        }
        assert!(is_loading_text("One moment", true));
        assert!(!is_loading_text(&"x".repeat(81), true));
    }

    #[test]
    fn less_is_enough_to_try_a_browser_than_to_doubt_a_value() {
        for text in ["Loading products", "Checking the stock..."] {
            assert!(may_be_loading(text, false), "{text}");
            assert!(!is_loading_text(text, false), "{text}");
        }
        assert!(!may_be_loading("Loadings of the week", false));
        assert!(!may_be_loading("US$ 120.50", false));
    }
}
