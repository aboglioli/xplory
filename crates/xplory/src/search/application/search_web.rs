use std::str::FromStr;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::access::contract::{Budget, Caller, Capability, Cost};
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
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchWebRequest {
    /// What to look for, in plain words.
    pub query: String,
    /// How many results, at most.
    #[serde(default)]
    pub limit: Option<usize>,
    /// BCP 47, such as `en` or `es-AR`.
    #[serde(default)]
    pub language: Option<String>,
    /// Only results published within this long.
    #[serde(default)]
    pub freshness: Option<FreshnessDto>,
    /// Only results from this host, such as `example.com`.
    #[serde(default)]
    pub site: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FreshnessDto {
    Day,
    Week,
    Month,
    Year,
}

impl SearchWebRequest {
    pub fn into_command(self, caller: Caller) -> SearchWebCommand {
        SearchWebCommand {
            caller,
            query: self.query,
            limit: self.limit,
            language: self.language,
            freshness: self.freshness.map(|freshness| {
                match freshness {
                    FreshnessDto::Day => "day",
                    FreshnessDto::Week => "week",
                    FreshnessDto::Month => "month",
                    FreshnessDto::Year => "year",
                }
                .to_owned()
            }),
            site: self.site,
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchDto {
    pub query: String,
    /// The search engine that answered.
    #[cfg_attr(feature = "openapi", schema(example = "searxng"))]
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
    /// The engine behind the provider that found it, when the provider says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
}

pub struct SearchWeb {
    searcher: Arc<dyn WebSearcher>,
    budget: Budget,
    cost: Cost,
    default_limit: usize,
}

impl SearchWeb {
    pub fn new(
        searcher: Arc<dyn WebSearcher>,
        budget: Budget,
        cost: Cost,
        default_limit: usize,
    ) -> Self {
        Self {
            searcher,
            budget,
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
        let mut hold = self.budget.hold_exactly(&command.caller, self.cost).await?;
        hold.spend(self.cost);
        let results = match self.searcher.search(&request).await {
            Ok(results) => results,
            Err(error) => {
                hold.take_back(self.cost);
                hold.settle().await;
                return Err(error);
            }
        };
        let cost = hold.settle().await;
        Ok(SearchDto {
            query: request.text.as_str().to_owned(),
            provider: self.searcher.name().to_owned(),
            cost: cost.units(),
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
