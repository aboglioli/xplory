use async_trait::async_trait;
use serde::Serialize;

use crate::access::contract::Caller;
use crate::browsing::contract::{SessionStep, SessionStepDto};
use crate::kernel::Result;

use super::read_dto::{ReadContentDto, ReadDto, ReadNoteDto};
use super::read_request::ReadPageRequest;
use super::select_options::{ScopeOptions, SelectOptions};

#[async_trait]
pub trait ReadingFacade: Send + Sync {
    async fn read_page(&self, caller: Caller, request: ReadPageRequest) -> Result<ReadDto>;
    async fn read_open_page(&self, command: ReadOpenPageCommand) -> Result<OpenPageDto>;
}

#[derive(Debug, Clone)]
pub struct ReadOpenPageCommand {
    pub caller: Caller,
    pub session_id: String,
    pub steps: Vec<SessionStep>,
    pub scope: ScopeOptions,
    pub select: SelectOptions,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OpenPageDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<SessionStepDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<ReadContentDto>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<ReadNoteDto>,
}
