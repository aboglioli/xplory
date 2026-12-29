use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::access::contract::{Caller, KeyId};
use crate::kernel::Result;

use super::watch_condition::Observation;

const REDACTED: &str = "redacted";
const PLAIN_ACTION_FIELDS: [&str; 5] = ["do", "selector", "contains", "key", "milliseconds"];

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

    pub fn without_secrets(&self) -> Self {
        match self {
            Self::Page { address, request } => Self::Page {
                address: address.clone(),
                request: redacted_request(request.clone()),
            },
            Self::Program { name, .. } => Self::Program {
                name: name.clone(),
                input: Value::from(REDACTED),
            },
        }
    }
}

fn redacted_request(mut request: Value) -> Value {
    let redact = |value: &mut Value| *value = Value::from(REDACTED);
    for group in ["/request/headers", "/request/cookies"] {
        if let Some(values) = request.pointer_mut(group).and_then(Value::as_object_mut) {
            values.values_mut().for_each(redact);
        }
    }
    if let Some(actions) = request
        .pointer_mut("/page/actions")
        .and_then(Value::as_array_mut)
    {
        actions
            .iter_mut()
            .filter_map(Value::as_object_mut)
            .flat_map(|action| action.iter_mut())
            .filter(|(name, _)| !PLAIN_ACTION_FIELDS.contains(&name.as_str()))
            .for_each(|(_, value)| redact(value));
    }
    request
}
