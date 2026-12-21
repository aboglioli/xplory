use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::TimeDelta;
use uuid::Uuid;

use crate::access::contract::{Caller, Capability, KeyId};
use crate::event_log::MemoryEventLog;
use crate::kernel::{ErrorCode, MemoryClock, UuidV7IdGenerator};
use crate::reading::domain::{
    DocumentExtent, DocumentFetcher, DocumentRequest, FailureCode, FetchedDocument, PageRenderer,
    ReadFailure, RenderRequest, RenderedPage,
};
use crate::reading::infrastructure::{
    DisabledProgramReader, EncodingDocumentDecoder, HtmlDocumentExtractor, MemoryBodyStore,
    MemoryReadRecordRepository, Sha256RequestFingerprinter,
};

use super::*;

const ARTICLE: &str = "<html><head><title>An article</title></head><body><article><h1>An article</h1>\
    <p>This paragraph is long enough to count as readable content for the sufficiency rule of the read plan, \
    because it has well over two hundred characters of visible text once the markup around it is removed and \
    the whitespace is collapsed into single spaces.</p></article></body></html>";
const SHELL: &str = "<html><head><title>App</title></head><body><div id=\"root\"></div>\
    <script src=\"/app.js\"></script></body></html>";
const RENDERED: &str = "<html><head><title>App</title></head><body><main><h1>Rendered</h1>\
    <p>Content that only exists after the scripts of the page ran in a real browser.</p></main></body></html>";

struct ScriptedFetcher {
    whole: std::result::Result<(u16, &'static str), ReadFailure>,
    requests: Mutex<Vec<DocumentRequest>>,
}

struct ScriptedRenderer {
    is_available: bool,
    requests: Mutex<Vec<RenderRequest>>,
}

#[async_trait]
impl DocumentFetcher for ScriptedFetcher {
    async fn fetch(
        &self,
        request: &DocumentRequest,
    ) -> std::result::Result<FetchedDocument, ReadFailure> {
        self.requests.lock().unwrap().push(request.clone());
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

    async fn render(
        &self,
        request: &RenderRequest,
    ) -> std::result::Result<RenderedPage, ReadFailure> {
        self.requests.lock().unwrap().push(request.clone());
        Ok(RenderedPage {
            final_address: request.address.clone(),
            status: 200,
            content: RENDERED.to_owned(),
            screenshot: request
                .should_capture_screenshot
                .then(|| Bytes::from_static(b"png")),
            network: None,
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
}

fn fixture(
    whole: std::result::Result<(u16, &'static str), ReadFailure>,
    can_render: bool,
) -> Fixture {
    let events = Arc::new(MemoryEventLog::new());
    let bodies = Arc::new(MemoryBodyStore::new());
    let clock = Arc::new(MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap()));
    let fetcher = Arc::new(ScriptedFetcher {
        whole,
        requests: Mutex::new(Vec::new()),
    });
    let renderer = Arc::new(ScriptedRenderer {
        is_available: can_render,
        requests: Mutex::new(Vec::new()),
    });
    let application = ReadingApplication::new(
        ReadPageDeps {
            fetcher: Arc::<ScriptedFetcher>::clone(&fetcher),
            decoder: Arc::new(EncodingDocumentDecoder),
            extractor: Arc::new(HtmlDocumentExtractor),
            renderer: Arc::<ScriptedRenderer>::clone(&renderer),
            programs: Arc::new(DisabledProgramReader),
            site_resolvers: Vec::new(),
            records: Arc::new(MemoryReadRecordRepository::new(Arc::clone(&events))),
            bodies: Arc::<MemoryBodyStore>::clone(&bodies),
            fingerprinter: Arc::new(Sha256RequestFingerprinter),
            ids: Arc::new(UuidV7IdGenerator),
            clock: Arc::<MemoryClock>::clone(&clock),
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
        want: want.iter().map(|part| (*part).to_owned()).collect(),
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
        wait_for: None,
        actions: Vec::new(),
        viewport: None,
        profile: None,
        should_capture_full_page: false,
    }
}

#[tokio::test]
async fn a_readable_page_is_answered_over_http_and_recorded() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let read = fixture
        .application
        .read_page
        .execute(command(&["metadata", "markdown", "response"], "auto"))
        .await
        .unwrap();
    assert!(read.ok);
    assert_eq!(read.via.as_deref(), Some("http"));
    assert_eq!(read.url, "https://example.com/article");
    assert_eq!(read.cost, 1);
    assert!(!read.cached);
    let content = read.content.unwrap();
    assert_eq!(content.metadata.unwrap().title.unwrap().value, "An article");
    assert!(content.markdown.unwrap().starts_with("# An article"));
    assert!(content.text.is_none());
    let response = content.response.unwrap();
    assert!(
        response
            .headers
            .contains(&("set-cookie".to_owned(), "session=secret".to_owned()))
    );
    assert_eq!(read.trace.len(), 1);
    assert_eq!(read.trace[0].outcome, "answered");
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
    assert_eq!(read.via.as_deref(), Some("head"));
    assert_eq!(
        fixture.fetcher.requests.lock().unwrap()[0].extent,
        DocumentExtent::Head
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
    assert_eq!(read.via.as_deref(), Some("browser"));
    assert_eq!(read.cost, 6);
    assert!(read.content.unwrap().markdown.unwrap().contains("Rendered"));
    let outcomes: Vec<&str> = read
        .trace
        .iter()
        .map(|step| step.outcome.as_str())
        .collect();
    assert_eq!(outcomes, ["insufficient", "answered"]);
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
    assert_eq!(read.via.as_deref(), Some("http"));
    assert_eq!(read.trace[0].outcome, "insufficient");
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
    assert_eq!(read.via.as_deref(), Some("http"));
    assert_eq!(read.cost, 1);
    assert_eq!(read.trace[1].outcome, "skipped");
    let mut too_small = command(&["screenshot"], "auto");
    too_small.max_cost = Some(3);
    let refused = fixture
        .application
        .read_page
        .execute(too_small)
        .await
        .unwrap();
    assert!(!refused.ok);
    assert_eq!(refused.failure.unwrap().code, "budget_exceeded");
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
    assert_eq!(read.via.as_deref(), Some("browser"));
    assert_eq!(read.trace[0].outcome, "failed");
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
    assert_eq!(read.failure.unwrap().code, "blocked_address");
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
    assert_eq!(second.via.as_deref(), Some("cache"));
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
    let mut private = command(&["markdown", "response"], "http");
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
    let response = first.content.unwrap().response.unwrap();
    assert!(
        response
            .headers
            .contains(&("set-cookie".to_owned(), "[redacted]".to_owned()))
    );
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
        (command(&["everything"], "auto"), "want"),
        (command(&["text"], "teleport"), "via"),
        (command(&["text"], "head"), "via"),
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
    let mut short = command(&["text", "markdown"], "http");
    short.max_chars = Some(40);
    let content = fixture
        .application
        .read_page
        .execute(short)
        .await
        .unwrap()
        .content
        .unwrap();
    assert_eq!(content.text.unwrap().chars().count(), 40);
    assert_eq!(content.truncated, vec!["text", "markdown"]);
}

#[tokio::test]
async fn a_screenshot_comes_from_the_browser_with_the_requested_options() {
    let fixture = fixture(Ok((200, ARTICLE)), true);
    let mut shot = command(&["screenshot", "text"], "auto");
    shot.wait_for = Some("main".to_owned());
    shot.should_capture_full_page = true;
    let read = fixture.application.read_page.execute(shot).await.unwrap();
    assert_eq!(read.content.unwrap().screenshot.unwrap().base64, "cG5n");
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
            before: None,
            limit: None,
            should_include_every_key: every,
        })
    };
    assert_eq!(
        listed(caller(&[Capability::Read]), false)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(listed(stranger.clone(), false).await.unwrap().is_empty());
    assert_eq!(
        listed(stranger, true).await.unwrap_err().code(),
        ErrorCode::Forbidden
    );
    assert_eq!(
        listed(Caller::trusted("operator"), true)
            .await
            .unwrap()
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
            before: None,
            limit: None,
            should_include_every_key: false,
        })
        .await
        .unwrap();
    assert!(listed.is_empty());
}
