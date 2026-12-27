use std::sync::{Arc, OnceLock, Weak};

use async_trait::async_trait;
use serde_json::{Value, json};
use xplory_address::WebAddress;

use crate::access::contract::{Caller, Cost};
use crate::kernel::DomainError;
use crate::reading::domain::{FailureCode, ProgramAnswer, ProgramReader, ReadFailure};
use crate::scripting::contract::{RunProgramCommand, ScriptingFacade};

#[derive(Default)]
pub struct LocalProgramReader {
    scripting: OnceLock<Weak<dyn ScriptingFacade>>,
}

impl LocalProgramReader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn connect(&self, scripting: &Arc<dyn ScriptingFacade>) {
        let _ = self.scripting.set(Arc::downgrade(scripting));
    }
}

#[async_trait]
impl ProgramReader for LocalProgramReader {
    async fn read(&self, program: &str, address: &WebAddress, caller: &Caller) -> ProgramAnswer {
        let Some(scripting) = self.scripting.get().and_then(Weak::upgrade) else {
            return ProgramAnswer::refused(ReadFailure::new(
                FailureCode::ProgramFailed,
                "programs are not available",
            ));
        };
        let run = match scripting
            .run_program(RunProgramCommand {
                caller: caller.clone(),
                program: program.to_owned(),
                input: json!({ "url": address.as_str() }),
            })
            .await
        {
            Ok(run) => run,
            Err(error) => return ProgramAnswer::refused(refused(error)),
        };
        let outcome = match (run.ok, run.failure) {
            (true, _) => Ok(run.value.unwrap_or(Value::Null)),
            (false, Some(failure)) => Err(ReadFailure::new(
                FailureCode::ProgramFailed,
                format!("{}: {}", failure.code.as_str(), failure.detail),
            )),
            (false, None) => Err(ReadFailure::new(
                FailureCode::ProgramFailed,
                "the program failed",
            )),
        };
        ProgramAnswer {
            outcome,
            cost: Cost::new(run.cost),
        }
    }
}

fn refused(error: DomainError) -> ReadFailure {
    ReadFailure::new(FailureCode::ProgramFailed, error.to_string())
}
