use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use serde_json::Value;
use xplory_address::WebAddress;

use crate::browsing::contract::{PageAction, Viewport};

use super::document_fetcher::{RequestCookie, RequestHeader};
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
    pub headers: Vec<RequestHeader>,
    pub cookies: Vec<RequestCookie>,
    pub timeout: Duration,
    pub wait_for: Option<String>,
    pub actions: Vec<PageAction>,
    pub viewport: Viewport,
    pub profile: Option<String>,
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
    pub screenshot: Option<Bytes>,
    pub network: Option<Vec<NetworkExchange>>,
    pub accessibility: Option<Value>,
    pub elapsed: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NetworkExchange {
    pub address: String,
    pub method: String,
    pub status: Option<u16>,
    pub resource_kind: String,
}
