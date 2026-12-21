use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::access::contract::{Caller, Capability};
use crate::kernel::{Clock, DomainError, IdGenerator, Result};
use crate::scripting::domain::{
    Program, ProgramName, ProgramRepository, ProgramSource, SourceTranslator, SourceVersioner,
};

#[derive(Debug, Clone)]
pub struct SaveProgramCommand {
    pub caller: Caller,
    pub name: String,
    pub description: String,
    pub source: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub owner: String,
    pub saved_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

pub struct SaveProgram {
    programs: Arc<dyn ProgramRepository>,
    translator: Arc<dyn SourceTranslator>,
    versioner: Arc<dyn SourceVersioner>,
    ids: Arc<dyn IdGenerator>,
    clock: Arc<dyn Clock>,
}

pub struct RemoveProgram {
    programs: Arc<dyn ProgramRepository>,
    clock: Arc<dyn Clock>,
}

pub struct GetProgram {
    programs: Arc<dyn ProgramRepository>,
}

pub struct ListPrograms {
    programs: Arc<dyn ProgramRepository>,
}

impl ProgramDto {
    fn of(program: &Program, should_include_source: bool) -> Self {
        Self {
            id: program.id().to_string(),
            name: program.name().as_str().to_owned(),
            description: program.description().to_owned(),
            version: program.version().as_str().to_owned(),
            owner: program.owner().to_string(),
            saved_at: program.saved_at().to_rfc3339(),
            source: should_include_source.then(|| program.source().as_str().to_owned()),
        }
    }
}

impl SaveProgram {
    pub fn new(
        programs: Arc<dyn ProgramRepository>,
        translator: Arc<dyn SourceTranslator>,
        versioner: Arc<dyn SourceVersioner>,
        ids: Arc<dyn IdGenerator>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            programs,
            translator,
            versioner,
            ids,
            clock,
        }
    }

    pub async fn execute(&self, command: SaveProgramCommand) -> Result<ProgramDto> {
        command.caller.require(Capability::Programs)?;
        let name = ProgramName::new(&command.name)?;
        let source = ProgramSource::new(&command.source)?;
        self.translator
            .translate(&source)
            .map_err(|failure| DomainError::validation("source", failure.detail()))?;
        let version = self.versioner.version(&source);
        let mut program = match self.programs.find_by_name(&name).await? {
            Some(mut program) => {
                program.replace(
                    command.caller.key_id(),
                    command.caller.can(Capability::Admin),
                    &command.description,
                    source,
                    version,
                    &*self.clock,
                )?;
                program
            }
            None => Program::create(
                name,
                command.caller.key_id(),
                &command.description,
                source,
                version,
                &*self.ids,
                &*self.clock,
            )?,
        };
        self.programs.save(&mut program).await?;
        Ok(ProgramDto::of(&program, true))
    }
}

impl RemoveProgram {
    pub fn new(programs: Arc<dyn ProgramRepository>, clock: Arc<dyn Clock>) -> Self {
        Self { programs, clock }
    }

    pub async fn execute(&self, caller: Caller, name: String) -> Result<()> {
        caller.require(Capability::Programs)?;
        let mut program = stored(&*self.programs, &name).await?;
        program.remove(caller.key_id(), caller.can(Capability::Admin), &*self.clock)?;
        self.programs.save(&mut program).await
    }
}

impl GetProgram {
    pub fn new(programs: Arc<dyn ProgramRepository>) -> Self {
        Self { programs }
    }

    pub async fn execute(&self, caller: Caller, name: String) -> Result<ProgramDto> {
        require_reader(&caller)?;
        Ok(ProgramDto::of(&stored(&*self.programs, &name).await?, true))
    }
}

impl ListPrograms {
    pub fn new(programs: Arc<dyn ProgramRepository>) -> Self {
        Self { programs }
    }

    pub async fn execute(&self, caller: Caller) -> Result<Vec<ProgramDto>> {
        require_reader(&caller)?;
        let programs = self.programs.list().await?;
        Ok(programs
            .iter()
            .map(|program| ProgramDto::of(program, false))
            .collect())
    }
}

fn require_reader(caller: &Caller) -> Result<()> {
    if caller.can(Capability::Programs) {
        return Ok(());
    }
    caller.require(Capability::Run)
}

async fn stored(programs: &dyn ProgramRepository, name: &str) -> Result<Program> {
    let name = ProgramName::new(name)?;
    programs
        .find_by_name(&name)
        .await?
        .filter(|program| !program.is_removed())
        .ok_or_else(|| DomainError::not_found("program", &name))
}
