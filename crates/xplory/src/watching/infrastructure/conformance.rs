use std::sync::Arc;

use chrono::TimeDelta;
use serde_json::{from_value, json};
use uuid::Uuid;

use crate::access::contract::KeyId;
use crate::event_log::MemoryEventLog;
use crate::kernel::{Clock, ErrorCode, MemoryClock, UuidV7IdGenerator};
use crate::postgres::TestDatabase;
use crate::watching::domain::{
    CheckInterval, DestinationName, Observation, Watch, WatchCondition, WatchPlan, WatchRepository,
    WatchedRead, WatchedSource,
};

use super::{MemoryWatchRepository, PostgresWatchRepository};

fn watch(owner: u128, clock: &MemoryClock) -> Watch {
    Watch::create(
        KeyId::new(Uuid::from_u128(owner)),
        WatchPlan {
            name: "Price".to_owned(),
            source: WatchedSource::page(
                WatchedRead::new(
                    from_value(
                        json!({ "url": "https://shop.example/p/1", "select": { "text": true } }),
                    )
                    .unwrap(),
                )
                .unwrap(),
            ),
            condition: WatchCondition::FallsBelow { value: 99.5 },
            every: CheckInterval::new(30).unwrap(),
            notify: vec![DestinationName::new("phone").unwrap()],
        },
        &UuidV7IdGenerator,
        clock,
    )
    .unwrap()
}

fn see(watch: &mut Watch, text: &str, clock: &MemoryClock) {
    watch
        .record_observation(
            Observation::of_text(text),
            Some("read-1".to_owned()),
            &UuidV7IdGenerator,
            clock,
        )
        .unwrap();
}

async fn a_watch_and_its_checks_come_back_as_saved(watches: &dyn WatchRepository) {
    let clock = MemoryClock::at("2026-12-23T10:00:00Z".parse().unwrap());
    let mut mine = watch(1, &clock);
    see(&mut mine, "$ 120", &clock);
    see(&mut mine, "$ 90", &clock);
    mine.record_failure("status 503".to_owned(), None, &UuidV7IdGenerator, &clock)
        .unwrap();
    watches.save(&mut mine).await.unwrap();
    let mut other = watch(2, &clock);
    watches.save(&mut other).await.unwrap();

    let found = watches.find(&mine.id()).await.unwrap().unwrap();
    assert_eq!(found.plan(), mine.plan());
    assert_eq!(found.progress(), mine.progress());
    assert_eq!(found.next_check_at(), mine.next_check_at());
    assert_eq!(watches.list(None).await.unwrap().len(), 2);
    assert_eq!(watches.list(Some(mine.owner())).await.unwrap().len(), 1);

    let checks = watches.checks(&mine.id(), None, 10).await.unwrap();
    assert_eq!(checks.len(), 3);
    assert_eq!(checks[0].outcome, Err("status 503".to_owned()));
    assert!(checks[1].is_notice_due);
    assert_eq!(checks[1].read_id.as_deref(), Some("read-1"));
    let older = watches
        .checks(&mine.id(), Some(checks[0].id), 1)
        .await
        .unwrap();
    assert_eq!(older, checks[1..2]);
    assert!(
        watches
            .checks(&other.id(), None, 10)
            .await
            .unwrap()
            .is_empty()
    );
}

async fn only_active_watches_whose_time_came_are_due(watches: &dyn WatchRepository) {
    let clock = MemoryClock::at("2026-12-23T10:00:00Z".parse().unwrap());
    let mut waiting = watch(1, &clock);
    see(&mut waiting, "$ 90", &clock);
    let mut due = watch(1, &clock);
    let mut paused = watch(1, &clock);
    paused.pause("asked", &clock).unwrap();
    let mut removed = watch(1, &clock);
    removed.remove(&clock).unwrap();
    for watch in [&mut waiting, &mut due, &mut paused, &mut removed] {
        watches.save(watch).await.unwrap();
    }
    let ids = |found: Vec<Watch>| found.iter().map(Watch::id).collect::<Vec<_>>();
    assert_eq!(ids(watches.due(clock.now(), 10).await.unwrap()), [due.id()]);
    assert_eq!(
        ids(watches
            .due(clock.now() + TimeDelta::minutes(30), 10)
            .await
            .unwrap()),
        [due.id(), waiting.id()]
    );
    assert_eq!(
        ids(watches.with_a_due_notice(10).await.unwrap()),
        [waiting.id()]
    );
    assert_eq!(watches.list(None).await.unwrap().len(), 3);
}

async fn a_stale_watch_is_not_saved(watches: &dyn WatchRepository) {
    let clock = MemoryClock::at("2026-12-23T10:00:00Z".parse().unwrap());
    let mut original = watch(1, &clock);
    watches.save(&mut original).await.unwrap();
    let mut first = watches.find(&original.id()).await.unwrap().unwrap();
    let mut second = watches.find(&original.id()).await.unwrap().unwrap();
    see(&mut first, "$ 1", &clock);
    see(&mut second, "$ 2", &clock);
    watches.save(&mut first).await.unwrap();
    assert_eq!(
        watches.save(&mut second).await.unwrap_err().code(),
        ErrorCode::Conflict
    );
    assert_eq!(
        watches
            .checks(&original.id(), None, 10)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn the_memory_repository_keeps_watches() {
    let memory = || MemoryWatchRepository::new(Arc::new(MemoryEventLog::new()));
    a_watch_and_its_checks_come_back_as_saved(&memory()).await;
    only_active_watches_whose_time_came_are_due(&memory()).await;
    a_stale_watch_is_not_saved(&memory()).await;
}

#[tokio::test]
async fn the_postgres_repository_keeps_watches() {
    let database = TestDatabase::start().await;
    let watches = PostgresWatchRepository::new(&database.database);
    let empty = async || {
        sqlx::query("TRUNCATE watching.watches CASCADE")
            .execute(database.database.pool())
            .await
            .unwrap();
    };
    a_watch_and_its_checks_come_back_as_saved(&watches).await;
    empty().await;
    only_active_watches_whose_time_came_are_due(&watches).await;
    empty().await;
    a_stale_watch_is_not_saved(&watches).await;
    empty().await;
    let clock = MemoryClock::at("2026-12-23T10:00:00Z".parse().unwrap());
    let (mut broken, mut sound) = (watch(1, &clock), watch(1, &clock));
    watches.save(&mut broken).await.unwrap();
    watches.save(&mut sound).await.unwrap();
    sqlx::query("UPDATE watching.watches SET source = '{}' WHERE id = $1")
        .bind(broken.id().as_uuid())
        .execute(database.database.pool())
        .await
        .unwrap();
    for found in [
        watches.due(clock.now(), 1).await.unwrap(),
        watches.due(clock.now(), 10).await.unwrap(),
        watches.list(None).await.unwrap(),
    ] {
        assert_eq!(
            found.iter().map(Watch::id).collect::<Vec<_>>(),
            [sound.id()]
        );
    }
}
