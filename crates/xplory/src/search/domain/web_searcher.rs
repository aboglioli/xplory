use std::num::NonZeroUsize;
use std::str::FromStr;

use async_trait::async_trait;
use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};

const MAX_QUERY_LENGTH: usize = 400;
pub const MAX_RESULTS: usize = 50;

#[async_trait]
pub trait WebSearcher: Send + Sync {
    fn can_search(&self) -> bool;
    fn name(&self) -> &str;
    async fn search(&self, request: &SearchRequest) -> Result<Vec<SearchResult>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchText(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchFreshness {
    Day,
    Week,
    Month,
    Year,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRequest {
    pub text: SearchText,
    pub limit: NonZeroUsize,
    pub language: Option<String>,
    pub freshness: Option<SearchFreshness>,
    pub site: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub address: WebAddress,
    pub title: String,
    pub snippet: String,
    pub source: Option<String>,
    pub published_at: Option<String>,
}

impl SearchText {
    pub fn new(text: &str) -> Result<Self> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty()
            || text.chars().count() > MAX_QUERY_LENGTH
            || text.chars().any(char::is_control)
        {
            return Err(DomainError::validation(
                "query",
                format!("must be 1 to {MAX_QUERY_LENGTH} characters of text"),
            ));
        }
        Ok(Self(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl SearchFreshness {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Year => "year",
        }
    }
}

impl FromStr for SearchFreshness {
    type Err = DomainError;

    fn from_str(text: &str) -> Result<Self> {
        [Self::Day, Self::Week, Self::Month, Self::Year]
            .into_iter()
            .find(|freshness| freshness.as_str() == text)
            .ok_or_else(|| DomainError::validation("freshness", "must be day, week, month or year"))
    }
}

impl SearchRequest {
    pub fn new(
        text: SearchText,
        limit: usize,
        language: Option<String>,
        freshness: Option<SearchFreshness>,
        site: Option<String>,
    ) -> Result<Self> {
        let limit = NonZeroUsize::new(limit)
            .filter(|limit| limit.get() <= MAX_RESULTS)
            .ok_or_else(|| {
                DomainError::validation("limit", format!("must be 1 to {MAX_RESULTS}"))
            })?;
        let is_language = |language: &String| {
            (2..=10).contains(&language.len())
                && language
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-')
        };
        if language
            .as_ref()
            .is_some_and(|language| !is_language(language))
        {
            return Err(DomainError::validation(
                "language",
                "must be a language tag such as es or en-US",
            ));
        }
        let is_site = |site: &String| {
            !site.is_empty()
                && site.len() <= 253
                && site
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        };
        if site.as_ref().is_some_and(|site| !is_site(site)) {
            return Err(DomainError::validation("site", "must be a host name"));
        }
        Ok(Self {
            text,
            limit,
            language,
            freshness,
            site,
        })
    }
}
