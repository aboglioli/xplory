use std::fmt;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use eventuary::{AggregateVersion, Changes, EventCollector, OrganizationId};

use crate::access::contract::KeyId;
use crate::kernel::{Clock, DomainError, IdGenerator, Result};
use crate::scripting::contract::{ProgramId, ProgramRemoved, ProgramSaved};

const MAX_SOURCE_BYTES: usize = 200 * 1024;
const MAX_DESCRIPTION_CHARS: usize = 500;

#[async_trait]
pub trait ProgramRepository: Send + Sync {
    async fn find_by_name(&self, name: &ProgramName) -> Result<Option<Program>>;
    async fn list(&self) -> Result<Vec<Program>>;
    async fn save(&self, program: &mut Program) -> Result<()>;
}

pub trait SourceVersioner: Send + Sync {
    fn version(&self, source: &ProgramSource) -> SourceVersion;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProgramName(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramSource(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceVersion(String);

pub struct Program {
    id: ProgramId,
    name: ProgramName,
    owner: KeyId,
    description: String,
    source: ProgramSource,
    version: SourceVersion,
    saved_at: DateTime<Utc>,
    removed_at: Option<DateTime<Utc>>,
    events: EventCollector,
}

pub struct RestoreProgram {
    pub id: ProgramId,
    pub name: ProgramName,
    pub owner: KeyId,
    pub description: String,
    pub source: ProgramSource,
    pub version: SourceVersion,
    pub saved_at: DateTime<Utc>,
    pub removed_at: Option<DateTime<Utc>>,
    pub aggregate_version: AggregateVersion,
}

impl ProgramName {
    pub fn new(text: &str) -> Result<Self> {
        let is_valid = !text.is_empty()
            && text.len() <= 64
            && text.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
            })
            && text
                .bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_lowercase());
        if !is_valid {
            return Err(DomainError::validation(
                "name",
                "must start with a letter and hold 1 to 64 lowercase letters, digits, dashes or underscores",
            ));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProgramName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl ProgramSource {
    pub fn new(text: &str) -> Result<Self> {
        if text.trim().is_empty() {
            return Err(DomainError::validation("source", "must not be empty"));
        }
        if text.len() > MAX_SOURCE_BYTES {
            return Err(DomainError::validation(
                "source",
                format!("must be at most {MAX_SOURCE_BYTES} bytes"),
            ));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl SourceVersion {
    pub fn new(text: &str) -> Result<Self> {
        if !(8..=128).contains(&text.len()) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(DomainError::validation(
                "version",
                "is not a source version",
            ));
        }
        Ok(Self(text.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Program {
    pub fn create(
        name: ProgramName,
        owner: KeyId,
        description: &str,
        source: ProgramSource,
        version: SourceVersion,
        ids: &dyn IdGenerator,
        clock: &dyn Clock,
    ) -> Result<Self> {
        let description = checked_description(description)?;
        let id = ProgramId::generate(ids);
        let now = clock.now();
        let mut events = EventCollector::new(OrganizationId::platform());
        events.record(
            saved(id, &name, owner, &description, &source, &version, now),
            now,
        )?;
        Ok(Self {
            id,
            name,
            owner,
            description,
            source,
            version,
            saved_at: now,
            removed_at: None,
            events,
        })
    }

    pub fn new(restore: RestoreProgram) -> Result<Self> {
        Ok(Self {
            id: restore.id,
            name: restore.name,
            owner: restore.owner,
            description: checked_description(&restore.description)?,
            source: restore.source,
            version: restore.version,
            saved_at: restore.saved_at,
            removed_at: restore.removed_at,
            events: EventCollector::restored(
                OrganizationId::platform(),
                restore.aggregate_version,
            )?,
        })
    }

    pub fn replace(
        &mut self,
        editor: KeyId,
        can_edit_any: bool,
        description: &str,
        source: ProgramSource,
        version: SourceVersion,
        clock: &dyn Clock,
    ) -> Result<()> {
        self.ensure_editable_by(editor, can_edit_any)?;
        let description = checked_description(description)?;
        if self.removed_at.is_none() && self.version == version && self.description == description {
            return Ok(());
        }
        let now = clock.now();
        self.events.record(
            saved(
                self.id,
                &self.name,
                self.owner,
                &description,
                &source,
                &version,
                now,
            ),
            now,
        )?;
        self.description = description;
        self.source = source;
        self.version = version;
        self.saved_at = now;
        self.removed_at = None;
        Ok(())
    }

    pub fn remove(&mut self, editor: KeyId, can_edit_any: bool, clock: &dyn Clock) -> Result<()> {
        self.ensure_editable_by(editor, can_edit_any)?;
        if self.removed_at.is_some() {
            return Ok(());
        }
        let now = clock.now();
        self.events.record(
            ProgramRemoved {
                program_id: self.id,
                name: self.name.as_str().to_owned(),
                removed_at: now,
            },
            now,
        )?;
        self.removed_at = Some(now);
        Ok(())
    }

    fn ensure_editable_by(&self, editor: KeyId, can_edit_any: bool) -> Result<()> {
        if can_edit_any || self.owner == editor {
            return Ok(());
        }
        Err(DomainError::forbidden(format!(
            "the program {} belongs to another key",
            self.name
        )))
    }

    pub fn take_changes(&mut self) -> Option<Changes> {
        self.events.take_changes()
    }

    pub fn id(&self) -> ProgramId {
        self.id
    }

    pub fn name(&self) -> &ProgramName {
        &self.name
    }

    pub fn owner(&self) -> KeyId {
        self.owner
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn source(&self) -> &ProgramSource {
        &self.source
    }

    pub fn version(&self) -> &SourceVersion {
        &self.version
    }

    pub fn saved_at(&self) -> DateTime<Utc> {
        self.saved_at
    }

    pub fn removed_at(&self) -> Option<DateTime<Utc>> {
        self.removed_at
    }

    pub fn is_removed(&self) -> bool {
        self.removed_at.is_some()
    }
}

fn checked_description(description: &str) -> Result<String> {
    let description = description.trim();
    if description.chars().count() > MAX_DESCRIPTION_CHARS
        || description.chars().any(|c| c.is_control() && c != '\n')
    {
        return Err(DomainError::validation(
            "description",
            format!("must be at most {MAX_DESCRIPTION_CHARS} characters of text"),
        ));
    }
    Ok(description.to_owned())
}

fn saved(
    id: ProgramId,
    name: &ProgramName,
    owner: KeyId,
    description: &str,
    source: &ProgramSource,
    version: &SourceVersion,
    now: DateTime<Utc>,
) -> ProgramSaved {
    ProgramSaved {
        program_id: id,
        name: name.as_str().to_owned(),
        owner,
        description: description.to_owned(),
        source: source.as_str().to_owned(),
        version: version.as_str().to_owned(),
        saved_at: now,
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use crate::kernel::{MemoryClock, MemoryIdGenerator};

    use super::*;

    fn clock() -> MemoryClock {
        MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap())
    }

    fn owner() -> KeyId {
        KeyId::new(Uuid::from_u128(1))
    }

    fn program() -> Program {
        Program::create(
            ProgramName::new("prices").unwrap(),
            owner(),
            "Compare prices",
            ProgramSource::new("async () => 1").unwrap(),
            SourceVersion::new("aaaaaaaa").unwrap(),
            &MemoryIdGenerator::new(),
            &clock(),
        )
        .unwrap()
    }

    fn restored(mut program: Program) -> Program {
        let version = program.take_changes().unwrap().version();
        Program::new(RestoreProgram {
            id: program.id(),
            name: program.name().clone(),
            owner: program.owner(),
            description: program.description().to_owned(),
            source: program.source().clone(),
            version: program.version().clone(),
            saved_at: program.saved_at(),
            removed_at: program.removed_at(),
            aggregate_version: version,
        })
        .unwrap()
    }

    #[test]
    fn creating_records_the_whole_program() {
        let mut program = program();
        let changes = program.take_changes().unwrap();
        assert_eq!(changes.events()[0].topic().to_string(), "program.saved");
        let payload: ProgramSaved = changes.events()[0].payload().to_json().unwrap();
        assert_eq!(payload.name, "prices");
        assert_eq!(payload.source, "async () => 1");
        assert_eq!(payload.version, "aaaaaaaa");
        assert_eq!(payload.description, "Compare prices");
    }

    #[test]
    fn replacing_with_a_new_version_records_it_and_the_same_one_records_nothing() {
        let mut program = restored(program());
        let same = |program: &mut Program| {
            program.replace(
                owner(),
                false,
                "Compare prices",
                ProgramSource::new("async () => 1").unwrap(),
                SourceVersion::new("aaaaaaaa").unwrap(),
                &clock(),
            )
        };
        same(&mut program).unwrap();
        assert!(program.take_changes().is_none());
        program
            .replace(
                owner(),
                false,
                "Compare prices",
                ProgramSource::new("async () => 2").unwrap(),
                SourceVersion::new("bbbbbbbb").unwrap(),
                &clock(),
            )
            .unwrap();
        let changes = program.take_changes().unwrap();
        let payload: ProgramSaved = changes.events()[0].payload().to_json().unwrap();
        assert_eq!(payload.version, "bbbbbbbb");
        assert_eq!(program.source().as_str(), "async () => 2");
    }

    #[test]
    fn only_the_owner_or_an_administrator_changes_a_program() {
        let mut program = restored(program());
        let stranger = KeyId::new(Uuid::from_u128(2));
        assert!(program.remove(stranger, false, &clock()).is_err());
        assert!(program.take_changes().is_none());
        assert!(!program.is_removed());
        program.remove(stranger, true, &clock()).unwrap();
        let changes = program.take_changes().unwrap();
        assert_eq!(changes.events()[0].topic().to_string(), "program.removed");
        assert!(program.is_removed());
    }

    #[test]
    fn removing_twice_records_once_and_saving_again_brings_it_back() {
        let mut program = restored(program());
        program.remove(owner(), false, &clock()).unwrap();
        program.take_changes();
        program.remove(owner(), false, &clock()).unwrap();
        assert!(program.take_changes().is_none());
        program
            .replace(
                owner(),
                false,
                "Compare prices",
                ProgramSource::new("async () => 1").unwrap(),
                SourceVersion::new("aaaaaaaa").unwrap(),
                &clock(),
            )
            .unwrap();
        assert!(!program.is_removed());
        assert!(program.take_changes().is_some());
    }

    #[test]
    fn names_and_sources_are_bounded() {
        for name in ["", "Prices", "1st", "a b", &"a".repeat(65)] {
            assert!(ProgramName::new(name).is_err(), "{name}");
        }
        assert!(ProgramSource::new("  ").is_err());
        assert!(ProgramSource::new(&"a".repeat(MAX_SOURCE_BYTES + 1)).is_err());
        assert!(SourceVersion::new("xyz").is_err());
    }
}
