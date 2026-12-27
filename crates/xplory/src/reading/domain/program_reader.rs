use async_trait::async_trait;
use serde_json::Value;
use xplory_address::WebAddress;

use crate::access::contract::{Caller, Cost};

use super::read_failure::ReadFailure;

#[async_trait]
pub trait ProgramReader: Send + Sync {
    async fn read(&self, program: &str, address: &WebAddress, caller: &Caller) -> ProgramAnswer;
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProgramAnswer {
    pub outcome: Result<Value, ReadFailure>,
    pub cost: Cost,
}

impl ProgramAnswer {
    pub fn refused(failure: ReadFailure) -> Self {
        Self {
            outcome: Err(failure),
            cost: Cost::FREE,
        }
    }
}
