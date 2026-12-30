use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::access::contract::Caller;
use crate::kernel::Result;

#[async_trait]
pub trait SearchFacade: Send + Sync {
    async fn search(&self, caller: Caller, request: SearchWebRequest) -> Result<SearchDto>;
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
