use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use xplory_address::WebAddress;

use crate::browsing::contract::{
    AccessibleNode, BlockedResource, NetworkFilter, PageAction, Viewport,
};
use crate::kernel::OriginScope;

use super::document_extractor::PageDocument;
use super::document_fetcher::{RequestCookie, RequestHeader, Reuse, RobotsRule};
use super::open_page_reader::PagePicture;
use super::page_allowance::PageAllowance;
use super::read_failure::{FailureCode, ReadFailure};
use super::read_plan::ReadStep;

#[async_trait]
pub trait PageSource: Send + Sync {
    fn takes(&self, step: ReadStep) -> bool;
    fn name(&self) -> Option<String>;
    async fn acquire(
        &self,
        step: ReadStep,
        request: &PageRequest,
    ) -> Result<AcquiredPage, ReadFailure>;
}

#[derive(Clone, Default)]
pub struct PageSources(Vec<Arc<dyn PageSource>>);

#[derive(Debug, Clone)]
pub struct PageRequest {
    pub address: WebAddress,
    pub scope: OriginScope,
    pub headers: Vec<RequestHeader>,
    pub cookies: Vec<RequestCookie>,
    pub timeout: Option<Duration>,
    pub allowance: PageAllowance,
    pub robots: RobotsRule,
    pub proxy: Option<String>,
    pub document: DocumentNeed,
    pub should_keep_what_was_sent: bool,
    pub live: LivePage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentNeed {
    Required,
    IfReadable,
    Nothing,
}

#[derive(Debug, Clone, Default)]
pub struct LivePage {
    pub wait_for: Option<String>,
    pub actions: Vec<PageAction>,
    pub viewport: Viewport,
    pub profile: Option<String>,
    pub blocked: Vec<BlockedResource>,
    pub network: Option<NetworkFilter>,
    pub picture: Option<PagePicture>,
    pub should_include_frames: bool,
    pub should_capture_accessibility: bool,
}

#[derive(Debug, Clone)]
pub struct AcquiredPage {
    pub final_address: WebAddress,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub redirects: u32,
    pub elapsed: Duration,
    pub reuse: Reuse,
    pub document: Option<PageDocument>,
    pub is_document_cut: bool,
    pub is_truncated: bool,
    pub sent: Option<Bytes>,
    pub screenshot: Option<Bytes>,
    pub network: Option<Vec<NetworkExchange>>,
    pub accessibility: Option<Vec<AccessibleNode>>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NetworkExchange {
    pub address: String,
    pub method: String,
    pub status: Option<u16>,
    pub resource_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_truncated: bool,
}

impl PageSources {
    pub fn new(sources: Vec<Arc<dyn PageSource>>) -> Self {
        Self(sources)
    }

    pub fn can_take(&self, step: ReadStep) -> bool {
        self.source_of(step).is_some()
    }

    pub fn name_of(&self, step: ReadStep) -> Option<String> {
        self.source_of(step).and_then(|source| source.name())
    }

    pub async fn acquire(
        &self,
        step: ReadStep,
        request: &PageRequest,
    ) -> Result<AcquiredPage, ReadFailure> {
        let Some(source) = self.source_of(step) else {
            let detail = if step.drives_a_page() {
                "no browser is configured".to_owned()
            } else {
                format!("this server has no way to take the {} step", step.as_str())
            };
            return Err(ReadFailure::new(FailureCode::RenderUnavailable, detail));
        };
        let page = source.acquire(step, request).await?;
        if page.status >= 400 {
            return Err(ReadFailure::refused_with_status(page.status));
        }
        request.allowance.admit(
            page.sent.as_ref().map(Bytes::len),
            page.document
                .as_ref()
                .map(|document| document.content.len()),
        )?;
        if let Some(missing) = page.first_missing(step, request) {
            return Err(ReadFailure::new(
                FailureCode::RenderUnavailable,
                format!("this way of getting the page did not give {missing}"),
            ));
        }
        Ok(page.with_only_what_was_asked(request))
    }

    fn source_of(&self, step: ReadStep) -> Option<&Arc<dyn PageSource>> {
        self.0.iter().find(|source| source.takes(step))
    }
}

impl AcquiredPage {
    fn with_only_what_was_asked(self, request: &PageRequest) -> Self {
        let live = &request.live;
        Self {
            document: self
                .document
                .filter(|_| request.document != DocumentNeed::Nothing),
            sent: self.sent.filter(|_| request.should_keep_what_was_sent),
            screenshot: self.screenshot.filter(|_| live.picture.is_some()),
            network: self.network.filter(|_| live.network.is_some()),
            accessibility: self
                .accessibility
                .filter(|_| live.should_capture_accessibility),
            ..self
        }
    }

    fn first_missing(&self, step: ReadStep, request: &PageRequest) -> Option<&'static str> {
        let live = &request.live;
        let is_live = step.drives_a_page();
        [
            (
                "the page",
                request.document == DocumentNeed::Required && self.document.is_none(),
            ),
            (
                "the file as it was sent",
                request.should_keep_what_was_sent && self.sent.is_none(),
            ),
            (
                "a screenshot",
                is_live && live.picture.is_some() && self.screenshot.is_none(),
            ),
            (
                "the network requests",
                is_live && live.network.is_some() && self.network.is_none(),
            ),
            (
                "the accessibility tree",
                is_live && live.should_capture_accessibility && self.accessibility.is_none(),
            ),
        ]
        .into_iter()
        .find(|(_, is_missing)| *is_missing)
        .map(|(what, _)| what)
    }
}

impl PageRequest {
    pub fn carries_credentials(&self) -> bool {
        !self.cookies.is_empty()
            || self.headers.iter().any(RequestHeader::is_credential)
            || self.live.profile.is_some()
    }
}

#[cfg(test)]
mod tests {
    use crate::reading::domain::DocumentKind;

    use super::*;

    struct FixedPageSource(AcquiredPage);

    #[async_trait]
    impl PageSource for FixedPageSource {
        fn takes(&self, _step: ReadStep) -> bool {
            true
        }

        fn name(&self) -> Option<String> {
            None
        }

        async fn acquire(
            &self,
            _step: ReadStep,
            _request: &PageRequest,
        ) -> Result<AcquiredPage, ReadFailure> {
            Ok(self.0.clone())
        }
    }

    fn address() -> WebAddress {
        WebAddress::new("https://shop.example/").unwrap()
    }

    fn page() -> AcquiredPage {
        AcquiredPage {
            final_address: address(),
            status: 200,
            headers: Vec::new(),
            redirects: 0,
            elapsed: Duration::ZERO,
            reuse: Reuse::Anyone,
            document: Some(PageDocument {
                address: address(),
                content: "<p>page</p>".to_owned(),
                kind: DocumentKind::Markup,
            }),
            is_document_cut: false,
            is_truncated: false,
            sent: None,
            screenshot: None,
            network: None,
            accessibility: None,
        }
    }

    fn request() -> PageRequest {
        PageRequest {
            address: address(),
            scope: OriginScope::new(address()),
            headers: Vec::new(),
            cookies: Vec::new(),
            timeout: None,
            allowance: PageAllowance::up_to(1_000).unwrap(),
            robots: RobotsRule::Ignore,
            proxy: None,
            document: DocumentNeed::Required,
            should_keep_what_was_sent: false,
            live: LivePage::default(),
        }
    }

    async fn refused(step: ReadStep, page: AcquiredPage, request: PageRequest) -> FailureCode {
        PageSources::new(vec![Arc::new(FixedPageSource(page))])
            .acquire(step, &request)
            .await
            .unwrap_err()
            .code()
    }

    #[tokio::test]
    async fn a_source_that_leaves_out_what_was_asked_did_not_answer() {
        let without_a_document = AcquiredPage {
            document: None,
            ..page()
        };
        let mut file = request();
        file.should_keep_what_was_sent = true;
        let mut pictured = request();
        pictured.live.picture = Some(PagePicture::Visible);
        let mut recorded = request();
        recorded.live.network = Some(NetworkFilter::everything());
        let mut described = request();
        described.live.should_capture_accessibility = true;
        for (step, page, request) in [
            (ReadStep::Fetch, without_a_document, request()),
            (ReadStep::Fetch, page(), file),
            (ReadStep::Browser, page(), pictured),
            (ReadStep::Browser, page(), recorded),
            (ReadStep::Browser, page(), described),
        ] {
            assert_eq!(
                refused(step, page, request).await,
                FailureCode::RenderUnavailable
            );
        }
    }

    #[tokio::test]
    async fn a_page_over_the_limit_is_refused_whoever_got_it() {
        let limited = |limit| PageRequest {
            allowance: PageAllowance::up_to(limit).unwrap(),
            ..request()
        };
        let sent = AcquiredPage {
            sent: Some(Bytes::from_static(b"<p>a longer page</p>")),
            ..page()
        };
        assert_eq!(
            refused(ReadStep::Fetch, page(), limited(5)).await,
            FailureCode::TooLarge
        );
        assert_eq!(
            refused(ReadStep::Fetch, sent.clone(), limited(15)).await,
            FailureCode::TooLarge
        );
        let sources = PageSources::new(vec![Arc::new(FixedPageSource(sent))]);
        assert!(sources.acquire(ReadStep::Fetch, &limited(20)).await.is_ok());
    }

    #[tokio::test]
    async fn only_what_was_asked_leaves_a_source() {
        let source = AcquiredPage {
            sent: Some(Bytes::from_static(b"file")),
            screenshot: Some(Bytes::from_static(b"picture")),
            network: Some(Vec::new()),
            accessibility: Some(Vec::new()),
            ..page()
        };
        let sources = PageSources::new(vec![Arc::new(FixedPageSource(source))]);
        let plain = sources
            .acquire(ReadStep::Browser, &request())
            .await
            .unwrap();
        assert!(plain.document.is_some());
        assert!(plain.sent.is_none() && plain.screenshot.is_none());
        assert!(plain.network.is_none() && plain.accessibility.is_none());
        let mut everything = request();
        everything.document = DocumentNeed::Nothing;
        everything.should_keep_what_was_sent = true;
        everything.live.picture = Some(PagePicture::Visible);
        everything.live.network = Some(NetworkFilter::everything());
        everything.live.should_capture_accessibility = true;
        let full = sources
            .acquire(ReadStep::Browser, &everything)
            .await
            .unwrap();
        assert!(full.document.is_none());
        assert!(full.sent.is_some() && full.screenshot.is_some());
        assert_eq!(full.network, Some(Vec::new()));
        assert_eq!(full.accessibility, Some(Vec::new()));
    }
}
