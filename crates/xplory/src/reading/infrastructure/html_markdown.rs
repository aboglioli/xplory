use htmd::HtmlToMarkdown;

use super::html_text::{SKIPPED_ELEMENTS, clean_text};

pub(super) fn markdown(content: &str) -> String {
    HtmlToMarkdown::builder()
        .skip_tags(SKIPPED_ELEMENTS.to_vec())
        .build()
        .convert(content)
        .map(|converted| clean_text(converted.trim()))
        .unwrap_or_default()
}
