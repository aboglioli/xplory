use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use eventuary::AggregateVersion;

use crate::event_log::MemoryEventLog;
use crate::kernel::{DomainError, Result};
use crate::reading::contract::ReadId;
use crate::reading::domain::{
    BodyDigest, ReadOutcome, ReadRecord, ReadRecordQuery, ReadRecordRepository, RequestHash,
    RestoreReadRecord,
};

pub struct MemoryReadRecordRepository {
    rows: Mutex<BTreeMap<ReadId, (ReadRecordRow, AggregateVersion)>>,
    events: Arc<MemoryEventLog>,
}

type ReadRecordRow = (
    crate::reading::domain::ReadIntent,
    ReadOutcome,
    crate::reading::domain::ReadEffort,
    DateTime<Utc>,
);

impl MemoryReadRecordRepository {
    pub fn new(events: Arc<MemoryEventLog>) -> Self {
        Self {
            rows: Mutex::new(BTreeMap::new()),
            events,
        }
    }

    fn restore(id: &ReadId, row: &(ReadRecordRow, AggregateVersion)) -> Result<ReadRecord> {
        let ((intent, outcome, effort, recorded_at), version) = row;
        ReadRecord::new(RestoreReadRecord {
            id: *id,
            intent: intent.clone(),
            outcome: outcome.clone(),
            effort: effort.clone(),
            recorded_at: *recorded_at,
            version: *version,
        })
    }
}

#[async_trait]
impl ReadRecordRepository for MemoryReadRecordRepository {
    async fn find(&self, id: &ReadId) -> Result<Option<ReadRecord>> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        rows.get(id).map(|row| Self::restore(id, row)).transpose()
    }

    async fn find_fresh(
        &self,
        request_hash: &RequestHash,
        not_before: DateTime<Utc>,
    ) -> Result<Option<ReadRecord>> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        rows.iter()
            .rev()
            .find(|(_, ((intent, outcome, _, recorded_at), _))| {
                intent.request_hash.as_ref() == Some(request_hash)
                    && matches!(outcome, ReadOutcome::Resolved { .. })
                    && *recorded_at >= not_before
            })
            .map(|(id, row)| Self::restore(id, row))
            .transpose()
    }

    async fn search(&self, query: &ReadRecordQuery) -> Result<Vec<ReadRecord>> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        rows.iter()
            .rev()
            .filter(|(id, ((intent, ..), _))| {
                query.key_id.is_none_or(|key_id| intent.key_id == key_id)
                    && query.before.is_none_or(|before| **id < before)
            })
            .take(query.limit)
            .map(|(id, row)| Self::restore(id, row))
            .collect()
    }

    async fn save(&self, record: &mut ReadRecord) -> Result<()> {
        let mut rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(changes) = record.take_changes() else {
            return Ok(());
        };
        if rows.contains_key(&record.id()) {
            return Err(DomainError::conflict("the read was already recorded"));
        }
        rows.insert(
            record.id(),
            (
                (
                    record.intent().clone(),
                    record.outcome().clone(),
                    record.effort().clone(),
                    record.recorded_at(),
                ),
                changes.version(),
            ),
        );
        self.events.append(changes.events());
        Ok(())
    }

    async fn expire(&self, before: DateTime<Utc>) -> Result<Vec<BodyDigest>> {
        let mut rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let digest_of = |outcome: &ReadOutcome| match outcome {
            ReadOutcome::Resolved { content, .. }
            | ReadOutcome::ServedFromCache { content, .. } => Some(content.digest.clone()),
            ReadOutcome::Failed(_) => None,
        };
        let mut expired = Vec::new();
        rows.retain(|_, ((_, outcome, _, recorded_at), _)| {
            if *recorded_at >= before {
                return true;
            }
            expired.extend(digest_of(outcome));
            false
        });
        expired.sort();
        expired.dedup();
        expired.retain(|digest| {
            !rows
                .values()
                .any(|((_, outcome, ..), _)| digest_of(outcome).as_ref() == Some(digest))
        });
        Ok(expired)
    }
}
