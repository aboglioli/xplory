use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use xplory_address::WebAddress;

use crate::browsing::contract::{
    BrowseFailureKind, BrowsingFacade, PageExchangeDto, RenderFailure, RenderPageCommand,
};
use crate::reading::domain::{
    AcquiredPage, DocumentKind, FailureCode, NetworkExchange, PageCut, PagePicture, PageRequest,
    PageSource, ReadFailure, ReadStep, RobotsRule,
};

use super::answer_reuse::reuse_of;

pub struct LocalBrowserPageSource {
    browsing: Arc<dyn BrowsingFacade>,
    default_timeout: Duration,
}

impl LocalBrowserPageSource {
    pub fn new(browsing: Arc<dyn BrowsingFacade>, default_timeout: Duration) -> Self {
        Self {
            browsing,
            default_timeout,
        }
    }
}

#[async_trait]
impl PageSource for LocalBrowserPageSource {
    fn takes(&self, step: ReadStep) -> bool {
        step.drives_a_page() && self.browsing.can_render()
    }

    fn name(&self) -> Option<String> {
        self.browsing.engine()
    }

    async fn acquire(
        &self,
        _step: ReadStep,
        request: &PageRequest,
    ) -> Result<AcquiredPage, ReadFailure> {
        let pairs = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let live = &request.live;
        let timeout = request.timeout.unwrap_or(self.default_timeout);
        let rendered = self
            .browsing
            .render_page(RenderPageCommand {
                url: request.address.as_str().to_owned(),
                home_url: request.scope.home().as_str().to_owned(),
                headers: request
                    .headers
                    .iter()
                    .map(|header| pairs(header.name(), header.value()))
                    .collect(),
                cookies: request
                    .cookies
                    .iter()
                    .map(|cookie| pairs(cookie.name(), cookie.value()))
                    .collect(),
                timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                wait_for: live.wait_for.clone(),
                actions: live.actions.clone(),
                viewport: live.viewport,
                profile: live.profile.clone(),
                proxy: request.proxy.clone(),
                blocked: live.blocked.clone(),
                network: live.network.clone(),
                should_include_frames: live.should_include_frames,
                should_obey_robots: request.robots == RobotsRule::Obey,
                should_capture_screenshot: live.picture.is_some(),
                should_capture_full_page: live.picture == Some(PagePicture::Whole),
                should_capture_accessibility: live.should_capture_accessibility,
            })
            .await
            .map_err(failure)?;
        let malformed = |what: &str| {
            ReadFailure::new(
                FailureCode::RenderUnavailable,
                format!("the browser returned {what}"),
            )
        };
        let final_address = WebAddress::new(&rendered.final_url)
            .map_err(|_| malformed("an address that cannot be read"))?;
        let mut page = AcquiredPage::landed(final_address, rendered.status)?;
        let screenshot = rendered
            .screenshot_base64
            .map(|image| STANDARD.decode(image).map(Bytes::from))
            .transpose()
            .map_err(|_| malformed("a screenshot that cannot be decoded"))?;
        page = page
            .reusable_by(reuse_of(&rendered.headers))
            .answering(
                rendered.headers,
                rendered.redirects,
                Duration::from_millis(rendered.elapsed_ms),
            )
            .cut_in(if rendered.is_truncated {
                PageCut::Document
            } else {
                PageCut::Nothing
            })
            .with_document(DocumentKind::Markup, rendered.content);
        if let Some(screenshot) = screenshot {
            page = page.with_screenshot(screenshot);
        }
        if let Some(network) = rendered.network {
            page = page.with_network(exchanges(network));
        }
        if let Some(accessibility) = rendered.accessibility {
            page = page.with_accessibility(accessibility);
        }
        Ok(page)
    }
}

fn exchanges(exchanges: Vec<PageExchangeDto>) -> Vec<NetworkExchange> {
    exchanges
        .into_iter()
        .map(|exchange| NetworkExchange {
            address: exchange.url,
            method: exchange.method,
            status: exchange.status,
            resource_kind: exchange.resource_kind,
            content_type: exchange.content_type,
            body: exchange.body,
            is_truncated: exchange.is_truncated,
        })
        .collect()
}

fn failure(failure: RenderFailure) -> ReadFailure {
    match failure {
        RenderFailure::Browse(failure) => {
            ReadFailure::new(code_of(failure.kind()), failure.detail())
        }
        RenderFailure::InvalidSelector { option } => ReadFailure::new(
            FailureCode::InvalidSelection,
            format!("{option}: is not a valid CSS selector"),
        ),
        RenderFailure::Refused(error) => {
            ReadFailure::new(FailureCode::RenderUnavailable, error.to_string())
        }
    }
}

fn code_of(kind: BrowseFailureKind) -> FailureCode {
    match kind {
        BrowseFailureKind::Unavailable => FailureCode::RenderUnavailable,
        BrowseFailureKind::BlockedAddress => FailureCode::BlockedAddress,
        BrowseFailureKind::RobotsDisallowed => FailureCode::RobotsDisallowed,
        BrowseFailureKind::Timeout => FailureCode::Timeout,
        BrowseFailureKind::Navigation => FailureCode::Unreachable,
        BrowseFailureKind::ElementNotFound => FailureCode::InvalidSelection,
        BrowseFailureKind::Script => FailureCode::ActionFailed,
        BrowseFailureKind::ProfileBusy => FailureCode::ProfileBusy,
    }
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use crate::access::contract::{Budget, ProfileName};
    use crate::access::infrastructure::MemoryBudgetKeeper;
    use crate::browsing::application::{
        BrowsingApplication, BrowsingApplicationDeps, BrowsingSettings,
    };
    use crate::browsing::contract::{BrowseFailure, BrowseResult, NetworkFilter, PageAction};
    use crate::browsing::domain::DestinationGuard;
    use crate::browsing::infrastructure::{
        DisabledBrowserEngine, MemoryBrowserEngine, MemoryPageScript, MemoryProfileStore,
    };
    use crate::kernel::{MemoryClock, OriginScope, UuidV7IdGenerator};
    use crate::reading::domain::{DocumentNeed, LivePage, PageAllowance, RequestHeader};

    use super::*;

    struct HostGuard;

    #[async_trait]
    impl DestinationGuard for HostGuard {
        async fn admit_connection(&self, _host: &str, _port: u16) -> BrowseResult<Vec<IpAddr>> {
            Ok(Vec::new())
        }

        async fn admit_navigation(
            &self,
            address: &WebAddress,
            should_obey_robots: bool,
        ) -> BrowseResult<()> {
            match address.host() {
                "private.example" => Err(BrowseFailure::new(
                    BrowseFailureKind::BlockedAddress,
                    "private",
                )),
                "robots.example" if should_obey_robots => Err(BrowseFailure::new(
                    BrowseFailureKind::RobotsDisallowed,
                    "disallowed",
                )),
                _ => Ok(()),
            }
        }
    }

    fn source(engine: Arc<dyn crate::browsing::domain::BrowserEngine>) -> LocalBrowserPageSource {
        LocalBrowserPageSource::new(
            Arc::new(BrowsingApplication::new(BrowsingApplicationDeps {
                engine,
                profiles: Arc::new(MemoryProfileStore::new()),
                guard: Arc::new(HostGuard),
                ids: Arc::new(UuidV7IdGenerator),
                clock: Arc::new(MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap())),
                budget: Budget::new(Arc::new(MemoryBudgetKeeper::unlimited())),
                settings: BrowsingSettings::default(),
            })),
            Duration::from_secs(5),
        )
    }

    fn request(url: &str) -> PageRequest {
        PageRequest {
            address: WebAddress::new(url).unwrap(),
            scope: OriginScope::new(WebAddress::new(url).unwrap()),
            headers: vec![RequestHeader::new("accept-language", "es").unwrap()],
            cookies: Vec::new(),
            timeout: None,
            allowance: PageAllowance::up_to(1_000_000).unwrap(),
            robots: RobotsRule::Obey,
            proxy: None,
            document: DocumentNeed::Required,
            should_keep_what_was_sent: false,
            live: LivePage {
                network: Some(NetworkFilter::everything()),
                picture: Some(PagePicture::Visible),
                ..LivePage::default()
            },
        }
    }

    fn engine() -> Arc<MemoryBrowserEngine> {
        let engine = Arc::new(MemoryBrowserEngine::new());
        for url in ["https://shop.example/", "https://robots.example/"] {
            engine.serve(
                url,
                MemoryPageScript {
                    status: 200,
                    content: "<html>rendered</html>".to_owned(),
                    ..MemoryPageScript::default()
                },
            );
        }
        engine
    }

    #[tokio::test]
    async fn a_rendered_page_comes_back_in_reading_terms() {
        let browser = source(engine());
        assert!(browser.takes(ReadStep::Browser));
        assert!(!browser.takes(ReadStep::Fetch));
        let page = browser
            .acquire(ReadStep::Browser, &request("https://shop.example/"))
            .await
            .unwrap();
        assert_eq!(page.final_address().as_str(), "https://shop.example/");
        assert_eq!(page.status(), 200);
        assert_eq!(page.document().unwrap().content, "<html>rendered</html>");
        assert_eq!(page.screenshot().unwrap(), &Bytes::from_static(b"png"));
        assert_eq!(page.network().unwrap()[0].address, "https://shop.example/");
    }

    #[tokio::test]
    async fn browser_failures_keep_their_meaning() {
        let browser = source(engine());
        let code = |outcome: Result<AcquiredPage, ReadFailure>| outcome.unwrap_err().code();
        assert_eq!(
            code(
                browser
                    .acquire(ReadStep::Browser, &request("https://private.example/"))
                    .await
            ),
            FailureCode::BlockedAddress
        );
        assert_eq!(
            code(
                browser
                    .acquire(ReadStep::Browser, &request("https://robots.example/"))
                    .await
            ),
            FailureCode::RobotsDisallowed
        );
        assert_eq!(
            code(
                browser
                    .acquire(ReadStep::Browser, &request("https://unknown.example/"))
                    .await
            ),
            FailureCode::Unreachable
        );
        let mut ignoring = request("https://robots.example/");
        ignoring.robots = RobotsRule::Ignore;
        assert!(browser.acquire(ReadStep::Browser, &ignoring).await.is_ok());
        let mut acting = request("https://shop.example/");
        acting.live.actions = vec![PageAction::Click {
            selector: "#missing".to_owned(),
        }];
        assert_eq!(
            code(browser.acquire(ReadStep::Browser, &acting).await),
            FailureCode::InvalidSelection
        );
        let mut with_profile = request("https://shop.example/");
        with_profile.live.profile = Some(ProfileName::new("nobody").unwrap());
        assert_eq!(
            code(browser.acquire(ReadStep::Browser, &with_profile).await),
            FailureCode::RenderUnavailable
        );
    }

    #[tokio::test]
    async fn a_browser_page_needs_a_2xx_final_status() {
        let engine = Arc::new(MemoryBrowserEngine::new());
        for status in [0, 99, 304, 399, 404, 500] {
            let url = format!("https://shop.example/status/{status}");
            engine.serve(
                &url,
                MemoryPageScript {
                    status,
                    content: "<html>rendered</html>".to_owned(),
                    ..MemoryPageScript::default()
                },
            );
        }
        for status in [200, 203, 204, 206, 299] {
            let url = format!("https://shop.example/status/{status}");
            engine.serve(
                &url,
                MemoryPageScript {
                    status,
                    content: "<html>rendered</html>".to_owned(),
                    ..MemoryPageScript::default()
                },
            );
        }
        let browser = source(engine);
        for status in [0, 99, 304, 399, 404, 500] {
            let failure = browser
                .acquire(
                    ReadStep::Browser,
                    &request(&format!("https://shop.example/status/{status}")),
                )
                .await
                .unwrap_err();
            assert_eq!(failure.code(), FailureCode::HttpError, "{status}");
        }
        for status in [200, 203, 204, 206, 299] {
            let page = browser
                .acquire(
                    ReadStep::Browser,
                    &request(&format!("https://shop.example/status/{status}")),
                )
                .await
                .unwrap();
            assert_eq!(page.status(), status);
        }
    }

    #[tokio::test]
    async fn without_a_browser_nothing_can_render() {
        let browser = source(Arc::new(DisabledBrowserEngine));
        assert!(!browser.takes(ReadStep::Browser));
        let failure = browser
            .acquire(ReadStep::Browser, &request("https://shop.example/"))
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::RenderUnavailable);
    }
}
