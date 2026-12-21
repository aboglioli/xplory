use std::sync::Arc;

use async_trait::async_trait;

use crate::scripting::domain::{
    ProgramHost, ProgramSource, RunnableSource, ScriptFailure, ScriptFailureKind, ScriptOutcome,
    ScriptRun, ScriptRuntime, SourceTranslator,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledScriptRuntime;

#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledSourceTranslator;

#[async_trait]
impl ScriptRuntime for DisabledScriptRuntime {
    fn name(&self) -> &str {
        "none"
    }

    async fn run(
        &self,
        _run: ScriptRun,
        _host: Arc<dyn ProgramHost>,
    ) -> Result<ScriptOutcome, ScriptFailure> {
        Err(disabled())
    }
}

impl SourceTranslator for DisabledSourceTranslator {
    fn translate(&self, _source: &ProgramSource) -> Result<RunnableSource, ScriptFailure> {
        Err(disabled())
    }
}

fn disabled() -> ScriptFailure {
    ScriptFailure::new(
        ScriptFailureKind::Runtime,
        "scripts are not enabled on this server",
    )
}
