use chrono::{DateTime, Utc};
use eventuary::domain_event;
use serde::{Deserialize, Serialize};

use super::capability::Capability;
use super::key_id::KeyId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyIssued {
    pub key_id: KeyId,
    pub name: String,
    pub prefix: String,
    pub capabilities: Vec<Capability>,
    pub profiles: Vec<String>,
    pub requests_per_minute: u32,
    pub concurrent_requests: u32,
    pub daily_cost: u64,
    pub expires_at: Option<DateTime<Utc>>,
    pub issued_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyRevoked {
    pub key_id: KeyId,
    pub revoked_at: DateTime<Utc>,
}

domain_event!(KeyIssued, "/access", "key.issued", key = key_id);
domain_event!(KeyRevoked, "/access", "key.revoked", key = key_id);
