use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::access::contract::KeyId;
use crate::event_log::MemoryEventLog;
use crate::kernel::{DomainError, Result};
use crate::watching::contract::{CheckId, WatchId};
use crate::watching::domain::{RestoreWatch, Watch, WatchCheck, WatchRepository};

use super::watch_checks::recorded_checks;

#[derive(Default)]
struct Rows {
    watches: BTreeMap<WatchId, RestoreWatch>,
    checks: BTreeMap<CheckId, (WatchId, WatchCheck)>,
}

pub struct MemoryWatchRepository {
    rows: Mutex<Rows>,
    events: Arc<MemoryEventLog>,
}

impl MemoryWatchRepository {
    pub fn new(events: Arc<MemoryEventLog>) -> Self {
        Self {
            rows: Mutex::new(Rows::default()),
            events,
        }
    }

    fn select(
        &self,
        limit: usize,
        order: impl Fn(&RestoreWatch) -> DateTime<Utc>,
        is_wanted: impl Fn(&RestoreWatch) -> bool,
    ) -> Result<Vec<Watch>> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut found: Vec<&RestoreWatch> = rows
            .watches
            .values()
            .filter(|row| row.removed_at.is_none() && is_wanted(row))
            .collect();
        found.sort_by_key(|row| (order(row), row.id));
        found
            .into_iter()
            .take(limit)
            .cloned()
            .map(Watch::new)
            .collect()
    }
}

#[async_trait]
impl WatchRepository for MemoryWatchRepository {
    async fn find(&self, id: &WatchId) -> Result<Option<Watch>> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        rows.watches.get(id).cloned().map(Watch::new).transpose()
    }

    async fn list(&self, owner: Option<KeyId>) -> Result<Vec<Watch>> {
        self.select(
            usize::MAX,
            |row| row.created_at,
            |row| owner.is_none_or(|owner| row.owner == owner),
        )
    }

    async fn due(&self, now: DateTime<Utc>, limit: usize) -> Result<Vec<Watch>> {
        self.select(
            limit,
            |row| row.next_check_at,
            |row| row.paused_because.is_none() && row.next_check_at <= now,
        )
    }

    async fn with_a_due_notice(&self, limit: usize) -> Result<Vec<Watch>> {
        self.select(
            limit,
            |row| row.next_check_at,
            |row| row.progress.due_notice.is_some(),
        )
    }

    async fn checks(
        &self,
        watch: &WatchId,
        before: Option<CheckId>,
        limit: usize,
    ) -> Result<Vec<WatchCheck>> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(rows
            .checks
            .iter()
            .rev()
            .filter(|(id, (owner, _))| owner == watch && before.is_none_or(|before| **id < before))
            .take(limit)
            .map(|(_, (_, check))| check.clone())
            .collect())
    }

    async fn save(&self, watch: &mut Watch) -> Result<()> {
        let mut rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(changes) = watch.take_changes() else {
            return Ok(());
        };
        if rows.watches.get(&watch.id()).map(|row| row.version) != changes.expected() {
            return Err(DomainError::conflict(
                "the watch changed since it was loaded",
            ));
        }
        for check in recorded_checks(changes.events())? {
            rows.checks.insert(check.id, (watch.id(), check));
        }
        rows.watches.insert(
            watch.id(),
            RestoreWatch {
                id: watch.id(),
                owner: watch.owner(),
                plan: watch.plan().clone(),
                progress: watch.progress().clone(),
                paused_because: watch.paused_because().map(str::to_owned),
                created_at: watch.created_at(),
                next_check_at: watch.next_check_at(),
                removed_at: watch.removed_at(),
                version: changes.version(),
            },
        );
        self.events.append(changes.events());
        Ok(())
    }
}
