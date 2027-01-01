use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::NaiveDate;

use crate::access::contract::{Capability, Cost, KeyId, ProfileName};
use crate::access::domain::{
    BudgetLedger, Key, KeyGrant, KeyLimits, KeyName, KeyPrefix, KeyRepository, KeyTokenHash,
};
use crate::event_log::MemoryEventLog;
use crate::kernel::{ErrorCode, MemoryClock, UuidV7IdGenerator};
use crate::postgres::TestDatabase;

use super::{MemoryBudgetLedger, MemoryKeyRepository, PostgresBudgetLedger, PostgresKeyRepository};

fn clock() -> MemoryClock {
    MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap())
}

fn issue(prefix: &str) -> Key {
    Key::issue(
        KeyGrant {
            name: KeyName::new("agents").unwrap(),
            prefix: KeyPrefix::new(prefix).unwrap(),
            token_hash: KeyTokenHash::new("aa11").unwrap(),
            capabilities: BTreeSet::from([Capability::Read, Capability::Profile]),
            profiles: BTreeSet::from([ProfileName::new("shop").unwrap()]),
            limits: KeyLimits::new(60, 4, 1000).unwrap(),
            expires_at: Some("2027-01-01T00:00:00Z".parse().unwrap()),
        },
        &UuidV7IdGenerator,
        &clock(),
    )
    .unwrap()
}

async fn a_saved_key_is_found_by_id_and_prefix(keys: &dyn KeyRepository) {
    let mut key = issue("aaaa1111");
    keys.save(&mut key).await.unwrap();
    for found in [
        keys.get(&key.id()).await.unwrap(),
        keys.find_by_prefix(key.prefix()).await.unwrap().unwrap(),
    ] {
        assert_eq!(found.id(), key.id());
        assert_eq!(found.name(), key.name());
        assert_eq!(found.capabilities(), key.capabilities());
        assert_eq!(found.profiles(), key.profiles());
        assert_eq!(found.limits(), key.limits());
        assert_eq!(found.expires_at(), key.expires_at());
        assert_eq!(found.issued_at(), key.issued_at());
        assert!(found.token_hash().matches(key.token_hash()));
    }
    assert!(
        keys.find(&KeyId::generate(&UuidV7IdGenerator))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        keys.find_by_prefix(&KeyPrefix::new("zzzz9999").unwrap())
            .await
            .unwrap()
            .is_none()
    );
}

async fn a_revocation_is_stored_and_listed(keys: &dyn KeyRepository) {
    let mut key = issue("bbbb2222");
    keys.save(&mut key).await.unwrap();
    let mut loaded = keys.get(&key.id()).await.unwrap();
    loaded.revoke(&clock()).unwrap();
    keys.save(&mut loaded).await.unwrap();
    assert!(keys.get(&key.id()).await.unwrap().is_revoked());
    assert!(
        keys.list()
            .await
            .unwrap()
            .iter()
            .any(|listed| listed.id() == key.id())
    );
}

async fn a_stale_save_conflicts(keys: &dyn KeyRepository) {
    let mut key = issue("cccc3333");
    keys.save(&mut key).await.unwrap();
    let mut first = keys.get(&key.id()).await.unwrap();
    let mut second = keys.get(&key.id()).await.unwrap();
    first.revoke(&clock()).unwrap();
    second.revoke(&clock()).unwrap();
    keys.save(&mut first).await.unwrap();
    assert_eq!(
        keys.save(&mut second).await.unwrap_err().code(),
        ErrorCode::Conflict
    );
}

async fn a_second_key_with_the_same_prefix_conflicts(keys: &dyn KeyRepository) {
    keys.save(&mut issue("dddd4444")).await.unwrap();
    assert_eq!(
        keys.save(&mut issue("dddd4444")).await.unwrap_err().code(),
        ErrorCode::Conflict
    );
}

async fn an_unchanged_key_saves_nothing(keys: &dyn KeyRepository) {
    let mut key = issue("eeee5555");
    keys.save(&mut key).await.unwrap();
    let mut loaded = keys.get(&key.id()).await.unwrap();
    keys.save(&mut loaded).await.unwrap();
    assert!(!keys.get(&key.id()).await.unwrap().is_revoked());
}

async fn key_scenarios(keys: &dyn KeyRepository) {
    a_saved_key_is_found_by_id_and_prefix(keys).await;
    a_revocation_is_stored_and_listed(keys).await;
    a_stale_save_conflicts(keys).await;
    a_second_key_with_the_same_prefix_conflicts(keys).await;
    an_unchanged_key_saves_nothing(keys).await;
}

async fn ledger_scenarios(ledger: &dyn BudgetLedger) {
    let key = KeyId::generate(&UuidV7IdGenerator);
    let other = KeyId::generate(&UuidV7IdGenerator);
    let today = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
    let tomorrow = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
    assert_eq!(ledger.spent(&key, today).await.unwrap(), Cost::FREE);
    let take = |least: u64, most: u64, limit: Option<u64>| {
        ledger.take(
            &key,
            today,
            Cost::new(least),
            Cost::new(most),
            limit.map(Cost::new),
        )
    };
    assert_eq!(take(3, 3, None).await.unwrap(), Some(Cost::new(3)));
    assert_eq!(take(1, 6, Some(8)).await.unwrap(), Some(Cost::new(5)));
    assert_eq!(take(1, 1, Some(8)).await.unwrap(), None);
    assert_eq!(take(2, 6, Some(9)).await.unwrap(), None);
    assert_eq!(ledger.spent(&key, today).await.unwrap(), Cost::new(8));
    let (one, two) = tokio::join!(take(1, 4, Some(10)), take(1, 4, Some(10)));
    let taken = [one.unwrap(), two.unwrap()];
    assert!(taken.contains(&Some(Cost::new(2))) && taken.contains(&None));
    ledger.give_back(&key, today, Cost::new(3)).await.unwrap();
    ledger
        .give_back(&key, tomorrow, Cost::new(3))
        .await
        .unwrap();
    assert_eq!(ledger.spent(&key, today).await.unwrap(), Cost::new(7));
    assert_eq!(ledger.spent(&key, tomorrow).await.unwrap(), Cost::FREE);
    assert_eq!(ledger.spent(&other, today).await.unwrap(), Cost::FREE);
}

#[tokio::test]
async fn the_memory_adapters_conform() {
    key_scenarios(&MemoryKeyRepository::new(Arc::new(MemoryEventLog::new()))).await;
    ledger_scenarios(&MemoryBudgetLedger::new()).await;
}

#[tokio::test]
async fn the_postgres_adapters_conform_and_write_events_with_state() {
    let test = TestDatabase::start().await;
    key_scenarios(&PostgresKeyRepository::new(&test.database)).await;
    ledger_scenarios(&PostgresBudgetLedger::new(&test.database)).await;
    let topics: Vec<String> = sqlx::query_scalar(
        "SELECT topic FROM events.events WHERE namespace = '/access' ORDER BY topic",
    )
    .fetch_all(test.database.pool())
    .await
    .unwrap();
    let issued = topics.iter().filter(|topic| *topic == "key.issued").count();
    let revoked = topics
        .iter()
        .filter(|topic| *topic == "key.revoked")
        .count();
    assert_eq!((issued, revoked), (5, 2));
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM access.keys")
        .fetch_one(test.database.pool())
        .await
        .unwrap();
    assert_eq!(rows, 5);

    sqlx::query(
        "UPDATE access.keys SET profiles = ARRAY['Shop', 'shop'] WHERE prefix = 'eeee5555'",
    )
    .execute(test.database.pool())
    .await
    .unwrap();
    let keys = PostgresKeyRepository::new(&test.database);
    let kept = keys
        .find_by_prefix(&KeyPrefix::new("eeee5555").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        kept.profiles(),
        &BTreeSet::from([ProfileName::new("shop").unwrap()]),
        "a key granted an unusable name still works, without it"
    );
    assert_eq!(keys.list().await.unwrap().len(), 5);
}
