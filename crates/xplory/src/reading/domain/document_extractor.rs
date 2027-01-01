use std::result::Result as StdResult;

use async_trait::async_trait;
use serde_json::Value;
use xplory_address::WebAddress;

use crate::kernel::Result;

use super::document_fetcher::FetchedDocument;
use super::field_rules::FieldRules;
use super::page::{ExtractedParts, PageSignals, SelectionNote};
use super::page_source::DocumentNeed;
use super::passage_search::PassageSearch;
use super::read_failure::ReadFailure;
use super::requested_parts::{Part, RequestedParts};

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

#[async_trait]
pub trait PageInspector: Send + Sync {
    async fn inspect(&self, document: &PageDocument) -> StdResult<PageSignals, ReadFailure>;
}

#[async_trait]
pub trait DataPicker: Send + Sync {
    fn check_rules(&self, option: &str, rules: &FieldRules) -> Result<()>;

    async fn pick(&self, documents: Vec<String>, rules: &FieldRules, option: &str) -> Vec<Picked>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum Picked {
    Values(Value, Vec<SelectionNote>),
    NotData,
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
pub struct PageScope {
    pub include: Option<String>,
    pub exclude: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractionRequest {
    pub parts: RequestedParts,
    pub scope: PageScope,
    pub regions: Vec<(Part, PageScope)>,
    pub article_parts: Vec<Part>,
    pub passages: Option<PassageSearch>,
    pub fields: Option<FieldRules>,
    pub trail: Option<PageTrail>,
}

impl ExtractionRequest {
    pub fn body_option(&self) -> Option<&'static str> {
        [
            ("follow", self.trail.is_some()),
            ("scope", !self.scope.is_whole_page()),
        ]
        .into_iter()
        .find(|(_, is_given)| *is_given)
        .map(|(option, _)| option)
    }

    pub fn document_need(&self) -> DocumentNeed {
        if !self.parts.is_answered_without_reading_the_page() {
            return DocumentNeed::Required;
        }
        if self.trail.is_some() {
            return DocumentNeed::IfReadable;
        }
        DocumentNeed::Nothing
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageTrail {
    Links,
    Next(String),
}

impl PageScope {
    pub fn is_whole_page(&self) -> bool {
        self.include.is_none() && self.exclude.is_none()
    }
}
