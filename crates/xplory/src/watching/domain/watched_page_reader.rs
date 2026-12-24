use async_trait::async_trait;
use serde_json::Value;

use crate::access::contract::{Caller, KeyId};
use crate::kernel::Result;

use super::watch_condition::Observation;

#[async_trait]
pub trait WatchedPageReader: Send + Sync {
    async fn observe(&self, caller: &Caller, request: &Value) -> Result<PageObservation>;
}

#[async_trait]
pub trait WatchOwnerDirectory: Send + Sync {
    async fn caller(&self, owner: KeyId) -> Result<OwnerStanding>;
    async fn charge(&self, owner: KeyId, cost: u64) -> Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerStanding {
    Active(Caller),
    OverBudget,
    Gone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageObservation {
    pub read_id: Option<String>,
    pub cost: u64,
    pub outcome: std::result::Result<Observation, String>,
}
