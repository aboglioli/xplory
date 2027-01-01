use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::TimeDelta;
use serde_json::{from_value, json};
use tracing::span::{Attributes, Id as SpanId, Record};
use tracing::{Event, Level, Metadata, Subscriber};
use uuid::Uuid;

use crate::access::contract::KeyId;
use crate::event_log::MemoryEventLog;
use crate::kernel::{Clock, ErrorCode, MemoryClock, UuidV7IdGenerator};
use crate::postgres::TestDatabase;
use crate::watching::domain::{
    CheckInterval, DestinationName, Observation, PauseReason, Watch, WatchCondition, WatchPlan,
    WatchRepository, WatchedRead, WatchedSource,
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
    paused.pause(&PauseReason::Asked, &clock).unwrap();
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

struct CountedErrors(Arc<AtomicUsize>);

impl Subscriber for CountedErrors {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() == Level::ERROR && metadata.target().starts_with("xplory")
    }

    fn new_span(&self, _span: &Attributes<'_>) -> SpanId {
        SpanId::from_u64(1)
    }

    fn record(&self, _span: &SpanId, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &SpanId, _follows: &SpanId) {}

    fn event(&self, _event: &Event<'_>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    fn enter(&self, _span: &SpanId) {}

    fn exit(&self, _span: &SpanId) {}
}

#[tokio::test]
async fn watches_that_cannot_be_restored_are_passed_over_once() {
    let database = TestDatabase::start().await;
    let pool = database.database.pool();
    let watches = PostgresWatchRepository::new(&database.database);
    let clock = MemoryClock::at("2026-12-23T10:00:00Z".parse().unwrap());
    let mut original = watch(1, &clock);
    see(&mut original, "$ 90", &clock);
    watches.save(&mut original).await.unwrap();
    sqlx::query(
        "INSERT INTO watching.watches SELECT (jsonb_populate_record(watch, jsonb_build_object( \
             'id', lpad(to_hex(place), 32, '0')::uuid, \
             'source', CASE WHEN place <= 250 OR place = 254 THEN '{}'::jsonb ELSE watch.source END, \
             'next_check_at', timestamptz '2026-12-23 09:00Z' + place / 150 * interval '1 minute' \
         ))).* FROM watching.watches watch, generate_series(1, 260) place",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM watching.checks")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM watching.watches WHERE id = $1")
        .bind(original.id().as_uuid())
        .execute(pool)
        .await
        .unwrap();
    let passed_over = Arc::new(AtomicUsize::new(0));
    let _counting = tracing::subscriber::set_default(CountedErrors(Arc::clone(&passed_over)));
    let now = clock.now();
    let places = |found: Vec<Watch>| {
        found
            .iter()
            .map(|watch| watch.id().as_uuid().as_u128())
            .collect::<Vec<_>>()
    };
    let sound = [251, 252, 253, 255, 256, 257, 258, 259, 260];
    for (limit, expected, bad_rows) in [
        (0, &sound[..0], 0),
        (1, &sound[..1], 250),
        (4, &sound[..4], 251),
        (50, &sound[..], 251),
    ] {
        for is_due in [true, false] {
            passed_over.store(0, Ordering::SeqCst);
            let found = if is_due {
                watches.due(now, limit).await
            } else {
                watches.with_a_due_notice(limit).await
            };
            assert_eq!(places(found.unwrap()), expected, "{limit}");
            assert_eq!(passed_over.load(Ordering::SeqCst), bad_rows, "{limit}");
        }
    }
    let change = async |change: &'static str| {
        sqlx::query(change).execute(pool).await.unwrap();
    };
    change("UPDATE watching.watches SET removed_at = now() WHERE id = lpad(to_hex(251), 32, '0')::uuid").await;
    change("UPDATE watching.watches SET paused_because = 'asked' WHERE id = lpad(to_hex(252), 32, '0')::uuid").await;
    assert_eq!(places(watches.due(now, 2).await.unwrap()), [253, 255]);
    assert_eq!(
        places(watches.with_a_due_notice(2).await.unwrap()),
        [252, 253]
    );
    change("UPDATE watching.watches SET source = '{}'").await;
    assert!(watches.due(now, 50).await.unwrap().is_empty());
    pool.close().await;
    assert!(watches.due(now, 50).await.is_err());
}
