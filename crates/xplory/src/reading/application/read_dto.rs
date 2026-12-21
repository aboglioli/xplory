use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::reading::domain::{
    NetworkExchange, PageLink, PageMetadata, PageResource, ReadOutcome, ReadRecord, StructuredData,
    TraceStep,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadDto {
    pub id: String,
    pub ok: bool,
    pub url: String,
    pub final_url: Option<String>,
    pub status: Option<u16>,
    pub via: Option<String>,
    pub cached: bool,
    pub cost: u64,
    pub elapsed_ms: u64,
    pub recorded_at: String,
    pub failure: Option<FailureDto>,
    pub content: Option<ReadContentDto>,
    pub trace: Vec<TraceStepDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureDto {
    pub code: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceStepDto {
    pub step: String,
    pub outcome: String,
    pub detail: String,
    pub elapsed_ms: u64,
    pub cost: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadContentDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<PageMetadata>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<PageLink>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured: Option<StructuredData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resources: Option<Vec<PageResource>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excerpts: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response: Option<ResponseDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<ScreenshotDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<Vec<NetworkExchange>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accessibility: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub truncated: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseDto {
    pub status: u16,
    pub final_url: String,
    pub headers: Vec<(String, String)>,
    pub redirects: u32,
    pub elapsed_ms: u64,
    pub is_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotDto {
    pub media_type: String,
    pub base64: String,
}

impl ReadDto {
    pub fn new(record: &ReadRecord, content: Option<ReadContentDto>) -> Self {
        let (via, failure, is_cached) = match record.outcome() {
            ReadOutcome::Resolved { step, .. } => (Some(step.as_str().to_owned()), None, false),
            ReadOutcome::ServedFromCache { .. } => (Some("cache".to_owned()), None, true),
            ReadOutcome::Failed(failure) => (
                None,
                Some(FailureDto {
                    code: failure.code().as_str().to_owned(),
                    detail: failure.detail().to_owned(),
                }),
                false,
            ),
        };
        Self {
            id: record.id().to_string(),
            ok: failure.is_none(),
            url: record.intent().address.as_str().to_owned(),
            final_url: record
                .content()
                .map(|content| content.final_address.as_str().to_owned()),
            status: record.content().map(|content| content.status),
            via,
            cached: is_cached,
            cost: record.effort().cost.units(),
            elapsed_ms: record.effort().elapsed_ms,
            recorded_at: record.recorded_at().to_rfc3339(),
            failure,
            content,
            trace: record
                .effort()
                .trace
                .iter()
                .map(TraceStepDto::from)
                .collect(),
        }
    }
}

impl From<&TraceStep> for TraceStepDto {
    fn from(step: &TraceStep) -> Self {
        Self {
            step: step.step.clone(),
            outcome: step.outcome.as_str().to_owned(),
            detail: step.detail.clone(),
            elapsed_ms: step.elapsed_ms,
            cost: step.cost.units(),
        }
    }
}
