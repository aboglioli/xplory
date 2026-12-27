use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::TimeDelta;
use uuid::Uuid;
use xplory_address::WebAddress;

use crate::access::contract::{Budget, Caller, Capability, Cost, KeyId};
use crate::access::infrastructure::MemoryBudgetKeeper;
use crate::browsing::contract::{BlockedResource, PageAction, Viewport};
use crate::event_log::MemoryEventLog;
use crate::kernel::{DomainError, ErrorCode, MemoryClock, UuidV7IdGenerator};
use crate::reading::domain::{
    DocumentExtent, DocumentFetcher, DocumentRequest, FailureCode, FetchedDocument, MetadataSource,
    NetworkExchange, OpenPageSnapshot, PageMetadata, PageRenderer, ReadFailure, RenderRequest,
    RenderedPage, Reuse, SiteMetadataResolver, Sourced,
};
use crate::reading::infrastructure::{
    DisabledProgramReader, EncodingDocumentDecoder, HtmlDocumentExtractor, MemoryBodyStore,
    MemoryOpenPageReader, MemoryReadRecordRepository, Sha256RequestFingerprinter,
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
    takes: Duration,
    requests: Mutex<Vec<RenderRequest>>,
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
impl PageRenderer for ScriptedRenderer {
    fn can_render(&self) -> bool {
        self.is_available
    }

    fn name(&self) -> Option<String> {
        self.is_available.then(|| "scripted".to_owned())
    }

    async fn render(
        &self,
        request: &RenderRequest,
    ) -> std::result::Result<RenderedPage, ReadFailure> {
        self.requests.lock().unwrap().push(request.clone());
        tokio::time::sleep(self.takes).await;
        if !self.is_available {
            return Err(ReadFailure::new(
                FailureCode::RenderUnavailable,
                "no browser is configured",
            ));
        }
        if self.status == 0 {
            return Err(ReadFailure::new(
                FailureCode::Unreachable,
                "the page could not be loaded",
            ));
        }
        Ok(RenderedPage {
            final_address: request.address.clone(),
            status: self.status,
            headers: vec![
                ("content-type".to_owned(), "text/html".to_owned()),
                ("set-cookie".to_owned(), "sid=1".to_owned()),
            ],
            redirects: 1,
            content: self.page.to_owned(),
            is_truncated: self.is_truncated,
            reuse: Reuse::SameCaller,
            screenshot: request
                .should_capture_screenshot
                .then(|| Bytes::from_static(b"png")),
            network: None,
            captured: (!request.captures.is_empty()).then(|| {
                vec![NetworkExchange {
                    address: "https://example.com/api/items".to_owned(),
                    method: "GET".to_owned(),
                    status: Some(200),
                    resource_kind: "fetch".to_owned(),
                    content_type: Some("application/json".to_owned()),
                    body: Some(r#"{"items":[1]}"#.to_owned()),
                    is_truncated: false,
                }]
            }),
            accessibility: None,
            elapsed: Duration::from_millis(900),
        })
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
    rendering_takes: Duration,
    site_resolvers: Vec<Arc<dyn SiteMetadataResolver>>,
    budget: Option<u64>,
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
            rendering_takes: Duration::ZERO,
            site_resolvers: Vec::new(),
            budget: None,
        }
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
                fetcher: Arc::<ScriptedFetcher>::clone(&fetcher),
                decoder: Arc::new(EncodingDocumentDecoder),
                extractor: Arc::new(HtmlDocumentExtractor),
                renderer: Arc::<ScriptedRenderer>::clone(&renderer),
                programs: Arc::new(DisabledProgramReader),
                site_resolvers: self.site_resolvers,
                records: Arc::new(MemoryReadRecordRepository::new(Arc::clone(&events))),
                bodies: Arc::<MemoryBodyStore>::clone(&bodies),
                fingerprinter: Arc::new(Sha256RequestFingerprinter),
                open_pages: Arc::<MemoryOpenPageReader>::clone(&open_pages),
                ids: Arc::new(UuidV7IdGenerator),
                clock: Arc::<MemoryClock>::clone(&clock),
                budget: Budget::new(Arc::<MemoryBudgetKeeper>::clone(&budget)),
                settings: ReadSettings::default(),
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

fn command(want: &[&str], via: &str) -> ReadPageCommand {
    ReadPageCommand {
        caller: caller(&[Capability::Read, Capability::Render]),
        url: "https://example.com/article#section".to_owned(),
        want: want
            .iter()
            .map(|part| serde_json::from_value(serde_json::json!(part)).unwrap())
            .collect(),
        via: via.to_owned(),
        headers: Vec::new(),
        cookies: Vec::new(),
        timeout_ms: None,
        max_bytes: None,
        should_ignore_robots: false,
        include: None,
        exclude: None,
        should_keep_main_content_only: false,
        query: None,
        max_age_seconds: None,
        max_cost: None,
        max_chars: None,
        offset: 0,
        fields: None,
        trail: None,
        wait_for: None,
        actions: Vec::new(),
        viewport: None,
        profile: None,
        should_capture_full_page: false,
        should_inline_screenshot: false,
        blocked: Vec::new(),
        captures: Vec::new(),
        should_include_frames: false,
        proxy: None,
        home: None,
    }
}

#[tokio::test]
async fn a_readable_page_is_answered_over_http_and_recorded() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let read = fixture
        .application
        .read_page
        .execute(command(&["metadata", "markdown", "http"], "auto"))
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
        .execute(command(&["metadata"], "auto"))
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
        .execute(command(&["markdown"], "auto"))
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
        .execute(command(&["markdown"], "auto"))
        .await
        .unwrap();
    assert!(read.ok);
    assert_eq!(read.via.as_deref(), Some("fetch"));
    assert_eq!(read.trace[0].outcome, StepOutcomeDto::Insufficient);
}

#[tokio::test]
async fn a_budget_too_small_for_the_browser_keeps_the_http_answer() {
    let fixture = fixture(Ok((200, SHELL)), true);
    let mut limited = command(&["markdown"], "auto");
    limited.max_cost = Some(3);
    let read = fixture
        .application
        .read_page
        .execute(limited)
        .await
        .unwrap();
    assert_eq!(read.via.as_deref(), Some("fetch"));
    assert_eq!(read.cost, 1);
    assert_eq!(read.trace[1].outcome, StepOutcomeDto::Skipped);
    let mut too_small = command(&["screenshot"], "auto");
    too_small.max_cost = Some(3);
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
async fn an_http_error_falls_through_to_the_browser() {
    let fixture = fixture(Ok((403, "<html>denied</html>")), true);
    let read = fixture
        .application
        .read_page
        .execute(command(&["text"], "auto"))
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
        .execute(command(&["text"], "auto"))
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
        .execute(command(&["markdown"], "auto"))
        .await
        .unwrap();
    let second = fixture
        .application
        .read_page
        .execute(command(&["markdown"], "auto"))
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
        .execute(command(&["markdown"], "auto"))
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
        .execute(command(&["markdown"], "auto"))
        .await
        .unwrap();
    let other_parts = fixture
        .application
        .read_page
        .execute(command(&["text"], "auto"))
        .await
        .unwrap();
    assert!(!other_parts.cached);
    let mut fresh = command(&["markdown"], "auto");
    fresh.max_age_seconds = Some(0);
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
    let mut private = command(&["markdown", "http"], "fetch");
    private.headers = vec![("Authorization".to_owned(), "Bearer abc".to_owned())];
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
    let mut reader_only = command(&["screenshot"], "auto");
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
    let mut ignoring = command(&["text"], "auto");
    ignoring.should_ignore_robots = true;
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
    let mut searcher = command(&["text"], "auto");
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
    let mut bad_url = command(&["text"], "auto");
    bad_url.url = "ftp://example.com".to_owned();
    let mut bad_header = command(&["text"], "auto");
    bad_header.headers = vec![("Host".to_owned(), "evil".to_owned())];
    for (invalid, field) in [
        (bad_url, "url"),
        (command(&["text"], "teleport"), "via"),
        (command(&["text"], "partial"), "want"),
        (bad_header, "header"),
    ] {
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
async fn long_parts_are_cut_and_named_as_truncated() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let mut short = command(&["text", "markdown"], "fetch");
    short.max_chars = Some(40);
    let content = fixture
        .application
        .read_page
        .execute(short)
        .await
        .unwrap()
        .content
        .unwrap();
    let text = content.text.unwrap();
    assert_eq!(text.chars().count(), 40);
    let cut: Vec<WantedPart> = content.truncated.iter().map(|part| part.part).collect();
    assert_eq!(cut, [WantedPart::Text, WantedPart::Markdown]);
    assert_eq!(content.truncated[0].offset, 0);
    assert_eq!(content.truncated[0].returned_chars, 40);
    let total_chars = content.truncated[0].total_chars;
    assert!(total_chars > 40);

    let mut rest = command(&["text"], "fetch");
    rest.max_chars = Some(40);
    rest.offset = 40;
    let next = fixture
        .application
        .read_page
        .execute(rest)
        .await
        .unwrap()
        .content
        .unwrap();
    assert_ne!(next.text.unwrap(), text);
    assert_eq!(next.truncated[0].offset, 40);
    assert_eq!(content.truncated[0].next_offset, Some(40));
    assert_eq!(next.truncated[0].total_chars, total_chars);
}

#[tokio::test]
async fn a_screenshot_comes_from_the_browser_with_the_requested_options() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let mut shot = command(&["screenshot", "text"], "auto");
    shot.wait_for = Some("main".to_owned());
    shot.should_capture_full_page = true;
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
            kind: AttachmentKind::Screenshot,
            caller: shot.caller.clone(),
            read_id: read.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(image.media_type, "image/png");
    assert_eq!(image.bytes, b"png");
    shot.should_inline_screenshot = true;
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
    assert!(requests[0].should_capture_screenshot && requests[0].should_capture_full_page);
    assert_eq!(requests[0].wait_for.as_deref(), Some("main"));
    assert!(fixture.fetcher.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn history_shows_a_key_only_its_own_reads() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let read = fixture
        .application
        .read_page
        .execute(command(&["markdown"], "auto"))
        .await
        .unwrap();
    let own = fixture
        .application
        .get_read
        .execute(GetReadQuery {
            caller: caller(&[Capability::Read]),
            read_id: read.id.clone(),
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
        .execute(command(&["markdown"], "auto"))
        .await
        .unwrap();
    assert_eq!(fixture.application.expire_reads.execute().await.unwrap(), 0);
    fixture.clock.advance(TimeDelta::days(31));
    assert_eq!(fixture.application.expire_reads.execute().await.unwrap(), 1);
    assert!(fixture.bodies.is_empty());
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
            .execute(command(&["markdown"], "auto"))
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
            .execute(command(&["markdown"], "auto"))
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
        .execute(command(&["http"], "browser"))
        .await
        .unwrap();
    let response = open.content.unwrap().http.unwrap();
    assert_eq!(response.redirects, 1);
    assert!(response.headers.contains(&HeaderDto {
        name: "set-cookie".to_owned(),
        value: "sid=1".to_owned()
    }));

    let mut signed = command(&["http"], "browser");
    signed.cookies = vec![("session".to_owned(), "abc".to_owned())];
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
        .execute(command(&["markdown"], "auto"))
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
        .execute(command(&["markdown"], "browser"))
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
        .execute(command(&["markdown"], "auto"))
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
    let mut asking = command(&["metadata"], "auto");
    asking.query = Some("sufficiency rule".to_owned());
    let read = fixture.application.read_page.execute(asking).await.unwrap();
    let content = read.content.unwrap();
    let matches = content.matches.unwrap();
    assert!(!matches.is_empty());
    assert!(matches[0].contains("sufficiency rule"));
    assert!(content.text.is_none());
    assert_eq!(read.via.as_deref(), Some("fetch"));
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
        .execute(command(&["metadata"], "auto"))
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
        .execute(command(&["metadata", "markdown"], "auto"))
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
        .execute(command(&["metadata", "markdown"], "auto"))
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
            .execute(command(&["metadata"], "auto"))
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
fn a_request_is_grouped_and_an_option_outside_its_group_is_refused() {
    let request: ReadPageRequest = serde_json::from_str(
        r#"{"url":"https://example.com/","want":["text"],
            "request":{"headers":{"accept-language":"es"},"ignore_robots":true},
            "select":{"main_content":true,"query":"price","max_chars":50},
            "limits":{"max_age_seconds":0,"max_cost":9,"max_bytes":1000,"timeout_ms":2000}}"#,
    )
    .unwrap();
    let command = request.into_command(caller(&[Capability::Read]));
    assert_eq!(
        command.headers,
        [("accept-language".to_owned(), "es".to_owned())]
    );
    assert_eq!(command.timeout_ms, Some(2000));
    assert!(command.should_ignore_robots && command.should_keep_main_content_only);
    assert_eq!(
        (command.max_cost, command.max_bytes, command.max_chars),
        (Some(9), Some(1000), Some(50))
    );
    for flat in [
        r#"{"url":"https://example.com/","wait_for":"main"}"#,
        r#"{"url":"https://example.com/","include":"main"}"#,
        r#"{"url":"https://example.com/","page":{"headers":{}}}"#,
        r#"{"url":"https://example.com/","request":{"timeout_ms":5}}"#,
        r#"{"url":"https://example.com/","want":["fields"]}"#,
        r#"{"url":"https://example.com/","want":["matches"]}"#,
        r#"{"url":"https://example.com/","select":{"include":["main"]}}"#,
    ] {
        assert!(
            serde_json::from_str::<ReadPageRequest>(flat).is_err(),
            "{flat}"
        );
    }
}

#[tokio::test]
async fn anything_that_needs_a_live_page_goes_straight_to_the_browser() {
    for prepare in [
        (|command: &mut ReadPageCommand| command.wait_for = Some("main".to_owned()))
            as fn(&mut ReadPageCommand),
        |command| command.should_include_frames = true,
        |command| {
            command.viewport = Some(Viewport {
                width: 390,
                height: 844,
            })
        },
        |command| command.actions = vec![PageAction::ScrollToBottom {}],
    ] {
        let fixture = fixture(Ok((200, ARTICLE)), true);
        let mut asking = command(&["metadata", "markdown"], "auto");
        prepare(&mut asking);
        let read = fixture.application.read_page.execute(asking).await.unwrap();
        assert_eq!(read.via.as_deref(), Some("browser:scripted"));
        assert_eq!(steps(&read), [pair("browser:scripted", "answered")]);
        assert!(fixture.fetcher.requests.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_way_that_cannot_do_what_was_asked_is_refused_naming_the_group() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let mut waiting = command(&["text"], "fetch");
    waiting.wait_for = Some("main".to_owned());
    let mut selecting = command(&["metadata"], "partial");
    selecting.include = Some("main".to_owned());
    for (asking, field) in [
        (waiting, "page"),
        (selecting, "select"),
        (command(&["text"], "partial"), "want"),
        (command(&["screenshot"], "fetch"), "want"),
    ] {
        let refused = fixture
            .application
            .read_page
            .execute(asking)
            .await
            .unwrap_err();
        assert_eq!(refused.code(), ErrorCode::Validation);
        assert!(refused.to_string().contains(field), "{refused}");
    }
    assert!(fixture.fetcher.requests.lock().unwrap().is_empty());
    assert!(fixture.renderer.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_page_is_needed_and_nothing_can_render_fails_without_a_partial_answer() {
    let fixture = fixture(Ok((200, ARTICLE)), false);
    let mut waiting = command(&["text"], "auto");
    waiting.wait_for = Some("main".to_owned());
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
        ["fields", "notes"]
    );
    assert!(content["fields"]["title"].is_string());
    assert!(content["fields"]["links"].is_array());

    let headless: ReadPageRequest = serde_json::from_str(
        r#"{"url":"https://example.com/","via":"partial","select":{"fields":{"title":"title"}}}"#,
    )
    .unwrap();
    let refused = fixture
        .application
        .read_page
        .execute(headless.into_command(caller(&[Capability::Read])))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("select.fields"), "{refused}");
}

#[tokio::test]
async fn blocking_and_capturing_use_the_browser_and_return_what_the_page_loaded() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let request: ReadPageRequest = serde_json::from_str(
        r#"{"url":"https://example.com/article","want":["metadata"],
            "page":{"block":["image","font"],"capture":["/api/"]}}"#,
    )
    .unwrap();
    let read = fixture
        .application
        .read_page
        .execute(request.into_command(caller(&[Capability::Read, Capability::Render])))
        .await
        .unwrap();
    assert_eq!(read.via.as_deref(), Some("browser:scripted"));
    let sent = fixture.renderer.requests.lock().unwrap()[0].clone();
    assert_eq!(
        sent.blocked,
        [BlockedResource::Image, BlockedResource::Font]
    );
    assert_eq!(sent.captures, ["/api/"]);
    let captured = read.content.unwrap().captured.unwrap();
    assert_eq!(captured[0].body.as_deref(), Some(r#"{"items":[1]}"#));

    let mut empty = command(&["metadata"], "auto");
    empty.captures = vec![" ".to_owned()];
    let refused = fixture
        .application
        .read_page
        .execute(empty)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("page.capture"), "{refused}");
    assert!(
        serde_json::from_str::<ReadPageRequest>(
            r#"{"url":"https://example.com/","page":{"block":["script"]}}"#
        )
        .is_err()
    );
}

#[tokio::test]
async fn a_rendered_page_larger_than_the_limit_is_refused() {
    let fixture = fixture(Ok((200, SHELL)), true);
    let mut small = command(&["markdown"], "browser");
    small.max_bytes = Some(20);
    let read = fixture.application.read_page.execute(small).await.unwrap();
    assert_eq!(read.failure.unwrap().code, FailureCodeDto::TooLarge);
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
    let ask = |want: Vec<WantedPart>, select: SelectOptions| {
        ReadOpenPageCommand::new(
            browsing.clone(),
            "session-1".to_owned(),
            want,
            select,
            false,
        )
    };
    let page = fixture
        .application
        .read_open_page
        .execute(ask(
            vec![
                WantedPart::Metadata,
                WantedPart::Text,
                WantedPart::Screenshot,
            ],
            SelectOptions {
                max_chars: Some(20),
                fields: Some(BTreeMap::from([(
                    "heading".to_owned(),
                    FieldSpec::First("h1".to_owned()),
                )])),
                ..SelectOptions::default()
            },
        ))
        .await
        .unwrap();
    assert_eq!(page.url, "https://example.com/after-login");
    assert_eq!(page.content.metadata.unwrap().title.unwrap(), "An article");
    assert_eq!(page.content.text.unwrap().chars().count(), 20);
    assert_eq!(page.content.truncated[0].part, WantedPart::Text);
    assert_eq!(page.content.fields.unwrap()["heading"], "An article");
    let screenshot = page.content.screenshot.unwrap();
    assert_eq!(
        (
            screenshot.url,
            screenshot.base64.as_deref(),
            screenshot.bytes
        ),
        (None, Some("cG5n"), 3)
    );
    assert!(fixture.fetcher.requests.lock().unwrap().is_empty());

    let refused = fixture
        .application
        .read_open_page
        .execute(ask(vec![WantedPart::Http], SelectOptions::default()))
        .await
        .unwrap_err();
    assert_eq!(refused.code(), ErrorCode::Validation);
    let whole = |caller: Caller, session: &str| {
        let select = SelectOptions::default();
        ReadOpenPageCommand::new(caller, session.to_owned(), Vec::new(), select, false)
    };
    let missing = whole(browsing.clone(), "session-2");
    assert_eq!(
        fixture
            .application
            .read_open_page
            .execute(missing)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::NotFound
    );
    let without_a_browser = whole(caller(&[Capability::Read]), "session-1");
    assert_eq!(
        fixture
            .application
            .read_open_page
            .execute(without_a_browser)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Forbidden
    );
}

fn asking(body: serde_json::Value) -> ReadPageCommand {
    let mut request = serde_json::json!({ "url": "https://example.com/article" });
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
            serde_json::json!(5),
            "a CSS selector or a JSONPath, a list with one field",
        ),
        (
            serde_json::json!({ "selector": "a", "attribute": "href" }),
            "unknown field `attribute`",
        ),
        (
            serde_json::json!({ "selector": "a", "as": "date" }),
            "unknown variant `date`",
        ),
    ] {
        let error = serde_json::from_value::<ReadPageRequest>(serde_json::json!({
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
        (
            serde_json::json!({ "select": { "include": "main[" } }),
            "select.include",
        ),
        (
            serde_json::json!({ "select": { "exclude": "" } }),
            "select.exclude",
        ),
        (
            serde_json::json!({ "select": { "fields": { "items": [{ "selector": "li", "fields": { "name": "b[[" } }] } } }),
            "select.fields.items.name",
        ),
        (
            serde_json::json!({ "select": { "fields": { "items": ["li", "a"] } } }),
            "select.fields.items",
        ),
        (
            serde_json::json!({ "select": { "fields": { "items": [["li"]] } } }),
            "select.fields.items",
        ),
        (
            serde_json::json!({ "select": { "fields": { "title": { "selector": "h1" } } } }),
            "select.fields.title",
        ),
        (
            serde_json::json!({ "select": { "fields": { "both": { "selector": "li", "as": "html", "fields": { "a": "a" } } } } }),
            "select.fields.both",
        ),
        (
            serde_json::json!({ "want": ["links"], "select": { "main_content": true } }),
            "select.main_content",
        ),
        (
            serde_json::json!({ "want": ["metadata"], "select": { "include": "main" } }),
            "select.include",
        ),
        (
            serde_json::json!({ "select": { "query": "  " } }),
            "select.query",
        ),
        (
            serde_json::json!({ "want": ["links"], "select": { "max_chars": 10 } }),
            "select.max_chars",
        ),
        (
            serde_json::json!({ "select": { "offset": 10, "fields": { "title": "h1" } } }),
            "select.offset",
        ),
        (
            serde_json::json!({ "want": ["text"], "select": { "max_chars": 0 } }),
            "select.max_chars",
        ),
        (
            serde_json::json!({ "limits": { "timeout_ms": 0 } }),
            "limits.timeout_ms",
        ),
        (
            serde_json::json!({ "limits": { "max_bytes": 0 } }),
            "limits.max_bytes",
        ),
        (
            serde_json::json!({ "via": "fetch", "page": { "full_page": true } }),
            "page.full_page",
        ),
        (
            serde_json::json!({ "via": "partial", "select": { "query": "a" } }),
            "select.query",
        ),
        (
            serde_json::json!({ "via": "partial", "select": { "fields": { "a": "$.a" } } }),
            "select.fields",
        ),
        (
            serde_json::json!({ "via": "fetch", "page": { "capture": ["/api/"] } }),
            "page.capture",
        ),
        (
            serde_json::json!({ "via": "fetch", "want": ["screenshot"], "page": { "full_page": true } }),
            "want",
        ),
        (
            serde_json::json!({ "via": "fetch", "page": { "block": ["image"], "include_frames": true } }),
            "page.block",
        ),
        (
            serde_json::json!({ "select": { "include": "main", "fields": { "a": "$..a" } } }),
            "select.include",
        ),
        (
            serde_json::json!({ "select": { "fields": { "a": "$..a[" } } }),
            "select.fields.a",
        ),
        (
            serde_json::json!({ "want": ["file"], "page": { "capture": ["/api/"] } }),
            "want",
        ),
        (
            serde_json::json!({ "via": "program:prices", "want": ["text"] }),
            "want",
        ),
        (
            serde_json::json!({ "via": "program:prices", "request": { "headers": { "a": "b" } } }),
            "request.headers",
        ),
        (
            serde_json::json!({ "via": "program:prices", "page": { "wait_for": "h1" } }),
            "page.wait_for",
        ),
        (
            serde_json::json!({ "via": "program:prices", "select": { "query": "a" } }),
            "select.query",
        ),
        (
            serde_json::json!({ "via": "program:prices", "limits": { "timeout_ms": 5 } }),
            "limits.timeout_ms",
        ),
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
    let content = fixture
        .application
        .read_page
        .execute(asking(serde_json::json!({
            "select": { "fields": { "title": "h1", "price": ".price", "tags": [".tag"] } }
        })))
        .await
        .unwrap()
        .content
        .unwrap();
    let content = serde_json::to_value(content).unwrap();
    assert_eq!(
        content["fields"],
        serde_json::json!({ "title": "An article", "price": null, "tags": [] })
    );
    assert_eq!(
        content["notes"],
        serde_json::json!([
            { "option": "select.fields.price", "code": "no_match" },
            { "option": "select.fields.tags", "code": "no_match" },
        ])
    );
}

#[tokio::test]
async fn an_option_that_names_a_part_asks_for_it() {
    for (body, parts) in [
        (serde_json::json!({}), vec!["markdown", "metadata"]),
        (
            serde_json::json!({ "page": {} }),
            vec!["markdown", "metadata"],
        ),
        (
            serde_json::json!({ "select": { "query": "readable" } }),
            vec!["matches"],
        ),
        (
            serde_json::json!({ "want": ["text"], "select": { "query": "readable" } }),
            vec!["matches", "text"],
        ),
        (
            serde_json::json!({ "page": { "full_page": true } }),
            vec!["screenshot"],
        ),
        (
            serde_json::json!({ "page": { "inline_screenshot": true } }),
            vec!["screenshot"],
        ),
        (
            serde_json::json!({ "page": { "capture": ["/api/"] } }),
            vec!["captured"],
        ),
        (
            serde_json::json!({
                "want": ["links"],
                "page": { "capture": ["/api/"], "full_page": true },
                "select": { "query": "browser", "fields": { "title": "h1" } }
            }),
            vec!["captured", "fields", "links", "matches", "screenshot"],
        ),
    ] {
        let fixture = fixture(Ok((200, ARTICLE)), true);
        let content = fixture
            .application
            .read_page
            .execute(asking(body.clone()))
            .await
            .unwrap()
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
    let read = async |select: serde_json::Value| {
        let body = serde_json::json!({ "want": ["text"], "select": select });
        fixture
            .application
            .read_page
            .execute(asking(body))
            .await
            .unwrap()
            .content
            .unwrap()
    };
    let whole = read(serde_json::json!({})).await;
    assert!(whole.truncated.is_empty());
    let mut pieces = String::new();
    let mut offset = Some(0);
    while let Some(from) = offset {
        let piece = read(serde_json::json!({ "max_chars": 100, "offset": from })).await;
        pieces.push_str(piece.text.as_deref().unwrap());
        offset = piece.truncated[0].next_offset;
        assert!(offset.is_none_or(|next| next > from));
    }
    assert_eq!(Some(pieces), whole.text);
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
    let rendered = reading(
        &fixture,
        as_key(1, &renders, command(&["markdown"], "auto")),
    )
    .await;
    assert_eq!(rendered.via.as_deref(), Some("browser:scripted"));
    for key in [1, 2] {
        let plain = reading(
            &fixture,
            as_key(key, &[Capability::Read], command(&["markdown"], "auto")),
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
        let ask = |key| as_key(key, &[Capability::Read], command(&["text"], "auto"));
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
    reading(&fixture, command(&["text"], "fetch")).await;
    let mut smaller = command(&["text"], "fetch");
    smaller.max_bytes = Some(2_000);
    assert!(!reading(&fixture, smaller).await.cached);
}

#[tokio::test]
async fn an_age_longer_than_time_itself_takes_any_stored_answer() {
    let fixture = Scene::default().staged();
    reading(&fixture, command(&["text"], "auto")).await;
    let mut ancient = command(&["text"], "auto");
    ancient.max_age_seconds = Some(u64::MAX);
    assert!(reading(&fixture, ancient).await.cached);
}

#[tokio::test]
async fn a_route_in_the_fragment_is_read_with_a_browser() {
    let fixture = Scene::default().staged();
    let mut routed = command(&["text"], "auto");
    routed.url = "https://example.com/#/products/123".to_owned();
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
        asking(serde_json::json!({ "select": { "fields": { "price": ".price" } } })),
    )
    .await;
    assert_eq!(needed.via.as_deref(), Some("browser:scripted"));
    let optional = reading(
        &fixture,
        asking(serde_json::json!({ "select": { "fields": {
            "title": "h1",
            "price": { "selector": ".price", "optional": true }
        } } })),
    )
    .await;
    assert_eq!(optional.via.as_deref(), Some("fetch"));
    let content = optional.content.unwrap();
    assert_eq!(content.fields.unwrap()["price"], serde_json::Value::Null);
    assert!(content.notes.is_empty());
}

#[tokio::test]
async fn a_rendered_page_cut_short_says_so() {
    let fixture = Scene {
        is_truncated: true,
        ..Scene::default()
    }
    .staged();
    let read = reading(&fixture, command(&["text"], "browser")).await;
    let content = serde_json::to_value(read.content.unwrap()).unwrap();
    assert_eq!(
        content["notes"],
        serde_json::json!([{ "option": "page", "code": "page_cut" }])
    );
}

#[tokio::test]
async fn a_damaged_answer_is_an_error_and_never_looks_like_an_absent_one() {
    let fixture = Scene::default().staged();
    let read = reading(&fixture, command(&["text"], "auto")).await;
    fixture.bodies.damage_every_body();
    let opened = fixture
        .application
        .get_read
        .execute(GetReadQuery {
            caller: caller(&[Capability::Read]),
            read_id: read.id,
        })
        .await;
    assert_eq!(opened.unwrap_err().code(), ErrorCode::Unavailable);
    let again = reading(&fixture, command(&["text"], "auto")).await;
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
    let mut hurried = command(&["text"], "auto");
    hurried.timeout_ms = Some(1_500);
    let started = tokio::time::Instant::now();
    let read = reading(&fixture, hurried).await;
    assert!(started.elapsed() <= Duration::from_millis(1_600));
    assert!(read.ok);
    assert_eq!(read.via.as_deref(), Some("fetch"));
    assert_eq!(steps(&read)[1], pair("browser:scripted", "failed"));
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
            command(&["text"], "fetch"),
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
    let read = reading(&fixture, command(&["text"], "auto")).await;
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
        .execute(command(&["text"], "auto"));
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
    let request = serde_json::from_value(serde_json::json!({
        "url": "https://example.com/start",
        "read": { "request": { "headers": { "X-Api-Key": "secret" } } },
        "follow": { "other_sites": true, "max_pages": 2 }
    }))
    .unwrap();
    let crawl = fixture
        .application
        .crawl_site
        .execute(caller(&[Capability::Read]), request)
        .await
        .unwrap();
    assert_eq!(crawl.pages.len(), 2);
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
async fn a_body_a_later_read_uses_again_outlives_the_first_read() {
    let fixture = Scene {
        reuse: Reuse::Nobody,
        ..Scene::default()
    }
    .staged();
    reading(&fixture, command(&["text"], "fetch")).await;
    fixture.clock.advance(TimeDelta::days(20));
    let later = reading(&fixture, command(&["text"], "fetch")).await;
    fixture.clock.advance(TimeDelta::days(11));
    assert_eq!(fixture.application.expire_reads.execute().await.unwrap(), 1);
    let kept = fixture
        .application
        .get_read
        .execute(GetReadQuery {
            caller: caller(&[Capability::Read]),
            read_id: later.id,
        })
        .await
        .unwrap();
    assert!(kept.content.is_some());
}
