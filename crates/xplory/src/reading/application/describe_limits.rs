use crate::browsing::contract::{MAX_ACTIONS, NetworkFilter};
use crate::reading::domain::{CrawlScope, FieldRule, MAX_FIELDS, MAX_QUERIES, PassageSearch};

use super::network_selection::MAX_NETWORK_BYTES;
use super::read_pages::{MAX_READS, MAX_SECONDS};
use super::read_settings::ReadSettings;

pub struct DescribeLimits {
    settings: ReadSettings,
}

impl DescribeLimits {
    pub fn new(settings: ReadSettings) -> Self {
        Self { settings }
    }

    pub fn of_a_read(&self) -> Vec<(&'static str, u64)> {
        let part_chars = self.settings.max_part_chars;
        counted([
            ("limits.snapshot_chars", part_chars),
            ("page.actions", MAX_ACTIONS),
            ("select.fields", MAX_FIELDS),
            ("select.html.max_chars", part_chars),
            ("select.markdown.max_chars", part_chars),
            ("select.matches.limit", PassageSearch::MOST_PASSAGES),
            ("select.matches.max_chars", PassageSearch::LONGEST_PASSAGE),
            ("select.matches.query", MAX_QUERIES),
            ("select.network.url_contains", NetworkFilter::MOST_TEXTS),
            ("select.network.filters", NetworkFilter::MOST_TOGETHER),
            ("select.network.bytes", MAX_NETWORK_BYTES),
            ("select.fields.max_chars", FieldRule::MAX_CHARS),
            ("select.text.max_chars", part_chars),
        ])
    }

    pub fn of_a_batch(&self) -> Vec<(&'static str, u64)> {
        let mut limits = counted([
            ("follow.max_depth", CrawlScope::DEEPEST),
            ("follow.max_pages", CrawlScope::MOST_PAGES),
            ("reads", MAX_READS),
        ]);
        limits.push(("limits.max_seconds", MAX_SECONDS));
        limits.push(("reads.content.bytes", self.settings.max_batch_bytes));
        limits
    }
}

fn counted<const N: usize>(limits: [(&'static str, usize); N]) -> Vec<(&'static str, u64)> {
    limits
        .into_iter()
        .map(|(option, most)| (option, most as u64))
        .collect()
}
