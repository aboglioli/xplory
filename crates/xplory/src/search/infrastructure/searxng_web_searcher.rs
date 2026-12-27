use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};
use crate::search::domain::{SearchRequest, SearchResult, WebSearcher};

const MAX_PAGES: usize = 5;
const MAX_SNIPPET: usize = 500;

pub struct SearxngWebSearcher {
    client: reqwest::Client,
    endpoint: String,
}

#[derive(Deserialize)]
struct SearxngAnswer {
    #[serde(default)]
    results: Vec<SearxngResult>,
}

#[derive(Deserialize)]
struct SearxngResult {
    url: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    engine: Option<String>,
    #[serde(default, rename = "publishedDate")]
    published_date: Option<String>,
}

impl SearxngWebSearcher {
    pub fn new(base_address: &str, timeout: Duration) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|error| {
                DomainError::unavailable(format!("the search client could not start: {error}"))
            })?;
        Ok(Self {
            client,
            endpoint: format!("{}/search", base_address.trim_end_matches('/')),
        })
    }

    async fn page(&self, request: &SearchRequest, page: usize) -> Result<Vec<SearxngResult>> {
        let text = match &request.site {
            Some(site) => format!("{} site:{site}", request.text.as_str()),
            None => request.text.as_str().to_owned(),
        };
        let mut parameters = vec![
            ("q", text),
            ("format", "json".to_owned()),
            ("pageno", page.to_string()),
        ];
        if let Some(language) = &request.language {
            parameters.push(("language", language.clone()));
        }
        if let Some(freshness) = request.freshness {
            parameters.push(("time_range", freshness.as_str().to_owned()));
        }
        let response = self
            .client
            .get(&self.endpoint)
            .query(&parameters)
            .send()
            .await
            .map_err(search_error)?;
        if !response.status().is_success() {
            return Err(DomainError::unavailable(format!(
                "the search engine answered {}",
                response.status().as_u16()
            )));
        }
        Ok(response
            .json::<SearxngAnswer>()
            .await
            .map_err(search_error)?
            .results)
    }
}

#[async_trait]
impl WebSearcher for SearxngWebSearcher {
    fn name(&self) -> &str {
        "searxng"
    }

    fn can_search(&self) -> bool {
        true
    }

    async fn search(&self, request: &SearchRequest) -> Result<Vec<SearchResult>> {
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        for page in 1..=MAX_PAGES {
            let results = self.page(request, page).await?;
            if results.is_empty() {
                break;
            }
            for result in results {
                let Ok(address) = WebAddress::new(&result.url) else {
                    continue;
                };
                if !seen.insert(address.cache_key()) {
                    continue;
                }
                found.push(SearchResult {
                    address,
                    title: clean(&result.title),
                    snippet: clean(result.content.as_deref().unwrap_or_default())
                        .chars()
                        .take(MAX_SNIPPET)
                        .collect(),
                    source: result.engine,
                    published_at: result.published_date,
                });
                if found.len() == request.limit.get() {
                    return Ok(found);
                }
            }
        }
        Ok(found)
    }
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn search_error(error: reqwest::Error) -> DomainError {
    DomainError::unavailable(format!(
        "the search engine could not be reached: {}",
        error.without_url()
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use axum::extract::{Query, State};
    use axum::routing::get;
    use axum::{Json, Router};
    use serde_json::{Value, json};
    use tokio::net::TcpListener;

    use crate::access::contract::{Budget, Caller, Capability, Cost};
    use crate::access::infrastructure::MemoryBudgetKeeper;
    use crate::kernel::ErrorCode;
    use crate::search::application::{SearchWeb, SearchWebCommand};
    use crate::search::infrastructure::DisabledWebSearcher;

    use super::*;

    type Seen = Arc<Mutex<Vec<HashMap<String, String>>>>;

    async fn answer(
        State(seen): State<Seen>,
        Query(parameters): Query<HashMap<String, String>>,
    ) -> Json<Value> {
        let page: usize = parameters["pageno"].parse().unwrap();
        seen.lock().unwrap().push(parameters);
        let results = match page {
            1 => json!([
                {"url": "https://a.example/one", "title": " First  result ", "content": "About\none", "engine": "brave", "publishedDate": "2026-01-01T00:00:00"},
                {"url": "https://a.example/one#again", "title": "Duplicate"},
                {"url": "javascript:alert(1)", "title": "Bad"},
                {"url": "https://b.example/two", "title": "Second"}
            ]),
            2 => json!([{"url": "https://c.example/three", "title": "Third"}]),
            _ => json!([]),
        };
        Json(json!({ "results": results }))
    }

    async fn engine() -> (String, Seen) {
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let router = Router::new()
            .route("/search", get(answer))
            .with_state(Arc::clone(&seen));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (address, seen)
    }

    fn command(limit: usize) -> SearchWebCommand {
        SearchWebCommand {
            caller: Caller::trusted("test"),
            query: "  rust   web  ".to_owned(),
            limit: Some(limit),
            language: Some("es".to_owned()),
            freshness: Some("week".to_owned()),
            site: Some("example.com".to_owned()),
        }
    }

    fn unlimited() -> Budget {
        Budget::new(Arc::new(MemoryBudgetKeeper::unlimited()))
    }

    #[tokio::test]
    async fn a_search_the_budget_cannot_pay_never_reaches_the_engine() {
        let (address, seen) = engine().await;
        let keeper = Arc::new(MemoryBudgetKeeper::limited_to(Cost::new(3)));
        let search = SearchWeb::new(
            Arc::new(SearxngWebSearcher::new(&address, Duration::from_secs(5)).unwrap()),
            Budget::new(Arc::<MemoryBudgetKeeper>::clone(&keeper)),
            Cost::new(2),
            10,
        );
        let mut keyed = command(1);
        keyed.caller = Caller::new(
            crate::access::contract::KeyId::new(uuid::Uuid::from_u128(1)),
            "searcher".to_owned(),
            [Capability::Search].into_iter().collect(),
            Default::default(),
        );
        search.execute(keyed.clone()).await.unwrap();
        let asked = seen.lock().unwrap().len();
        assert_eq!(
            search.execute(keyed).await.unwrap_err().code(),
            ErrorCode::Limited
        );
        assert_eq!(seen.lock().unwrap().len(), asked);
        assert_eq!(keeper.spent(), Cost::new(2));
    }

    #[tokio::test]
    async fn results_are_cleaned_deduplicated_and_paged_until_the_limit() {
        let (address, seen) = engine().await;
        let search = SearchWeb::new(
            Arc::new(SearxngWebSearcher::new(&address, Duration::from_secs(5)).unwrap()),
            unlimited(),
            Cost::new(2),
            10,
        );
        let found = search.execute(command(3)).await.unwrap();
        assert_eq!(found.query, "rust web");
        assert_eq!(found.cost, 2);
        let urls: Vec<&str> = found
            .results
            .iter()
            .map(|result| result.url.as_str())
            .collect();
        assert_eq!(
            urls,
            [
                "https://a.example/one",
                "https://b.example/two",
                "https://c.example/three"
            ]
        );
        assert_eq!(found.provider, "searxng");
        assert_eq!(found.results[0].title, "First result");
        assert_eq!(found.results[0].snippet, "Aboutone");
        assert_eq!(found.results[0].source.as_deref(), Some("brave"));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0]["q"], "rust web site:example.com");
        assert_eq!(seen[0]["language"], "es");
        assert_eq!(seen[0]["time_range"], "week");
        assert_eq!(seen[0]["format"], "json");
    }

    #[tokio::test]
    async fn a_search_stops_when_the_engine_has_no_more_results() {
        let (address, seen) = engine().await;
        let search = SearchWeb::new(
            Arc::new(SearxngWebSearcher::new(&address, Duration::from_secs(5)).unwrap()),
            unlimited(),
            Cost::new(2),
            10,
        );
        assert_eq!(search.execute(command(50)).await.unwrap().results.len(), 3);
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn invalid_requests_and_missing_capabilities_are_refused() {
        let (address, _) = engine().await;
        let search = SearchWeb::new(
            Arc::new(SearxngWebSearcher::new(&address, Duration::from_secs(5)).unwrap()),
            unlimited(),
            Cost::new(2),
            10,
        );
        let mut empty = command(3);
        empty.query = "   ".to_owned();
        let mut too_many = command(51);
        too_many.site = None;
        let mut bad_site = command(3);
        bad_site.site = Some("a b".to_owned());
        let mut bad_freshness = command(3);
        bad_freshness.freshness = Some("decade".to_owned());
        for invalid in [empty, too_many, bad_site, bad_freshness] {
            assert_eq!(
                search.execute(invalid).await.unwrap_err().code(),
                ErrorCode::Validation
            );
        }
        let mut reader = command(3);
        reader.caller = Caller::new(
            crate::access::contract::KeyId::new(uuid::Uuid::from_u128(1)),
            "reader".to_owned(),
            [Capability::Read].into_iter().collect(),
            Default::default(),
        );
        assert_eq!(
            search.execute(reader).await.unwrap_err().code(),
            ErrorCode::Forbidden
        );
    }

    #[tokio::test]
    async fn an_unreachable_or_missing_engine_is_unavailable() {
        let unreachable = SearchWeb::new(
            Arc::new(
                SearxngWebSearcher::new("http://127.0.0.1:1", Duration::from_secs(2)).unwrap(),
            ),
            unlimited(),
            Cost::new(2),
            10,
        );
        assert_eq!(
            unreachable.execute(command(3)).await.unwrap_err().code(),
            ErrorCode::Unavailable
        );
        let disabled = SearchWeb::new(Arc::new(DisabledWebSearcher), unlimited(), Cost::new(2), 10);
        assert!(!disabled.is_available());
        assert_eq!(
            disabled.execute(command(3)).await.unwrap_err().code(),
            ErrorCode::Unavailable
        );
    }
}
