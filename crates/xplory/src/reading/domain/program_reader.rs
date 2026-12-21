use async_trait::async_trait;
use serde_json::Value;
use xplory_address::WebAddress;

use crate::access::contract::Caller;

use super::read_failure::ReadFailure;

#[async_trait]
pub trait ProgramReader: Send + Sync {
    async fn read(
        &self,
        program: &str,
        address: &WebAddress,
        caller: &Caller,
    ) -> Result<Value, ReadFailure>;
}
