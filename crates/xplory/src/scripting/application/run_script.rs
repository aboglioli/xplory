use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::Semaphore;

use crate::access::contract::{Budget, Caller, Capability};
use crate::kernel::{DomainError, Result};
use crate::scripting::contract::{ProgramReferenceDto, RunDto, RunFailureCode, RunFailureDto};
use crate::scripting::domain::{
    ProgramHostProvider, ProgramName, ProgramRepository, ProgramSource, ScriptFailure,
    ScriptFailureKind, ScriptLimits, ScriptRun, ScriptRuntime, SourceTranslator,
};

use super::scripting_settings::ScriptingSettings;

#[derive(Debug, Clone)]
pub struct RunScriptCommand {
    pub caller: Caller,
    pub source: Option<String>,
    pub program: Option<String>,
    pub input: Value,
    pub timeout_ms: Option<u64>,
}

pub struct RunScript {
    programs: Arc<dyn ProgramRepository>,
    translator: Arc<dyn SourceTranslator>,
    runtime: Arc<dyn ScriptRuntime>,
    hosts: Arc<dyn ProgramHostProvider>,
    budget: Budget,
    settings: ScriptingSettings,
    running: Semaphore,
}

impl RunScript {
    pub fn new(
        programs: Arc<dyn ProgramRepository>,
        translator: Arc<dyn SourceTranslator>,
        runtime: Arc<dyn ScriptRuntime>,
        hosts: Arc<dyn ProgramHostProvider>,
        budget: Budget,
        settings: ScriptingSettings,
    ) -> Self {
        Self {
            programs,
            translator,
            runtime,
            hosts,
            budget,
            settings,
            running: Semaphore::new(settings.max_concurrent_runs.max(1)),
        }
    }

    pub async fn execute(&self, command: RunScriptCommand) -> Result<RunDto> {
        command.caller.require(Capability::Run)?;
        let timeout = match command.timeout_ms {
            None => self.settings.timeout,
            Some(0) => {
                return Err(DomainError::validation(
                    "timeout_ms",
                    "must be greater than zero",
                ));
            }
            Some(milliseconds) => {
                Duration::from_millis(milliseconds).min(self.settings.max_timeout)
            }
        };
        let (source, program) = match (command.source, command.program) {
            (Some(source), None) => (ProgramSource::new(&source)?, None),
            (None, Some(name)) => {
                let name = ProgramName::new(&name).map_err(|error| error.at("program"))?;
                let stored = self
                    .programs
                    .find_by_name(&name)
                    .await?
                    .filter(|program| !program.is_removed())
                    .ok_or_else(|| DomainError::not_found("program", &name))?;
                let reference = ProgramReferenceDto {
                    name: name.as_str().to_owned(),
                    version: stored.version().as_str().to_owned(),
                };
                (stored.source().clone(), Some(reference))
            }
            (Some(_), Some(_)) => {
                return Err(DomainError::contradiction(
                    "source",
                    "program",
                    "give either the source of a script or the name of a program, not both",
                ));
            }
            (None, None) => {
                return Err(DomainError::missing(
                    "source",
                    "say what to run: the source of a script, or the name of a stored program in program",
                ));
            }
        };
        let mut hold = self
            .budget
            .hold_exactly(&command.caller, self.settings.run_cost)
            .await?;
        hold.spend(self.settings.run_cost);
        let runnable = match self.translator.translate(&source) {
            Ok(runnable) => runnable,
            Err(failure) => {
                return Ok(failed(
                    &failure,
                    hold.settle().await.units(),
                    0,
                    0,
                    self.runtime.name().to_owned(),
                    program,
                ));
            }
        };
        let _permit = self
            .running
            .acquire()
            .await
            .map_err(|_| DomainError::unavailable("scripts cannot run right now"))?;
        let host = self.hosts.host_for(&command.caller);
        let started = Instant::now();
        let outcome = self
            .runtime
            .run(
                ScriptRun {
                    source: runnable,
                    input: command.input,
                    limits: ScriptLimits {
                        timeout,
                        memory_bytes: self.settings.memory_bytes,
                        max_host_calls: self.settings.max_host_calls,
                        max_output_bytes: self.settings.max_output_bytes,
                        max_log_lines: self.settings.max_log_lines,
                    },
                },
                Arc::clone(&host),
            )
            .await;
        let cost = (host.finish().await + hold.settle().await).units();
        let runtime = self.runtime.name().to_owned();
        Ok(match outcome {
            Ok(outcome) => RunDto {
                ok: true,
                value: Some(outcome.value),
                failure: None,
                logs: outcome.logs,
                cost,
                calls: outcome.host_calls,
                elapsed_ms: u64::try_from(outcome.elapsed.as_millis()).unwrap_or(u64::MAX),
                runtime,
                program,
            },
            Err(failure) => failed(
                &failure,
                cost,
                0,
                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                runtime,
                program,
            ),
        })
    }
}

fn failed(
    failure: &ScriptFailure,
    cost: u64,
    calls: usize,
    elapsed_ms: u64,
    runtime: String,
    program: Option<ProgramReferenceDto>,
) -> RunDto {
    RunDto {
        ok: false,
        value: None,
        failure: Some(RunFailureDto {
            code: match failure.kind() {
                ScriptFailureKind::Syntax => RunFailureCode::SyntaxError,
                ScriptFailureKind::Thrown => RunFailureCode::ScriptThrew,
                ScriptFailureKind::Timeout => RunFailureCode::Timeout,
                ScriptFailureKind::OutOfMemory => RunFailureCode::OutOfMemory,
                ScriptFailureKind::TooManyCalls => RunFailureCode::TooManyCalls,
                ScriptFailureKind::OutputTooLarge => RunFailureCode::OutputTooLarge,
                ScriptFailureKind::NeverFinished => RunFailureCode::NeverFinished,
                ScriptFailureKind::Runtime => RunFailureCode::RuntimeFailed,
            },
            detail: failure.detail().to_owned(),
            retry: failure.kind().retry(),
            retry_after_seconds: None,
        }),
        logs: failure.logs().to_vec(),
        cost,
        calls,
        elapsed_ms,
        runtime,
        program,
    }
}
