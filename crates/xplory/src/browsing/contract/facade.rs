use std::result::Result as StdResult;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::access::contract::{Caller, ProfileName};
use crate::kernel::Result;

use super::browse_failure::RenderFailure;
use super::network_filter::NetworkFilter;
use super::page_action::{BlockedResource, PageAction, Viewport};

#[async_trait]
pub trait BrowsingFacade: Send + Sync {
    fn can_render(&self) -> bool;
    fn engine(&self) -> Option<String>;
    async fn render_page(
        &self,
        command: RenderPageCommand,
    ) -> StdResult<RenderedPageDto, RenderFailure>;
    async fn open_session(
        &self,
        caller: Caller,
        profile: Option<ProfileName>,
        viewport: Option<Viewport>,
    ) -> Result<OpenedSessionDto>;
    async fn run_session_step(&self, command: SessionStepCommand) -> Result<SessionStepDto>;
    async fn run_session(&self, command: RunSessionCommand) -> Result<SessionRunDto>;
    async fn close_session(&self, caller: Caller, session_id: String) -> Result<()>;
}

/// One element of a page as assistive technology sees it.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessibleNode {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RenderPageCommand {
    pub url: String,
    pub home_url: String,
    pub headers: Vec<(String, String)>,
    pub cookies: Vec<(String, String)>,
    pub timeout_ms: u64,
    pub wait_for: Option<String>,
    pub actions: Vec<PageAction>,
    pub viewport: Viewport,
    pub profile: Option<ProfileName>,
    pub proxy: Option<String>,
    pub blocked: Vec<BlockedResource>,
    pub network: Option<NetworkFilter>,
    pub should_include_frames: bool,
    pub should_obey_robots: bool,
    pub should_capture_screenshot: bool,
    pub should_capture_full_page: bool,
    pub should_capture_accessibility: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderedPageDto {
    pub final_url: String,
    pub status: u16,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub redirects: u32,
    pub content: String,
    pub is_truncated: bool,
    pub screenshot_base64: Option<String>,
    pub network: Option<Vec<PageExchangeDto>>,
    pub accessibility: Option<Vec<AccessibleNode>>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageExchangeDto {
    pub url: String,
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

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDto {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The address the page is at. Absent until it opens one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub opened_at: String,
    pub last_used_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedSessionDto {
    pub session: SessionDto,
    pub cost: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum SessionStep {
    Goto {
        url: String,
        #[serde(default)]
        ignore_robots: bool,
    },
    Act {
        #[serde(flatten)]
        action: PageAction,
    },
    Evaluate {
        script: String,
        #[serde(default)]
        argument: Value,
    },
    Content,
    Text,
    Find {
        text: String,
    },
    Screenshot {
        #[serde(default)]
        full_page: bool,
    },
}

#[derive(Debug, Clone)]
pub struct RunSessionCommand {
    pub caller: Caller,
    pub session_id: String,
    pub steps: Vec<SessionStep>,
    pub view: Option<SessionView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionView {
    Markup,
    WithViewportPicture,
    WithWholePicture,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionRunDto {
    pub steps: Vec<SessionStepDto>,
    pub view: Option<SessionViewDto>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionViewDto {
    pub url: String,
    pub content: String,
    pub is_truncated: bool,
    pub screenshot_base64: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SessionStepCommand {
    pub caller: Caller,
    pub session_id: String,
    pub step: SessionStep,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionStepDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot_base64: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BrowserTrafficDto {
    pub forwarded: u64,
    pub refused: u64,
    pub unreachable: u64,
    pub malformed: u64,
    pub bytes_sent: u64,
    pub bytes_received: u64,
}
