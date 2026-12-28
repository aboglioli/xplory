use async_trait::async_trait;
use bytes::Bytes;
use xplory_address::WebAddress;

use crate::access::contract::Caller;
use crate::browsing::contract::{SessionStep, SessionStepDto};
use crate::kernel::Result;

#[async_trait]
pub trait OpenPageReader: Send + Sync {
    async fn drive(&self, caller: &Caller, page: &str, visit: PageVisit) -> Result<DrivenPage>;
}

#[derive(Debug, Clone)]
pub struct PageVisit {
    pub steps: Vec<SessionStep>,
    pub should_take_a_snapshot: bool,
    pub picture: Option<PagePicture>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrivenPage {
    pub steps: Vec<SessionStepDto>,
    pub snapshot: Option<OpenPageSnapshot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagePicture {
    Visible,
    Whole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPageSnapshot {
    pub address: WebAddress,
    pub markup: String,
    pub is_truncated: bool,
    pub picture: Option<Bytes>,
}
