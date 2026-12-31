use chrono::{DateTime, Utc};
use eventuary::domain_event;
use serde::{Deserialize, Serialize};

use crate::access::contract::KeyId;

use super::read_id::ReadId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceStepPayload {
    pub step: String,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judged_by: Option<String>,
    pub detail: String,
    pub elapsed_ms: u64,
    pub cost: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadResolved {
    pub read_id: ReadId,
    pub key_id: KeyId,
    pub address: String,
    pub final_address: String,
    pub parts: Vec<String>,
    pub step: String,
    pub status: u16,
    pub content_digest: String,
    pub content_bytes: u64,
    pub request_hash: Option<String>,
    pub cost: u64,
    pub elapsed_ms: u64,
    pub trace: Vec<TraceStepPayload>,
    pub resolved_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadFailed {
    pub read_id: ReadId,
    pub key_id: KeyId,
    pub address: String,
    pub parts: Vec<String>,
    pub failure_code: String,
    pub failure_detail: String,
    pub cost: u64,
    pub elapsed_ms: u64,
    pub trace: Vec<TraceStepPayload>,
    pub failed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadServedFromCache {
    pub read_id: ReadId,
    pub key_id: KeyId,
    pub address: String,
    pub final_address: String,
    pub parts: Vec<String>,
    pub source_read_id: ReadId,
    pub status: u16,
    pub content_digest: String,
    pub content_bytes: u64,
    pub request_hash: String,
    pub served_at: DateTime<Utc>,
}

domain_event!(ReadResolved, "/reading", "read.resolved", key = read_id);
domain_event!(ReadFailed, "/reading", "read.failed", key = read_id);
domain_event!(
    ReadServedFromCache,
    "/reading",
    "read.served_from_cache",
    key = read_id
);
