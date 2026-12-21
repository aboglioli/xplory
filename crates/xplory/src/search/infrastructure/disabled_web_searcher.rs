use async_trait::async_trait;

use crate::kernel::{DomainError, Result};
use crate::search::domain::{SearchRequest, SearchResult, WebSearcher};

#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledWebSearcher;

#[async_trait]
impl WebSearcher for DisabledWebSearcher {
    fn name(&self) -> &str {
        "none"
    }

    fn can_search(&self) -> bool {
        false
    }

    async fn search(&self, _request: &SearchRequest) -> Result<Vec<SearchResult>> {
        Err(DomainError::unavailable("no search engine is configured"))
    }
}
