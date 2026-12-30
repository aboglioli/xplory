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
    pub max_bytes: Option<u64>,
    pub robots: RobotsRule,
    pub proxy: Option<String>,
    pub document: DocumentNeed,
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
        if request.max_bytes.is_some_and(|limit| page.made() > limit) {
            return Err(ReadFailure::new(
                FailureCode::TooLarge,
                "the page is larger than the limit of this read",
            ));
        }
        Ok(page)
    }

    fn source_of(&self, step: ReadStep) -> Option<&Arc<dyn PageSource>> {
        self.0.iter().find(|source| source.takes(step))
    }
}

impl AcquiredPage {
    fn made(&self) -> u64 {
        match (&self.sent, &self.document) {
            (None, Some(document)) => document.content.len() as u64,
            _ => 0,
        }
    }
}

impl PageRequest {
    pub fn carries_credentials(&self) -> bool {
        !self.cookies.is_empty()
            || self.headers.iter().any(RequestHeader::is_credential)
            || self.live.profile.is_some()
    }
}
