use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, from_value, json};

use xplory::access::contract::Caller;
use xplory::browsing::infrastructure::{MemoryBrowserEngine, MemoryPageScript};
use xplory::kernel::{DomainError, Result};
use xplory::reading::contract::{ReadDto, ReadPageRequest, ReadingFacade};
use xplory::reading::domain::{
    AcquiredPage, DocumentKind, PageDocument, PageRequest, PageSource, ReadFailure, ReadStep, Reuse,
};
use xplory::search::contract::{SearchFacade, SearchWebRequest};
use xplory::search::domain::{SearchRequest, SearchResult, WebSearcher};
use xplory::watching::domain::WatchedRead;
use xplory::{BrowserSettings, Xplory, XplorySettings};
use xplory_address::WebAddress;

const PAGE: &str = "<html><head><title>Nova</title></head><body><main><h1>Nova headphones</h1>\
    <p>The page of an application that keeps its own copies of what it reads.</p></main></body></html>";

struct ArchivePageSource {
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl PageSource for ArchivePageSource {
    fn takes(&self, step: ReadStep) -> bool {
        matches!(step, ReadStep::Partial | ReadStep::Fetch)
    }

    fn name(&self) -> Option<String> {
        Some("archive".to_owned())
    }

    async fn acquire(
        &self,
        _step: ReadStep,
        request: &PageRequest,
    ) -> std::result::Result<AcquiredPage, ReadFailure> {
        self.asked
            .lock()
            .unwrap()
            .push(request.address.as_str().to_owned());
        Ok(AcquiredPage {
            final_address: request.address.clone(),
            status: 200,
            headers: Vec::new(),
            redirects: 0,
            elapsed: Duration::ZERO,
            reuse: Reuse::Anyone,
            document: Some(PageDocument {
                address: request.address.clone(),
                content: PAGE.to_owned(),
                kind: DocumentKind::Markup,
            }),
            is_document_cut: false,
            is_truncated: false,
            sent: None,
            screenshot: None,
            network: None,
            accessibility: None,
        })
    }
}

struct CatalogueSearcher;

#[async_trait]
impl WebSearcher for CatalogueSearcher {
    fn can_search(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "catalogue"
    }

    async fn search(&self, request: &SearchRequest) -> Result<Vec<SearchResult>> {
        Ok(vec![SearchResult {
            address: WebAddress::new("https://shop.example/p/1").unwrap(),
            title: request.text.as_str().to_owned(),
            snippet: String::new(),
            source: None,
            published_at: None,
        }])
    }
}

fn caller() -> Caller {
    Caller::trusted("application")
}

fn settings() -> XplorySettings {
    XplorySettings {
        should_ask_sites_for_metadata: false,
        ..XplorySettings::default()
    }
}

async fn read(xplory: &Xplory, request: Value) -> ReadDto {
    let request: ReadPageRequest = from_value(request).unwrap();
    xplory.reading.read_page(caller(), request).await.unwrap()
}

#[tokio::test]
async fn an_application_brings_its_own_page_source_and_searcher() {
    let archive = Arc::new(ArchivePageSource {
        asked: Mutex::new(Vec::new()),
    });
    let xplory = Xplory::builder(settings())
        .page_source(Arc::clone(&archive) as _)
        .web_searcher(Arc::new(CatalogueSearcher))
        .start()
        .await
        .unwrap();
    let answer = read(
        &xplory,
        json!({ "url": "https://shop.example/p/1", "select": { "fields": { "name": "h1" } } }),
    )
    .await;
    assert!(answer.ok, "{:?}", answer.failure);
    assert_eq!(
        serde_json::to_value(answer.content.unwrap()).unwrap()["fields"],
        json!({ "name": "Nova headphones" })
    );
    assert_eq!(
        *archive.asked.lock().unwrap(),
        ["https://shop.example/p/1".to_owned()]
    );
    let file = read(
        &xplory,
        json!({ "url": "https://shop.example/p/2", "select": { "file": true } }),
    )
    .await;
    assert!(!file.ok, "the archive has no file to give");
    assert!(xplory.can_search());
    let request: SearchWebRequest = from_value(json!({ "query": "nova" })).unwrap();
    let found = xplory.search.search(caller(), request).await.unwrap();
    assert_eq!(found.provider, "catalogue");
    assert_eq!(found.results[0].url, "https://shop.example/p/1");
}

#[tokio::test]
async fn an_application_brings_its_own_browser() {
    let engine = Arc::new(MemoryBrowserEngine::new());
    engine.serve(
        "https://shop.example/app",
        MemoryPageScript {
            status: 200,
            content: PAGE.to_owned(),
            ..MemoryPageScript::default()
        },
    );
    let without = Xplory::start(settings()).await.unwrap();
    assert!(!without.can_render());
    let behind_the_policy_proxy = XplorySettings {
        browser: Some(BrowserSettings {
            endpoint: "http://127.0.0.1:9".to_owned(),
            proxy_listen: "127.0.0.1:0".parse().unwrap(),
            proxy_address: None,
            user_agent: None,
            connect_timeout: Duration::from_secs(1),
            command_timeout: Duration::from_secs(1),
        }),
        ..settings()
    };
    let xplory = Xplory::builder(behind_the_policy_proxy)
        .browser_engine(engine)
        .start()
        .await
        .unwrap();
    assert!(xplory.can_render());
    assert!(xplory.browser_traffic().is_some());
}

#[test]
fn a_watch_the_api_would_refuse_cannot_be_built_by_an_application() {
    for (request, refused) in [
        (
            json!({ "select": { "text": true, "links": true } }),
            "read.select",
        ),
        (
            json!({ "select": { "text": true, "http": true } }),
            "read.select",
        ),
        (
            json!({ "limits": { "max_age_seconds": 60 } }),
            "read.limits.max_age_seconds",
        ),
    ] {
        let mut request = request;
        request["url"] = json!("https://shop.example/p/1");
        let refusal = WatchedRead::new(from_value(request).unwrap()).unwrap_err();
        assert!(
            matches!(&refusal, DomainError::Validation { field, .. } if field == refused),
            "{refusal}"
        );
    }
}
