mod facade;
mod programs;
mod run_script;
mod scripting_settings;

#[cfg(test)]
mod tests;

use std::sync::Arc;

pub use programs::{
    GetProgram, ListPrograms, ProgramDto, RemoveProgram, SaveProgram, SaveProgramCommand,
};
pub use run_script::{RunScript, RunScriptCommand};
pub use scripting_settings::ScriptingSettings;

use crate::access::contract::Budget;
use crate::kernel::{Clock, IdGenerator};
use crate::scripting::domain::{
    ProgramHostProvider, ProgramRepository, ScriptRuntime, SourceTranslator, SourceVersioner,
};

pub const SCRIPT_API: &str = include_str!("script_api.d.ts");

pub struct ScriptingApplicationDeps {
    pub programs: Arc<dyn ProgramRepository>,
    pub translator: Arc<dyn SourceTranslator>,
    pub versioner: Arc<dyn SourceVersioner>,
    pub runtime: Arc<dyn ScriptRuntime>,
    pub hosts: Arc<dyn ProgramHostProvider>,
    pub budget: Budget,
    pub ids: Arc<dyn IdGenerator>,
    pub clock: Arc<dyn Clock>,
    pub settings: ScriptingSettings,
}

pub struct ScriptingApplication {
    pub run_script: RunScript,
    pub save_program: SaveProgram,
    pub remove_program: RemoveProgram,
    pub get_program: GetProgram,
    pub list_programs: ListPrograms,
}

impl ScriptingApplication {
    pub fn new(deps: ScriptingApplicationDeps) -> Self {
        Self {
            run_script: RunScript::new(
                Arc::clone(&deps.programs),
                Arc::clone(&deps.translator),
                deps.runtime,
                deps.hosts,
                deps.budget,
                deps.settings,
            ),
            save_program: SaveProgram::new(
                Arc::clone(&deps.programs),
                deps.translator,
                deps.versioner,
                deps.ids,
                Arc::clone(&deps.clock),
            ),
            remove_program: RemoveProgram::new(Arc::clone(&deps.programs), deps.clock),
            get_program: GetProgram::new(Arc::clone(&deps.programs)),
            list_programs: ListPrograms::new(deps.programs),
        }
    }
}
