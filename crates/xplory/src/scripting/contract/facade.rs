use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::access::contract::Caller;
use crate::kernel::{Result, RetryAdvice};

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
/// One run of a script. `ok` says whether it returned a value; when it did not, `failure` says
/// why and the HTTP status of this answer is still 200.
pub struct RunDto {
    pub ok: bool,
    /// What the function returned, as JSON; `null` when it returned nothing. Absent when it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Value>))]
    pub value: Option<Value>,
    /// Present when `ok` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<RunFailureDto>,
    /// What the script wrote with `console.log`.
    pub logs: Vec<String>,
    /// Cost units charged: the run itself plus everything the script read or searched.
    pub cost: u64,
    /// How many times the script called the server.
    pub calls: usize,
    pub elapsed_ms: u64,
    /// The sandbox that ran it.
    #[cfg_attr(feature = "openapi", schema(example = "quickjs"))]
    pub runtime: String,
    /// The stored program that ran, when the run named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<ProgramReferenceDto>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFailureDto {
    pub code: RunFailureCode,
    /// One sentence for a person; for `script_threw`, the message of the error.
    pub detail: String,
    /// What to do next.
    pub retry: RetryAdvice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunFailureCode {
    /// The source is not one valid function.
    SyntaxError,
    /// The function threw or rejected.
    ScriptThrew,
    Timeout,
    OutOfMemory,
    /// The script called the server more often than a run allows.
    TooManyCalls,
    /// The returned value is larger than a run allows.
    OutputTooLarge,
    /// The function returned a promise that never settled.
    NeverFinished,
    /// The sandbox itself failed.
    RuntimeFailed,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramReferenceDto {
    pub name: String,
    pub version: String,
}

impl RunFailureCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SyntaxError => "syntax_error",
            Self::ScriptThrew => "script_threw",
            Self::Timeout => "timeout",
            Self::OutOfMemory => "out_of_memory",
            Self::TooManyCalls => "too_many_calls",
            Self::OutputTooLarge => "output_too_large",
            Self::NeverFinished => "never_finished",
            Self::RuntimeFailed => "runtime_failed",
        }
    }
}
