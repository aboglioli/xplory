use async_trait::async_trait;
use serde_json::Value;

use crate::kernel::Result;
use crate::scripting::contract::{RunDto, RunProgramCommand, ScriptingFacade};

use super::ScriptingApplication;
use super::run_script::RunScriptCommand;

#[async_trait]
impl ScriptingFacade for ScriptingApplication {
    async fn run_program(&self, command: RunProgramCommand) -> Result<RunDto> {
        self.run_script
            .execute(RunScriptCommand {
                caller: command.caller,
                source: None,
                program: Some(command.program),
                input: if command.input.is_null() {
                    Value::Null
                } else {
                    command.input
                },
                timeout_ms: None,
            })
            .await
    }
}
