use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::access::contract::Caller;
use crate::kernel::Result;

#[async_trait]
pub trait ScriptingFacade: Send + Sync {
    async fn run_program(&self, command: RunProgramCommand) -> Result<RunDto>;
}

#[derive(Debug, Clone)]
pub struct RunProgramCommand {
    pub caller: Caller,
    pub program: String,
    pub input: Value,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunDto {
    pub ok: bool,
    pub value: Option<Value>,
    pub failure: Option<RunFailureDto>,
    pub logs: Vec<String>,
    pub cost: u64,
    pub calls: usize,
    pub elapsed_ms: u64,
    pub runtime: String,
    pub program: Option<ProgramReferenceDto>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFailureDto {
    pub code: String,
    pub detail: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramReferenceDto {
    pub name: String,
    pub version: String,
}
