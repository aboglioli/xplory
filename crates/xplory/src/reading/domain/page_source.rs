use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use xplory_address::WebAddress;

use crate::access::contract::ProfileName;
use crate::browsing::contract::{BlockedResource, NetworkFilter, PageAction, Viewport};
use crate::kernel::OriginScope;

use super::acquired_page::AcquiredPage;
use super::document_fetcher::{RequestCookie, RequestHeader, RobotsRule};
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
    pub profile: Option<ProfileName>,
    pub blocked: Vec<BlockedResource>,
    pub network: Option<NetworkFilter>,
    pub picture: Option<PagePicture>,
    pub should_include_frames: bool,
    pub should_capture_accessibility: bool,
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
        source
            .acquire(step, request)
            .await?
            .admitted_for(step, request)
    }

    fn source_of(&self, step: ReadStep) -> Option<&Arc<dyn PageSource>> {
        self.0.iter().find(|source| source.takes(step))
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
    use bytes::Bytes;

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

    fn blank() -> AcquiredPage {
        AcquiredPage::landed(address(), 200).unwrap()
    }

    fn page() -> AcquiredPage {
        blank().with_document(DocumentKind::Markup, "<p>page</p>")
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
        let mut file = request();
        file.should_keep_what_was_sent = true;
        let mut pictured = request();
        pictured.live.picture = Some(PagePicture::Visible);
        let mut recorded = request();
        recorded.live.network = Some(NetworkFilter::everything());
        let mut described = request();
        described.live.should_capture_accessibility = true;
        for (step, page, request) in [
            (ReadStep::Fetch, blank(), request()),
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
        let sent = page().with_what_was_sent(Bytes::from_static(b"<p>a longer page</p>"));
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
        let source = page()
            .with_what_was_sent(Bytes::from_static(b"file"))
            .with_screenshot(Bytes::from_static(b"picture"))
            .with_network(Vec::new())
            .with_accessibility(Vec::new());
        let sources = PageSources::new(vec![Arc::new(FixedPageSource(source))]);
        let plain = sources
            .acquire(ReadStep::Browser, &request())
            .await
            .unwrap();
        assert!(plain.document().is_some());
        assert!(plain.sent().is_none() && plain.screenshot().is_none());
        assert!(plain.network().is_none() && plain.accessibility().is_none());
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
        assert!(full.document().is_none());
        assert!(full.sent().is_some() && full.screenshot().is_some());
        assert!(full.network().is_some());
        assert!(full.accessibility().is_some());
    }
}
