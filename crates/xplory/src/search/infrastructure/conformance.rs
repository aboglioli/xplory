use std::collections::HashSet;
use std::time::Duration;

use axum::extract::Query;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::kernel::ErrorCode;
use crate::search::domain::{SearchRequest, SearchText, WebSearcher};

use super::{DisabledWebSearcher, SearxngWebSearcher};

#[derive(serde::Deserialize)]
struct Asked {
    q: String,
    pageno: usize,
}

fn request(text: &str, limit: usize) -> SearchRequest {
    SearchRequest::new(SearchText::new(text).unwrap(), limit, None, None, None).unwrap()
}

async fn web_searcher_scenarios(searcher: &dyn WebSearcher) {
    assert!(searcher.can_search());
    assert!(!searcher.name().is_empty());
    let every = searcher.search(&request("nova", 50)).await.unwrap();
    assert!(every.len() > 1);
    let addresses: HashSet<&str> = every.iter().map(|result| result.address.as_str()).collect();
    assert_eq!(addresses.len(), every.len(), "an address comes back once");
    for result in &every {
        for text in [&result.title, &result.snippet] {
            assert_eq!(text.trim(), text);
            assert!(!text.chars().any(char::is_control), "{text:?}");
        }
    }
    let first = searcher.search(&request("nova", 1)).await.unwrap();
    assert_eq!(first, every[..1]);
    let nothing = searcher.search(&request("nothing", 5)).await.unwrap();
    assert!(nothing.is_empty(), "finding nothing is an answer");
}

async fn unavailable_searcher_scenarios(searcher: &dyn WebSearcher) {
    let refused = searcher.search(&request("nova", 5)).await.unwrap_err();
    assert_eq!(refused.code(), ErrorCode::Unavailable);
}

async fn answer(Query(asked): Query<Asked>) -> Json<Value> {
    let results = match (asked.q.as_str(), asked.pageno) {
        ("nova", 1) => json!([
            { "url": "https://a.example/one", "title": " First  result ", "content": "About\none" },
            { "url": "https://a.example/one", "title": "Again" },
            { "url": "javascript:alert(1)", "title": "Not an address of the web" }
        ]),
        ("nova", 2) => json!([{ "url": "https://b.example/two", "title": "Second" }]),
        _ => json!([]),
    };
    Json(json!({ "results": results }))
}

fn searxng(base_address: &str) -> SearxngWebSearcher {
    SearxngWebSearcher::new(base_address, Duration::from_secs(5)).unwrap()
}

#[tokio::test]
async fn the_searxng_web_searcher_conforms() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().route("/search", get(answer));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    web_searcher_scenarios(&searxng(&address)).await;
}

#[tokio::test]
async fn a_searcher_that_cannot_answer_says_so_the_same_way() {
    unavailable_searcher_scenarios(&searxng("http://127.0.0.1:1")).await;
    unavailable_searcher_scenarios(&DisabledWebSearcher).await;
    assert!(!DisabledWebSearcher.can_search());
}
