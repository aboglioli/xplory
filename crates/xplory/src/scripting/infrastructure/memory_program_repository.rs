use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use crate::event_log::MemoryEventLog;
use crate::kernel::{DomainError, Result};
use crate::scripting::contract::ProgramId;
use crate::scripting::domain::{Program, ProgramName, ProgramRepository, RestoreProgram};

pub struct MemoryProgramRepository {
    rows: Mutex<BTreeMap<ProgramId, RestoreProgram>>,
    events: Arc<MemoryEventLog>,
}

impl MemoryProgramRepository {
    pub fn new(events: Arc<MemoryEventLog>) -> Self {
        Self {
            rows: Mutex::new(BTreeMap::new()),
            events,
        }
    }

    fn restore(row: &RestoreProgram) -> Result<Program> {
        Program::new(RestoreProgram {
            id: row.id,
            name: row.name.clone(),
            owner: row.owner,
            description: row.description.clone(),
            source: row.source.clone(),
            version: row.version.clone(),
            saved_at: row.saved_at,
            removed_at: row.removed_at,
            aggregate_version: row.aggregate_version,
        })
    }
}

#[async_trait]
impl ProgramRepository for MemoryProgramRepository {
    async fn find_by_name(&self, name: &ProgramName) -> Result<Option<Program>> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        rows.values()
            .find(|row| row.name == *name)
            .map(Self::restore)
            .transpose()
    }

    async fn list(&self) -> Result<Vec<Program>> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut programs = rows
            .values()
            .filter(|row| row.removed_at.is_none())
            .map(Self::restore)
            .collect::<Result<Vec<_>>>()?;
        programs.sort_by(|left, right| left.name().cmp(right.name()));
        Ok(programs)
    }

    async fn save(&self, program: &mut Program) -> Result<()> {
        let mut rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(changes) = program.take_changes() else {
            return Ok(());
        };
        if rows.get(&program.id()).map(|row| row.aggregate_version) != changes.expected() {
            return Err(DomainError::conflict(
                "the program changed since it was loaded",
            ));
        }
        if changes.is_creation() && rows.values().any(|row| row.name == *program.name()) {
            return Err(DomainError::conflict(
                "a program with this name already exists",
            ));
        }
        rows.insert(
            program.id(),
            RestoreProgram {
                id: program.id(),
                name: program.name().clone(),
                owner: program.owner(),
                description: program.description().to_owned(),
                source: program.source().clone(),
                version: program.version().clone(),
                saved_at: program.saved_at(),
                removed_at: program.removed_at(),
                aggregate_version: changes.version(),
            },
        );
        self.events.append(changes.events());
        Ok(())
    }
}
