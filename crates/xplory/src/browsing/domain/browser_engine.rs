use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use xplory_address::WebAddress;

use crate::browsing::contract::{AccessibleNode, BlockedResource, PageAction, Viewport};

use super::scoped_headers::ScopedHeaders;

pub type BrowseResult<T> = Result<T, BrowseFailure>;

#[async_trait]
pub trait BrowserEngine: Send + Sync {
    fn is_available(&self) -> bool;
    fn name(&self) -> &str;
    async fn open(&self, options: &PageOptions) -> BrowseResult<Box<dyn BrowserPage>>;
}

#[async_trait]
pub trait BrowserPage: Send + Sync {
    async fn goto(&self, address: &WebAddress) -> BrowseResult<Landing>;
    async fn address(&self) -> BrowseResult<Option<WebAddress>>;
    async fn content(&self) -> BrowseResult<String>;
    async fn evaluate(&self, script: &str, argument: &Value) -> BrowseResult<Value>;
    async fn perform(&self, action: &PageAction) -> BrowseResult<()>;
    async fn screenshot(&self, should_capture_full_page: bool) -> BrowseResult<Bytes>;
    async fn accessibility(&self) -> BrowseResult<Vec<AccessibleNode>>;
    async fn exchanges(&self) -> Vec<PageExchange>;
    async fn cookies(&self) -> BrowseResult<Vec<BrowserCookie>>;
    async fn close(&self) -> BrowseResult<()>;
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Landing {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub redirects: u32,
}

impl Landing {
    pub fn with_status(status: u16) -> Self {
        Self {
            status,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageOptions {
    pub viewport: Viewport,
    pub timeout: Duration,
    pub headers: ScopedHeaders,
    pub cookies: Vec<BrowserCookie>,
    pub blocked: Vec<BlockedResource>,
    pub captures: Vec<String>,
    pub should_include_frames: bool,
    pub proxy: Option<String>,
    pub should_record_exchanges: bool,
}

impl PageOptions {
    pub fn captures(&self, address: &str) -> bool {
        self.captures
            .iter()
            .any(|part| address.contains(part.as_str()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    #[serde(default = "root_path")]
    pub path: String,
    #[serde(default)]
    pub expires: Option<i64>,
    #[serde(default, alias = "httpOnly")]
    pub http_only: bool,
    #[serde(default)]
    pub secure: bool,
    #[serde(default, alias = "sameSite")]
    pub same_site: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageExchange {
    pub address: String,
    pub method: String,
    pub status: Option<u16>,
    pub resource_kind: String,
    pub content_type: Option<String>,
    pub body: Option<String>,
    pub is_truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowseFailureKind {
    Unavailable,
    BlockedAddress,
    RobotsDisallowed,
    Timeout,
    Navigation,
    ElementNotFound,
    Script,
    ProfileBusy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseFailure {
    kind: BrowseFailureKind,
    detail: String,
}

impl BrowseFailure {
    pub fn new(kind: BrowseFailureKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    pub fn kind(&self) -> BrowseFailureKind {
        self.kind
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl BrowseFailureKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Unavailable => "render_unavailable",
            Self::BlockedAddress => "blocked_address",
            Self::RobotsDisallowed => "robots_disallowed",
            Self::Timeout => "timeout",
            Self::Navigation => "navigation_failed",
            Self::ElementNotFound => "element_not_found",
            Self::Script => "script_failed",
            Self::ProfileBusy => "profile_busy",
        }
    }
}

impl fmt::Display for BrowseFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.kind.as_str(), self.detail)
    }
}

impl std::error::Error for BrowseFailure {}

fn root_path() -> String {
    "/".to_owned()
}
