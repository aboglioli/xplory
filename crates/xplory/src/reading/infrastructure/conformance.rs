use std::sync::Arc;

use bytes::Bytes;
use chrono::TimeDelta;
use uuid::Uuid;
use xplory_address::WebAddress;

use crate::access::contract::{Cost, KeyId};
use crate::event_log::MemoryEventLog;
use crate::kernel::{Clock, ErrorCode, MemoryClock, UuidV7IdGenerator};
use crate::postgres::TestDatabase;
use crate::reading::domain::{
    BodyDigest, BodyStore, FailureCode, Part, ReadEffort, ReadFailure, ReadIntent, ReadRecord,
    ReadRecordQuery, ReadRecordRepository, ReadStep, RequestHash, RequestedParts, Shortfall,
    StepReason, StoredContent, TraceOutcome, TraceStep,
};

use super::{
    DiskBodyStore, MemoryBodyStore, MemoryReadRecordRepository, PostgresReadRecordRepository,
};

fn clock() -> MemoryClock {
    MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap())
}

fn intent(key: u128, hash: Option<&str>) -> ReadIntent {
    ReadIntent {
        key_id: KeyId::new(Uuid::from_u128(key)),
        address: WebAddress::new("https://example.com/a?b=1").unwrap(),
        parts: RequestedParts::new([Part::Metadata, Part::Links]).unwrap(),
        request_hash: hash.map(|hash| RequestHash::new(hash).unwrap()),
    }
}

fn content(digest: &str) -> StoredContent {
    StoredContent {
        final_address: WebAddress::new("https://example.com/final").unwrap(),
        status: 203,
        digest: BodyDigest::new(digest).unwrap(),
        bytes: 77,
    }
}

fn effort() -> ReadEffort {
    ReadEffort {
        cost: Cost::new(6),
        elapsed_ms: 420,
        trace: vec![
            TraceStep {
                step: "fetch".to_owned(),
                outcome: TraceOutcome::Insufficient,
                reason: Some(StepReason::Shortfall(Shortfall::Text)),
                chosen_by: None,
                judged_by: Some("signals".to_owned()),
                detail: "status 200".to_owned(),
                elapsed_ms: 20,
                cost: Cost::new(1),
            },
            TraceStep {
                step: "browser".to_owned(),
                outcome: TraceOutcome::Answered,
                reason: None,
                chosen_by: Some("site_rules".to_owned()),
                judged_by: None,
                detail: "status 200".to_owned(),
                elapsed_ms: 400,
                cost: Cost::new(5),
            },
        ],
    }
}

async fn record_scenarios(records: &dyn ReadRecordRepository) {
    let ids = UuidV7IdGenerator;
    let clock = clock();
    let hash = "ab".repeat(32);
    let digest = "cd".repeat(32);

    let mut resolved = ReadRecord::resolve(
        intent(1, Some(&hash)),
        ReadStep::Browser,
        content(&digest),
        effort(),
        &ids,
        &clock,
    )
    .unwrap();
    records.save(&mut resolved).await.unwrap();
    let found = records.find(&resolved.id()).await.unwrap().unwrap();
    assert_eq!(found.intent(), resolved.intent());
    assert_eq!(found.outcome(), resolved.outcome());
    assert_eq!(found.effort(), resolved.effort());
    assert_eq!(found.recorded_at(), resolved.recorded_at());

    let mut failed = ReadRecord::fail(
        intent(1, Some(&hash)),
        ReadFailure::new(FailureCode::RobotsDisallowed, "the site refuses"),
        effort(),
        &ids,
        &clock,
    )
    .unwrap();
    records.save(&mut failed).await.unwrap();
    assert_eq!(
        records.find(&failed.id()).await.unwrap().unwrap().outcome(),
        failed.outcome()
    );

    let fresh = records
        .find_fresh(&RequestHash::new(&hash).unwrap(), clock.now())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fresh.id(), resolved.id());
    assert!(
        records
            .find_fresh(
                &RequestHash::new(&hash).unwrap(),
                clock.now() + TimeDelta::seconds(1)
            )
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        records
            .find_fresh(&RequestHash::new(&"ef".repeat(32)).unwrap(), clock.now())
            .await
            .unwrap()
            .is_none()
    );

    clock.advance(TimeDelta::hours(1));
    let mut served =
        ReadRecord::serve_from_cache(intent(2, Some(&hash)), &resolved, &ids, &clock).unwrap();
    records.save(&mut served).await.unwrap();
    assert_eq!(
        records.find(&served.id()).await.unwrap().unwrap().outcome(),
        served.outcome()
    );

    let mut again = ReadRecord::resolve(
        intent(1, None),
        ReadStep::Fetch,
        content(&digest),
        effort(),
        &ids,
        &clock,
    )
    .unwrap();
    records.save(&mut again).await.unwrap();
    assert!(records.save(&mut again).await.is_ok());

    let of_key = |key: Option<u128>, before, limit| ReadRecordQuery {
        key_id: key.map(|key| KeyId::new(Uuid::from_u128(key))),
        before,
        limit,
    };
    let first_key = records.search(&of_key(Some(1), None, 10)).await.unwrap();
    let ids_of = |list: &[ReadRecord]| list.iter().map(ReadRecord::id).collect::<Vec<_>>();
    assert_eq!(
        ids_of(&first_key),
        vec![again.id(), failed.id(), resolved.id()]
    );
    assert_eq!(
        records
            .search(&of_key(Some(2), None, 10))
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        records.search(&of_key(None, None, 10)).await.unwrap().len(),
        4
    );
    let page = records.search(&of_key(Some(1), None, 2)).await.unwrap();
    assert_eq!(ids_of(&page), vec![again.id(), failed.id()]);
    let next = records
        .search(&of_key(Some(1), Some(failed.id()), 2))
        .await
        .unwrap();
    assert_eq!(ids_of(&next), vec![resolved.id()]);

    let expired = records
        .expire(clock.now() - TimeDelta::minutes(30), 10)
        .await
        .unwrap();
    assert_eq!(expired, 2);
    assert!(records.find(&resolved.id()).await.unwrap().is_none());
    assert!(records.find(&served.id()).await.unwrap().is_some());
    let used = BodyDigest::new(&digest).unwrap();
    let unused = BodyDigest::new(&"ef".repeat(32)).unwrap();
    let asked = [used.clone(), unused];
    assert_eq!(records.referenced(&asked).await.unwrap(), [used]);
    let later = clock.now() + TimeDelta::minutes(1);
    assert_eq!(records.expire(later, 1).await.unwrap(), 1);
    assert!(records.expire(later, 10).await.unwrap() > 0);
    assert_eq!(records.expire(later, 10).await.unwrap(), 0);
    assert!(records.referenced(&asked).await.unwrap().is_empty());
    assert!(
        records
            .search(&of_key(None, None, 10))
            .await
            .unwrap()
            .is_empty()
    );
}

async fn a_duplicate_read_conflicts(records: &dyn ReadRecordRepository) {
    let fixed = crate::kernel::MemoryIdGenerator::new();
    let twin = crate::kernel::MemoryIdGenerator::new();
    let digest = "cd".repeat(32);
    let mut first = ReadRecord::resolve(
        intent(5, None),
        ReadStep::Fetch,
        content(&digest),
        effort(),
        &fixed,
        &clock(),
    )
    .unwrap();
    let mut second = ReadRecord::resolve(
        intent(5, None),
        ReadStep::Fetch,
        content(&digest),
        effort(),
        &twin,
        &clock(),
    )
    .unwrap();
    assert_eq!(first.id(), second.id());
    records.save(&mut first).await.unwrap();
    assert_eq!(
        records.save(&mut second).await.unwrap_err().code(),
        ErrorCode::Conflict
    );
}

async fn body_scenarios(bodies: &dyn BodyStore) {
    let first = clock().now();
    let hour = TimeDelta::hours(1);
    let digest = bodies
        .put(Bytes::from_static(b"hello"), first)
        .await
        .unwrap();
    assert_eq!(
        digest.as_str(),
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );
    assert_eq!(
        bodies
            .put(Bytes::from_static(b"hello"), first + hour)
            .await
            .unwrap(),
        digest
    );
    assert_eq!(
        bodies.get(&digest).await.unwrap().unwrap(),
        Bytes::from_static(b"hello")
    );
    let missing = BodyDigest::new(&"00".repeat(32)).unwrap();
    assert!(bodies.get(&missing).await.unwrap().is_none());
    bodies.renew(&missing, first).await.unwrap();
    assert!(bodies.collect_stale(first + hour).await.unwrap().is_empty());
    assert!(!bodies.remove_stale(&digest, first + hour).await.unwrap());
    bodies.renew(&digest, first + hour * 2).await.unwrap();
    assert!(
        !bodies
            .remove_stale(&digest, first + hour * 2)
            .await
            .unwrap()
    );
    let limit = first + hour * 3;
    assert_eq!(
        bodies.collect_stale(limit).await.unwrap(),
        std::slice::from_ref(&digest)
    );
    assert!(bodies.remove_stale(&digest, limit).await.unwrap());
    assert!(!bodies.remove_stale(&digest, limit).await.unwrap());
    assert!(bodies.get(&digest).await.unwrap().is_none());
}

#[tokio::test]
async fn the_memory_adapters_conform() {
    let records = MemoryReadRecordRepository::new(Arc::new(MemoryEventLog::new()));
    record_scenarios(&records).await;
    a_duplicate_read_conflicts(&records).await;
    body_scenarios(&MemoryBodyStore::new()).await;
}

#[tokio::test]
async fn the_disk_body_store_conforms() {
    let root = std::env::temp_dir().join(format!("xplory-bodies-{}", Uuid::now_v7()));
    body_scenarios(&DiskBodyStore::new(&root)).await;
    tokio::fs::remove_dir_all(&root).await.unwrap();
}

#[tokio::test]
async fn a_damaged_body_is_reported_and_repaired_by_the_next_put() {
    let root = std::env::temp_dir().join(format!("xplory-bodies-{}", Uuid::now_v7()));
    let bodies = DiskBodyStore::new(&root);
    let body = Bytes::from_static(b"hello");
    let digest = bodies.put(body.clone(), clock().now()).await.unwrap();
    let name = digest.as_str();
    let path = root.join(&name[..2]).join(&name[2..4]).join(name);
    tokio::fs::write(&path, b"hel").await.unwrap();
    assert_eq!(
        bodies.get(&digest).await.unwrap_err().code(),
        ErrorCode::Unavailable
    );
    bodies.put(body.clone(), clock().now()).await.unwrap();
    assert_eq!(bodies.get(&digest).await.unwrap(), Some(body));
    tokio::fs::remove_dir_all(&root).await.unwrap();
}

#[tokio::test]
async fn the_postgres_repository_conforms_and_writes_events_with_state() {
    let test = TestDatabase::start().await;
    let records = PostgresReadRecordRepository::new(&test.database);
    record_scenarios(&records).await;
    a_duplicate_read_conflicts(&records).await;
    let topics: Vec<String> = sqlx::query_scalar(
        "SELECT topic FROM events.events WHERE namespace = '/reading' ORDER BY topic",
    )
    .fetch_all(test.database.pool())
    .await
    .unwrap();
    assert_eq!(
        topics,
        vec![
            "read.failed",
            "read.resolved",
            "read.resolved",
            "read.resolved",
            "read.served_from_cache"
        ]
    );
}
