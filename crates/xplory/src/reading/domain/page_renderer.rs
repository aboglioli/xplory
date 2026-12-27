use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use xplory_address::WebAddress;

use crate::browsing::contract::{AccessibleNode, BlockedResource, PageAction, Viewport};
use crate::kernel::OriginScope;

use super::document_fetcher::{RequestCookie, RequestHeader, Reuse};
use super::read_failure::ReadFailure;

#[async_trait]
pub trait PageRenderer: Send + Sync {
    fn can_render(&self) -> bool;
    fn name(&self) -> Option<String>;
    async fn render(&self, request: &RenderRequest) -> Result<RenderedPage, ReadFailure>;
}

#[derive(Debug, Clone)]
pub struct RenderRequest {
    pub address: WebAddress,
    pub scope: OriginScope,
    pub headers: Vec<RequestHeader>,
    pub cookies: Vec<RequestCookie>,
    pub timeout: Duration,
    pub wait_for: Option<String>,
    pub actions: Vec<PageAction>,
    pub viewport: Viewport,
    pub profile: Option<String>,
    pub proxy: Option<String>,
    pub blocked: Vec<BlockedResource>,
    pub captures: Vec<String>,
    pub should_include_frames: bool,
    pub should_obey_robots: bool,
    pub should_capture_screenshot: bool,
    pub should_capture_full_page: bool,
    pub should_record_network: bool,
    pub should_capture_accessibility: bool,
}

#[derive(Debug, Clone)]
pub struct RenderedPage {
    pub final_address: WebAddress,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub redirects: u32,
    pub content: String,
    pub is_truncated: bool,
    pub reuse: Reuse,
    pub screenshot: Option<Bytes>,
    pub network: Option<Vec<NetworkExchange>>,
    pub captured: Option<Vec<NetworkExchange>>,
    pub accessibility: Option<Vec<AccessibleNode>>,
    pub elapsed: Duration,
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
