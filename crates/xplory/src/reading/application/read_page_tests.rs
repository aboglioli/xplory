use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::TimeDelta;
use serde_json::json;
use uuid::Uuid;
use xplory_address::WebAddress;

use crate::access::contract::{Budget, Caller, Capability, Cost, KeyId};
use crate::access::infrastructure::MemoryBudgetKeeper;
use crate::browsing::contract::{BlockedResource, NetworkFilter, PageAction, SessionStep};
use crate::event_log::MemoryEventLog;
use crate::kernel::{DomainError, ErrorCode, MemoryClock, UuidV7IdGenerator};
use crate::reading::contract::*;
use crate::reading::domain::{
    AcquiredPage, DocumentExtent, DocumentFetcher, DocumentKind, DocumentRequest, FailureCode,
    FetchedDocument, FirstOpinionReadHeuristic, MetadataSource, NetworkExchange, OpenPageSnapshot,
    PageAllowance, PageCut, PageMetadata, PagePicture, PageRequest, PageSource, PageSources,
    PageTrail, ReadFailure, ReadStep, Reuse, SignalReadHeuristic, SiteMetadataResolver, Sourced,
};
use crate::reading::infrastructure::{
    EncodingDocumentDecoder, FetchPageSource, HtmlDocumentExtractor, HtmlPageInspector,
    MemoryBodyStore, MemoryOpenPageReader, MemoryReadRecordRepository, Sha256RequestFingerprinter,
};

use super::*;

const ARTICLE: &str = "<html><head><title>An article</title></head><body><article><h1>An article</h1>\
    <p>This paragraph is long enough to count as readable content for the sufficiency rule of the read plan, \
    because it has well over two hundred characters of visible text once the markup around it is removed and \
    the whitespace is collapsed into single spaces.</p></article></body></html>";
const SCRIPTED_ARTICLE: &str = "<html><head><title>An article</title></head><body><article><h1>An article</h1>\
    <p>This paragraph is long enough to count as readable content for the sufficiency rule of the read plan, \
    because it has well over two hundred characters of visible text once the markup around it is removed and \
    the whitespace is collapsed into single spaces.</p></article><script src=\"/price.js\"></script></body></html>";
const SHELL: &str = "<html><head><title>App</title></head><body><div id=\"root\"></div>\
    <script src=\"/app.js\"></script></body></html>";
const RENDERED: &str = "<html><head><title>App</title></head><body><main><h1>Rendered</h1>\
    <p>Content that only exists after the scripts of the page ran in a real browser.</p></main></body></html>";

struct ScriptedFetcher {
    whole: std::result::Result<(u16, &'static str), ReadFailure>,
    reuse: Reuse,
    takes: Duration,
    requests: Mutex<Vec<DocumentRequest>>,
}

struct ScriptedRenderer {
    is_available: bool,
    status: u16,
    page: &'static str,
    is_truncated: bool,
    exchanges: Vec<NetworkExchange>,
    takes: Duration,
    requests: Mutex<Vec<PageRequest>>,
}

#[async_trait]
impl DocumentFetcher for ScriptedFetcher {
    async fn fetch(
        &self,
        request: &DocumentRequest,
    ) -> std::result::Result<FetchedDocument, ReadFailure> {
        self.requests.lock().unwrap().push(request.clone());
        tokio::time::sleep(self.takes).await;
        let (status, body) = self.whole.clone()?;
        Ok(FetchedDocument {
            final_address: request.address.clone(),
            status,
            headers: vec![
                (
                    "content-type".to_owned(),
                    "text/html; charset=utf-8".to_owned(),
                ),
                ("set-cookie".to_owned(), "session=secret".to_owned()),
            ],
            body: Bytes::from_static(body.as_bytes()),
            redirects: 0,
            elapsed: Duration::from_millis(12),
            is_truncated: false,
            reuse: self.reuse,
        })
    }

    async fn admit(
        &self,
        _address: &xplory_address::WebAddress,
        _robots: crate::reading::domain::RobotsRule,
    ) -> std::result::Result<(), ReadFailure> {
        Ok(())
    }
}

#[async_trait]
impl PageSource for ScriptedRenderer {
    fn takes(&self, step: ReadStep) -> bool {
        step.drives_a_page() && self.is_available
    }

    fn name(&self) -> Option<String> {
        self.is_available.then(|| "scripted".to_owned())
    }

    async fn acquire(
        &self,
        _step: ReadStep,
        request: &PageRequest,
    ) -> std::result::Result<AcquiredPage, ReadFailure> {
        self.requests.lock().unwrap().push(request.clone());
        tokio::time::sleep(self.takes).await;
        if self.status == 0 {
            return Err(ReadFailure::new(
                FailureCode::Unreachable,
                "the page could not be loaded",
            ));
        }
        let mut page = AcquiredPage::landed(request.address.clone(), self.status)?
            .answering(
                vec![
                    ("content-type".to_owned(), "text/html".to_owned()),
                    ("set-cookie".to_owned(), "sid=1".to_owned()),
                ],
                1,
                Duration::from_millis(900),
            )
            .reusable_by(Reuse::SameCaller)
            .cut_in(if self.is_truncated {
                PageCut::Document
            } else {
                PageCut::Nothing
            })
            .with_document(DocumentKind::Markup, self.page);
        if request.live.picture.is_some() {
            page = page.with_screenshot(Bytes::from_static(b"png"));
        }
        if request.live.network.is_some() {
            page = page.with_network(self.exchanges.clone());
        }
        Ok(page)
    }
}

struct Fixture {
    application: ReadingApplication,
    fetcher: Arc<ScriptedFetcher>,
    renderer: Arc<ScriptedRenderer>,
    events: Arc<MemoryEventLog>,
    bodies: Arc<MemoryBodyStore>,
    clock: Arc<MemoryClock>,
    open_pages: Arc<MemoryOpenPageReader>,
    budget: Arc<MemoryBudgetKeeper>,
}

struct Scene {
    whole: std::result::Result<(u16, &'static str), ReadFailure>,
    reuse: Reuse,
    takes: Duration,
    can_render: bool,
    rendered_status: u16,
    rendered: &'static str,
    is_truncated: bool,
    exchanges: Vec<NetworkExchange>,
    rendering_takes: Duration,
    site_resolvers: Vec<Arc<dyn SiteMetadataResolver>>,
    budget: Option<u64>,
    settings: ReadSettings,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            whole: Ok((200, ARTICLE)),
            reuse: Reuse::SameCaller,
            takes: Duration::ZERO,
            can_render: true,
            rendered_status: 200,
            rendered: RENDERED,
            is_truncated: false,
            exchanges: vec![exchange(Some(r#"{"items":[1]}"#))],
            rendering_takes: Duration::ZERO,
            site_resolvers: Vec::new(),
            budget: None,
            settings: ReadSettings::default(),
        }
    }
}

fn exchange(body: Option<&str>) -> NetworkExchange {
    NetworkExchange {
        address: "https://example.com/api/items".to_owned(),
        method: "GET".to_owned(),
        status: Some(200),
        resource_kind: "fetch".to_owned(),
        content_type: Some("application/json".to_owned()),
        body: body.map(str::to_owned),
        is_truncated: false,
    }
}

struct DescribingSite {
    outcome: std::result::Result<Option<PageMetadata>, ReadFailure>,
    asked: Mutex<u32>,
}

#[async_trait]
impl SiteMetadataResolver for DescribingSite {
    fn name(&self) -> &str {
        "describing"
    }

    async fn resolve(
        &self,
        _address: &xplory_address::WebAddress,
    ) -> std::result::Result<Option<PageMetadata>, ReadFailure> {
        *self.asked.lock().unwrap() += 1;
        self.outcome.clone()
    }
}

fn described(title: &str) -> Arc<DescribingSite> {
    Arc::new(DescribingSite {
        outcome: Ok(Some(PageMetadata {
            title: Some(Sourced::new(
                title.to_owned(),
                MetadataSource::site_resolver("describing"),
            )),
            author: Some(Sourced::new(
                "The channel".to_owned(),
                MetadataSource::site_resolver("describing"),
            )),
            ..PageMetadata::default()
        })),
        asked: Mutex::new(0),
    })
}

fn fixture(
    whole: std::result::Result<(u16, &'static str), ReadFailure>,
    can_render: bool,
) -> Fixture {
    fixture_with(whole, can_render, 200, Vec::new())
}

fn fixture_with(
    whole: std::result::Result<(u16, &'static str), ReadFailure>,
    can_render: bool,
    rendered_status: u16,
    site_resolvers: Vec<Arc<dyn SiteMetadataResolver>>,
) -> Fixture {
    Scene {
        whole,
        can_render,
        rendered_status,
        site_resolvers,
        ..Scene::default()
    }
    .staged()
}

impl Scene {
    fn staged(self) -> Fixture {
        let events = Arc::new(MemoryEventLog::new());
        let bodies = Arc::new(MemoryBodyStore::new());
        let open_pages = Arc::new(MemoryOpenPageReader::default());
        let clock = Arc::new(MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap()));
        let fetcher = Arc::new(ScriptedFetcher {
            whole: self.whole,
            reuse: self.reuse,
            takes: self.takes,
            requests: Mutex::new(Vec::new()),
        });
        let renderer = Arc::new(ScriptedRenderer {
            is_available: self.can_render,
            status: self.rendered_status,
            page: self.rendered,
            is_truncated: self.is_truncated,
            exchanges: self.exchanges,
            takes: self.rendering_takes,
            requests: Mutex::new(Vec::new()),
        });
        let budget = Arc::new(
            self.budget
                .map_or_else(MemoryBudgetKeeper::unlimited, |limit| {
                    MemoryBudgetKeeper::limited_to(Cost::new(limit))
                }),
        );
        let application = ReadingApplication::new(
            ReadPageDeps {
                sources: PageSources::new(vec![
                    Arc::new(FetchPageSource::new(
                        Arc::<ScriptedFetcher>::clone(&fetcher),
                        Arc::new(EncodingDocumentDecoder),
                    )),
                    Arc::<ScriptedRenderer>::clone(&renderer),
                ]),
                extractor: Arc::new(HtmlDocumentExtractor),
                inspector: Arc::new(HtmlPageInspector),
                picker: Arc::new(HtmlDocumentExtractor),
                heuristic: Arc::new(FirstOpinionReadHeuristic::new(vec![
                    Arc::new(self.settings.sites.clone()),
                    Arc::new(SignalReadHeuristic),
                ])),
                site_resolvers: self.site_resolvers,
                records: Arc::new(MemoryReadRecordRepository::new(Arc::clone(&events))),
                bodies: Arc::<MemoryBodyStore>::clone(&bodies),
                fingerprinter: Arc::new(Sha256RequestFingerprinter),
                open_pages: Arc::<MemoryOpenPageReader>::clone(&open_pages),
                ids: Arc::new(UuidV7IdGenerator),
                clock: Arc::<MemoryClock>::clone(&clock),
                budget: Budget::new(Arc::<MemoryBudgetKeeper>::clone(&budget)),
                allowance: PageAllowance::up_to(10 * 1024 * 1024).unwrap(),
                settings: self.settings,
            },
            Duration::from_secs(30 * 24 * 3600),
        );
        Fixture {
            application,
            fetcher,
            renderer,
            events,
            bodies,
            clock,
            open_pages,
            budget,
        }
    }
}

fn caller(capabilities: &[Capability]) -> Caller {
    Caller::new(
        KeyId::new(Uuid::from_u128(1)),
        "agents".to_owned(),
        capabilities.iter().copied().collect(),
        BTreeSet::new(),
    )
}

fn command(parts: &[&str], render: Option<bool>) -> ReadPageCommand {
    let select: serde_json::Map<String, serde_json::Value> = parts
        .iter()
        .map(|part| ((*part).to_owned(), true.into()))
        .collect();
    let mut command = asking(json!({ "select": select }));
    command.request.url = "https://example.com/article#section".to_owned();
    command.request.page.render = render;
    command
}

#[tokio::test]
async fn a_readable_page_is_answered_over_http_and_recorded() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let read = fixture
        .application
        .read_page
        .execute(command(&["metadata", "markdown", "http"], None))
        .await
        .unwrap();
    assert!(read.ok);
    assert_eq!(read.via.as_deref(), Some("fetch"));
    assert_eq!(read.url, "https://example.com/article");
    assert_eq!(read.cost, 1);
    assert!(!read.cached);
    let content = read.content.unwrap();
    assert_eq!(content.metadata.unwrap().title.unwrap(), "An article");
    assert!(content.markdown.unwrap().starts_with("# An article"));
    assert!(content.text.is_none());
    let response = content.http.unwrap();
    assert!(response.headers.contains(&HeaderDto {
        name: "set-cookie".to_owned(),
        value: "session=secret".to_owned()
    }));
    assert_eq!(read.trace.len(), 1);
    assert_eq!(read.trace[0].outcome, StepOutcomeDto::Answered);
    assert_eq!(fixture.events.topics(), vec!["read.resolved"]);
    assert_eq!(fixture.bodies.len(), 1);
    assert!(fixture.renderer.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn metadata_alone_reads_only_the_head() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let read = fixture
        .application
        .read_page
        .execute(command(&["metadata"], None))
        .await
        .unwrap();
    assert_eq!(read.via.as_deref(), Some("partial"));
    assert_eq!(
        fixture.fetcher.requests.lock().unwrap()[0].extent,
        DocumentExtent::Partial
    );
}

#[tokio::test]
async fn a_page_that_needs_scripts_escalates_to_the_browser() {
    let fixture = fixture(Ok((200, SHELL)), true);
    let read = fixture
        .application
        .read_page
        .execute(command(&["markdown"], None))
        .await
        .unwrap();
    assert_eq!(read.via.as_deref(), Some("browser:scripted"));
    assert_eq!(read.cost, 6);
    assert!(read.content.unwrap().markdown.unwrap().contains("Rendered"));
    let outcomes: Vec<StepOutcomeDto> = read.trace.iter().map(|step| step.outcome).collect();
    assert_eq!(
        outcomes,
        [StepOutcomeDto::Insufficient, StepOutcomeDto::Answered]
    );
}

#[tokio::test]
async fn without_a_browser_the_thin_answer_is_returned_as_it_is() {
    let fixture = fixture(Ok((200, SHELL)), false);
    let read = fixture
        .application
        .read_page
        .execute(command(&["markdown"], None))
        .await
        .unwrap();
    assert!(read.ok);
    assert_eq!(read.via.as_deref(), Some("fetch"));
    assert_eq!(read.trace[0].outcome, StepOutcomeDto::Insufficient);
}

#[tokio::test]
async fn a_budget_too_small_for_the_browser_keeps_the_http_answer() {
    let fixture = fixture(Ok((200, SHELL)), true);
    let mut limited = command(&["markdown"], None);
    limited.request.limits.max_cost = Some(3);
    let read = fixture
        .application
        .read_page
        .execute(limited)
        .await
        .unwrap();
    assert_eq!(read.via.as_deref(), Some("fetch"));
    assert_eq!(read.cost, 1);
    assert_eq!(read.trace[1].outcome, StepOutcomeDto::Skipped);
    let mut too_small = command(&["screenshot"], None);
    too_small.request.limits.max_cost = Some(3);
    let refused = fixture
        .application
        .read_page
        .execute(too_small)
        .await
        .unwrap();
    assert!(!refused.ok);
    assert_eq!(
        refused.failure.unwrap().code,
        FailureCodeDto::BudgetExceeded
    );
}

#[tokio::test]
async fn a_skipped_browser_never_turns_a_thin_answer_into_a_cache_hit() {
    let fixture = fixture(Ok((200, SHELL)), true);
    let mut limited = command(&["markdown"], None);
    limited.request.limits.max_cost = Some(3);
    let first = reading(&fixture, limited.clone()).await;
    assert_eq!(first.via.as_deref(), Some("fetch"));
    let retry = reading(&fixture, command(&["markdown"], None)).await;
    assert!(!retry.cached);
    assert_eq!(retry.via.as_deref(), Some("browser:scripted"));
    let last = reading(&fixture, limited).await;
    assert!(last.cached);
    assert_eq!(last.cached_from.as_deref(), Some(retry.id.as_str()));
    assert_eq!(last.cost, 0);
    assert_eq!(fixture.renderer.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_failed_browser_attempt_can_be_tried_again() {
    let fixture = fixture_with(Ok((200, SHELL)), true, 503, vec![]);
    for _ in 0..2 {
        let read = reading(&fixture, command(&["markdown"], None)).await;
        assert!(!read.cached);
        assert_eq!(read.via.as_deref(), Some("fetch"));
    }
    assert_eq!(fixture.renderer.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn an_http_error_falls_through_to_the_browser() {
    let fixture = fixture(Ok((403, "<html>denied</html>")), true);
    let read = fixture
        .application
        .read_page
        .execute(command(&["text"], None))
        .await
        .unwrap();
    assert_eq!(read.via.as_deref(), Some("browser:scripted"));
    assert_eq!(read.trace[0].outcome, StepOutcomeDto::Failed);
}

#[tokio::test]
async fn a_blocked_address_fails_at_once_and_is_recorded() {
    let fixture = fixture(
        Err(ReadFailure::new(
            FailureCode::BlockedAddress,
            "the address is private",
        )),
        true,
    );
    let read = fixture
        .application
        .read_page
        .execute(command(&["text"], None))
        .await
        .unwrap();
    assert!(!read.ok);
    assert_eq!(read.failure.unwrap().code, FailureCodeDto::BlockedAddress);
    assert!(read.content.is_none());
    assert!(fixture.renderer.requests.lock().unwrap().is_empty());
    assert_eq!(fixture.events.topics(), vec!["read.failed"]);
    assert!(fixture.bodies.is_empty());
}

#[tokio::test]
async fn a_repeated_read_is_served_from_cache_until_it_ages() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let first = fixture
        .application
        .read_page
        .execute(command(&["markdown"], None))
        .await
        .unwrap();
    let second = fixture
        .application
        .read_page
        .execute(command(&["markdown"], None))
        .await
        .unwrap();
    assert!(second.cached);
    assert_eq!(second.via.as_deref(), Some("fetch"));
    assert_eq!(second.cached_from.as_deref(), Some(first.id.as_str()));
    assert_eq!(
        second.cached_at.as_deref(),
        Some(first.recorded_at.as_str())
    );
    assert_eq!(second.cost, 0);
    assert_eq!(second.content, first.content);
    assert_ne!(second.id, first.id);
    assert_eq!(fixture.fetcher.requests.lock().unwrap().len(), 1);
    fixture.clock.advance(TimeDelta::seconds(301));
    let third = fixture
        .application
        .read_page
        .execute(command(&["markdown"], None))
        .await
        .unwrap();
    assert!(!third.cached);
    assert_eq!(
        fixture.events.topics(),
        vec!["read.resolved", "read.served_from_cache", "read.resolved"]
    );
}

#[tokio::test]
async fn different_parts_or_a_zero_age_do_not_share_the_cache() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    fixture
        .application
        .read_page
        .execute(command(&["markdown"], None))
        .await
        .unwrap();
    let other_parts = fixture
        .application
        .read_page
        .execute(command(&["text"], None))
        .await
        .unwrap();
    assert!(!other_parts.cached);
    let mut fresh = command(&["markdown"], None);
    fresh.request.limits.max_age_seconds = Some(0);
    assert!(
        !fixture
            .application
            .read_page
            .execute(fresh)
            .await
            .unwrap()
            .cached
    );
}

#[tokio::test]
async fn a_read_with_credentials_is_never_cached_and_hides_the_cookies_it_received() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let mut private = command(&["markdown", "http"], Some(false));
    private.request.request.headers =
        BTreeMap::from([("Authorization".to_owned(), "Bearer abc".to_owned())]);
    let first = fixture
        .application
        .read_page
        .execute(private.clone())
        .await
        .unwrap();
    let second = fixture
        .application
        .read_page
        .execute(private)
        .await
        .unwrap();
    assert!(!second.cached);
    let response = first.content.unwrap().http.unwrap();
    assert!(response.headers.contains(&HeaderDto {
        name: "set-cookie".to_owned(),
        value: "[redacted]".to_owned()
    }));
}

#[tokio::test]
async fn capabilities_gate_the_browser_and_ignoring_robots() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let mut reader_only = command(&["screenshot"], None);
    reader_only.caller = caller(&[Capability::Read]);
    assert_eq!(
        fixture
            .application
            .read_page
            .execute(reader_only)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Forbidden
    );
    let mut ignoring = command(&["text"], None);
    ignoring.request.request.ignore_robots = true;
    assert_eq!(
        fixture
            .application
            .read_page
            .execute(ignoring)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Forbidden
    );
    let mut searcher = command(&["text"], None);
    searcher.caller = caller(&[Capability::Search]);
    assert_eq!(
        fixture
            .application
            .read_page
            .execute(searcher)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Forbidden
    );
    assert!(fixture.events.topics().is_empty());
}

#[tokio::test]
async fn invalid_input_names_its_field() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let mut bad_url = command(&["text"], None);
    bad_url.request.url = "ftp://example.com".to_owned();
    let mut bad_header = command(&["text"], None);
    bad_header.request.request.headers = BTreeMap::from([("Host".to_owned(), "evil".to_owned())]);
    for (invalid, field) in [(bad_url, "url"), (bad_header, "header")] {
        let error = fixture
            .application
            .read_page
            .execute(invalid)
            .await
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::Validation);
        assert!(error.to_string().contains(field), "{error}");
    }
}

#[tokio::test]
async fn a_text_cut_short_says_how_much_of_it_came_back() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let read = reading(
        &fixture,
        asking(json!({ "select": {
            "text": { "max_chars": 40 },
            "markdown": { "max_chars": 10, "offset": 5 },
            "html": true
        } })),
    )
    .await;
    let content = read.content.unwrap();
    assert_eq!(content.text.unwrap().chars().count(), 40);
    assert_eq!(content.markdown.unwrap().chars().count(), 10);
    assert!(content.html.unwrap().chars().count() > 40);
    let notes = serde_json::to_value(&read.notes).unwrap();
    assert_eq!(notes.as_array().unwrap().len(), 2);
    let total = notes[0]["total_chars"].as_u64().unwrap();
    assert!(total > 40);
    assert_eq!(
        notes[0],
        json!({
            "option": "select.text", "code": "cut", "total_chars": total,
            "offset": 0, "returned_chars": 40, "next_offset": 40
        })
    );
    assert_eq!(notes[1]["option"], "select.markdown");
    assert_eq!(notes[1]["offset"], 5);
    assert_eq!(notes[1]["next_offset"], 15);
}

#[tokio::test]
async fn a_screenshot_comes_from_the_browser_with_the_requested_options() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let mut shot =
        asking(json!({ "select": { "text": true, "screenshot": { "full_page": true } } }));
    shot.request.page.wait_for = Some("main".to_owned());
    let read = fixture
        .application
        .read_page
        .execute(shot.clone())
        .await
        .unwrap();
    let screenshot = read.content.unwrap().screenshot.unwrap();
    assert_eq!(screenshot.base64, None);
    assert_eq!(screenshot.bytes, 3);
    assert_eq!(
        screenshot.url,
        Some(format!("/v1/reads/{}/screenshot", read.id))
    );
    let image = fixture
        .application
        .get_attachment
        .execute(GetAttachmentQuery {
            name: "screenshot".to_owned(),
            caller: shot.caller.clone(),
            read_id: read.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(image.media_type, "image/png");
    assert_eq!(image.bytes, b"png");
    shot.request.select.screenshot = Some(AskedWith::With(ScreenshotOptions {
        full_page: true,
        inline: true,
    }));
    let inlined = fixture.application.read_page.execute(shot).await.unwrap();
    assert_eq!(
        inlined
            .content
            .unwrap()
            .screenshot
            .unwrap()
            .base64
            .as_deref(),
        Some("cG5n")
    );
    let requests = fixture.renderer.requests.lock().unwrap();
    assert_eq!(requests[0].live.picture, Some(PagePicture::Whole));
    assert_eq!(requests[0].live.wait_for.as_deref(), Some("main"));
    assert!(fixture.fetcher.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn history_shows_a_key_only_its_own_reads() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let read = fixture
        .application
        .read_page
        .execute(command(&["markdown"], None))
        .await
        .unwrap();
    let own = fixture
        .application
        .get_read
        .execute(GetReadQuery {
            caller: caller(&[Capability::Read]),
            read_id: read.id.clone(),
            snapshot: SnapshotQuery::default(),
        })
        .await
        .unwrap();
    assert_eq!(own.content, read.content);
    let stranger = Caller::new(
        KeyId::new(Uuid::from_u128(2)),
        "other".to_owned(),
        BTreeSet::from([Capability::Read]),
        BTreeSet::new(),
    );
    let hidden = fixture
        .application
        .get_read
        .execute(GetReadQuery {
            caller: stranger.clone(),
            read_id: read.id.clone(),
            snapshot: SnapshotQuery::default(),
        })
        .await
        .unwrap_err();
    assert_eq!(hidden.code(), ErrorCode::NotFound);
    let listed = |caller: Caller, every: bool| {
        fixture.application.list_reads.execute(ListReadsQuery {
            caller,
            cursor: None,
            limit: None,
            should_include_every_key: every,
        })
    };
    assert_eq!(
        listed(caller(&[Capability::Read]), false)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    assert!(
        listed(stranger.clone(), false)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        listed(stranger, true).await.unwrap_err().code(),
        ErrorCode::Forbidden
    );
    assert_eq!(
        listed(Caller::trusted("operator"), true)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
}

#[tokio::test]
async fn expired_reads_lose_their_record_and_their_stored_content() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    fixture
        .application
        .read_page
        .execute(command(&["markdown"], None))
        .await
        .unwrap();
    assert_eq!(fixture.application.expire_reads.execute().await.unwrap(), 0);
    fixture.clock.advance(TimeDelta::days(31));
    assert_eq!(fixture.application.expire_reads.execute().await.unwrap(), 1);
    assert!(fixture.bodies.is_empty());
    assert_eq!(fixture.application.expire_reads.expired_reads(), 1);
    assert_eq!(fixture.application.expire_reads.removed_bodies(), 1);
    assert_eq!(fixture.application.expire_reads.failures(), 0);
    let listed = fixture
        .application
        .list_reads
        .execute(ListReadsQuery {
            caller: caller(&[Capability::Read]),
            cursor: None,
            limit: None,
            should_include_every_key: false,
        })
        .await
        .unwrap();
    assert!(listed.items.is_empty());
}

fn steps(read: &ReadDto) -> Vec<(String, String)> {
    read.trace
        .iter()
        .map(|step| {
            let outcome = serde_json::to_value(step.outcome).unwrap();
            (step.step.clone(), outcome.as_str().unwrap().to_owned())
        })
        .collect()
}

fn pair(step: &str, outcome: &str) -> (String, String) {
    (step.to_owned(), outcome.to_owned())
}

#[tokio::test]
async fn a_page_that_does_not_exist_fails_without_trying_the_browser() {
    for status in [404, 410, 401, 500] {
        let fixture = fixture(Ok((status, "<html><body>no</body></html>")), true);
        let read = fixture
            .application
            .read_page
            .execute(command(&["markdown"], None))
            .await
            .unwrap();
        assert!(!read.ok, "{status}");
        let failure = read.failure.clone().unwrap();
        assert_eq!(failure.code, FailureCodeDto::HttpError);
        assert_eq!(failure.detail, format!("the server answered {status}"));
        assert_eq!(read.cost, 1);
        assert_eq!(steps(&read), [pair("fetch", "failed")]);
        assert!(fixture.renderer.requests.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_refusal_a_browser_may_pass_is_tried_in_the_browser() {
    for status in [403, 429, 503] {
        let fixture = fixture(Ok((status, "<html><body>wait</body></html>")), true);
        let read = fixture
            .application
            .read_page
            .execute(command(&["markdown"], None))
            .await
            .unwrap();
        assert!(read.ok, "{status}");
        assert_eq!(read.via.as_deref(), Some("browser:scripted"));
        assert_eq!(
            steps(&read),
            [
                pair("fetch", "failed"),
                pair("browser:scripted", "answered")
            ]
        );
    }
}

#[tokio::test]
async fn the_browser_reports_the_response_it_received_and_hides_cookies_of_a_credentialed_read() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let open = fixture
        .application
        .read_page
        .execute(command(&["http"], Some(true)))
        .await
        .unwrap();
    let response = open.content.unwrap().http.unwrap();
    assert_eq!(response.redirects, 1);
    assert!(response.headers.contains(&HeaderDto {
        name: "set-cookie".to_owned(),
        value: "sid=1".to_owned()
    }));

    let mut signed = command(&["http"], Some(true));
    signed.request.request.cookies = BTreeMap::from([("session".to_owned(), "abc".to_owned())]);
    let hidden = fixture.application.read_page.execute(signed).await.unwrap();
    let response = hidden.content.unwrap().http.unwrap();
    assert!(response.headers.contains(&HeaderDto {
        name: "set-cookie".to_owned(),
        value: "[redacted]".to_owned()
    }));
    assert!(response.headers.contains(&HeaderDto {
        name: "content-type".to_owned(),
        value: "text/html".to_owned()
    }));
}

#[tokio::test]
async fn an_error_page_in_the_browser_is_a_failure_not_content() {
    let fixture = fixture_with(
        Ok((429, "<html><body>wait</body></html>")),
        true,
        429,
        Vec::new(),
    );
    let read = fixture
        .application
        .read_page
        .execute(command(&["markdown"], None))
        .await
        .unwrap();
    assert!(!read.ok);
    assert!(read.content.is_none());
    let failure = read.failure.clone().unwrap();
    assert_eq!(failure.code, FailureCodeDto::HttpError);
    assert_eq!(failure.detail, "the server answered 429");
    assert_eq!(
        steps(&read),
        [pair("fetch", "failed"), pair("browser:scripted", "failed")]
    );

    let forced = fixture_with(Ok((200, ARTICLE)), true, 404, Vec::new());
    let read = forced
        .application
        .read_page
        .execute(command(&["markdown"], Some(true)))
        .await
        .unwrap();
    assert_eq!(read.failure.unwrap().detail, "the server answered 404");
}

#[tokio::test]
async fn a_document_that_is_not_a_page_fails_without_trying_the_browser() {
    let fixture = fixture(
        Err(ReadFailure::new(
            FailureCode::UnsupportedContent,
            "application/pdf is not a readable document",
        )),
        true,
    );
    let read = fixture
        .application
        .read_page
        .execute(command(&["markdown"], None))
        .await
        .unwrap();
    assert!(!read.ok);
    assert_eq!(
        read.failure.unwrap().code,
        FailureCodeDto::UnsupportedContent
    );
    assert_eq!(read.cost, 1);
    assert!(fixture.renderer.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_query_brings_the_passages_that_match_it() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let one = reading(
        &fixture,
        asking(
            json!({ "select": { "matches": { "query": "sufficiency rule", "max_chars": 14 } } }),
        ),
    )
    .await;
    assert_eq!(one.via.as_deref(), Some("fetch"));
    assert_eq!(
        serde_json::to_value(one.content.unwrap()).unwrap(),
        json!({ "matches": ["This paragraph"] })
    );
    let named = reading(
        &fixture,
        asking(json!({ "select": { "matches": {
            "query": { "rule": "sufficiency", "nothing": "zeppelin" }, "limit": 1
        } }, "page": { "render": false } })),
    )
    .await;
    let content = serde_json::to_value(named.content.unwrap()).unwrap();
    assert_eq!(content["matches"]["nothing"], json!([]));
    assert_eq!(content["matches"]["rule"].as_array().unwrap().len(), 1);
    assert_eq!(
        serde_json::to_value(&named.notes).unwrap(),
        json!([{ "option": "select.matches.query.nothing", "code": "no_match" }])
    );
}

#[tokio::test]
async fn a_site_that_describes_the_address_answers_metadata_without_loading_the_page() {
    let site = described("A video");
    let fixture = fixture_with(
        Ok((429, "<html><body>wait</body></html>")),
        true,
        429,
        vec![Arc::<DescribingSite>::clone(&site)],
    );
    let read = fixture
        .application
        .read_page
        .execute(command(&["metadata"], None))
        .await
        .unwrap();
    assert!(read.ok);
    assert_eq!(read.via.as_deref(), Some("site:describing"));
    assert_eq!(read.cost, 1);
    assert_eq!(steps(&read), [pair("site:describing", "answered")]);
    let metadata = read.content.unwrap().metadata.unwrap();
    assert_eq!(metadata.title.unwrap(), "A video");
    assert_eq!(metadata.sources["author"], "site_resolver:describing");
    assert!(fixture.fetcher.requests.lock().unwrap().is_empty());
    assert_eq!(*site.asked.lock().unwrap(), 1);
}

#[tokio::test]
async fn what_the_site_says_survives_a_page_that_refuses_to_load() {
    let fixture = fixture_with(
        Ok((429, "<html><body>wait</body></html>")),
        true,
        429,
        vec![described("A video")],
    );
    let read = fixture
        .application
        .read_page
        .execute(command(&["metadata", "markdown"], None))
        .await
        .unwrap();
    assert!(read.ok);
    assert_eq!(read.via.as_deref(), Some("site:describing"));
    assert_eq!(
        steps(&read),
        [
            pair("site:describing", "insufficient"),
            pair("fetch", "failed"),
            pair("browser:scripted", "failed")
        ]
    );
    let content = read.content.unwrap();
    assert_eq!(content.metadata.unwrap().title.unwrap(), "A video");
    assert!(content.markdown.is_none());
    assert_eq!(
        serde_json::to_value(&read.notes).unwrap(),
        json!([{ "option": "select.markdown", "code": "unavailable" }])
    );
    let again = reading(&fixture, command(&["metadata", "markdown"], None)).await;
    assert!(!again.cached, "half an answer is not kept for later");
}

#[tokio::test]
async fn what_the_site_says_is_never_the_answer_to_a_read_that_needs_a_browser() {
    let scene = |can_render, rendered_status| {
        fixture_with(
            Ok((200, ARTICLE)),
            can_render,
            rendered_status,
            vec![described("A video")],
        )
    };
    for (body, max_cost, can_render, rendered_status, code) in [
        (
            json!({ "page": { "render": true }, "select": { "metadata": true } }),
            1,
            true,
            200,
            FailureCodeDto::BudgetExceeded,
        ),
        (
            json!({ "select": { "metadata": true, "screenshot": true } }),
            4,
            true,
            200,
            FailureCodeDto::BudgetExceeded,
        ),
        (
            json!({ "page": { "render": true }, "select": { "metadata": true } }),
            100,
            false,
            200,
            FailureCodeDto::RenderUnavailable,
        ),
        (
            json!({ "select": { "metadata": true, "screenshot": true } }),
            100,
            false,
            200,
            FailureCodeDto::RenderUnavailable,
        ),
        (
            json!({ "page": { "wait_for": "h1" }, "select": { "metadata": true } }),
            100,
            false,
            200,
            FailureCodeDto::RenderUnavailable,
        ),
        (
            json!({ "page": { "render": true }, "select": { "metadata": true } }),
            100,
            true,
            500,
            FailureCodeDto::HttpError,
        ),
    ] {
        let fixture = scene(can_render, rendered_status);
        let mut command = asking(body.clone());
        command.request.limits.max_cost = Some(max_cost);
        for _ in 0..2 {
            let read = reading(&fixture, command.clone()).await;
            assert!(!read.ok && !read.cached, "{body} {max_cost}: {read:?}");
            assert_eq!(read.failure.unwrap().code, code, "{body} {max_cost}");
        }
    }
}

#[tokio::test]
async fn asking_the_site_never_takes_the_budget_the_page_needs() {
    for (body, max_cost, via, cost) in [
        (
            json!({ "page": { "render": true }, "select": { "metadata": true, "screenshot": true } }),
            5,
            "browser:scripted",
            5,
        ),
        (
            json!({ "page": { "render": true }, "select": { "metadata": true, "screenshot": true } }),
            6,
            "browser:scripted",
            6,
        ),
        (
            json!({ "select": { "metadata": true, "markdown": true } }),
            1,
            "fetch",
            1,
        ),
        (
            json!({ "select": { "metadata": true } }),
            1,
            "site:describing",
            1,
        ),
    ] {
        let fixture = fixture_with(Ok((200, ARTICLE)), true, 200, vec![described("A video")]);
        let mut command = asking(body.clone());
        command.request.limits.max_cost = Some(max_cost);
        let read = reading(&fixture, command).await;
        assert!(read.ok, "{body} {max_cost}: {read:?}");
        assert_eq!(read.via.as_deref(), Some(via), "{body} {max_cost}");
        assert_eq!(read.cost, cost, "{body} {max_cost}");
    }
}

#[tokio::test]
async fn what_the_site_says_wins_over_the_page_and_the_page_fills_the_rest() {
    let site = described("The real title");
    let fixture = fixture_with(
        Ok((200, ARTICLE)),
        true,
        200,
        vec![Arc::<DescribingSite>::clone(&site)],
    );
    let read = fixture
        .application
        .read_page
        .execute(command(&["metadata", "markdown"], None))
        .await
        .unwrap();
    assert_eq!(read.via.as_deref(), Some("fetch"));
    assert_eq!(read.cost, 2);
    let content = read.content.unwrap();
    let metadata = content.metadata.unwrap();
    assert_eq!(metadata.title.unwrap(), "The real title");
    assert_eq!(metadata.language.as_deref(), None);
    assert!(content.markdown.unwrap().starts_with("# An article"));
    assert_eq!(*site.asked.lock().unwrap(), 1);
}

#[tokio::test]
async fn a_site_that_does_not_know_the_address_or_fails_changes_nothing() {
    for outcome in [
        Ok(None),
        Err(ReadFailure::new(FailureCode::Unreachable, "down")),
    ] {
        let has_failed = outcome.is_err();
        let site = Arc::new(DescribingSite {
            outcome,
            asked: Mutex::new(0),
        });
        let fixture = fixture_with(Ok((200, ARTICLE)), true, 200, vec![site]);
        let read = fixture
            .application
            .read_page
            .execute(command(&["metadata"], None))
            .await
            .unwrap();
        assert!(read.ok);
        assert_eq!(read.via.as_deref(), Some("partial"));
        assert_eq!(read.trace.len(), if has_failed { 2 } else { 1 });
        assert_eq!(
            read.content.unwrap().metadata.unwrap().title.unwrap(),
            "An article"
        );
    }
}

#[test]
fn an_option_outside_its_place_or_a_switch_that_is_not_true_is_refused() {
    for refused in [
        json!({ "want": ["text"] }),
        json!({ "via": "browser" }),
        json!({ "wait_for": "main" }),
        json!({ "include": "main" }),
        json!({ "page": { "headers": {} } }),
        json!({ "page": { "render": null } }),
        json!({ "page": { "capture": ["/api/"] } }),
        json!({ "request": { "timeout_ms": 5 } }),
        json!({ "scope": { "include": ["main"] } }),
        json!({ "select": { "include": "main" } }),
        json!({ "select": { "program": true } }),
        json!({ "select": { "text": false } }),
        json!({ "select": { "text": null } }),
        json!({ "select": { "text": {} } }),
        json!({ "select": { "text": { "main_content": false } } }),
        json!({ "select": { "html": { "main_content": true } } }),
        json!({ "select": { "links": { "max_chars": 5 } } }),
        json!({ "select": { "metadata": false } }),
        json!({ "select": { "fields": true } }),
        json!({ "select": { "matches": true } }),
        json!({ "select": { "matches": { "limit": 2 } } }),
        json!({ "select": { "matches": { "query": ["a"] } } }),
        json!({ "select": { "network": { "body": true, "fields": {} } } }),
        json!({ "select": { "network": { "url_contains": ["a"], "body": {} } } }),
        json!({ "select": { "network": { "url_contains": ["a"], "body": false } } }),
    ] {
        let mut request = refused.clone();
        request["url"] = json!("https://example.com/");
        assert!(
            serde_json::from_value::<ReadPageRequest>(request).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn a_request_written_out_and_read_again_is_the_same() {
    let request = json!({
        "url": "https://example.com/",
        "request": { "headers": { "accept-language": "es" }, "ignore_robots": true },
        "page": { "render": true, "wait_for": "h1" },
        "scope": { "include": "main" },
        "select": {
            "metadata": true,
            "text": { "main_content": true, "max_chars": 50 },
            "matches": { "query": { "price": "price" }, "limit": 2 },
            "fields": { "title": "h1", "tags": [{ "selector": ".tag", "exclude": "i" }] },
            "network": { "url_contains": ["/api/"], "body": { "fields": { "name": "$.name" } } }
        },
        "limits": { "max_age_seconds": 0 }
    });
    let read: ReadPageRequest = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(serde_json::to_value(read).unwrap(), request);
}

#[tokio::test]
async fn anything_that_needs_a_live_page_goes_straight_to_the_browser() {
    for page in [
        json!({ "wait_for": "main" }),
        json!({ "include_frames": true }),
        json!({ "viewport": { "width": 390, "height": 844 } }),
        json!({ "actions": [{ "do": "scroll_to_bottom" }] }),
        json!({ "render": true }),
    ] {
        let fixture = fixture(Ok((200, ARTICLE)), true);
        let read = reading(&fixture, asking(json!({ "page": page }))).await;
        assert_eq!(read.via.as_deref(), Some("browser:scripted"));
        assert_eq!(steps(&read), [pair("browser:scripted", "answered")]);
        assert!(fixture.fetcher.requests.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_page_is_needed_and_nothing_can_render_fails_without_a_partial_answer() {
    let fixture = fixture(Ok((200, ARTICLE)), false);
    let mut waiting = command(&["text"], None);
    waiting.request.page.wait_for = Some("main".to_owned());
    let read = fixture.application.read_page.execute(waiting).await;
    let is_refused = match read {
        Ok(read) => !read.ok && read.content.is_none(),
        Err(error) => error.code() == ErrorCode::Unavailable,
    };
    assert!(is_refused);
    assert!(fixture.fetcher.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn named_fields_come_back_alone_and_never_from_the_head() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let request: ReadPageRequest = serde_json::from_str(
        r#"{"url":"https://example.com/article",
            "select":{"fields":{"title":"title","links":["a@href"]}}}"#,
    )
    .unwrap();
    let read = fixture
        .application
        .read_page
        .execute(request.into_command(caller(&[Capability::Read])))
        .await
        .unwrap();
    assert_eq!(read.via.as_deref(), Some("fetch"));
    let content = serde_json::to_value(read.content.unwrap()).unwrap();
    assert_eq!(
        content.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["fields"]
    );
    assert!(content["fields"]["title"].is_string());
    assert!(content["fields"]["links"].is_array());
}

#[tokio::test]
async fn the_requests_of_a_page_come_from_the_browser_with_the_bodies_asked_for() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let read = reading(
        &fixture,
        asking(json!({
            "page": { "block": ["image", "font"] },
            "select": { "network": { "url_contains": ["/api/"], "body": true } }
        })),
    )
    .await;
    assert_eq!(read.via.as_deref(), Some("browser:scripted"));
    assert!(read.notes.is_empty());
    let sent = fixture.renderer.requests.lock().unwrap()[0].clone();
    assert_eq!(
        sent.live.blocked,
        [BlockedResource::Image, BlockedResource::Font]
    );
    assert_eq!(
        sent.live.network,
        Some(
            NetworkFilter::matching(&["/api/".to_owned()])
                .unwrap()
                .with_bodies()
                .unwrap()
        )
    );
    let NetworkDto::Single(network) = read.content.unwrap().network.unwrap() else {
        panic!()
    };
    assert_eq!(network[0].body, Some(json!(r#"{"items":[1]}"#)));

    let summary = reading(&fixture, command(&["network"], None)).await;
    assert!(summary.ok);
    assert_eq!(
        fixture.renderer.requests.lock().unwrap()[1].live.network,
        Some(NetworkFilter::everything())
    );
}

#[tokio::test]
async fn the_values_of_a_json_body_replace_it_and_a_body_that_is_not_whole_is_never_read() {
    let mut cut = exchange(Some(r#"{"items":[1]}"#));
    cut.is_truncated = true;
    let fixture = Scene {
        exchanges: vec![
            exchange(Some(r#"{"items":[{"name":"One"},{"name":"Two"}]}"#)),
            exchange(Some("<html></html>")),
            cut,
            exchange(None),
        ],
        ..Scene::default()
    }
    .staged();
    let read = reading(
        &fixture,
        asking(json!({ "select": { "network": {
            "url_contains": ["/api/"],
            "body": { "fields": { "names": ["$.items[*].name"], "total": "$.total" } }
        } } })),
    )
    .await;
    let NetworkDto::Single(network) = read.content.unwrap().network.unwrap() else {
        panic!()
    };
    assert_eq!(
        network[0].body,
        Some(json!({ "names": ["One", "Two"], "total": null }))
    );
    assert!(network[1..].iter().all(|exchange| exchange.body.is_none()));
    let mut notes: Vec<(String, ReadNoteCode)> = read
        .notes
        .into_iter()
        .map(|note| (note.option, note.code))
        .collect();
    notes.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(notes.len(), 4);
    for code in [
        ReadNoteCode::Unavailable,
        ReadNoteCode::Cut,
        ReadNoteCode::NotJson,
    ] {
        assert!(notes.contains(&("select.network.body".to_owned(), code)));
    }
    assert!(notes.contains(&(
        "select.network.body.fields.total".to_owned(),
        ReadNoteCode::NoMatch
    )));
}

#[tokio::test]
async fn overlapping_filters_share_one_navigation_but_only_return_the_bodies_requested() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let read = reading(
        &fixture,
        asking(json!({"select":{"network":{"filters":{
            "overview":true,
            "summary":{"url_contains":["items"]},
            "raw":{"url_contains":["/api/"],"body":true},
            "stock":{"url_contains":["items"],"body":{"fields":{"count":"$.items[0]"}}},
            "empty":{"url_contains":["missing"]}
        }}}})),
    )
    .await;
    let shown = serde_json::to_value(read.content.unwrap().network.unwrap()).unwrap();
    for key in ["overview", "summary"] {
        assert!(shown[key][0].get("body").is_none());
    }
    assert!(shown["raw"][0]["body"].is_string());
    assert_eq!(shown["stock"][0]["body"], json!({"count":1}));
    assert_eq!(shown["empty"], json!([]));
    let calls = fixture.renderer.requests.lock().unwrap();
    assert_eq!(calls.len(), 1);
    let filter = calls[0].live.network.as_ref().unwrap();
    assert!(filter.admits("/asset"));
    assert!(!filter.keeps_body("/asset"));
    assert!(filter.keeps_body("/api/items"));
}

#[tokio::test]
async fn a_binary_file_is_answered_whether_or_not_its_links_are_followed() {
    let fixture = fixture(Ok((200, "\u{0}\u{1}not a page")), false);
    let mut file = command(&["file", "http"], None);
    let alone = reading(&fixture, file.clone()).await;
    assert!(alone.ok, "{:?}", alone.failure);
    file.trail = Some(PageTrail::Links);
    let followed = reading(&fixture, file).await;
    assert!(followed.ok, "{:?}", followed.failure);
    assert!(followed.content.unwrap().file.is_some());
}

#[tokio::test]
async fn a_rendered_page_larger_than_the_limit_is_refused() {
    let fixture = fixture(Ok((200, SHELL)), true);
    let mut small = command(&["markdown"], Some(true));
    small.request.limits.max_bytes = Some(20);
    let read = fixture.application.read_page.execute(small).await.unwrap();
    assert_eq!(read.failure.unwrap().code, FailureCodeDto::TooLarge);
}

#[tokio::test]
async fn a_session_and_a_direct_read_recognize_the_same_gate_and_placeholders() {
    const PAGE: &str = "<form><input type=password></form><b>Loading...</b>";
    let fixture = fixture(Ok((200, PAGE)), false);
    let request = asking(json!({"select":{"fields":{"price":"b"},"text":{"include":"b"}}}));
    fixture.open_pages.open(
        "session",
        OpenPageSnapshot {
            address: WebAddress::new(&request.request.url).unwrap(),
            markup: PAGE.to_owned(),
            picture: None,
            is_truncated: false,
        },
    );
    let open = fixture
        .application
        .read_open_page
        .execute(ReadOpenPageCommand {
            caller: caller(&[Capability::Read, Capability::Render]),
            session_id: "session".to_owned(),
            steps: vec![],
            scope: request.request.scope.clone(),
            select: request.request.select.clone(),
        })
        .await
        .unwrap();
    let direct = reading(&fixture, request).await;
    assert!(
        direct
            .notes
            .iter()
            .any(|note| note.code == ReadNoteCode::Gated)
    );
    assert!(
        direct
            .notes
            .iter()
            .any(|note| note.code == ReadNoteCode::Placeholder)
    );
    assert_eq!(open.notes, direct.notes);
    assert_eq!(open.content, direct.content);
    assert_eq!(fixture.fetcher.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn the_page_a_session_has_open_is_read_in_the_shape_of_a_read() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    fixture.open_pages.open(
        "session-1",
        OpenPageSnapshot {
            address: WebAddress::new("https://example.com/after-login").unwrap(),
            markup: ARTICLE.to_owned(),
            picture: None,
            is_truncated: false,
        },
    );
    let browsing = caller(&[Capability::Read, Capability::Render]);
    let ask = |body: serde_json::Value| {
        let mut read = asking(body).request;
        ReadOpenPageCommand {
            caller: browsing.clone(),
            session_id: "session-1".to_owned(),
            steps: Vec::new(),
            scope: std::mem::take(&mut read.scope),
            select: read.select,
        }
    };
    let page = fixture
        .application
        .read_open_page
        .execute(ask(json!({ "select": {
            "metadata": true,
            "screenshot": true,
            "text": { "max_chars": 20 },
            "fields": { "heading": "h1" }
        } })))
        .await
        .unwrap();
    assert_eq!(page.url.as_deref(), Some("https://example.com/after-login"));
    assert_eq!(page.notes[0].option, "select.text");
    assert_eq!(page.notes[0].next_offset, Some(20));
    let content = page.content.unwrap();
    assert_eq!(content.metadata.unwrap().title.unwrap(), "An article");
    assert_eq!(content.text.unwrap().chars().count(), 20);
    assert_eq!(content.fields.unwrap()["heading"], "An article");
    let screenshot = content.screenshot.unwrap();
    assert_eq!(
        (
            screenshot.url,
            screenshot.base64.as_deref(),
            screenshot.bytes
        ),
        (None, Some("cG5n"), 3)
    );
    assert!(fixture.fetcher.requests.lock().unwrap().is_empty());

    let mut stepping = ask(json!({}));
    stepping.steps = vec![SessionStep::Act {
        action: PageAction::Reload {},
    }];
    let stepped = fixture
        .application
        .read_open_page
        .execute(stepping.clone())
        .await
        .unwrap();
    assert_eq!((stepped.steps.len(), stepped.content), (1, None));

    let code_of = async |command: ReadOpenPageCommand| {
        fixture
            .application
            .read_open_page
            .execute(command)
            .await
            .unwrap_err()
    };
    for (body, field) in [
        (json!({ "select": { "http": true } }), "select.http"),
        (json!({ "select": { "file": true } }), "select.file"),
        (json!({ "select": { "network": true } }), "select.network"),
        (
            json!({ "select": { "screenshot": { "inline": true } } }),
            "select.screenshot.inline",
        ),
        (
            json!({ "select": { "metadata": true }, "scope": { "include": "h1" } }),
            "scope",
        ),
    ] {
        let refused = code_of(ask(body)).await;
        assert!(refused.is_about(field), "{refused}");
    }
    let mut missing = ask(json!({}));
    missing.session_id = "session-2".to_owned();
    assert_eq!(code_of(missing).await.code(), ErrorCode::NotFound);
    let mut without_a_browser = ask(json!({}));
    without_a_browser.caller = caller(&[Capability::Read]);
    assert_eq!(
        code_of(without_a_browser).await.code(),
        ErrorCode::Forbidden
    );
}

fn asking(body: serde_json::Value) -> ReadPageCommand {
    let mut request = json!({ "url": "https://example.com/article" });
    request
        .as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    serde_json::from_value::<ReadPageRequest>(request)
        .unwrap()
        .into_command(caller(&[Capability::Read, Capability::Render]))
}

#[test]
fn a_field_that_is_not_written_right_says_what_it_takes() {
    for (field, reason) in [
        (
            json!(5),
            "a CSS selector or a JSONPath, a list with one field",
        ),
        (
            json!({ "selector": "a", "attribute": "href" }),
            "unknown field `attribute`",
        ),
        (
            json!({ "selector": "a", "as": "date" }),
            "unknown variant `date`",
        ),
    ] {
        let error = serde_json::from_value::<ReadPageRequest>(json!({
            "url": "https://example.com/",
            "select": { "fields": { "value": field } }
        }))
        .unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
    }
}

#[tokio::test]
async fn a_selection_that_cannot_work_is_refused_by_name_before_anything_is_read() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    for (body, field) in [
        (json!({ "scope": { "include": "main[" } }), "scope.include"),
        (json!({ "scope": { "exclude": "" } }), "scope.exclude"),
        (
            json!({ "scope": { "include": "main" }, "select": { "metadata": true, "data": true } }),
            "scope",
        ),
        (
            json!({ "scope": { "include": "main" }, "select": { "fields": { "a": "$..a" } } }),
            "scope",
        ),
        (
            json!({ "select": { "fields": { "items": [{ "selector": "li", "fields": { "name": "b[[" } }] } } }),
            "select.fields.items.name",
        ),
        (
            json!({ "select": { "fields": { "items": ["li", "a"] } } }),
            "select.fields.items",
        ),
        (
            json!({ "select": { "fields": { "items": [["li"]] } } }),
            "select.fields.items",
        ),
        (
            json!({ "select": { "fields": { "title": { "selector": "h1" } } } }),
            "select.fields.title",
        ),
        (
            json!({ "select": { "fields": { "both": { "selector": "li", "as": "html", "fields": { "a": "a" } } } } }),
            "select.fields.both",
        ),
        (
            json!({ "select": { "fields": { "a": { "selector": "li", "exclude": "b[" } } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": { "selector": "li@class", "exclude": "b" } } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": "$..a[" } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "matches": { "query": "  " } } }),
            "select.matches.query",
        ),
        (
            json!({ "select": { "matches": { "query": {} } } }),
            "select.matches.query",
        ),
        (
            json!({ "select": { "matches": { "query": { "a": "" } } } }),
            "select.matches.query.a",
        ),
        (
            json!({ "select": { "matches": { "query": "a", "limit": 6 } } }),
            "select.matches.limit",
        ),
        (
            json!({ "select": { "matches": { "query": "a", "max_chars": 0 } } }),
            "select.matches.max_chars",
        ),
        (
            json!({ "select": { "text": { "max_chars": 0 } } }),
            "select.text.max_chars",
        ),
        (
            json!({ "select": { "network": { "url_contains": ["a", " "] } } }),
            "select.network.url_contains[1]",
        ),
        (
            json!({ "select": { "network": { "url_contains": vec!["a"; 11] } } }),
            "select.network.url_contains",
        ),
        (
            json!({ "select": { "network": { "body": true } } }),
            "select.network.body",
        ),
        (
            json!({ "select": { "network": { "url_contains": ["a"], "body": { "fields": { "a": "h1" } } } } }),
            "select.network.body.fields",
        ),
        (
            json!({ "select": { "network": { "url_contains": ["a"], "body": { "fields": { "a": "$[" } } } } }),
            "select.network.body.fields.a",
        ),
        (
            json!({ "page": { "render": false, "wait_for": "h1" } }),
            "page.wait_for",
        ),
        (
            json!({ "page": { "render": false, "block": ["image"], "include_frames": true } }),
            "page.block",
        ),
        (
            json!({ "page": { "render": false }, "select": { "screenshot": true } }),
            "select.screenshot",
        ),
        (
            json!({ "page": { "render": false }, "select": { "network": true } }),
            "select.network",
        ),
        (
            json!({ "page": { "render": true }, "select": { "file": true } }),
            "select.file",
        ),
        (
            json!({ "select": { "file": true, "network": true } }),
            "select.file",
        ),
        (json!({ "page": { "wait_for": " " } }), "page.wait_for"),
        (
            json!({ "page": { "actions": [{ "do": "reload" }, { "do": "click", "selector": "" }] } }),
            "page.actions[1].selector",
        ),
        (
            json!({ "page": { "actions": [{ "do": "wait", "milliseconds": 0 }] } }),
            "page.actions[0].milliseconds",
        ),
        (
            json!({ "limits": { "timeout_ms": 0 } }),
            "limits.timeout_ms",
        ),
        (json!({ "limits": { "max_bytes": 0 } }), "limits.max_bytes"),
    ] {
        let error = fixture
            .application
            .read_page
            .execute(asking(body.clone()))
            .await
            .unwrap_err();
        let DomainError::Validation { field: named, .. } = &error else {
            panic!("{error}");
        };
        assert_eq!(named, field, "{body}");
    }
    assert!(fixture.fetcher.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn what_a_selector_did_not_find_is_told_beside_the_content() {
    let fixture = fixture(Ok((200, ARTICLE)), false);
    let read = reading(
        &fixture,
        asking(json!({
            "select": { "fields": { "title": "h1", "price": ".price", "tags": [".tag"] } }
        })),
    )
    .await;
    let content = serde_json::to_value(read.content.unwrap()).unwrap();
    assert_eq!(
        content["fields"],
        json!({ "title": "An article", "price": null, "tags": [] })
    );
    assert_eq!(
        serde_json::to_value(&read.notes).unwrap(),
        json!([
            { "option": "select.fields.price", "code": "no_match" },
            { "option": "select.fields.tags", "code": "no_match" },
        ])
    );
}

#[tokio::test]
async fn the_answer_has_the_keys_that_were_selected() {
    for (body, parts) in [
        (json!({}), vec!["markdown", "metadata"]),
        (
            json!({ "page": {}, "select": {} }),
            vec!["markdown", "metadata"],
        ),
        (
            json!({ "scope": { "include": "article" } }),
            vec!["markdown", "metadata"],
        ),
        (
            json!({ "select": { "text": true, "matches": { "query": "readable" } } }),
            vec!["matches", "text"],
        ),
        (
            json!({ "select": {
                "links": true, "screenshot": { "full_page": true }, "network": true,
                "matches": { "query": "browser" }, "fields": { "title": "h1" }
            } }),
            vec!["fields", "links", "matches", "network", "screenshot"],
        ),
    ] {
        let fixture = fixture(Ok((200, ARTICLE)), true);
        let content = reading(&fixture, asking(body.clone()))
            .await
            .content
            .unwrap();
        let content = serde_json::to_value(content).unwrap();
        let mut given: Vec<&String> = content.as_object().unwrap().keys().collect();
        given.sort();
        assert_eq!(given, parts, "{body}");
    }
}

#[tokio::test]
async fn a_long_part_is_read_to_its_end_following_the_next_offset() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let read = async |text: serde_json::Value| {
        reading(&fixture, asking(json!({ "select": { "text": text } }))).await
    };
    let whole = read(json!(true)).await;
    assert!(whole.notes.is_empty());
    let mut pieces = String::new();
    let mut offset = Some(0);
    while let Some(from) = offset {
        let piece = read(json!({ "max_chars": 100, "offset": from })).await;
        offset = piece.notes[0].next_offset;
        pieces.push_str(&piece.content.unwrap().text.unwrap());
        assert!(offset.is_none_or(|next| next > from));
    }
    assert_eq!(Some(pieces), whole.content.unwrap().text);
}

#[tokio::test]
async fn reads_are_paged_without_an_empty_last_page() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    for part in ["text", "markdown", "html", "links"] {
        reading(&fixture, command(&[part], None)).await;
    }
    let list = |cursor, limit| {
        fixture.application.list_reads.execute(ListReadsQuery {
            caller: caller(&[Capability::Read]),
            cursor,
            limit: Some(limit),
            should_include_every_key: false,
        })
    };
    let first = list(None, 2).await.unwrap();
    let second = list(first.next_cursor.clone(), 2).await.unwrap();
    assert_eq!((first.items.len(), second.items.len()), (2, 2));
    assert!(first.next_cursor.is_some() && second.next_cursor.is_none());
    for limit in [0, 201] {
        assert!(list(None, limit).await.unwrap_err().is_about("limit"));
    }
}

#[tokio::test]
async fn a_crawl_that_asks_only_for_http_facts_or_files_still_follows_links() {
    let page = "<html><body><p>Links</p><a href=\"/a\">A</a></body></html>";
    for part in ["http", "file"] {
        let fixture = fixture(Ok((200, page)), false);
        let request = serde_json::from_value(json!({
            "reads": [{ "url": "https://example.com/start", "select": { part: true } }],
            "follow": { "max_pages": 2 }
        }))
        .unwrap();
        let crawl = fixture
            .application
            .read_pages
            .execute(caller(&[Capability::Read]), request)
            .await
            .unwrap();
        assert_eq!(crawl.reads.len(), 2, "{part}");
    }
}

async fn reading(fixture: &Fixture, command: ReadPageCommand) -> ReadDto {
    fixture
        .application
        .read_page
        .execute(command)
        .await
        .unwrap()
}

fn as_key(key: u128, capabilities: &[Capability], command: ReadPageCommand) -> ReadPageCommand {
    ReadPageCommand {
        caller: Caller::new(
            KeyId::new(Uuid::from_u128(key)),
            "agents".to_owned(),
            capabilities.iter().copied().collect(),
            BTreeSet::new(),
        ),
        ..command
    }
}

#[tokio::test]
async fn a_key_without_the_render_permission_never_gets_what_a_browser_read() {
    let fixture = Scene {
        whole: Ok((200, SHELL)),
        reuse: Reuse::Anyone,
        ..Scene::default()
    }
    .staged();
    let renders = [Capability::Read, Capability::Render];
    let rendered = reading(&fixture, as_key(1, &renders, command(&["markdown"], None))).await;
    assert_eq!(rendered.via.as_deref(), Some("browser:scripted"));
    for key in [1, 2] {
        let plain = reading(
            &fixture,
            as_key(key, &[Capability::Read], command(&["markdown"], None)),
        )
        .await;
        assert_eq!(plain.via.as_deref(), Some("fetch"));
    }
    assert_eq!(fixture.renderer.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn what_a_site_sent_to_one_key_is_not_reused_for_another() {
    for (reuse, for_the_same_key, for_another_key) in [
        (Reuse::Anyone, true, true),
        (Reuse::SameCaller, true, false),
        (Reuse::Nobody, false, false),
    ] {
        let fixture = Scene {
            reuse,
            ..Scene::default()
        }
        .staged();
        let ask = |key| as_key(key, &[Capability::Read], command(&["text"], None));
        assert!(!reading(&fixture, ask(1)).await.cached);
        assert_eq!(
            reading(&fixture, ask(1)).await.cached,
            for_the_same_key,
            "{reuse:?}"
        );
        assert_eq!(
            reading(&fixture, ask(2)).await.cached,
            for_another_key,
            "{reuse:?}"
        );
    }
}

#[tokio::test]
async fn a_smaller_byte_limit_is_not_answered_from_a_larger_read() {
    let fixture = Scene::default().staged();
    reading(&fixture, command(&["text"], Some(false))).await;
    let mut smaller = command(&["text"], Some(false));
    smaller.request.limits.max_bytes = Some(2_000);
    assert!(!reading(&fixture, smaller).await.cached);
}

#[tokio::test]
async fn an_age_longer_than_time_itself_takes_any_stored_answer() {
    let fixture = Scene::default().staged();
    reading(&fixture, command(&["text"], None)).await;
    let mut ancient = command(&["text"], None);
    ancient.request.limits.max_age_seconds = Some(u64::MAX);
    assert!(reading(&fixture, ancient).await.cached);
}

#[tokio::test]
async fn a_description_never_replaces_the_page_of_a_scripted_route() {
    let fixture = Scene {
        site_resolvers: vec![described("A description")],
        ..Scene::default()
    }
    .staged();
    let mut routed = command(&["metadata"], None);
    routed.request.url = "https://example.com/#/products/123".to_owned();
    let read = reading(&fixture, routed).await;
    assert_eq!(read.via.as_deref(), Some("browser:scripted"));
    assert_eq!(read.url, "https://example.com/#/products/123");
    assert_eq!(
        steps(&read),
        [
            pair("site:describing", "insufficient"),
            pair("browser:scripted", "answered")
        ]
    );
    let metadata = read.content.unwrap().metadata.unwrap();
    assert_eq!(metadata.title.as_deref(), Some("App"));
    assert_eq!(metadata.author.as_deref(), Some("The channel"));
    assert!(fixture.fetcher.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_route_in_the_fragment_is_read_with_a_browser() {
    let fixture = Scene::default().staged();
    let mut routed = command(&["text"], None);
    routed.request.url = "https://example.com/#/products/123".to_owned();
    let read = reading(&fixture, routed).await;
    assert_eq!(read.via.as_deref(), Some("browser:scripted"));
    assert_eq!(read.url, "https://example.com/#/products/123");
    assert!(fixture.fetcher.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_missing_field_is_looked_for_in_the_browser_unless_it_is_optional() {
    let fixture = Scene {
        whole: Ok((200, SCRIPTED_ARTICLE)),
        ..Scene::default()
    }
    .staged();
    let needed = reading(
        &fixture,
        asking(json!({ "select": { "fields": { "price": ".price" } } })),
    )
    .await;
    assert_eq!(needed.via.as_deref(), Some("browser:scripted"));
    let optional = reading(
        &fixture,
        asking(json!({ "select": { "fields": {
            "title": "h1",
            "price": { "selector": ".price", "optional": true }
        } } })),
    )
    .await;
    assert_eq!(optional.via.as_deref(), Some("fetch"));
    assert!(optional.notes.is_empty());
    let content = optional.content.unwrap();
    assert_eq!(content.fields.unwrap()["price"], serde_json::Value::Null);
}

#[tokio::test]
async fn a_rendered_page_cut_short_says_so() {
    let fixture = Scene {
        is_truncated: true,
        ..Scene::default()
    }
    .staged();
    let read = reading(&fixture, command(&["text"], Some(true))).await;
    assert_eq!(
        serde_json::to_value(&read.notes).unwrap(),
        json!([{ "option": "page", "code": "page_cut" }])
    );
}

#[tokio::test]
async fn a_damaged_answer_is_an_error_and_never_looks_like_an_absent_one() {
    let fixture = Scene::default().staged();
    let read = reading(&fixture, command(&["text"], None)).await;
    fixture.bodies.damage_every_body();
    let opened = fixture
        .application
        .get_read
        .execute(GetReadQuery {
            caller: caller(&[Capability::Read]),
            read_id: read.id,
            snapshot: SnapshotQuery::default(),
        })
        .await;
    assert_eq!(opened.unwrap_err().code(), ErrorCode::Unavailable);
    let again = reading(&fixture, command(&["text"], None)).await;
    assert!(!again.cached);
}

#[tokio::test(start_paused = true)]
async fn the_time_limit_covers_every_step_together() {
    let fixture = Scene {
        whole: Ok((200, SHELL)),
        takes: Duration::from_millis(900),
        rendering_takes: Duration::from_millis(900),
        ..Scene::default()
    }
    .staged();
    let mut hurried = command(&["text"], None);
    hurried.request.limits.timeout_ms = Some(1_500);
    let started = tokio::time::Instant::now();
    let read = reading(&fixture, hurried).await;
    assert!(started.elapsed() <= Duration::from_millis(1_600));
    assert!(read.ok);
    assert_eq!(read.via.as_deref(), Some("fetch"));
    assert_eq!(steps(&read)[1], pair("browser:scripted", "failed"));
    let retry = reading(&fixture, command(&["text"], None)).await;
    assert!(!retry.cached);
    assert_eq!(retry.via.as_deref(), Some("browser:scripted"));
}

#[tokio::test]
async fn reads_at_the_same_time_never_spend_more_than_the_budget() {
    let fixture = Scene {
        budget: Some(1),
        takes: Duration::from_millis(50),
        ..Scene::default()
    }
    .staged();
    let ask = || {
        fixture.application.read_page.execute(as_key(
            1,
            &[Capability::Read],
            command(&["text"], Some(false)),
        ))
    };
    let (first, second, third) = tokio::join!(ask(), ask(), ask());
    let refused = [first, second, third]
        .into_iter()
        .filter_map(Result::err)
        .map(|error| error.code())
        .collect::<Vec<_>>();
    assert_eq!(refused, [ErrorCode::Limited, ErrorCode::Limited]);
    assert_eq!(fixture.fetcher.requests.lock().unwrap().len(), 1);
    assert_eq!(fixture.budget.spent(), Cost::new(1));
}

#[tokio::test]
async fn what_a_read_did_not_use_returns_to_the_budget() {
    let fixture = Scene {
        budget: Some(100),
        ..Scene::default()
    }
    .staged();
    let read = reading(&fixture, command(&["text"], None)).await;
    assert_eq!(read.cost, 1);
    assert_eq!(fixture.budget.spent(), Cost::new(1));
}

#[tokio::test]
async fn a_read_nobody_waits_for_still_pays_for_what_it_did() {
    let fixture = Scene {
        budget: Some(100),
        takes: Duration::from_secs(60),
        ..Scene::default()
    }
    .staged();
    let abandoned = fixture
        .application
        .read_page
        .execute(command(&["text"], None));
    let waited = tokio::time::timeout(Duration::from_millis(100), abandoned).await;
    assert!(waited.is_err());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fixture.budget.spent(), Cost::new(1));
}

#[tokio::test]
async fn a_crawl_reads_every_page_from_the_origin_it_started_at() {
    let fixture = Scene {
        whole: Ok((
            200,
            "<html><body><p>Links</p><a href=\"https://other.example/a\">Other</a></body></html>",
        )),
        can_render: false,
        ..Scene::default()
    }
    .staged();
    let request = serde_json::from_value(json!({
        "reads": [{ "url": "https://example.com/start", "request": { "headers": { "X-Api-Key": "secret" } } }],
        "follow": { "other_sites": true, "max_pages": 2 }
    }))
    .unwrap();
    let crawl = fixture
        .application
        .read_pages
        .execute(caller(&[Capability::Read]), request)
        .await
        .unwrap();
    assert_eq!(crawl.reads.len(), 2);
    let requests = fixture.fetcher.requests.lock().unwrap();
    assert_eq!(requests[1].address.as_str(), "https://other.example/a");
    for request in requests.iter() {
        assert!(
            !request
                .scope
                .is_home(&WebAddress::new("https://other.example/a").unwrap())
        );
        assert!(
            request
                .scope
                .is_home(&WebAddress::new("https://example.com/").unwrap())
        );
    }
}

#[tokio::test]
async fn a_browser_is_opened_once_for_a_page_that_needs_it_and_never_for_one_that_does_not() {
    let menu = "<li>A long menu entry that says nothing about the page itself</li>".repeat(20);
    let hollow: &'static str = format!(
        "<html><head><title>Shop</title></head><body><nav>{menu}</nav><main></main><script src=\"/app.js\"></script></body></html>"
    )
    .leak();
    let legitimately_empty: &'static str = format!(
        "<html><head><title>Shop</title></head><body><nav>{menu}</nav><main></main></body></html>"
    )
    .leak();
    let missing = json!({ "fields": { "price": ".price" } });
    let optional = json!({ "fields": { "price": { "selector": ".price", "optional": true } } });
    for (page, select, opened, reason) in [
        (ARTICLE, json!({ "markdown": true }), 0, None),
        (SCRIPTED_ARTICLE, json!({ "markdown": true }), 0, None),
        (SCRIPTED_ARTICLE, optional, 0, None),
        (ARTICLE, missing.clone(), 0, None),
        (legitimately_empty, json!({ "markdown": true }), 0, None),
        (hollow, json!({ "data": true }), 0, None),
        (hollow, json!({ "markdown": true }), 1, Some("missing_text")),
        (SHELL, json!({ "markdown": true }), 1, Some("missing_text")),
        (SCRIPTED_ARTICLE, missing, 1, Some("missing_selection")),
    ] {
        let fixture = fixture(Ok((200, page)), true);
        let read = reading(&fixture, asking(json!({ "select": select }))).await;
        assert_eq!(
            fixture.renderer.requests.lock().unwrap().len(),
            opened,
            "{select} of {page}"
        );
        assert_eq!(fixture.fetcher.requests.lock().unwrap().len(), 1);
        assert_eq!(read.cost, 1 + 5 * opened as u64, "{select} of {page}");
        let told = serde_json::to_value(&read.trace[0]).unwrap();
        assert_eq!(
            told.get("reason").and_then(|reason| reason.as_str()),
            reason,
            "{told}"
        );
    }
}

#[tokio::test]
async fn a_body_a_later_read_uses_again_outlives_the_first_read() {
    let fixture = Scene {
        reuse: Reuse::Nobody,
        ..Scene::default()
    }
    .staged();
    reading(&fixture, command(&["text"], Some(false))).await;
    fixture.clock.advance(TimeDelta::days(20));
    let later = reading(&fixture, command(&["text"], Some(false))).await;
    fixture.clock.advance(TimeDelta::days(11));
    assert_eq!(fixture.application.expire_reads.execute().await.unwrap(), 1);
    let kept = fixture
        .application
        .get_read
        .execute(GetReadQuery {
            caller: caller(&[Capability::Read]),
            read_id: later.id,
            snapshot: SnapshotQuery::default(),
        })
        .await
        .unwrap();
    assert!(kept.content.is_some());
}

#[tokio::test]
async fn an_area_that_scripts_still_have_to_fill_is_read_with_a_browser() {
    let prose = "<p>A sentence that says something about the shop and its history.</p>".repeat(8);
    let page = |area: &str, script: &str| -> &'static str {
        format!("<html><head><title>Shop</title></head><body>{prose}{area}{script}</body></html>")
            .leak()
    };
    let script = "<script src=\"/app.js\"></script>";
    let markdown = json!({ "markdown": true });
    let optional = json!({ "fields": { "price": { "selector": ".price", "optional": true } } });
    for (area, script, select, opened) in [
        ("<div id=\"stock\"></div>", script, &markdown, 1),
        ("<div id=\"stock\">Loading...</div>", script, &markdown, 1),
        (
            "<div id=\"stock\">Loading...</div>",
            script,
            &json!({"fields":{"stock":"#stock"}}),
            1,
        ),
        (
            "<div id=\"stock\">Loading...</div>",
            script,
            &json!({"fields":{"stock":{"selector":"#stock","as":"number"}}}),
            1,
        ),
        (
            "<div id=\"stock\">0</div>",
            script,
            &json!({"fields":{"stock":"#stock"}}),
            0,
        ),
        (
            "<div id=\"stock\">Loading the products of this shop</div>",
            script,
            &markdown,
            1,
        ),
        (
            "<div id=\"stock\" aria-busy=\"true\">One moment</div>",
            script,
            &markdown,
            1,
        ),
        (
            "<div id=\"stock\">Buscando productos…</div>",
            script,
            &markdown,
            1,
        ),
        ("<div id=\"stock\">$ 19</div>", script, &markdown, 0),
        (
            "<div id=\"stock\"><img src=\"a.png\"></div>",
            script,
            &markdown,
            0,
        ),
        ("<div id=\"stock\"></div>", script, &optional, 0),
        ("<div id=\"stock\"></div>", "", &markdown, 0),
        ("<div id=\"stock\">Loading...</div>", "", &markdown, 0),
    ] {
        let fixture = fixture(Ok((200, page(area, script))), true);
        let read = reading(
            &fixture,
            asking(json!({ "scope": { "include": "#stock" }, "select": select })),
        )
        .await;
        let requests = fixture.renderer.requests.lock().unwrap().len();
        assert_eq!(requests, opened, "{area} {script} {select}: {read:?}");
    }
    let whole = page("<main>Loading the products of this shop...</main>", script);
    let fixture = fixture(Ok((200, whole)), true);
    reading(&fixture, asking(json!({ "select": markdown }))).await;
    assert_eq!(fixture.renderer.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_selector_no_page_can_use_is_refused_before_anything_is_opened() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    for (page, field) in [
        (json!({ "wait_for": "[" }), "page.wait_for"),
        (
            json!({ "actions": [
                { "do": "click", "selector": "#buy" },
                { "do": "click", "selector": "div:foo((" }
            ] }),
            "page.actions[1].selector",
        ),
    ] {
        let error = fixture
            .application
            .read_page
            .execute(asking(json!({ "page": page })))
            .await
            .unwrap_err();
        assert!(error.is_about(field), "{error}");
    }
    assert!(fixture.renderer.requests.lock().unwrap().is_empty());
    assert!(fixture.fetcher.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_group_keeps_its_context_and_element_collections_keep_their_shape() {
    const PAGE: &str = "<nav><a href='/topic'>Topic</a><script src='/main.js'></script></nav><a href='/outside'>Other</a>";
    let fixture = fixture(Ok((200, PAGE)), false);
    let read = reading(&fixture,asking(json!({"select":{"fields":{
        "menu":{"fields":{"first":"nav a", "links":{"selector":"nav","as":"links"},"assets":{"selector":"nav","as":"assets"}}},
        "item":{"selector":"nav","fields":{"group":{"fields":{"href":"a@href"}}}}
    }}}))).await;
    let fields = read.content.unwrap().fields.unwrap();
    assert_eq!(fields["menu"]["links"].as_array().unwrap().len(), 1);
    assert_eq!(fields["menu"]["links"][0]["text"], "Topic");
    assert_eq!(
        fields["menu"]["assets"][0]["url"],
        "https://example.com/main.js"
    );
    assert_eq!(fields["item"]["group"]["href"], "https://example.com/topic");
}

#[tokio::test]
async fn separate_regions_and_field_limits_do_not_change_their_siblings() {
    const PAGE: &str = "<nav><a href='/a'>News</a></nav><article><b>🌏βγ</b><aside>extra</aside></article><footer>footer</footer>";
    let fixture = fixture(Ok((200, PAGE)), true);
    let read = reading(
        &fixture,
        asking(json!({"scope":{"exclude":"footer"},"select":{
            "markdown":{"include":"article","exclude":"aside"},"text":{"include":"nav"},"html":true,
            "links":{"include":"nav"},"matches":{"include":"article","query":"extra"},
            "fields":{"short":{"selector":"b","max_chars":2},"full":"b"}
        }})),
    )
    .await;
    let content = serde_json::to_value(read.content.unwrap()).unwrap();
    assert_eq!(content["fields"], json!({"short":"🌏β","full":"🌏βγ"}));
    assert!(
        read.notes
            .iter()
            .any(|n| n.option == "select.fields.short" && n.code == ReadNoteCode::Cut)
    );
    assert_eq!(content["text"], "News");
    assert_eq!(content["links"].as_array().unwrap().len(), 1);
    assert!(!content["markdown"].as_str().unwrap().contains("extra"));
    assert!(content["html"].as_str().unwrap().contains("extra"));
    assert!(!content["html"].as_str().unwrap().contains("footer"));
    assert!(!content["matches"].as_array().unwrap().is_empty());
    assert_eq!(fixture.fetcher.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_sign_in_page_in_the_place_of_the_content_is_told_in_a_note() {
    const SIGN_IN: &str = "<html><head><title>Shop</title></head><body><h1>Sign in</h1>\
        <form><input name=\"user\"><input type=\"password\"></form></body></html>";
    let fixture = fixture(Ok((200, SIGN_IN)), false);
    let read = reading(&fixture, asking(json!({ "select": { "text": true } }))).await;
    assert!(read.ok);
    assert_eq!(
        serde_json::to_value(&read.notes).unwrap(),
        json!([{ "option": "page", "code": "gated" }])
    );
    let mut wanted = asking(json!({ "select": { "text": true } }));
    wanted.request.url = "https://example.com/login".to_owned();
    assert!(reading(&fixture, wanted).await.notes.is_empty());
}

#[tokio::test]
async fn a_batch_starts_no_read_once_it_holds_as_much_as_it_may_return() {
    let fixture = Scene {
        settings: ReadSettings {
            max_batch_bytes: 100,
            ..ReadSettings::default()
        },
        ..Scene::default()
    }
    .staged();
    let read = json!({ "url": "https://example.com/a", "select": { "text": true } });
    let batch = fixture
        .application
        .read_pages
        .execute(
            caller(&[Capability::Read]),
            serde_json::from_value(json!({ "reads": vec![read; 9] })).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(batch.reads.len(), 9);
    assert!(!batch.reads[0].ok);
    assert!(batch.reads[0].id.is_some());
    assert_eq!(batch.reads[0].cost, 1);
    assert!(batch.reads.iter().all(|read| read.content.is_none()));
    assert_eq!(
        batch.reads[0].failure.as_ref().unwrap().code,
        FailureCodeDto::TooLarge
    );
    let last = batch.reads[8].failure.as_ref().unwrap();
    assert_eq!(last.code, FailureCodeDto::TooLarge);
    assert!(last.detail.contains("before this read started"), "{last:?}");
}

#[tokio::test]
async fn a_crawl_stops_once_it_holds_as_much_as_it_may_return() {
    let fixture = Scene {
        whole: Ok((
            200,
            "<html><body><p>Links</p><a href=\"/a\">A</a><a href=\"/b\">B</a></body></html>",
        )),
        can_render: false,
        settings: ReadSettings {
            max_batch_bytes: 1,
            ..ReadSettings::default()
        },
        ..Scene::default()
    }
    .staged();
    let request = json!({ "reads": [{ "url": "https://example.com/start" }], "follow": true });
    let crawl = fixture
        .application
        .read_pages
        .execute(
            caller(&[Capability::Read]),
            serde_json::from_value(request).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(crawl.reads.len(), 1);
    assert!(crawl.reads[0].content.is_none());
    assert!(crawl.reads[0].id.is_some());
    assert_eq!(
        crawl.reads[0].failure.as_ref().unwrap().code,
        FailureCodeDto::TooLarge
    );
    assert_eq!(
        serde_json::to_value(crawl.follow.unwrap()).unwrap(),
        json!({ "stopped": "max_bytes", "unread_links": 2 })
    );
}

#[tokio::test]
async fn a_local_selector_cannot_find_descendants_of_a_removed_subtree() {
    const PAGE: &str = "<main><a href='/other'>Unrelated</a><script src='/other.js'></script></main><aside><div class='wanted'>Removed</div></aside>";
    for scope in [json!({"include":"main"}), json!({"exclude":"aside"})] {
        let fixture = fixture(Ok((200, PAGE)), false);
        let read = reading(&fixture, asking(json!({"scope":scope,"select":{
            "text":{"include":".wanted"},"html":{"include":".wanted"},"markdown":{"include":".wanted"},
            "links":{"include":".wanted"},"assets":{"include":".wanted"},"matches":{"include":".wanted","query":"Unrelated"}
        }}))).await;
        let content = serde_json::to_value(read.content.unwrap()).unwrap();
        for part in ["text", "html", "markdown", "links", "assets", "matches"] {
            let empty = if matches!(part, "links" | "assets" | "matches") {
                json!([])
            } else {
                json!("")
            };
            assert_eq!(content[part], empty, "{scope} {part}");
            assert!(
                read.notes
                    .iter()
                    .any(|note| note.option == format!("select.{part}.include")
                        && note.code == ReadNoteCode::NoMatch),
                "{scope} {part}: {:?}",
                read.notes
            );
        }
    }
}

#[tokio::test]
async fn ancestors_help_match_the_included_roots_but_are_not_results() {
    const PAGE: &str = "<section data-id='outside'><a href='/outer'><span data-id='one'>First</span></a><span data-id='two'>Second</span></section>";
    let fixture = fixture(Ok((200, PAGE)), false);
    let read = reading(
        &fixture,
        asking(json!({"scope":{"include":"span"},"select":{
            "html":{"include":"section"},"text":{"include":"section a span"},"links":true,
            "fields":{"outside":"section@data-id","ids":["section span@data-id"],"first":"@data-id"}
        }})),
    )
    .await;
    let content = serde_json::to_value(read.content.unwrap()).unwrap();
    assert_eq!(content["html"], "");
    assert_eq!(content["text"], "First");
    assert_eq!(content["links"], json!([]));
    assert_eq!(
        content["fields"],
        json!({"outside":null,"ids":["one","two"],"first":"one"})
    );
}

#[tokio::test]
async fn a_loading_note_describes_the_final_page_not_an_earlier_attempt() {
    const WAITING: &str = "<main>Loading...</main><script src='/app.js'></script>";
    for (rendered, is_waiting) in [(WAITING, true), ("<main>Loading dock hours</main>", false)] {
        let fixture = Scene {
            whole: Ok((200, WAITING)),
            rendered,
            ..Scene::default()
        }
        .staged();
        let read = reading(
            &fixture,
            asking(json!({"scope":{"include":"main"},"select":{"text":true,"markdown":true}})),
        )
        .await;
        assert!(read.ok);
        assert_eq!(fixture.renderer.requests.lock().unwrap().len(), 1);
        for part in ["select.text", "select.markdown"] {
            assert_eq!(
                read.notes
                    .iter()
                    .any(|note| note.option == part && note.code == ReadNoteCode::Placeholder),
                is_waiting,
                "{read:?}"
            );
        }
    }
}

#[tokio::test]
async fn loading_notes_belong_only_to_the_outputs_still_waiting() {
    const PAGE: &str =
        "<h1>Loading dock hours</h1><b>Loading...</b><script src='/app.js'></script>";
    for page in [json!({}), json!({"render":false})] {
        let fixture = fixture(Ok((200, PAGE)), false);
        let read = reading(
            &fixture,
            asking(json!({"page":page,"select":{
                "text":{"include":"b"},"markdown":{"include":"h1"},"fields":{"title":"h1"}
            }})),
        )
        .await;
        let content = read.content.unwrap();
        assert_eq!(content.text.as_deref(), Some("Loading..."));
        assert_eq!(content.fields.unwrap()["title"], "Loading dock hours");
        assert_eq!(
            serde_json::to_value(read.notes).unwrap(),
            json!([{"option":"select.text","code":"placeholder"}])
        );
    }
}

#[tokio::test]
async fn a_part_keeps_the_markup_of_the_shared_scope_however_it_is_narrowed() {
    const PAGE: &str = "<html><head><title>T</title></head><body><main><p>Hi</p><i class='ad'>ad</i></main>\
        <main><p>Bye</p></main><footer>f</footer></body></html>";
    let html = async |ask: serde_json::Value| {
        let fixture = fixture(Ok((200, PAGE)), false);
        reading(&fixture, asking(ask)).await.content.unwrap().html
    };
    let together =
        html(json!({"scope":{"include":"main","exclude":".ad"},"select":{"html":true}})).await;
    assert_eq!(
        together.as_deref(),
        Some("<main><p>Hi</p></main>\n<main><p>Bye</p></main>")
    );
    for ask in [
        json!({"scope":{"include":"main"},"select":{"html":{"exclude":".ad"}}}),
        json!({"scope":{"exclude":".ad"},"select":{"html":{"include":"main"}}}),
        json!({"select":{"html":{"include":"main","exclude":".ad"}}}),
    ] {
        assert_eq!(html(ask.clone()).await, together, "{ask}");
    }
    let nothing = html(json!({"scope":{"include":"aside"},"select":{"html":{"exclude":".ad"}}}));
    assert_eq!(nothing.await.as_deref(), Some(""));
}

#[tokio::test]
async fn a_field_that_still_shows_a_loading_text_is_told_in_a_note() {
    let prose = "<p>A sentence that says something about the shop.</p>".repeat(20);
    let page: &str = Box::leak(
        format!("<h1>Shop</h1><script src='/a.js'></script><b>Loading...</b><i>A headline cut short...</i>{prose}").into_boxed_str(),
    );
    let read = async |field: serde_json::Value, has_browser: bool| {
        let fixture = fixture(Ok((200, page)), has_browser);
        reading(
            &fixture,
            asking(json!({"select":{"fields":{"value":field}}})),
        )
        .await
    };
    let told = json!([{ "option": "select.fields.value", "code": "placeholder" }]);
    for field in [
        json!("b"),
        json!({"selector":"b","optional":true}),
        json!({"selector":"b","as":"html"}),
        json!({"selector":"b","as":"markdown"}),
    ] {
        let read = read(field.clone(), false).await;
        assert!(read.ok);
        assert_eq!(serde_json::to_value(&read.notes).unwrap(), told, "{field}");
    }
    let headline = read(json!("i"), true).await;
    assert_eq!(headline.cost, 1);
    assert!(headline.notes.is_empty());
}

#[tokio::test]
async fn links_and_assets_have_one_shape_as_a_part_and_as_a_field() {
    const PAGE: &str =
        "<nav><a href='/a' rel='next nofollow'>News</a><script src='/a.js'></script></nav>";
    let fixture = fixture(Ok((200, PAGE)), false);
    let read = reading(
        &fixture,
        asking(json!({"select":{"links":true,"assets":true,"fields":{
            "links":{"selector":"nav","as":"links"},"assets":{"selector":"nav","as":"assets"}
        }}})),
    )
    .await;
    let content = serde_json::to_value(read.content.unwrap()).unwrap();
    assert_eq!(content["links"][0]["same_site"], true);
    assert_eq!(content["fields"]["links"], content["links"]);
    assert_eq!(content["fields"]["assets"], content["assets"]);
}

#[tokio::test]
async fn a_field_that_names_what_is_loading_is_looked_for_with_a_browser() {
    let prose = "<p>A sentence that says something about the shop.</p>".repeat(20);
    for (value, renders) in [
        ("Loading price...", 1),
        ("Cargando precio…", 1),
        ("Loading dock hours", 0),
    ] {
        let page: &str = Box::leak(
            format!("<script src='/app.js'></script><b>{value}</b>{prose}").into_boxed_str(),
        );
        let fixture = Scene {
            whole: Ok((200, page)),
            rendered: page,
            ..Scene::default()
        }
        .staged();
        let read = reading(&fixture, asking(json!({"select":{"fields":{"price":"b"}}}))).await;
        assert_eq!(
            fixture.renderer.requests.lock().unwrap().len(),
            renders,
            "{value}"
        );
        assert_eq!(read.content.unwrap().fields.unwrap()["price"], value);
        let is_doubted = read
            .notes
            .iter()
            .any(|note| note.code == ReadNoteCode::Placeholder);
        assert_eq!(is_doubted, renders == 1, "{value}");
    }
}
