use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::access::contract::{Caller, KeyId};
use crate::kernel::Result;

use super::watch_condition::Observation;

#[async_trait]
pub trait WatchedSourceReader: Send + Sync {
    async fn observe(&self, caller: &Caller, source: &WatchedSource) -> Result<SourceObservation>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchedSource {
    Page { address: String, request: Value },
    Program { name: String, input: Value },
}

#[async_trait]
pub trait WatchOwnerDirectory: Send + Sync {
    async fn caller(&self, owner: KeyId) -> Result<OwnerStanding>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerStanding {
    Active(Caller),
    OverBudget,
    Gone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceObservation {
    pub read_id: Option<String>,
    pub cost: u64,
    pub outcome: std::result::Result<Observation, String>,
}

impl WatchedSource {
    pub fn address(&self) -> Option<&str> {
        match self {
            Self::Page { address, .. } => Some(address),
            Self::Program { .. } => None,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Page { address, .. } => address,
            Self::Program { name, .. } => name,
        }
    }
}
