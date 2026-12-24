use std::result::Result as StdResult;

use async_trait::async_trait;
use xplory_address::WebAddress;

use crate::kernel::Result;

use super::document_fetcher::FetchedDocument;
use super::field_rules::FieldRules;
use super::page::ExtractedParts;
use super::read_failure::ReadFailure;
use super::requested_parts::RequestedParts;

#[async_trait]
pub trait DocumentDecoder: Send + Sync {
    async fn decode(&self, document: &FetchedDocument) -> StdResult<PageDocument, ReadFailure>;
}

#[async_trait]
pub trait DocumentExtractor: Send + Sync {
    fn check(&self, request: &ExtractionRequest) -> Result<()>;

    async fn extract(
        &self,
        document: &PageDocument,
        request: &ExtractionRequest,
    ) -> StdResult<ExtractedParts, ReadFailure>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentKind {
    Markup,
    PlainText,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageDocument {
    pub address: WebAddress,
    pub content: String,
    pub kind: DocumentKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ContentSelection {
    pub include: Option<String>,
    pub exclude: Option<String>,
    pub should_keep_main_content_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractionRequest {
    pub parts: RequestedParts,
    pub selection: ContentSelection,
    pub query: Option<String>,
    pub fields: Option<FieldRules>,
    pub trail: Option<PageTrail>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageTrail {
    Links,
    Next(String),
}

impl ContentSelection {
    pub fn is_whole_page(&self) -> bool {
        self.include.is_none() && self.exclude.is_none()
    }
}
