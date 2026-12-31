use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use eventuary::{AggregateVersion, Changes, EventCollector, OrganizationId};
use serde_json::{Value, to_value};

use crate::access::contract::KeyId;
use crate::kernel::{Clock, DomainError, IdGenerator, Result};
use crate::watching::contract::{
    CheckId, WatchCheckFailed, WatchChecked, WatchCreated, WatchId, WatchNoticeSent, WatchPaused,
    WatchRemoved, WatchResumed,
};

use super::change_notifier::{ChangeNotice, DestinationName, DueNotice, NoticeKind};
use super::pause_reason::PauseReason;
use super::watch_condition::{CheckVerdict, Observation, WatchCondition};
use super::watched_source::WatchedSource;

const MAX_NAME_CHARS: usize = 120;
const MAX_DESTINATIONS: usize = 5;
const FAILURES_BEFORE_A_NOTICE: u32 = 5;
const MAX_BACKOFF_FACTOR: u32 = 8;

#[async_trait]
pub trait WatchRepository: Send + Sync {
    async fn find(&self, id: &WatchId) -> Result<Option<Watch>>;
    async fn list(&self, owner: Option<KeyId>) -> Result<Vec<Watch>>;
    async fn due(&self, now: DateTime<Utc>, limit: usize) -> Result<Vec<Watch>>;
    async fn with_a_due_notice(&self, limit: usize) -> Result<Vec<Watch>>;
    async fn checks(
        &self,
        watch: &WatchId,
        before: Option<CheckId>,
        limit: usize,
    ) -> Result<Vec<WatchCheck>>;
    async fn save(&self, watch: &mut Watch) -> Result<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckInterval(u32);

#[derive(Debug, Clone, PartialEq)]
pub struct WatchCheck {
    pub id: CheckId,
    pub read_id: Option<String>,
    pub outcome: std::result::Result<CheckedContent, String>,
    pub is_notice_due: bool,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckedContent {
    pub verdict: CheckVerdict,
    pub observation: Observation,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WatchPlan {
    pub name: String,
    pub source: WatchedSource,
    pub condition: WatchCondition,
    pub every: CheckInterval,
    pub notify: Vec<DestinationName>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WatchProgress {
    pub last: Option<Observation>,
    pub noticed: Option<Observation>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub failures: u32,
    pub last_failure: Option<String>,
    pub due_notice: Option<DueNotice>,
}

pub struct Watch {
    id: WatchId,
    owner: KeyId,
    plan: WatchPlan,
    progress: WatchProgress,
    paused_because: Option<String>,
    created_at: DateTime<Utc>,
    next_check_at: DateTime<Utc>,
    removed_at: Option<DateTime<Utc>>,
    events: EventCollector,
}

#[derive(Debug, Clone)]
pub struct RestoreWatch {
    pub id: WatchId,
    pub owner: KeyId,
    pub plan: WatchPlan,
    pub progress: WatchProgress,
    pub paused_because: Option<String>,
    pub created_at: DateTime<Utc>,
    pub next_check_at: DateTime<Utc>,
    pub removed_at: Option<DateTime<Utc>>,
    pub version: AggregateVersion,
}

impl CheckInterval {
    pub const SHORTEST: u32 = 5;
    pub const LONGEST: u32 = 60 * 24 * 30;

    pub fn new(minutes: u32) -> Result<Self> {
        if !(Self::SHORTEST..=Self::LONGEST).contains(&minutes) {
            return Err(DomainError::validation(
                "every_minutes",
                format!("must be between {} and {}", Self::SHORTEST, Self::LONGEST),
            ));
        }
        Ok(Self(minutes))
    }

    pub fn minutes(&self) -> u32 {
        self.0
    }

    fn after(&self, now: DateTime<Utc>, factor: u32) -> DateTime<Utc> {
        let minutes = self.0.saturating_mul(factor).min(Self::LONGEST);
        now + TimeDelta::minutes(i64::from(minutes))
    }
}

impl WatchPlan {
    fn checked(self) -> Result<Self> {
        let name = self.name.trim().to_owned();
        if name.is_empty()
            || name.chars().count() > MAX_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(DomainError::validation(
                "name",
                format!("must hold 1 to {MAX_NAME_CHARS} characters on one line"),
            ));
        }
        if self.notify.len() > MAX_DESTINATIONS {
            return Err(DomainError::validation(
                "notify",
                format!("takes at most {MAX_DESTINATIONS} destinations"),
            ));
        }
        Ok(Self {
            name,
            condition: self.condition.checked()?,
            ..self
        })
    }
}

impl Watch {
    pub fn create(
        owner: KeyId,
        plan: WatchPlan,
        ids: &dyn IdGenerator,
        clock: &dyn Clock,
    ) -> Result<Self> {
        let plan = plan.checked()?;
        let id = WatchId::generate(ids);
        let now = clock.now();
        let mut events = EventCollector::new(OrganizationId::platform());
        events.record(
            WatchCreated {
                watch_id: id,
                owner,
                name: plan.name.clone(),
                source: json_of(&plan.source.without_secrets())?,
                condition: json_of(&plan.condition)?,
                every_minutes: plan.every.minutes(),
                notify: plan.notify.iter().map(ToString::to_string).collect(),
                created_at: now,
            },
            now,
        )?;
        Ok(Self {
            id,
            owner,
            plan,
            progress: WatchProgress::default(),
            paused_because: None,
            created_at: now,
            next_check_at: now,
            removed_at: None,
            events,
        })
    }

    pub fn new(restore: RestoreWatch) -> Result<Self> {
        Ok(Self {
            id: restore.id,
            owner: restore.owner,
            plan: restore.plan.checked()?,
            progress: restore.progress,
            paused_because: restore.paused_because,
            created_at: restore.created_at,
            next_check_at: restore.next_check_at,
            removed_at: restore.removed_at,
            events: EventCollector::restored(OrganizationId::platform(), restore.version)?,
        })
    }

    pub fn record_observation(
        &mut self,
        observation: Observation,
        read_id: Option<String>,
        ids: &dyn IdGenerator,
        clock: &dyn Clock,
    ) -> Result<()> {
        self.ensure_present()?;
        if self.plan.condition.needs_a_number() && observation.number().is_none() {
            let detail = format!("no number was found in: {}", observation.summary());
            return self.record_failure(detail, read_id, ids, clock);
        }
        let before = self.progress.last.as_ref();
        let is_met =
            self.plan
                .condition
                .is_met(before, self.progress.noticed.as_ref(), &observation);
        let is_notice_due = is_met && !self.plan.notify.is_empty();
        let now = clock.now();
        let check_id = CheckId::generate(ids);
        let next_check_at = self.plan.every.after(now, 1);
        self.events.record(
            WatchChecked {
                watch_id: self.id,
                check_id,
                read_id,
                verdict: observation.verdict_after(before).as_str().to_owned(),
                observation: json_of(&observation)?,
                is_notice_due,
                checked_at: now,
                next_check_at,
            },
            now,
        )?;
        if is_notice_due {
            self.progress.due_notice = Some(DueNotice {
                check_id,
                kind: NoticeKind::ConditionMet,
                before: before.map(Observation::summary),
                now: observation.summary(),
                checked_at: now,
            });
        }
        if is_met || self.progress.noticed.is_none() {
            self.progress.noticed = Some(observation.clone());
        }
        self.progress.last = Some(observation);
        self.progress.last_checked_at = Some(now);
        self.progress.failures = 0;
        self.progress.last_failure = None;
        self.next_check_at = next_check_at;
        Ok(())
    }

    pub fn record_failure(
        &mut self,
        detail: String,
        read_id: Option<String>,
        ids: &dyn IdGenerator,
        clock: &dyn Clock,
    ) -> Result<()> {
        self.ensure_present()?;
        let now = clock.now();
        let failures = self.progress.failures.saturating_add(1);
        let is_notice_due = failures == FAILURES_BEFORE_A_NOTICE && !self.plan.notify.is_empty();
        let check_id = CheckId::generate(ids);
        let factor = 2_u32.saturating_pow(failures - 1).min(MAX_BACKOFF_FACTOR);
        let next_check_at = self.plan.every.after(now, factor);
        self.events.record(
            WatchCheckFailed {
                watch_id: self.id,
                check_id,
                read_id,
                detail: detail.clone(),
                is_notice_due,
                checked_at: now,
                next_check_at,
            },
            now,
        )?;
        if is_notice_due && self.progress.due_notice.is_none() {
            self.progress.due_notice = Some(DueNotice {
                check_id,
                kind: NoticeKind::CannotBeRead,
                before: None,
                now: detail.clone(),
                checked_at: now,
            });
        }
        self.progress.failures = failures;
        self.progress.last_failure = Some(detail);
        self.progress.last_checked_at = Some(now);
        self.next_check_at = next_check_at;
        Ok(())
    }

    pub fn record_notice_sent(&mut self, check_id: CheckId, clock: &dyn Clock) -> Result<()> {
        let is_still_due = self
            .progress
            .due_notice
            .as_ref()
            .is_some_and(|due| due.check_id == check_id);
        if !is_still_due {
            return Ok(());
        }
        let now = clock.now();
        self.events.record(
            WatchNoticeSent {
                watch_id: self.id,
                check_id,
                notify: self.plan.notify.iter().map(ToString::to_string).collect(),
                sent_at: now,
            },
            now,
        )?;
        self.progress.due_notice = None;
        Ok(())
    }

    pub fn pause(&mut self, reason: &PauseReason, clock: &dyn Clock) -> Result<()> {
        self.ensure_present()?;
        if self.paused_because.is_some() {
            return Ok(());
        }
        let now = clock.now();
        let reason = reason.to_string();
        self.events.record(
            WatchPaused {
                watch_id: self.id,
                reason: reason.clone(),
                paused_at: now,
            },
            now,
        )?;
        self.paused_because = Some(reason);
        Ok(())
    }

    pub fn resume(&mut self, clock: &dyn Clock) -> Result<()> {
        self.ensure_present()?;
        if self.paused_because.is_none() {
            return Ok(());
        }
        let now = clock.now();
        self.events.record(
            WatchResumed {
                watch_id: self.id,
                resumed_at: now,
            },
            now,
        )?;
        self.paused_because = None;
        self.next_check_at = now;
        Ok(())
    }

    pub fn remove(&mut self, clock: &dyn Clock) -> Result<()> {
        if self.removed_at.is_some() {
            return Ok(());
        }
        let now = clock.now();
        self.events.record(
            WatchRemoved {
                watch_id: self.id,
                removed_at: now,
            },
            now,
        )?;
        self.removed_at = Some(now);
        self.progress.due_notice = None;
        Ok(())
    }

    fn ensure_present(&self) -> Result<()> {
        if self.removed_at.is_some() {
            return Err(DomainError::not_found("watch", self.id));
        }
        Ok(())
    }

    pub fn take_changes(&mut self) -> Option<Changes> {
        self.events.take_changes()
    }

    pub fn notice(&self) -> Option<ChangeNotice> {
        self.progress.due_notice.as_ref().map(|due| ChangeNotice {
            watch_id: self.id,
            watch_name: self.plan.name.clone(),
            address: self.plan.source.address().map(str::to_owned),
            due: due.clone(),
        })
    }

    pub fn id(&self) -> WatchId {
        self.id
    }

    pub fn owner(&self) -> KeyId {
        self.owner
    }

    pub fn plan(&self) -> &WatchPlan {
        &self.plan
    }

    pub fn progress(&self) -> &WatchProgress {
        &self.progress
    }

    pub fn paused_because(&self) -> Option<&str> {
        self.paused_because.as_deref()
    }

    pub fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }

    pub fn next_check_at(&self) -> DateTime<Utc> {
        self.next_check_at
    }

    pub fn removed_at(&self) -> Option<DateTime<Utc>> {
        self.removed_at
    }

    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        self.removed_at.is_none() && self.paused_because.is_none() && self.next_check_at <= now
    }
}

fn json_of<T: serde::Serialize>(value: &T) -> Result<Value> {
    to_value(value).map_err(|_| DomainError::validation("watch", "holds a value JSON cannot carry"))
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json};
    use uuid::Uuid;

    use crate::kernel::{MemoryClock, UuidV7IdGenerator};

    use crate::watching::domain::WatchedRead;

    use super::*;

    fn clock() -> MemoryClock {
        MemoryClock::at("2026-12-23T10:00:00Z".parse().unwrap())
    }

    fn watch(condition: WatchCondition, clock: &MemoryClock) -> Watch {
        Watch::create(
            KeyId::new(Uuid::from_u128(1)),
            WatchPlan {
                name: " Headphones ".to_owned(),
                source: WatchedSource::page(
                    WatchedRead::new(
                        from_value(json!({ "url": "https://shop.example/p/1" })).unwrap(),
                    )
                    .unwrap(),
                ),
                condition,
                every: CheckInterval::new(60).unwrap(),
                notify: vec![DestinationName::new("phone").unwrap()],
            },
            &UuidV7IdGenerator,
            clock,
        )
        .unwrap()
    }

    fn topics(watch: &mut Watch) -> Vec<String> {
        watch
            .take_changes()
            .map(|changes| {
                changes
                    .events()
                    .iter()
                    .map(|event| event.topic().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn see(watch: &mut Watch, text: &str, clock: &MemoryClock) {
        watch
            .record_observation(Observation::of_text(text), None, &UuidV7IdGenerator, clock)
            .unwrap();
    }

    #[test]
    fn a_new_watch_is_due_at_once_and_then_after_its_interval() {
        let clock = clock();
        let mut watch = watch(WatchCondition::Changes, &clock);
        assert_eq!(watch.plan().name, "Headphones");
        assert!(watch.is_due(clock.now()));
        see(&mut watch, "a", &clock);
        assert!(!watch.is_due(clock.now()));
        assert!(watch.is_due(clock.now() + TimeDelta::minutes(60)));
        assert_eq!(topics(&mut watch), ["watch.created", "watch.checked"]);
    }

    #[test]
    fn a_notice_that_became_due_while_another_was_sent_stays_due() {
        let clock = clock();
        let mut watch = watch(WatchCondition::Changes, &clock);
        see(&mut watch, "a", &clock);
        see(&mut watch, "b", &clock);
        let sent = watch.notice().unwrap();
        see(&mut watch, "c", &clock);
        watch.record_notice_sent(sent.due.check_id, &clock).unwrap();
        let newer = watch.notice().unwrap();
        assert_ne!(newer.due.check_id, sent.due.check_id);
        watch
            .record_notice_sent(newer.due.check_id, &clock)
            .unwrap();
        assert!(watch.notice().is_none());
    }

    #[test]
    fn a_newer_notice_replaces_one_that_was_never_sent() {
        let clock = clock();
        let mut watch = watch(WatchCondition::Changes, &clock);
        for text in ["a", "b", "c"] {
            see(&mut watch, text, &clock);
        }
        let notice = watch.notice().unwrap();
        assert_eq!(notice.text(), "Now: c\nBefore: b");
        watch
            .record_notice_sent(notice.due.check_id, &clock)
            .unwrap();
        assert!(watch.notice().is_none());
    }

    #[test]
    fn a_failure_never_replaces_a_change_that_was_not_told_yet() {
        let clock = clock();
        let mut watch = watch(WatchCondition::Changes, &clock);
        see(&mut watch, "a", &clock);
        see(&mut watch, "b", &clock);
        for _ in 0..FAILURES_BEFORE_A_NOTICE {
            watch
                .record_failure("status 503".to_owned(), None, &UuidV7IdGenerator, &clock)
                .unwrap();
        }
        assert_eq!(watch.notice().unwrap().text(), "Now: b\nBefore: a");
    }

    #[test]
    fn the_event_of_a_new_watch_holds_no_secret() {
        let created = |source: WatchedSource| {
            let mut watch = Watch::create(
                KeyId::new(Uuid::from_u128(1)),
                WatchPlan {
                    name: "Orders".to_owned(),
                    source: source.clone(),
                    condition: WatchCondition::Changes,
                    every: CheckInterval::new(60).unwrap(),
                    notify: Vec::new(),
                },
                &UuidV7IdGenerator,
                &clock(),
            )
            .unwrap();
            assert_eq!(watch.plan().source, source);
            let changes = watch.take_changes().unwrap();
            changes.events()[0].payload().to_json::<Value>().unwrap()
        };
        let page = created(WatchedSource::page(
            WatchedRead::new(
                from_value(json!({
                    "url": "https://shop.example/orders",
                    "request": {
                        "headers": { "authorization": "Bearer hush-1" },
                        "cookies": { "sid": "hush-2" }
                    },
                    "page": { "actions": [
                        { "do": "type", "selector": "#q", "text": "hush-3" },
                        { "do": "fill", "selector": "#p", "value": "hush-4" }
                    ] }
                }))
                .unwrap(),
            )
            .unwrap(),
        ));
        assert!(!page.to_string().contains("hush"), "{page}");
        assert!(page.to_string().contains("authorization"), "{page}");
        let program = created(WatchedSource::Program {
            name: "orders".to_owned(),
            input: json!({ "token": "hush-5" }),
        });
        assert!(!program.to_string().contains("hush"), "{program}");
    }

    #[test]
    fn a_met_condition_owes_a_notice_until_it_is_sent() {
        let clock = clock();
        let mut watch = watch(WatchCondition::FallsBelow { value: 100.0 }, &clock);
        see(&mut watch, "$ 120", &clock);
        assert!(watch.notice().is_none());
        see(&mut watch, "$ 90", &clock);
        let notice = watch.notice().unwrap();
        assert_eq!(notice.text(), "Now: $ 90\nBefore: $ 120");
        watch
            .record_notice_sent(notice.due.check_id, &clock)
            .unwrap();
        assert!(watch.notice().is_none());
        watch
            .record_notice_sent(notice.due.check_id, &clock)
            .unwrap();
        assert_eq!(
            topics(&mut watch),
            [
                "watch.created",
                "watch.checked",
                "watch.checked",
                "watch.notice_sent"
            ]
        );
    }

    #[test]
    fn repeated_failures_wait_longer_and_owe_one_notice() {
        let clock = clock();
        let mut watch = watch(WatchCondition::Changes, &clock);
        for failures in 1..=6 {
            watch
                .record_failure("status 503".to_owned(), None, &UuidV7IdGenerator, &clock)
                .unwrap();
            assert_eq!(watch.notice().is_some(), failures >= 5, "{failures}");
        }
        assert_eq!(
            watch.next_check_at() - clock.now(),
            TimeDelta::minutes(60 * 8)
        );
        see(&mut watch, "back", &clock);
        assert_eq!(watch.progress().failures, 0);
    }

    #[test]
    fn a_missing_number_is_a_failed_check_and_keeps_the_last_price() {
        let clock = clock();
        let mut watch = watch(WatchCondition::MovesBy { percent: 5.0 }, &clock);
        see(&mut watch, "$ 100", &clock);
        see(&mut watch, "sold out", &clock);
        assert_eq!(watch.progress().failures, 1);
        assert_eq!(
            watch.progress().last.as_ref().and_then(Observation::number),
            Some(100.0)
        );
    }

    #[test]
    fn a_paused_watch_is_not_due_and_a_removed_one_refuses_changes() {
        let clock = clock();
        let mut watch = watch(WatchCondition::Changes, &clock);
        watch.pause(&PauseReason::Asked, &clock).unwrap();
        watch.pause(&PauseReason::OwnerGone, &clock).unwrap();
        assert!(!watch.is_due(clock.now()));
        watch.resume(&clock).unwrap();
        watch.resume(&clock).unwrap();
        assert!(watch.is_due(clock.now()));
        watch.remove(&clock).unwrap();
        watch.remove(&clock).unwrap();
        assert!(!watch.is_due(clock.now()));
        assert_eq!(
            topics(&mut watch),
            [
                "watch.created",
                "watch.paused",
                "watch.resumed",
                "watch.removed"
            ]
        );
        assert!(watch.pause(&PauseReason::Asked, &clock).is_err());
        assert!(watch.take_changes().is_none());
    }

    #[test]
    fn an_interval_outside_its_bounds_is_refused() {
        assert!(CheckInterval::new(4).is_err());
        assert!(CheckInterval::new(CheckInterval::LONGEST + 1).is_err());
    }
}
