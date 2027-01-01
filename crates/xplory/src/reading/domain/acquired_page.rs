use std::time::Duration;

use bytes::Bytes;
use xplory_address::WebAddress;

use crate::browsing::contract::AccessibleNode;

use super::document_extractor::{DocumentKind, PageDocument};
use super::document_fetcher::Reuse;
use super::page_source::{DocumentNeed, PageRequest};
use super::read_failure::{FailureCode, ReadFailure};
use super::read_plan::ReadStep;

#[derive(Debug, Clone)]
#[must_use = "a page that is not returned was read for nothing"]
pub struct AcquiredPage {
    final_address: WebAddress,
    status: u16,
    headers: Vec<(String, String)>,
    redirects: u32,
    elapsed: Duration,
    reuse: Reuse,
    cut: PageCut,
    document: Option<PageDocument>,
    sent: Option<Bytes>,
    screenshot: Option<Bytes>,
    network: Option<Vec<NetworkExchange>>,
    accessibility: Option<Vec<AccessibleNode>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PageCut {
    #[default]
    Nothing,
    Answer,
    Document,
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

pub(super) fn is_successful_status(status: u16) -> bool {
    (200..300).contains(&status)
}

impl AcquiredPage {
    pub fn landed(final_address: WebAddress, status: u16) -> Result<Self, ReadFailure> {
        if !is_successful_status(status) {
            return Err(ReadFailure::refused_with_status(status));
        }
        Ok(Self {
            final_address,
            status,
            headers: Vec::new(),
            redirects: 0,
            elapsed: Duration::ZERO,
            reuse: Reuse::Nobody,
            cut: PageCut::Nothing,
            document: None,
            sent: None,
            screenshot: None,
            network: None,
            accessibility: None,
        })
    }

    pub fn answering(
        self,
        headers: Vec<(String, String)>,
        redirects: u32,
        elapsed: Duration,
    ) -> Self {
        Self {
            headers,
            redirects,
            elapsed,
            ..self
        }
    }

    pub fn reusable_by(self, reuse: Reuse) -> Self {
        Self { reuse, ..self }
    }

    pub fn cut_in(self, cut: PageCut) -> Self {
        Self { cut, ..self }
    }

    pub fn with_document(self, kind: DocumentKind, content: impl Into<String>) -> Self {
        Self {
            document: Some(PageDocument {
                address: self.final_address.clone(),
                content: content.into(),
                kind,
            }),
            ..self
        }
    }

    pub fn with_what_was_sent(self, sent: Bytes) -> Self {
        Self {
            sent: Some(sent),
            ..self
        }
    }

    pub fn with_screenshot(self, screenshot: Bytes) -> Self {
        Self {
            screenshot: Some(screenshot),
            ..self
        }
    }

    pub fn with_network(self, exchanges: Vec<NetworkExchange>) -> Self {
        Self {
            network: Some(exchanges),
            ..self
        }
    }

    pub fn with_accessibility(self, nodes: Vec<AccessibleNode>) -> Self {
        Self {
            accessibility: Some(nodes),
            ..self
        }
    }

    pub(super) fn admitted_for(
        self,
        step: ReadStep,
        request: &PageRequest,
    ) -> Result<Self, ReadFailure> {
        request.allowance.admit(
            self.sent.as_ref().map(Bytes::len),
            self.document
                .as_ref()
                .map(|document| document.content.len()),
        )?;
        if let Some(missing) = self.first_missing(step, request) {
            return Err(ReadFailure::new(
                FailureCode::RenderUnavailable,
                format!("this way of getting the page did not give {missing}"),
            ));
        }
        Ok(self.with_only_what_was_asked(request))
    }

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

    pub fn final_address(&self) -> &WebAddress {
        &self.final_address
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    pub fn redirects(&self) -> u32 {
        self.redirects
    }

    pub fn elapsed(&self) -> Duration {
        self.elapsed
    }

    pub fn reuse(&self) -> Reuse {
        self.reuse
    }

    pub fn is_truncated(&self) -> bool {
        self.cut != PageCut::Nothing
    }

    pub fn is_document_cut(&self) -> bool {
        self.cut == PageCut::Document
    }

    pub fn document(&self) -> Option<&PageDocument> {
        self.document.as_ref()
    }

    pub fn sent(&self) -> Option<&Bytes> {
        self.sent.as_ref()
    }

    pub fn screenshot(&self) -> Option<&Bytes> {
        self.screenshot.as_ref()
    }

    pub fn network(&self) -> Option<&[NetworkExchange]> {
        self.network.as_deref()
    }

    pub fn accessibility(&self) -> Option<&[AccessibleNode]> {
        self.accessibility.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address() -> WebAddress {
        WebAddress::new("https://shop.example/p/1").unwrap()
    }

    #[test]
    fn only_a_successful_final_status_is_a_page() {
        for status in [
            0,
            99,
            100,
            101,
            199,
            300,
            301,
            302,
            304,
            307,
            308,
            399,
            400,
            403,
            404,
            406,
            429,
            500,
            503,
            599,
            600,
            u16::MAX,
        ] {
            let refused = AcquiredPage::landed(address(), status).unwrap_err();
            assert_eq!(refused.code(), FailureCode::HttpError, "{status}");
            assert!(!is_successful_status(status), "{status}");
        }
        for status in [200, 201, 203, 204, 206, 299] {
            assert_eq!(
                AcquiredPage::landed(address(), status).unwrap().status(),
                status
            );
            assert!(is_successful_status(status), "{status}");
        }
    }

    #[test]
    fn a_page_is_kept_for_nobody_until_its_source_says_otherwise() {
        let page = AcquiredPage::landed(address(), 200).unwrap();
        assert_eq!(page.reuse(), Reuse::Nobody);
        assert_eq!(page.reusable_by(Reuse::Anyone).reuse(), Reuse::Anyone);
    }

    #[test]
    fn a_document_is_always_the_one_at_the_final_address_and_a_cut_one_is_a_cut_answer() {
        let page = AcquiredPage::landed(address(), 200)
            .unwrap()
            .with_document(DocumentKind::Markup, "<p>page</p>");
        assert_eq!(page.document().unwrap().address, address());
        let cut = |cut| {
            let page = page.clone().cut_in(cut);
            (page.is_truncated(), page.is_document_cut())
        };
        assert_eq!(cut(PageCut::Nothing), (false, false));
        assert_eq!(cut(PageCut::Answer), (true, false));
        assert_eq!(cut(PageCut::Document), (true, true));
    }
}
