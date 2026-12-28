use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::TimeDelta;
use serde_json::json;
use uuid::Uuid;

use crate::access::contract::{Caller, Capability, KeyId};
use crate::event_log::MemoryEventLog;
use crate::kernel::{ErrorCode, MemoryClock, UuidV7IdGenerator};
use crate::watching::contract::WatchId;
use crate::watching::domain::{
    DestinationName, NoticeKind, OwnerStanding, WatchCondition, WatchedSource,
};
use crate::watching::infrastructure::{
    MemoryChangeNotifier, MemoryWatchOwnerDirectory, MemoryWatchRepository,
    MemoryWatchedSourceReader,
};

use super::*;

struct Fixture {
    application: WatchingApplication,
    page: Arc<MemoryWatchedSourceReader>,
    owners: Arc<MemoryWatchOwnerDirectory>,
    phone: Arc<MemoryChangeNotifier>,
    events: Arc<MemoryEventLog>,
    clock: Arc<MemoryClock>,
    owner: Caller,
}

fn caller(key: u128, capabilities: &[Capability]) -> Caller {
    Caller::new(
        KeyId::new(Uuid::from_u128(key)),
        "tester".to_owned(),
        capabilities.iter().copied().collect(),
        BTreeSet::new(),
    )
}

fn fixture(page: &str) -> Fixture {
    let owner = caller(1, &[Capability::Read, Capability::Saved]);
    let events = Arc::new(MemoryEventLog::new());
    let clock = Arc::new(MemoryClock::at("2026-12-23T10:00:00Z".parse().unwrap()));
    let page = Arc::new(MemoryWatchedSourceReader::showing(page));
    let owners = Arc::new(MemoryWatchOwnerDirectory::new(OwnerStanding::Active(
        owner.clone(),
    )));
    let phone = Arc::new(MemoryChangeNotifier::new(
        DestinationName::new("phone").unwrap(),
    ));
    let application = WatchingApplication::new(WatchingApplicationDeps {
        watches: Arc::new(MemoryWatchRepository::new(Arc::clone(&events))),
        sources: Arc::clone(&page) as _,
        owners: Arc::clone(&owners) as _,
        notifiers: vec![Arc::clone(&phone) as _],
        ids: Arc::new(UuidV7IdGenerator),
        clock: Arc::clone(&clock) as _,
    });
    Fixture {
        application,
        page,
        owners,
        phone,
        events,
        clock,
        owner,
    }
}

fn command(caller: &Caller, condition: WatchCondition) -> CreateWatchCommand {
    CreateWatchCommand {
        caller: caller.clone(),
        name: None,
        source: WatchedSource::Page {
            address: "https://shop.example/p/1".to_owned(),
            request: json!({ "url": "https://shop.example/p/1" }),
        },
        condition,
        every_minutes: 60,
        notify: vec!["phone".to_owned()],
    }
}

impl Fixture {
    async fn watch(&self, condition: WatchCondition) -> WatchId {
        self.application
            .create_watch
            .execute(command(&self.owner, condition))
            .await
            .unwrap()
            .watch
            .id
            .parse()
            .unwrap()
    }

    async fn next_round(&self) -> usize {
        self.clock.advance(TimeDelta::minutes(60));
        self.application.check_watches.check_due().await.unwrap()
    }

    async fn dto(&self, id: WatchId) -> WatchDto {
        self.application
            .get_watch
            .execute(self.owner.clone(), id)
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn a_price_that_falls_below_the_limit_sends_one_notice() {
    let fixture = fixture("$ 120.000");
    let id = fixture
        .watch(WatchCondition::FallsBelow { value: 100_000.0 })
        .await;
    assert_eq!(
        fixture.application.check_watches.check_due().await.unwrap(),
        0
    );
    assert_eq!(fixture.next_round().await, 1);
    assert!(fixture.phone.sent().is_empty());
    fixture.page.show(Ok("$ 99.999"));
    fixture.next_round().await;
    fixture.page.show(Ok("$ 98.000"));
    fixture.next_round().await;
    let sent = fixture.phone.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].text(), "Now: $ 99.999\nBefore: $ 120.000");
    assert_eq!(fixture.dto(id).await.last_number, Some(98_000.0));
    let topics = fixture.events.topics();
    assert_eq!(topics[0], "watch.created");
    assert_eq!(
        topics
            .iter()
            .filter(|topic| *topic == "watch.checked")
            .count(),
        4
    );
    assert_eq!(
        topics
            .iter()
            .filter(|topic| *topic == "watch.notice_sent")
            .count(),
        1
    );
}

#[tokio::test]
async fn a_notice_that_cannot_be_delivered_is_tried_again() {
    let fixture = fixture("one");
    let id = fixture.watch(WatchCondition::Changes).await;
    fixture.phone.set_down(true);
    fixture.page.show(Ok("two"));
    fixture.next_round().await;
    assert!(fixture.dto(id).await.notice_pending);
    fixture.phone.set_down(false);
    assert_eq!(
        fixture.application.check_watches.check_due().await.unwrap(),
        0
    );
    assert_eq!(fixture.phone.sent().len(), 1);
    assert!(!fixture.dto(id).await.notice_pending);
}

#[tokio::test]
async fn a_watch_that_could_never_fire_is_refused_when_created() {
    let fixture = fixture("sold out");
    let refused = fixture
        .application
        .create_watch
        .execute(command(
            &fixture.owner,
            WatchCondition::FallsBelow { value: 1.0 },
        ))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("there is none in: sold out"));
    fixture.page.show(Err("status 404"));
    let unreadable = fixture
        .application
        .create_watch
        .execute(command(&fixture.owner, WatchCondition::Changes))
        .await
        .unwrap_err();
    assert!(unreadable.to_string().contains("status 404"));
    let mut unknown = command(&fixture.owner, WatchCondition::Changes);
    unknown.notify = vec!["pager".to_owned()];
    let unknown = fixture
        .application
        .create_watch
        .execute(unknown)
        .await
        .unwrap_err();
    assert!(unknown.to_string().contains("not one of: phone"));
    assert!(fixture.events.topics().is_empty());
}

#[tokio::test]
async fn a_page_that_stops_answering_is_reported_once() {
    let fixture = fixture("fine");
    fixture.watch(WatchCondition::Changes).await;
    fixture.page.show(Err("status 503"));
    for _ in 0..40 {
        fixture.next_round().await;
    }
    let sent = fixture.phone.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].due.kind, NoticeKind::CannotBeRead);
}

#[tokio::test]
async fn a_watch_of_a_revoked_key_pauses_and_one_over_budget_waits() {
    let fixture = fixture("fine");
    let id = fixture.watch(WatchCondition::Changes).await;
    fixture.owners.set(OwnerStanding::OverBudget);
    fixture.next_round().await;
    assert_eq!(fixture.dto(id).await.failures, 1);
    fixture.owners.set(OwnerStanding::Gone);
    fixture.next_round().await;
    let paused = fixture.dto(id).await;
    assert_eq!(paused.state, WatchState::Paused);
    assert_eq!(fixture.next_round().await, 0);
    let resumed = fixture
        .application
        .set_watch_state
        .execute(fixture.owner.clone(), id, WatchState::Active)
        .await
        .unwrap();
    assert_eq!(resumed.state, WatchState::Active);
}

#[tokio::test]
async fn a_watch_belongs_to_its_key() {
    let fixture = fixture("fine");
    let id = fixture.watch(WatchCondition::Changes).await;
    let stranger = caller(2, &[Capability::Saved]);
    let application = &fixture.application;
    for error in [
        application
            .get_watch
            .execute(stranger.clone(), id)
            .await
            .unwrap_err(),
        application
            .remove_watch
            .execute(stranger.clone(), id)
            .await
            .unwrap_err(),
        application
            .check_watches
            .check_now(stranger.clone(), id)
            .await
            .unwrap_err(),
    ] {
        assert_eq!(error.code(), ErrorCode::NotFound);
    }
    assert!(
        application
            .list_watches
            .execute(stranger.clone(), false)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        application
            .list_watches
            .execute(stranger, true)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Forbidden
    );
    application
        .remove_watch
        .execute(fixture.owner.clone(), id)
        .await
        .unwrap();
    assert_eq!(fixture.next_round().await, 0);
}

#[tokio::test]
async fn the_checks_of_a_watch_are_paged_newest_first() {
    let fixture = fixture("one");
    let id = fixture.watch(WatchCondition::Changes).await;
    fixture.page.show(Ok("two"));
    fixture.next_round().await;
    fixture.page.show(Err("status 500"));
    fixture.next_round().await;
    let list = |cursor| {
        fixture
            .application
            .list_checks
            .execute(fixture.owner.clone(), id, cursor, Some(2))
    };
    let first = list(None).await.unwrap();
    assert_eq!(
        first
            .items
            .iter()
            .map(|check| check.result)
            .collect::<Vec<_>>(),
        [CheckResultDto::Failed, CheckResultDto::Changed]
    );
    assert!(first.items[1].noticed);
    let second = list(first.next_cursor).await.unwrap();
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].result, CheckResultDto::First);
    assert!(second.next_cursor.is_none());
}

#[tokio::test]
async fn what_a_watch_was_given_to_send_is_never_returned() {
    let fixture = fixture("fine");
    let mut secret = command(&fixture.owner, WatchCondition::Changes);
    secret.source = WatchedSource::Page {
        address: "https://shop.example/p/1".to_owned(),
        request: json!({
            "url": "https://shop.example/p/1",
            "request": {
                "headers": { "authorization": "Bearer hunter2" },
                "cookies": { "session": "hunter2" }
            },
            "page": { "actions": [
                { "do": "fill", "selector": "#password", "value": "hunter2" },
                { "do": "upload", "selector": "#id", "file_name": "hunter2", "base64": "hunter2" },
                { "do": "click", "selector": "#enter" }
            ] },
            "select": { "text": true }
        }),
    };
    let created = fixture
        .application
        .create_watch
        .execute(secret)
        .await
        .unwrap()
        .watch;
    let shown = serde_json::to_string(&created).unwrap();
    assert!(!shown.contains("hunter2"), "{shown}");
    let read = created.read.unwrap();
    assert_eq!(read["request"]["headers"]["authorization"], "redacted");
    assert_eq!(read["page"]["actions"][0]["selector"], "#password");
    assert_eq!(read["page"]["actions"][2]["do"], "click");
    assert_eq!(read["select"], json!({ "text": true }));
}

#[tokio::test]
async fn a_watched_program_has_no_address_and_keeps_its_input_to_itself() {
    let fixture = fixture("42");
    let mut program = command(&fixture.owner, WatchCondition::Changes);
    program.source = WatchedSource::Program {
        name: "prices".to_owned(),
        input: json!({ "token": "hunter2" }),
    };
    let created = fixture
        .application
        .create_watch
        .execute(program)
        .await
        .unwrap()
        .watch;
    assert_eq!(created.name, "prices");
    assert_eq!(created.url, None);
    assert_eq!(created.read, None);
    let shown = serde_json::to_value(&created).unwrap();
    assert_eq!(shown["run"], json!({ "program": "prices" }));
}
