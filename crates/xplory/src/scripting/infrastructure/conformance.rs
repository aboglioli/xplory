use std::sync::Arc;

use uuid::Uuid;

use crate::access::contract::KeyId;
use crate::event_log::MemoryEventLog;
use crate::kernel::{ErrorCode, MemoryClock, UuidV7IdGenerator};
use crate::postgres::TestDatabase;
use crate::scripting::domain::{
    Program, ProgramName, ProgramRepository, ProgramSource, SourceVersion,
};

use super::{MemoryProgramRepository, PostgresProgramRepository};

fn clock() -> MemoryClock {
    MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap())
}

fn owner() -> KeyId {
    KeyId::new(Uuid::from_u128(7))
}

fn program(name: &str) -> Program {
    Program::create(
        ProgramName::new(name).unwrap(),
        owner(),
        "Compare prices",
        ProgramSource::new("async () => 1").unwrap(),
        SourceVersion::new("aaaaaaaa").unwrap(),
        &UuidV7IdGenerator,
        &clock(),
    )
    .unwrap()
}

async fn scenarios(programs: &dyn ProgramRepository) {
    let name = ProgramName::new("prices").unwrap();
    assert!(programs.find_by_name(&name).await.unwrap().is_none());
    let mut created = program("prices");
    programs.save(&mut created).await.unwrap();
    programs.save(&mut program("alerts")).await.unwrap();
    assert_eq!(
        programs
            .save(&mut program("prices"))
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Conflict
    );

    let mut loaded = programs.find_by_name(&name).await.unwrap().unwrap();
    assert_eq!(loaded.id(), created.id());
    assert_eq!(loaded.owner(), owner());
    assert_eq!(loaded.description(), "Compare prices");
    assert_eq!(loaded.source().as_str(), "async () => 1");
    assert_eq!(loaded.saved_at(), created.saved_at());
    let mut stale = programs.find_by_name(&name).await.unwrap().unwrap();
    programs.save(&mut loaded).await.unwrap();

    let replace = |program: &mut Program, source: &str, version: &str| {
        program.replace(
            owner(),
            false,
            "Compare more prices",
            ProgramSource::new(source).unwrap(),
            SourceVersion::new(version).unwrap(),
            &clock(),
        )
    };
    replace(&mut loaded, "async () => 2", "bbbbbbbb").unwrap();
    programs.save(&mut loaded).await.unwrap();
    replace(&mut stale, "async () => 3", "cccccccc").unwrap();
    assert_eq!(
        programs.save(&mut stale).await.unwrap_err().code(),
        ErrorCode::Conflict
    );
    let stored = programs.find_by_name(&name).await.unwrap().unwrap();
    assert_eq!(stored.source().as_str(), "async () => 2");
    assert_eq!(stored.version().as_str(), "bbbbbbbb");
    assert_eq!(stored.description(), "Compare more prices");

    let names = |listed: Vec<Program>| {
        listed
            .iter()
            .map(|p| p.name().as_str().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(programs.list().await.unwrap()), ["alerts", "prices"]);
    let mut removed = programs.find_by_name(&name).await.unwrap().unwrap();
    removed.remove(owner(), false, &clock()).unwrap();
    programs.save(&mut removed).await.unwrap();
    assert_eq!(names(programs.list().await.unwrap()), ["alerts"]);
    assert!(
        programs
            .find_by_name(&name)
            .await
            .unwrap()
            .unwrap()
            .is_removed()
    );
}

#[tokio::test]
async fn memory_programs_keep_the_contract() {
    let events = Arc::new(MemoryEventLog::new());
    scenarios(&MemoryProgramRepository::new(Arc::clone(&events))).await;
    assert_eq!(
        events.topics(),
        vec![
            "program.saved",
            "program.saved",
            "program.saved",
            "program.removed"
        ]
    );
}

#[tokio::test]
async fn postgres_programs_keep_the_contract() {
    let database = TestDatabase::start().await;
    scenarios(&PostgresProgramRepository::new(&database.database)).await;
    let topics: Vec<String> = sqlx::query_scalar(
        "SELECT topic FROM events.events WHERE namespace = '/scripting' ORDER BY topic",
    )
    .fetch_all(database.database.pool())
    .await
    .unwrap();
    assert_eq!(
        topics,
        [
            "program.removed",
            "program.saved",
            "program.saved",
            "program.saved"
        ]
    );
}
