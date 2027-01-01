use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use serde_json::{Value, from_value, json};

use xplory::access::contract::Caller;
use xplory::browsing::infrastructure::{MemoryBrowserEngine, MemoryPageScript};
use xplory::event_log::MemoryEventLog;
use xplory::kernel::{DomainError, Result};
use xplory::reading::application::{
    GetAttachmentQuery, GetReadQuery, ReadPagesRequest, SnapshotQuery,
};
use xplory::reading::contract::{
    FailureCodeDto, ReadDto, ReadPageRequest, ReadingFacade, StepOutcomeDto,
};
use xplory::reading::domain::{
    AcquiredPage, BodyDigest, BodyStore, DocumentExtractor, DocumentFetcher, DocumentKind,
    DocumentRequest, ExtractedParts, ExtractionRequest, FailureCode, FetchedDocument,
    NetworkExchange, Opinion, PageDocument, PageRequest, PageSignals, PageSource, Part,
    ReadFailure, ReadHeuristic, ReadStep, ReadVerdict, Reading, RenderPolicy, Reuse, RobotsRule,
    SelectionEvidence, StaleBodies,
};
use xplory::reading::infrastructure::{MemoryBodyStore, MemoryReadRecordRepository};
use xplory::scripting::application::RunScriptCommand;
use xplory::search::contract::{SearchFacade, SearchWebRequest};
use xplory::search::domain::{SearchRequest, SearchResult, WebSearcher};
use xplory::watching::application::CreateWatchCommand;
use xplory::watching::contract::WatchId;
use xplory::watching::domain::{WatchCondition, WatchedRead, WatchedSource};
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
        Ok(AcquiredPage::landed(request.address.clone(), 200)?
            .reusable_by(Reuse::Anyone)
            .with_document(DocumentKind::Markup, PAGE))
    }
}

struct OwnPageSource {
    page: AcquiredPage,
    acquired: AtomicUsize,
}

impl OwnPageSource {
    fn giving(page: AcquiredPage) -> Arc<Self> {
        Arc::new(Self {
            page,
            acquired: AtomicUsize::new(0),
        })
    }

    fn times_asked(&self) -> usize {
        self.acquired.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl PageSource for OwnPageSource {
    fn takes(&self, step: ReadStep) -> bool {
        step != ReadStep::Site
    }

    fn name(&self) -> Option<String> {
        Some("own".to_owned())
    }

    async fn acquire(
        &self,
        _step: ReadStep,
        _request: &PageRequest,
    ) -> std::result::Result<AcquiredPage, ReadFailure> {
        self.acquired.fetch_add(1, Ordering::SeqCst);
        Ok(self.page.clone())
    }
}

struct OlderBodyStore {
    bodies: MemoryBodyStore,
    is_first: AtomicBool,
}

#[async_trait]
impl BodyStore for OlderBodyStore {
    async fn put(&self, body: Bytes, now: DateTime<Utc>) -> Result<BodyDigest> {
        if !self.is_first.swap(false, Ordering::SeqCst) {
            return self.bodies.put(body, now).await;
        }
        let mut answer: Value = serde_json::from_slice(&body).unwrap();
        answer.as_object_mut().unwrap().remove("retained").unwrap();
        self.bodies
            .put(serde_json::to_vec(&answer).unwrap().into(), now)
            .await
    }

    async fn get(&self, digest: &BodyDigest) -> Result<Option<Bytes>> {
        self.bodies.get(digest).await
    }

    async fn renew(&self, digest: &BodyDigest, now: DateTime<Utc>) -> Result<()> {
        self.bodies.renew(digest, now).await
    }
}

#[async_trait]
impl StaleBodies for OlderBodyStore {
    async fn collect_stale(&self, before: DateTime<Utc>) -> Result<Vec<BodyDigest>> {
        self.bodies.collect_stale(before).await
    }

    async fn remove_stale(&self, digest: &BodyDigest, before: DateTime<Utc>) -> Result<bool> {
        self.bodies.remove_stale(digest, before).await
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

fn own_page(content: &str) -> AcquiredPage {
    AcquiredPage::landed(WebAddress::new("https://shop.example/p/1").unwrap(), 200)
        .unwrap()
        .answering(
            vec![("content-type".to_owned(), "text/html".to_owned())],
            0,
            Duration::ZERO,
        )
        .reusable_by(Reuse::Anyone)
        .with_document(DocumentKind::Markup, content)
}

fn a_page_with_everything() -> AcquiredPage {
    own_page(PAGE)
        .with_what_was_sent(Bytes::from_static(b"the file"))
        .with_screenshot(Bytes::from_static(b"the picture"))
        .with_network(vec![NetworkExchange {
            address: "https://shop.example/api".to_owned(),
            method: "GET".to_owned(),
            status: Some(200),
            resource_kind: "fetch".to_owned(),
            content_type: None,
            body: None,
            is_truncated: false,
        }])
        .with_accessibility(Vec::new())
}

async fn reading_through(source: &Arc<OwnPageSource>, max_bytes: u64) -> Xplory {
    let mut settings = settings();
    settings.fetch.max_bytes = max_bytes;
    Xplory::builder(settings)
        .page_source(Arc::clone(source) as _)
        .start()
        .await
        .unwrap()
}

fn keys_of(read: ReadDto) -> Vec<String> {
    let content = serde_json::to_value(read.content.unwrap()).unwrap();
    content.as_object().unwrap().keys().cloned().collect()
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

struct StaticListReadHeuristic {
    dynamic: &'static [&'static str],
    complete: &'static [&'static str],
}

impl ReadHeuristic for StaticListReadHeuristic {
    fn preferred_render(&self, address: &WebAddress) -> Option<Opinion<RenderPolicy>> {
        self.dynamic
            .contains(&address.host())
            .then_some(Opinion::new("own_list", RenderPolicy::Required))
    }

    fn verdict(&self, reading: &Reading<'_>) -> Option<Opinion<ReadVerdict>> {
        self.complete
            .contains(&reading.address.host())
            .then_some(Opinion::new("own_list", ReadVerdict::Enough))
    }
}

#[tokio::test]
async fn an_application_adds_its_own_heuristic_before_the_ones_that_come_with_it() {
    const SHELL: &str = "<title>Shop</title><div id=root></div><script src=a.js></script>";
    let source = OwnPageSource::giving(own_page(SHELL));
    let xplory = Xplory::builder(settings())
        .page_source(Arc::clone(&source) as _)
        .read_heuristic(Arc::new(StaticListReadHeuristic {
            dynamic: &["app.example"],
            complete: &["shop.example"],
        }))
        .start()
        .await
        .unwrap();
    let ways = async |request: Value| {
        let read = read(&xplory, request).await;
        let steps = read.trace.into_iter().map(|step| step.step);
        steps
            .map(|step| step.split(':').next().unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    };
    let text = json!({ "text": true });
    assert_eq!(
        ways(json!({ "url": "https://app.example/", "select": text })).await,
        ["browser"]
    );
    assert_eq!(
        ways(json!({ "url": "https://shop.example/", "select": text })).await,
        ["fetch"]
    );
    let decided = async |url: &str| {
        let read = read(&xplory, json!({ "url": url, "select": text })).await;
        let step = read.trace.into_iter().next().unwrap();
        (step.chosen_by, step.judged_by)
    };
    let own = || Some("own_list".to_owned());
    assert_eq!(decided("https://app.example/2").await, (own(), None));
    assert_eq!(decided("https://shop.example/2").await, (None, own()));
    let never =
        json!({ "url": "https://app.example/", "select": text, "page": { "render": false } });
    assert_eq!(
        ways(never).await,
        ["fetch"],
        "the request has the last word"
    );
}

#[tokio::test]
async fn the_ones_that_come_with_it_still_decide_what_an_own_heuristic_leaves_open() {
    const SHELL: &str = "<title>Shop</title><div id=root></div><script src=a.js></script>";
    let source = OwnPageSource::giving(own_page(SHELL));
    let xplory = Xplory::builder(settings())
        .page_source(Arc::clone(&source) as _)
        .read_heuristic(Arc::new(StaticListReadHeuristic {
            dynamic: &[],
            complete: &[],
        }))
        .start()
        .await
        .unwrap();
    let request = json!({ "url": "https://shop.example/", "select": { "text": true } });
    let trace = read(&xplory, request).await.trace;
    assert_eq!(trace.len(), 2);
    assert_eq!(trace[0].judged_by.as_deref(), Some("signals"));
    assert_eq!(trace[1].judged_by, None);
}

struct ShoutingExtractor;

#[async_trait]
impl DocumentExtractor for ShoutingExtractor {
    fn check(&self, _request: &ExtractionRequest) -> Result<()> {
        Ok(())
    }

    async fn extract(
        &self,
        document: &PageDocument,
        _request: &ExtractionRequest,
    ) -> std::result::Result<ExtractedParts, ReadFailure> {
        Ok(ExtractedParts {
            text: Some(document.content.to_uppercase()),
            ..ExtractedParts::default()
        })
    }
}

struct ShelfFetcher;

#[async_trait]
impl DocumentFetcher for ShelfFetcher {
    async fn fetch(
        &self,
        request: &DocumentRequest,
    ) -> std::result::Result<FetchedDocument, ReadFailure> {
        self.admit(&request.address, request.robots).await?;
        Ok(FetchedDocument {
            final_address: request.address.clone(),
            status: 200,
            headers: vec![("content-type".to_owned(), "text/html".to_owned())],
            body: Bytes::from_static(b"from the shelf"),
            redirects: 0,
            elapsed: Duration::ZERO,
            is_truncated: false,
            reuse: Reuse::Nobody,
        })
    }

    async fn admit(
        &self,
        address: &WebAddress,
        _robots: RobotsRule,
    ) -> std::result::Result<(), ReadFailure> {
        match address.host() {
            "shelf.example" => Ok(()),
            _ => Err(ReadFailure::new(
                FailureCode::BlockedAddress,
                "not on the shelf",
            )),
        }
    }
}

#[tokio::test]
async fn an_application_brings_its_own_fetcher_and_extractor() {
    let xplory = Xplory::builder(settings())
        .document_fetcher(Arc::new(ShelfFetcher))
        .document_extractor(Arc::new(ShoutingExtractor))
        .start()
        .await
        .unwrap();
    let request = |url: &str| json!({ "url": url, "select": { "text": true } });
    let found = read(&xplory, request("https://shelf.example/a")).await;
    assert_eq!(found.via.as_deref(), Some("fetch"));
    assert_eq!(
        found.content.unwrap().text.as_deref(),
        Some("FROM THE SHELF")
    );
    let refused = read(&xplory, request("https://other.example/a")).await;
    assert_eq!(
        refused.failure.map(|failure| failure.code),
        Some(FailureCodeDto::BlockedAddress)
    );
}

#[tokio::test]
async fn a_page_an_own_extractor_says_nothing_about_still_reaches_the_browser() {
    const SHELL: &str = "<title>Shop</title><div id=root></div><script src=a.js></script>";
    let source = OwnPageSource::giving(own_page(SHELL));
    let xplory = Xplory::builder(settings())
        .page_source(Arc::clone(&source) as _)
        .document_extractor(Arc::new(ShoutingExtractor))
        .start()
        .await
        .unwrap();
    let request = json!({ "url": "https://shop.example/", "select": { "text": true } });
    let trace = read(&xplory, request).await.trace;
    assert_eq!(trace.len(), 2);
    assert_eq!(trace[0].judged_by.as_deref(), Some("signals"));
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

#[tokio::test]
async fn an_own_source_never_gives_more_than_the_operator_allows() {
    for (page, asked, is_answered) in [
        (own_page(PAGE), None, false),
        (own_page(PAGE), Some(200), false),
        (own_page(PAGE), Some(5), false),
        (own_page(PAGE), Some(3), false),
        (own_page("page"), None, true),
        (own_page("page5"), None, true),
        (own_page("page5"), Some(200), true),
        (own_page("page5"), Some(4), false),
        (own_page("page66"), None, false),
        (own_page("añ€"), None, false),
        (
            own_page(PAGE).with_what_was_sent(Bytes::from_static(b"tiny")),
            None,
            false,
        ),
        (
            own_page("page").with_what_was_sent(Bytes::from_static(b"six six")),
            None,
            false,
        ),
        (
            own_page("año").with_what_was_sent(Bytes::from_static(b"a\xf1o")),
            Some(3),
            true,
        ),
    ] {
        let source = OwnPageSource::giving(page.clone());
        let xplory = reading_through(&source, 5).await;
        assert_eq!(xplory.limits()["read"]["limits.max_bytes"], 5);
        let mut request = json!({
            "url": "https://shop.example/p/1",
            "select": { "text": true },
            "page": { "render": false },
        });
        if let Some(asked) = asked {
            request["limits"] = json!({ "max_bytes": asked });
        }
        let answer = read(&xplory, request).await;
        let code = answer.failure.map(|failure| failure.code);
        assert_eq!(answer.ok, is_answered, "{asked:?} of {page:?}: {code:?}");
        if !is_answered {
            assert_eq!(
                code,
                Some(FailureCodeDto::TooLarge),
                "{asked:?} of {page:?}"
            );
        }
    }
}

#[tokio::test]
async fn what_an_own_source_gives_beyond_the_request_leaves_nowhere() {
    let source = OwnPageSource::giving(a_page_with_everything());
    let xplory = reading_through(&source, 10_000).await;
    let request = json!({ "url": "https://shop.example/p/1", "select": { "text": true } });
    let first = read(&xplory, request.clone()).await;
    let id = first.id.clone();
    assert_eq!(keys_of(first), ["text"]);
    let cached = read(&xplory, request).await;
    assert!(cached.cached);
    assert_eq!(keys_of(cached), ["text"]);
    assert_eq!(source.times_asked(), 1);
    let query = GetReadQuery {
        caller: caller(),
        read_id: id.clone(),
        snapshot: SnapshotQuery::default(),
    };
    assert_eq!(
        keys_of(xplory.reading.get_read.execute(query).await.unwrap()),
        ["text"]
    );
    for name in ["screenshot", "file"] {
        let query = GetAttachmentQuery {
            caller: caller(),
            read_id: id.clone(),
            name: name.to_owned(),
        };
        assert!(xplory.reading.get_attachment.execute(query).await.is_err());
    }
    for part in ["screenshot", "network", "accessibility", "file"] {
        let answer = read(
            &xplory,
            json!({ "url": "https://shop.example/p/1", "select": { part: true } }),
        )
        .await;
        assert!(answer.ok, "{part}: {:?}", answer.failure);
        assert_eq!(keys_of(answer), [part]);
    }
}

#[tokio::test]
async fn a_stored_answer_without_the_text_it_should_keep_is_read_again() {
    let source = OwnPageSource::giving(own_page(PAGE));
    let xplory = Xplory::builder(settings())
        .page_source(Arc::clone(&source) as _)
        .body_store(Arc::new(OlderBodyStore {
            bodies: MemoryBodyStore::new(),
            is_first: AtomicBool::new(true),
        }))
        .start()
        .await
        .unwrap();
    let request = json!({
        "url": "https://shop.example/p/1",
        "select": { "text": { "max_chars": 2 } },
        "limits": { "snapshot_chars": 7 },
    });
    let older = read(&xplory, request.clone()).await;
    let again = read(&xplory, request.clone()).await;
    assert!(!again.cached);
    assert_eq!(source.times_asked(), 2);
    let cached = read(&xplory, request).await;
    assert!(cached.cached);
    assert_eq!(source.times_asked(), 2);
    let slice = async |read_id: String| {
        let snapshot = from_value(json!({ "part": "text", "offset": 2, "max_chars": 5 })).unwrap();
        let query = GetReadQuery {
            caller: caller(),
            read_id,
            snapshot,
        };
        xplory.reading.get_read.execute(query).await
    };
    assert!(slice(older.id).await.is_err());
    for id in [again.id, cached.id] {
        let read = slice(id).await.unwrap();
        assert_eq!(read.content.unwrap().text.as_deref(), Some("va he"));
        assert_eq!(read.notes[0].retained_chars, Some(7));
        assert_eq!(read.notes[0].next_offset, None);
    }
    assert_eq!(source.times_asked(), 2);
}

#[tokio::test]
async fn an_answer_is_reused_only_under_the_limit_it_was_read_with() {
    let source = OwnPageSource::giving(own_page(PAGE));
    let records = Arc::new(MemoryReadRecordRepository::new(Arc::new(
        MemoryEventLog::new(),
    )));
    let bodies = Arc::new(MemoryBodyStore::new());
    let start = async |max_bytes| {
        let mut settings = settings();
        settings.fetch.max_bytes = max_bytes;
        Xplory::builder(settings)
            .page_source(Arc::clone(&source) as _)
            .read_records(Arc::clone(&records) as _)
            .body_store(Arc::clone(&bodies) as _)
            .start()
            .await
            .unwrap()
    };
    let request = |limits: Value| {
        json!({
            "url": "https://shop.example/p/1",
            "select": { "text": true },
            "limits": limits,
        })
    };
    let generous = start(10_000).await;
    assert!(!read(&generous, request(json!({}))).await.cached);
    assert!(
        read(&generous, request(json!({ "max_bytes": 90_000 })))
            .await
            .cached
    );
    assert!(
        !read(&generous, request(json!({ "max_bytes": 5_000 })))
            .await
            .cached
    );
    let strict = start(5).await;
    let refused = read(&strict, request(json!({}))).await;
    assert_eq!(
        refused.failure.map(|failure| failure.code),
        Some(FailureCodeDto::TooLarge)
    );
}

#[tokio::test]
async fn a_server_that_allows_no_bytes_does_not_start() {
    let mut settings = settings();
    settings.fetch.max_bytes = 0;
    assert!(matches!(
        Xplory::start(settings).await.err(),
        Some(DomainError::Validation { field, .. }) if field == "fetch.max_bytes"
    ));
}

#[tokio::test]
async fn a_page_an_own_source_makes_too_large_is_asked_of_the_next_way() {
    let archive = Arc::new(ArchivePageSource {
        asked: Mutex::new(Vec::new()),
    });
    let engine = Arc::new(MemoryBrowserEngine::new());
    engine.serve(
        "https://shop.example/p/1",
        MemoryPageScript {
            status: 200,
            content: "<main><p>Small page</p></main>".to_owned(),
            ..MemoryPageScript::default()
        },
    );
    let mut settings = settings();
    settings.fetch.max_bytes = 100;
    let xplory = Xplory::builder(settings)
        .page_source(Arc::clone(&archive) as _)
        .browser_engine(engine)
        .start()
        .await
        .unwrap();
    let answer = read(
        &xplory,
        json!({ "url": "https://shop.example/p/1", "select": { "text": true } }),
    )
    .await;
    assert!(answer.ok, "{:?}", answer.failure);
    assert_eq!(archive.asked.lock().unwrap().len(), 1);
    assert_eq!(answer.content.unwrap().text.as_deref(), Some("Small page"));
}

struct CapturingBodyStore {
    bodies: MemoryBodyStore,
    saved: Mutex<Vec<Vec<u8>>>,
}

impl CapturingBodyStore {
    fn new() -> Self {
        Self {
            bodies: MemoryBodyStore::new(),
            saved: Mutex::new(Vec::new()),
        }
    }

    fn saved(&self) -> Vec<Value> {
        self.saved
            .lock()
            .unwrap()
            .iter()
            .map(|body| serde_json::from_slice(body).unwrap())
            .collect()
    }
}

#[async_trait]
impl BodyStore for CapturingBodyStore {
    async fn put(&self, body: Bytes, now: DateTime<Utc>) -> Result<BodyDigest> {
        self.saved.lock().unwrap().push(body.to_vec());
        self.bodies.put(body, now).await
    }

    async fn get(&self, digest: &BodyDigest) -> Result<Option<Bytes>> {
        self.bodies.get(digest).await
    }

    async fn renew(&self, digest: &BodyDigest, now: DateTime<Utc>) -> Result<()> {
        self.bodies.renew(digest, now).await
    }
}

#[async_trait]
impl StaleBodies for CapturingBodyStore {
    async fn collect_stale(&self, before: DateTime<Utc>) -> Result<Vec<BodyDigest>> {
        self.bodies.collect_stale(before).await
    }

    async fn remove_stale(&self, digest: &BodyDigest, before: DateTime<Utc>) -> Result<bool> {
        self.bodies.remove_stale(digest, before).await
    }
}

const GIVEN_MARKDOWN: &str = "# Año dorado\n\nTexto de prueba con acentos: áéíóú.";

struct MarkdownAndExtraExtractor {
    signals: Option<PageSignals>,
}

#[async_trait]
impl DocumentExtractor for MarkdownAndExtraExtractor {
    fn check(&self, _request: &ExtractionRequest) -> Result<()> {
        Ok(())
    }

    async fn extract(
        &self,
        _document: &PageDocument,
        request: &ExtractionRequest,
    ) -> std::result::Result<ExtractedParts, ReadFailure> {
        Ok(ExtractedParts {
            markdown: request
                .parts
                .contains(Part::Markdown)
                .then(|| GIVEN_MARKDOWN.to_owned()),
            text: Some("private text that was not selected".to_owned()),
            fields: Some(json!({ "private": "field that was not selected" })),
            evidence: SelectionEvidence {
                has_unfilled_region: true,
                has_matched_field: true,
                has_unfilled_field: true,
            },
            signals: self.signals,
            trail: request.trail.as_ref().map(|_| Vec::new()),
            ..ExtractedParts::default()
        })
    }
}

struct SignalSpy {
    seen: Mutex<Vec<PageSignals>>,
}

impl ReadHeuristic for SignalSpy {
    fn verdict(&self, reading: &Reading<'_>) -> Option<Opinion<ReadVerdict>> {
        self.seen.lock().unwrap().push(*reading.signals);
        None
    }
}

fn snapshot(part: &str, offset: usize, max_chars: usize) -> SnapshotQuery {
    from_value(json!({
        "part": part,
        "offset": offset,
        "max_chars": max_chars,
    }))
    .unwrap()
}

fn keys_in(value: &Value) -> Vec<String> {
    value.as_object().unwrap().keys().cloned().collect()
}

#[tokio::test]
async fn an_extractor_cannot_substitute_another_part_for_the_one_asked() {
    let source = OwnPageSource::giving(own_page(PAGE));
    let bodies = Arc::new(CapturingBodyStore::new());
    let xplory = Xplory::builder(settings())
        .page_source(Arc::clone(&source) as _)
        .document_extractor(Arc::new(ShoutingExtractor))
        .body_store(Arc::clone(&bodies) as _)
        .start()
        .await
        .unwrap();
    let request = json!({
        "url": "https://shop.example/p/1",
        "select": { "markdown": true },
    });
    let first = read(&xplory, request.clone()).await;
    assert!(!first.ok);
    assert!(first.content.is_none());
    assert_eq!(
        first.failure.as_ref().map(|failure| failure.code),
        Some(FailureCodeDto::UnsupportedContent)
    );
    assert!(
        first
            .trace
            .iter()
            .all(|step| step.outcome != StepOutcomeDto::Answered)
    );
    let id = first.id.clone();
    let history = xplory
        .reading
        .get_read
        .execute(GetReadQuery {
            caller: caller(),
            read_id: id.clone(),
            snapshot: SnapshotQuery::default(),
        })
        .await
        .unwrap();
    assert!(!history.ok && history.content.is_none());
    assert!(
        xplory
            .reading
            .get_read
            .execute(GetReadQuery {
                caller: caller(),
                read_id: id,
                snapshot: snapshot("text", 1, 3),
            })
            .await
            .is_err()
    );
    let again = read(&xplory, request).await;
    assert!(!again.cached);
    assert!(!again.ok);
    assert_eq!(source.times_asked(), 2);
    assert!(bodies.saved().is_empty());
}

#[tokio::test]
async fn an_extractor_cannot_keep_parts_outside_the_selection() {
    let source = OwnPageSource::giving(own_page(PAGE));
    let bodies = Arc::new(CapturingBodyStore::new());
    let xplory = Xplory::builder(settings())
        .page_source(Arc::clone(&source) as _)
        .document_extractor(Arc::new(MarkdownAndExtraExtractor { signals: None }))
        .body_store(Arc::clone(&bodies) as _)
        .start()
        .await
        .unwrap();
    let request = json!({
        "url": "https://shop.example/p/1",
        "select": { "markdown": { "max_chars": 10 } },
        "limits": { "snapshot_chars": 12 },
    });
    let first = read(&xplory, request.clone()).await;
    assert!(first.ok, "{:?}", first.failure);
    assert!(!first.cached);
    let prefix: String = GIVEN_MARKDOWN.chars().take(10).collect();
    assert_eq!(
        first.content.as_ref().unwrap().markdown.as_deref(),
        Some(prefix.as_str())
    );
    assert_eq!(keys_of(first.clone()), ["markdown"]);
    let first_id = first.id.clone();
    let cached = read(&xplory, request).await;
    assert!(cached.cached);
    let cached_id = cached.id.clone();
    assert_eq!(keys_of(cached), ["markdown"]);
    assert_eq!(source.times_asked(), 1);
    for page in bodies.saved() {
        assert_eq!(keys_in(page.get("content").unwrap()), ["markdown"]);
        assert_eq!(keys_in(page.get("retained").unwrap()), ["markdown"]);
        let rendered = page.to_string();
        assert!(!rendered.contains("private text that was not selected"));
        assert!(!rendered.contains("field that was not selected"));
    }
    assert_eq!(bodies.saved().len(), 1);
    for id in [first_id, cached_id] {
        let full = xplory
            .reading
            .get_read
            .execute(GetReadQuery {
                caller: caller(),
                read_id: id.clone(),
                snapshot: SnapshotQuery::default(),
            })
            .await
            .unwrap();
        assert_eq!(keys_of(full), ["markdown"]);
        let refused = xplory
            .reading
            .get_read
            .execute(GetReadQuery {
                caller: caller(),
                read_id: id.clone(),
                snapshot: snapshot("text", 1, 3),
            })
            .await
            .unwrap_err();
        assert!(refused.is_about("part"), "{refused}");
        let slice = xplory
            .reading
            .get_read
            .execute(GetReadQuery {
                caller: caller(),
                read_id: id,
                snapshot: snapshot("markdown", 1, 4),
            })
            .await
            .unwrap();
        let expected: String = GIVEN_MARKDOWN.chars().skip(1).take(4).collect();
        assert_eq!(
            slice.content.unwrap().markdown.as_deref(),
            Some(expected.as_str())
        );
    }
    assert_eq!(source.times_asked(), 1);
}

#[tokio::test]
async fn supplied_signals_are_kept_and_missing_signals_are_inspected() {
    let supplied = PageSignals {
        text_length: 4242,
        script_count: 7,
        ..PageSignals::default()
    };
    for (signals, seen) in [(Some(supplied), true), (None, false)] {
        let source = OwnPageSource::giving(own_page(PAGE));
        let spy = Arc::new(SignalSpy {
            seen: Mutex::new(Vec::new()),
        });
        let xplory = Xplory::builder(settings())
            .page_source(Arc::clone(&source) as _)
            .document_extractor(Arc::new(MarkdownAndExtraExtractor { signals }))
            .read_heuristic(Arc::clone(&spy) as _)
            .start()
            .await
            .unwrap();
        let answer = read(
            &xplory,
            json!({
                "url": "https://shop.example/p/1",
                "select": { "markdown": true },
            }),
        )
        .await;
        assert!(answer.ok, "{:?}", answer.failure);
        let observed = spy.seen.lock().unwrap().last().copied().unwrap();
        if seen {
            assert_eq!(observed, supplied);
        } else {
            assert_ne!(observed.text_length, 4242);
            assert!(observed.text_length > 0);
        }
    }
}

#[tokio::test]
async fn an_open_session_uses_the_same_selection_admission_without_navigating_twice() {
    use xplory::browsing::contract::{BrowsingFacade, SessionStep};
    use xplory::reading::contract::ReadOpenPageCommand;

    let engine = Arc::new(MemoryBrowserEngine::new());
    engine.serve(
        "https://shop.example/app",
        MemoryPageScript {
            status: 200,
            content: PAGE.to_owned(),
            ..MemoryPageScript::default()
        },
    );
    let xplory = Xplory::builder(settings())
        .browser_engine(Arc::clone(&engine) as _)
        .document_extractor(Arc::new(MarkdownAndExtraExtractor { signals: None }))
        .start()
        .await
        .unwrap();
    let opened = xplory
        .browsing
        .open_session(caller(), None, None)
        .await
        .unwrap();
    let page = xplory
        .reading
        .read_open_page
        .execute(ReadOpenPageCommand {
            caller: caller(),
            session_id: opened.session.id.clone(),
            steps: vec![SessionStep::Goto {
                url: "https://shop.example/app".to_owned(),
                ignore_robots: false,
            }],
            scope: Default::default(),
            select: from_value(json!({ "markdown": true })).unwrap(),
        })
        .await
        .unwrap();
    assert_eq!(keys_of_page(page.content.unwrap()), ["markdown"]);
    let navigations = engine
        .journal()
        .into_iter()
        .filter(|entry| entry.starts_with("goto https://shop.example/app"))
        .count();
    assert_eq!(navigations, 1);
    xplory
        .browsing
        .close_session(caller(), opened.session.id)
        .await
        .unwrap();
}

fn keys_of_page(content: xplory::reading::contract::ReadContentDto) -> Vec<String> {
    keys_in(&serde_json::to_value(content).unwrap())
}

#[tokio::test]
async fn every_entry_point_keeps_the_same_selection_contract() {
    let source = OwnPageSource::giving(own_page(PAGE));
    let xplory = Xplory::builder(settings())
        .page_source(Arc::clone(&source) as _)
        .document_extractor(Arc::new(MarkdownAndExtraExtractor { signals: None }))
        .start()
        .await
        .unwrap();
    let direct = read(
        &xplory,
        json!({
            "url": "https://shop.example/p/1",
            "select": { "markdown": true },
        }),
    )
    .await;
    assert!(direct.ok);
    assert_eq!(keys_of(direct), ["markdown"]);

    let batch_request: ReadPagesRequest = from_value(json!({
        "reads": [{
            "url": "https://shop.example/p/1",
            "select": { "markdown": true },
        }],
        "follow": true,
    }))
    .unwrap();
    let batch = xplory
        .reading
        .read_pages
        .execute(caller(), batch_request)
        .await
        .unwrap();
    let batch_content = serde_json::to_value(batch.reads[0].content.as_ref().unwrap()).unwrap();
    assert_eq!(keys_in(&batch_content), ["markdown"]);

    if xplory.can_run() {
        let run = xplory
            .scripting
            .run_script
            .execute(RunScriptCommand {
                caller: caller(),
                source: Some("async (xplory) => { const page = await xplory.read('https://shop.example/p/1?script=1', { select: { markdown: true } }); return Object.keys(page.content); }".to_owned()),
                program: None,
                input: Value::Null,
                timeout_ms: None,
            })
            .await
            .unwrap();
        assert!(run.ok, "{:?}", run.failure);
        assert_eq!(run.value, Some(json!(["markdown"])));
    }

    let watched = WatchedRead::new(
        from_value(json!({
            "url": "https://shop.example/p/1?watch=1",
            "select": { "markdown": true },
        }))
        .unwrap(),
    )
    .unwrap();
    let created = xplory
        .watching
        .create_watch
        .execute(CreateWatchCommand {
            caller: caller(),
            name: Some("page".to_owned()),
            source: WatchedSource::page(watched),
            condition: WatchCondition::Changes,
            every_minutes: 60,
            notify: Vec::new(),
        })
        .await
        .unwrap();
    let last_seen = created.watch.last_seen.unwrap_or_default();
    assert!(!last_seen.contains("private text that was not selected"));
    let watch_id: WatchId = created.watch.id.parse().unwrap();
    let checks = xplory
        .watching
        .list_checks
        .execute(caller(), watch_id, None, None)
        .await
        .unwrap();
    let read_id = checks.items[0].read_id.clone().unwrap();
    let stored = xplory
        .reading
        .get_read
        .execute(GetReadQuery {
            caller: caller(),
            read_id,
            snapshot: SnapshotQuery::default(),
        })
        .await
        .unwrap();
    assert_eq!(keys_of(stored), ["markdown"]);
    assert_eq!(source.times_asked(), 4);
    xplory.stop().await;
}
