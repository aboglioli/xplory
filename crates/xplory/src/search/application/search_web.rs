use std::str::FromStr;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::access::contract::{Caller, Capability, Cost};
use crate::kernel::{DomainError, Result};
use crate::search::domain::{
    SearchFreshness, SearchRequest, SearchResult, SearchText, WebSearcher,
};

#[derive(Debug, Clone)]
pub struct SearchWebCommand {
    pub caller: Caller,
    pub query: String,
    pub limit: Option<usize>,
    pub language: Option<String>,
    pub freshness: Option<String>,
    pub site: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchWebRequest {
    pub query: String,
    pub limit: Option<usize>,
    pub language: Option<String>,
    pub freshness: Option<String>,
    pub site: Option<String>,
}

impl SearchWebRequest {
    pub fn into_command(self, caller: Caller) -> SearchWebCommand {
        SearchWebCommand {
            caller,
            query: self.query,
            limit: self.limit,
            language: self.language,
            freshness: self.freshness,
            site: self.site,
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchDto {
    pub query: String,
    pub provider: String,
    pub cost: u64,
    pub results: Vec<SearchResultDto>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResultDto {
    pub url: String,
    pub title: String,
    pub snippet: String,
    pub source: Option<String>,
    pub published_at: Option<String>,
}

pub struct SearchWeb {
    searcher: Arc<dyn WebSearcher>,
    cost: Cost,
    default_limit: usize,
}

impl SearchWeb {
    pub fn new(searcher: Arc<dyn WebSearcher>, cost: Cost, default_limit: usize) -> Self {
        Self {
            searcher,
            cost,
            default_limit,
        }
    }

    pub fn is_available(&self) -> bool {
        self.searcher.can_search()
    }

    pub async fn execute(&self, command: SearchWebCommand) -> Result<SearchDto> {
        command.caller.require(Capability::Search)?;
        let request = SearchRequest::new(
            SearchText::new(&command.query)?,
            command.limit.unwrap_or(self.default_limit),
            command.language,
            command
                .freshness
                .as_deref()
                .map(SearchFreshness::from_str)
                .transpose()?,
            command.site,
        )?;
        if !self.searcher.can_search() {
            return Err(DomainError::unavailable("no search engine is configured"));
        }
        let results = self.searcher.search(&request).await?;
        Ok(SearchDto {
            query: request.text.as_str().to_owned(),
            provider: self.searcher.name().to_owned(),
            cost: self.cost.units(),
            results: results.iter().map(SearchResultDto::from).collect(),
        })
    }
}

impl From<&SearchResult> for SearchResultDto {
    fn from(result: &SearchResult) -> Self {
        Self {
            url: result.address.as_str().to_owned(),
            title: result.title.clone(),
            snippet: result.snippet.clone(),
            source: result.source.clone(),
            published_at: result.published_at.clone(),
        }
    }
}
