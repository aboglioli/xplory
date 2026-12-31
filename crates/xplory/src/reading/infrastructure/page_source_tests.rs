use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::http::StatusCode;
use axum::response::Html;
use axum::routing::get;
use tokio::net::TcpListener;
use xplory_address::WebAddress;

use crate::access::contract::Budget;
use crate::access::infrastructure::MemoryBudgetKeeper;
use crate::browsing::application::{
    BrowsingApplication, BrowsingApplicationDeps, BrowsingSettings,
};
use crate::browsing::contract::{BrowseFailure, BrowseFailureKind, BrowseResult};
use crate::browsing::domain::DestinationGuard;
use crate::browsing::infrastructure::{MemoryBrowserEngine, MemoryPageScript, MemoryProfileStore};
use crate::kernel::{MemoryClock, OriginScope, UuidV7IdGenerator};
use crate::reading::domain::{
    DestinationPolicy, DocumentKind, DocumentNeed, FailureCode, LivePage, PageAllowance,
    PageRequest, PageSource, PageSources, PrivateAllowance, ReadStep, RobotsRule,
};

use super::{
    EncodingDocumentDecoder, FetchPageSource, FetchSettings, LocalBrowserPageSource,
    MemoryHostResolver, ReqwestDocumentFetcher,
};

const PAGE: &str = "<html><title>Nova</title><p>Headphones</p></html>";

struct Site {
    page: WebAddress,
    refused_by_robots: WebAddress,
    failing: WebAddress,
    blocked: WebAddress,
}

fn address(text: &str) -> WebAddress {
    WebAddress::new(text).unwrap()
}

fn request(address: &WebAddress) -> PageRequest {
    PageRequest {
        address: address.clone(),
        scope: OriginScope::new(address.clone()),
        headers: Vec::new(),
        cookies: Vec::new(),
        timeout: None,
        allowance: PageAllowance::up_to(1_000_000).unwrap(),
        robots: RobotsRule::Obey,
        proxy: None,
        document: DocumentNeed::Required,
        should_keep_what_was_sent: false,
        live: LivePage::default(),
    }
}

async fn page_source_scenarios(source: Arc<dyn PageSource>, step: ReadStep, site: &Site) {
    assert!(source.takes(step));
    assert!(
        !source.takes(ReadStep::Site),
        "a site resolver answers that"
    );

    let page = source.acquire(step, &request(&site.page)).await.unwrap();
    assert_eq!(page.final_address(), &site.page);
    assert_eq!(page.status(), 200);
    assert!(!page.is_truncated());
    let document = page.document().unwrap();
    assert_eq!(document.kind, DocumentKind::Markup);
    assert_eq!(document.address, site.page);
    assert!(document.content.contains("Headphones"));

    let code = async |address: &WebAddress| {
        source
            .acquire(step, &request(address))
            .await
            .unwrap_err()
            .code()
    };
    assert_eq!(code(&site.blocked).await, FailureCode::BlockedAddress);
    assert_eq!(
        code(&site.refused_by_robots).await,
        FailureCode::RobotsDisallowed
    );
    assert!(source.acquire(step, &request(&site.failing)).await.is_err());
    let mut ignoring = request(&site.refused_by_robots);
    ignoring.robots = RobotsRule::Ignore;
    assert!(source.acquire(step, &ignoring).await.is_ok());

    let sources = PageSources::new(vec![source]);
    let mut narrow = request(&site.page);
    narrow.allowance = PageAllowance::up_to(5).unwrap();
    if let Ok(page) = sources.acquire(step, &narrow).await {
        assert!(page.is_truncated());
        assert!(page.document().unwrap().content.len() <= 15);
    }
}

#[tokio::test]
async fn the_fetch_page_source_conforms() {
    let router = Router::new()
        .route(
            "/robots.txt",
            get(|| async { "User-agent: *\nDisallow: /private" }),
        )
        .route("/page", get(|| async { Html(PAGE) }))
        .route("/private", get(|| async { Html(PAGE) }))
        .route(
            "/failing",
            get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, Html(PAGE)) }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let resolver = Arc::new(MemoryHostResolver::new());
    resolver.point("site.test", &[IpAddr::V4(Ipv4Addr::LOCALHOST)]);
    resolver.point("internal.test", &["10.0.0.5".parse().unwrap()]);
    let policy = DestinationPolicy::new(
        vec![PrivateAllowance::new("127.0.0.1").unwrap()],
        vec![port],
    )
    .unwrap();
    let settings = FetchSettings {
        per_host_pause: Duration::ZERO,
        timeout: Duration::from_secs(5),
        should_respect_robots: true,
        ..FetchSettings::default()
    };
    let source = FetchPageSource::new(
        Arc::new(ReqwestDocumentFetcher::new(Arc::new(policy), resolver, settings).unwrap()),
        Arc::new(EncodingDocumentDecoder),
    );
    let site = Site {
        page: address(&format!("http://site.test:{port}/page")),
        refused_by_robots: address(&format!("http://site.test:{port}/private")),
        failing: address(&format!("http://site.test:{port}/failing")),
        blocked: address(&format!("http://internal.test:{port}/page")),
    };
    page_source_scenarios(Arc::new(source), ReadStep::Fetch, &site).await;
}

struct SiteGuard;

#[async_trait]
impl DestinationGuard for SiteGuard {
    async fn admit_connection(&self, _host: &str, _port: u16) -> BrowseResult<Vec<IpAddr>> {
        Ok(Vec::new())
    }

    async fn admit_navigation(
        &self,
        address: &WebAddress,
        should_obey_robots: bool,
    ) -> BrowseResult<()> {
        let kind = match address.as_str() {
            "https://internal.test/page" => BrowseFailureKind::BlockedAddress,
            "https://site.test/private" if should_obey_robots => {
                BrowseFailureKind::RobotsDisallowed
            }
            _ => return Ok(()),
        };
        Err(BrowseFailure::new(kind, "not admitted"))
    }
}

#[tokio::test]
async fn the_local_browser_page_source_conforms() {
    let site = Site {
        page: address("https://site.test/page"),
        refused_by_robots: address("https://site.test/private"),
        failing: address("https://site.test/failing"),
        blocked: address("https://internal.test/page"),
    };
    let engine = Arc::new(MemoryBrowserEngine::new());
    for (address, status) in [
        (&site.page, 200),
        (&site.refused_by_robots, 200),
        (&site.failing, 500),
    ] {
        engine.serve(
            address.as_str(),
            MemoryPageScript {
                status,
                content: PAGE.to_owned(),
                ..MemoryPageScript::default()
            },
        );
    }
    let browsing = BrowsingApplication::new(BrowsingApplicationDeps {
        engine,
        profiles: Arc::new(MemoryProfileStore::new()),
        guard: Arc::new(SiteGuard),
        ids: Arc::new(UuidV7IdGenerator),
        clock: Arc::new(MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap())),
        budget: Budget::new(Arc::new(MemoryBudgetKeeper::unlimited())),
        settings: BrowsingSettings::default(),
    });
    let source = LocalBrowserPageSource::new(Arc::new(browsing), Duration::from_secs(5));
    page_source_scenarios(Arc::new(source), ReadStep::Browser, &site).await;
}
