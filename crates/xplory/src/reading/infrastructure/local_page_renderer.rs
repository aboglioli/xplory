use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use xplory_address::WebAddress;

use crate::browsing::contract::{BrowsingFacade, PageExchangeDto, RenderPageCommand};
use crate::kernel::DomainError;
use crate::reading::domain::{
    FailureCode, NetworkExchange, PagePicture, PageRenderer, ReadFailure, RenderRequest,
    RenderedPage,
};

use super::answer_reuse::reuse_of;

pub struct LocalPageRenderer {
    browsing: Arc<dyn BrowsingFacade>,
}

impl LocalPageRenderer {
    pub fn new(browsing: Arc<dyn BrowsingFacade>) -> Self {
        Self { browsing }
    }
}

#[async_trait]
impl PageRenderer for LocalPageRenderer {
    fn can_render(&self) -> bool {
        self.browsing.can_render()
    }

    fn name(&self) -> Option<String> {
        self.browsing.engine()
    }

    async fn render(&self, request: &RenderRequest) -> Result<RenderedPage, ReadFailure> {
        let pairs = |name: &str, value: &str| (name.to_owned(), value.to_owned());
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
                timeout_ms: u64::try_from(request.timeout.as_millis()).unwrap_or(u64::MAX),
                wait_for: request.wait_for.clone(),
                actions: request.actions.clone(),
                viewport: request.viewport,
                profile: request.profile.clone(),
                proxy: request.proxy.clone(),
                blocked: request.blocked.clone(),
                network: request.network.clone(),
                should_include_frames: request.should_include_frames,
                should_obey_robots: request.should_obey_robots,
                should_capture_screenshot: request.picture.is_some(),
                should_capture_full_page: request.picture == Some(PagePicture::Whole),
                should_capture_accessibility: request.should_capture_accessibility,
            })
            .await
            .map_err(failure)?;
        let malformed = |what: &str| {
            ReadFailure::new(
                FailureCode::RenderUnavailable,
                format!("the browser returned {what}"),
            )
        };
        Ok(RenderedPage {
            final_address: WebAddress::new(&rendered.final_url)
                .map_err(|_| malformed("an address that cannot be read"))?,
            status: rendered.status,
            reuse: reuse_of(&rendered.headers),
            headers: rendered.headers,
            redirects: rendered.redirects,
            content: rendered.content,
            is_truncated: rendered.is_truncated,
            screenshot: rendered
                .screenshot_base64
                .map(|image| STANDARD.decode(image).map(Bytes::from))
                .transpose()
                .map_err(|_| malformed("a screenshot that cannot be decoded"))?,
            network: rendered.network.map(exchanges),
            accessibility: rendered.accessibility,
            elapsed: Duration::from_millis(rendered.elapsed_ms),
        })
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

fn failure(error: DomainError) -> ReadFailure {
    if let DomainError::Validation { field, message, .. } = &error
        && (field == "page.wait_for" || field.ends_with(".selector"))
    {
        return ReadFailure::new(FailureCode::InvalidSelection, format!("{field}: {message}"));
    }
    let message = match &error {
        DomainError::Validation { message, .. } => message.clone(),
        other => other.to_string(),
    };
    let known = [
        ("blocked_address", FailureCode::BlockedAddress),
        ("robots_disallowed", FailureCode::RobotsDisallowed),
        ("timeout", FailureCode::Timeout),
        ("profile_busy", FailureCode::ProfileBusy),
        ("render_unavailable", FailureCode::RenderUnavailable),
        ("navigation_failed", FailureCode::Unreachable),
        ("element_not_found", FailureCode::InvalidSelection),
        ("script_failed", FailureCode::ActionFailed),
    ];
    for (marker, code) in known {
        if let Some(position) = message.find(&format!("{marker}: ")) {
            return ReadFailure::new(code, &message[position + marker.len() + 2..]);
        }
    }
    ReadFailure::new(FailureCode::RenderUnavailable, message)
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use crate::access::contract::Budget;
    use crate::access::infrastructure::MemoryBudgetKeeper;
    use crate::browsing::application::{
        BrowsingApplication, BrowsingApplicationDeps, BrowsingSettings,
    };
    use crate::browsing::contract::{NetworkFilter, PageAction, Viewport};
    use crate::browsing::domain::{
        BrowseFailure, BrowseFailureKind, BrowseResult, DestinationGuard,
    };
    use crate::browsing::infrastructure::{
        DisabledBrowserEngine, MemoryBrowserEngine, MemoryPageScript, MemoryProfileStore,
    };
    use crate::kernel::{MemoryClock, OriginScope, UuidV7IdGenerator};
    use crate::reading::domain::RequestHeader;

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

    fn renderer(engine: Arc<dyn crate::browsing::domain::BrowserEngine>) -> LocalPageRenderer {
        LocalPageRenderer::new(Arc::new(BrowsingApplication::new(
            BrowsingApplicationDeps {
                engine,
                profiles: Arc::new(MemoryProfileStore::new()),
                guard: Arc::new(HostGuard),
                ids: Arc::new(UuidV7IdGenerator),
                clock: Arc::new(MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap())),
                budget: Budget::new(Arc::new(MemoryBudgetKeeper::unlimited())),
                settings: BrowsingSettings::default(),
            },
        )))
    }

    fn request(url: &str) -> RenderRequest {
        RenderRequest {
            address: WebAddress::new(url).unwrap(),
            scope: OriginScope::new(WebAddress::new(url).unwrap()),
            headers: vec![RequestHeader::new("accept-language", "es").unwrap()],
            cookies: Vec::new(),
            timeout: Duration::from_secs(5),
            wait_for: None,
            actions: Vec::new(),
            viewport: Viewport::DESKTOP,
            profile: None,
            blocked: Vec::new(),
            network: Some(NetworkFilter::everything()),
            picture: Some(PagePicture::Visible),
            should_include_frames: false,
            proxy: None,
            should_obey_robots: true,
            should_capture_accessibility: false,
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
        let renderer = renderer(engine());
        assert!(renderer.can_render());
        let page = renderer
            .render(&request("https://shop.example/"))
            .await
            .unwrap();
        assert_eq!(page.final_address.as_str(), "https://shop.example/");
        assert_eq!(page.status, 200);
        assert_eq!(page.content, "<html>rendered</html>");
        assert_eq!(page.screenshot.unwrap(), Bytes::from_static(b"png"));
        assert_eq!(page.network.unwrap()[0].address, "https://shop.example/");
    }

    #[tokio::test]
    async fn browser_failures_keep_their_meaning() {
        let renderer = renderer(engine());
        let code = |outcome: Result<RenderedPage, ReadFailure>| outcome.unwrap_err().code();
        assert_eq!(
            code(renderer.render(&request("https://private.example/")).await),
            FailureCode::BlockedAddress
        );
        assert_eq!(
            code(renderer.render(&request("https://robots.example/")).await),
            FailureCode::RobotsDisallowed
        );
        assert_eq!(
            code(renderer.render(&request("https://unknown.example/")).await),
            FailureCode::Unreachable
        );
        let mut ignoring = request("https://robots.example/");
        ignoring.should_obey_robots = false;
        assert!(renderer.render(&ignoring).await.is_ok());
        let mut acting = request("https://shop.example/");
        acting.actions = vec![PageAction::Click {
            selector: "#missing".to_owned(),
        }];
        assert_eq!(
            code(renderer.render(&acting).await),
            FailureCode::InvalidSelection
        );
        let mut with_profile = request("https://shop.example/");
        with_profile.profile = Some("nobody".to_owned());
        assert_eq!(
            code(renderer.render(&with_profile).await),
            FailureCode::RenderUnavailable
        );
    }

    #[tokio::test]
    async fn without_a_browser_nothing_can_render() {
        let renderer = renderer(Arc::new(DisabledBrowserEngine));
        assert!(!renderer.can_render());
        let failure = renderer
            .render(&request("https://shop.example/"))
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::RenderUnavailable);
    }
}
