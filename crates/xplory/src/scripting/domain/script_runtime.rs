use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use crate::access::contract::{Caller, Cost};
use crate::kernel::RetryAdvice;

use super::program::ProgramSource;

pub trait SourceTranslator: Send + Sync {
    fn translate(&self, source: &ProgramSource) -> Result<RunnableSource, ScriptFailure>;
}

#[async_trait]
pub trait ScriptRuntime: Send + Sync {
    fn name(&self) -> &str;
    async fn run(
        &self,
        run: ScriptRun,
        host: Arc<dyn ProgramHost>,
    ) -> Result<ScriptOutcome, ScriptFailure>;
}

#[async_trait]
pub trait ProgramHost: Send + Sync {
    async fn call(&self, function: &str, argument: Value) -> Result<Value, String>;
    async fn finish(&self) -> Cost;
}

pub trait ProgramHostProvider: Send + Sync {
    fn host_for(&self, caller: &Caller) -> Arc<dyn ProgramHost>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnableSource(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptLimits {
    pub timeout: Duration,
    pub memory_bytes: usize,
    pub max_host_calls: usize,
    pub max_output_bytes: usize,
    pub max_log_lines: usize,
}

#[derive(Debug, Clone)]
pub struct ScriptRun {
    pub source: RunnableSource,
    pub input: Value,
    pub limits: ScriptLimits,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScriptOutcome {
    pub value: Value,
    pub logs: Vec<String>,
    pub host_calls: usize,
    pub elapsed: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptFailureKind {
    Syntax,
    Thrown,
    Timeout,
    OutOfMemory,
    TooManyCalls,
    OutputTooLarge,
    NeverFinished,
    Runtime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptFailure {
    kind: ScriptFailureKind,
    detail: String,
    logs: Vec<String>,
}

impl RunnableSource {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl ScriptFailure {
    pub fn new(kind: ScriptFailureKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
            logs: Vec::new(),
        }
    }

    pub fn with_logs(mut self, logs: Vec<String>) -> Self {
        self.logs = logs;
        self
    }

    pub fn kind(&self) -> ScriptFailureKind {
        self.kind
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }

    pub fn logs(&self) -> &[String] {
        &self.logs
    }
}

impl ScriptFailureKind {
    pub fn retry(&self) -> RetryAdvice {
        match self {
            Self::Runtime => RetryAdvice::Later,
            _ => RetryAdvice::WithChanges,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Syntax => "syntax_error",
            Self::Thrown => "script_threw",
            Self::Timeout => "timeout",
            Self::OutOfMemory => "out_of_memory",
            Self::TooManyCalls => "too_many_calls",
            Self::OutputTooLarge => "output_too_large",
            Self::NeverFinished => "never_finished",
            Self::Runtime => "runtime_failed",
        }
    }
}

impl fmt::Display for ScriptFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.kind.as_str(), self.detail)
    }
}

impl std::error::Error for ScriptFailure {}
