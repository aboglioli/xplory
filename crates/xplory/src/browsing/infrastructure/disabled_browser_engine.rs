use async_trait::async_trait;

use crate::browsing::contract::{BrowseFailure, BrowseFailureKind, BrowseResult};
use crate::browsing::domain::{BrowserEngine, BrowserPage, PageOptions};

#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledBrowserEngine;

#[async_trait]
impl BrowserEngine for DisabledBrowserEngine {
    fn name(&self) -> &str {
        "none"
    }

    fn is_available(&self) -> bool {
        false
    }

    async fn open(&self, _options: &PageOptions) -> BrowseResult<Box<dyn BrowserPage>> {
        Err(BrowseFailure::new(
            BrowseFailureKind::Unavailable,
            "no browser is configured",
        ))
    }
}
