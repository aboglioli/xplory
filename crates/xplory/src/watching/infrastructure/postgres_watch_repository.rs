use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use eventuary::AggregateVersion;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, from_value, to_value};
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Postgres, QueryBuilder, Row};
use uuid::Uuid;

use crate::access::contract::KeyId;
use crate::event_log::PostgresEventLog;
use crate::kernel::{DomainError, Result};
use crate::postgres::{PostgresDatabase, database_error, version_column};
use crate::watching::contract::{CheckId, WatchId};
use crate::watching::domain::{
    CheckInterval, CheckedContent, DestinationName, RestoreWatch, Watch, WatchCheck, WatchPlan,
    WatchProgress, WatchRepository,
};

use super::watch_checks::{recorded_checks, verdict};

const COLUMNS: &str = "id, owner, name, source, condition, every_minutes, notify, \
    last_observation, noticed_observation, last_checked_at, failures, last_failure, due_notice, \
    paused_because, created_at, next_check_at, removed_at, version";

const ROWS_PER_SCAN: usize = 100;

pub struct PostgresWatchRepository {
    pool: PgPool,
    events: Arc<PostgresEventLog>,
}

#[derive(Clone, Copy)]
enum WatchQueue {
    Due(DateTime<Utc>),
    Notices,
}

impl PostgresWatchRepository {
    pub fn new(database: &PostgresDatabase) -> Self {
        Self {
            pool: database.pool().clone(),
            events: database.events(),
        }
    }
}

impl WatchQueue {
    fn page_after(&self, last_scanned: Option<(DateTime<Utc>, Uuid)>) -> QueryBuilder<Postgres> {
        let mut query = QueryBuilder::new(format!(
            "SELECT {COLUMNS} FROM watching.watches WHERE removed_at IS NULL"
        ));
        match self {
            Self::Due(now) => query
                .push(" AND paused_because IS NULL AND next_check_at <= ")
                .push_bind(*now),
            Self::Notices => query.push(" AND due_notice IS NOT NULL"),
        };
        if let Some((next_check_at, id)) = last_scanned {
            query
                .push(" AND (next_check_at, id) > (")
                .push_bind(next_check_at)
                .push(", ")
                .push_bind(id)
                .push(")");
        }
        query
            .push(" ORDER BY next_check_at, id LIMIT ")
            .push_bind(row_limit(ROWS_PER_SCAN));
        query
    }
}

impl PostgresWatchRepository {
    async fn first_readable(&self, queue: WatchQueue, limit: usize) -> Result<Vec<Watch>> {
        let mut watches: Vec<Watch> = Vec::new();
        let mut last_scanned: Option<(DateTime<Utc>, Uuid)> = None;
        while watches.len() < limit {
            let rows = queue
                .page_after(last_scanned)
                .build()
                .fetch_all(&self.pool)
                .await
                .map_err(database_error)?;
            for watch in rows.iter().filter_map(readable_watch) {
                if watches.len() == limit {
                    break;
                }
                if !watches.iter().any(|found| found.id() == watch.id()) {
                    watches.push(watch);
                }
            }
            let Some(last) = rows.last().filter(|_| rows.len() == ROWS_PER_SCAN) else {
                break;
            };
            last_scanned = Some((
                last.try_get("next_check_at").map_err(database_error)?,
                last.try_get("id").map_err(database_error)?,
            ));
        }
        Ok(watches)
    }
}

#[async_trait]
impl WatchRepository for PostgresWatchRepository {
    async fn find(&self, id: &WatchId) -> Result<Option<Watch>> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM watching.watches WHERE id = $1"
        )))
        .bind(id.as_uuid())
        .fetch_optional(&self.pool)
        .await
        .map_err(database_error)?
        .as_ref()
        .map(watch_from_row)
        .transpose()
    }

    async fn list(&self, owner: Option<KeyId>) -> Result<Vec<Watch>> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM watching.watches \
             WHERE removed_at IS NULL AND ($1::uuid IS NULL OR owner = $1) ORDER BY created_at, id"
        )))
        .bind(owner.map(|owner| owner.as_uuid()))
        .fetch_all(&self.pool)
        .await
        .map_err(database_error)?;
        Ok(rows.iter().filter_map(readable_watch).collect())
    }

    async fn due(&self, now: DateTime<Utc>, limit: usize) -> Result<Vec<Watch>> {
        self.first_readable(WatchQueue::Due(now), limit).await
    }

    async fn with_a_due_notice(&self, limit: usize) -> Result<Vec<Watch>> {
        self.first_readable(WatchQueue::Notices, limit).await
    }

    async fn checks(
        &self,
        watch: &WatchId,
        before: Option<CheckId>,
        limit: usize,
    ) -> Result<Vec<WatchCheck>> {
        sqlx::query(
            "SELECT id, read_id, verdict, observation, failure, is_notice_due, checked_at \
             FROM watching.checks WHERE watch_id = $1 AND ($2::uuid IS NULL OR id < $2) \
             ORDER BY id DESC LIMIT $3",
        )
        .bind(watch.as_uuid())
        .bind(before.map(|before| before.as_uuid()))
        .bind(row_limit(limit))
        .fetch_all(&self.pool)
        .await
        .map_err(database_error)?
        .iter()
        .map(check_from_row)
        .collect()
    }

    async fn save(&self, watch: &mut Watch) -> Result<()> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let Some(changes) = watch.take_changes() else {
            return Ok(());
        };
        let plan = watch.plan();
        let progress = watch.progress();
        let statement = match changes.expected() {
            None => format!(
                "INSERT INTO watching.watches ({COLUMNS}) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, \
                 $11, $12, $13, $14, $15, $16, $17, $18) ON CONFLICT DO NOTHING"
            ),
            Some(_) => "UPDATE watching.watches SET owner = $2, name = $3, source = $4, \
                 condition = $5, every_minutes = $6, notify = $7, last_observation = $8, \
                 noticed_observation = $9, last_checked_at = $10, failures = $11, last_failure = $12, \
                 due_notice = $13, paused_because = $14, created_at = $15, next_check_at = $16, \
                 removed_at = $17, version = $18 WHERE id = $1 AND version = $19"
                .to_owned(),
        };
        let query = sqlx::query(sqlx::AssertSqlSafe(statement))
            .bind(watch.id().as_uuid())
            .bind(watch.owner().as_uuid())
            .bind(plan.name.as_str())
            .bind(json(&plan.source)?)
            .bind(json(&plan.condition)?)
            .bind(i32::try_from(plan.every.minutes()).unwrap_or(i32::MAX))
            .bind(
                plan.notify
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>(),
            )
            .bind(progress.last.as_ref().map(json).transpose()?)
            .bind(progress.noticed.as_ref().map(json).transpose()?)
            .bind(progress.last_checked_at)
            .bind(i32::try_from(progress.failures).unwrap_or(i32::MAX))
            .bind(progress.last_failure.as_deref())
            .bind(progress.due_notice.as_ref().map(json).transpose()?)
            .bind(watch.paused_because())
            .bind(watch.created_at())
            .bind(watch.next_check_at())
            .bind(watch.removed_at())
            .bind(version_column(changes.version())?);
        let query = match changes.expected() {
            Some(expected) => query.bind(version_column(expected)?),
            None => query,
        };
        let written = query
            .execute(&mut *transaction)
            .await
            .map_err(database_error)?;
        if written.rows_affected() == 0 {
            return Err(DomainError::conflict(
                "the watch changed since it was loaded",
            ));
        }
        for check in recorded_checks(changes.events())? {
            let (verdict, observation, failure) = match &check.outcome {
                Ok(content) => (
                    Some(content.verdict.as_str()),
                    Some(json(&content.observation)?),
                    None,
                ),
                Err(detail) => (None, None, Some(detail.as_str())),
            };
            sqlx::query(
                "INSERT INTO watching.checks \
                 (id, watch_id, read_id, verdict, observation, failure, is_notice_due, checked_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(check.id.as_uuid())
            .bind(watch.id().as_uuid())
            .bind(check.read_id.as_deref())
            .bind(verdict)
            .bind(observation)
            .bind(failure)
            .bind(check.is_notice_due)
            .bind(check.checked_at)
            .execute(&mut *transaction)
            .await
            .map_err(database_error)?;
        }
        self.events
            .append(&mut transaction, changes.events())
            .await?;
        transaction.commit().await.map_err(database_error)
    }
}

fn row_limit(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

fn unreadable(field: &str) -> DomainError {
    DomainError::validation(field, "holds a value the watch cannot be restored from")
}

fn json<T: Serialize>(value: &T) -> Result<Value> {
    to_value(value).map_err(|_| unreadable("watch"))
}

fn column<T: DeserializeOwned>(row: &PgRow, name: &str) -> Result<Option<T>> {
    row.try_get::<Option<Value>, _>(name)
        .map_err(database_error)?
        .map(|value| from_value(value).map_err(|_| unreadable(name)))
        .transpose()
}

fn readable_watch(row: &PgRow) -> Option<Watch> {
    watch_from_row(row)
        .inspect_err(|error| {
            let id = row.try_get::<Uuid, _>("id").ok();
            let reason = error.code();
            tracing::error!(watch = ?id, %reason, "a stored watch cannot be restored and is left out");
        })
        .ok()
}

fn watch_from_row(row: &PgRow) -> Result<Watch> {
    let version: i64 = row.try_get("version").map_err(database_error)?;
    let every: i32 = row.try_get("every_minutes").map_err(database_error)?;
    let failures: i32 = row.try_get("failures").map_err(database_error)?;
    let notify: Vec<String> = row.try_get("notify").map_err(database_error)?;
    Watch::new(RestoreWatch {
        id: WatchId::new(row.try_get::<Uuid, _>("id").map_err(database_error)?),
        owner: KeyId::new(row.try_get::<Uuid, _>("owner").map_err(database_error)?),
        plan: WatchPlan {
            name: row.try_get("name").map_err(database_error)?,
            source: column(row, "source")?.ok_or_else(|| unreadable("source"))?,
            condition: column(row, "condition")?.ok_or_else(|| unreadable("condition"))?,
            every: CheckInterval::new(
                u32::try_from(every).map_err(|_| unreadable("every_minutes"))?,
            )?,
            notify: notify
                .iter()
                .map(|name| DestinationName::new(name))
                .collect::<Result<_>>()?,
        },
        progress: WatchProgress {
            last: column(row, "last_observation")?,
            noticed: column(row, "noticed_observation")?,
            last_checked_at: row.try_get("last_checked_at").map_err(database_error)?,
            failures: u32::try_from(failures).map_err(|_| unreadable("failures"))?,
            last_failure: row.try_get("last_failure").map_err(database_error)?,
            due_notice: column(row, "due_notice")?,
        },
        paused_because: row.try_get("paused_because").map_err(database_error)?,
        created_at: row.try_get("created_at").map_err(database_error)?,
        next_check_at: row.try_get("next_check_at").map_err(database_error)?,
        removed_at: row.try_get("removed_at").map_err(database_error)?,
        version: u64::try_from(version)
            .ok()
            .and_then(|value| AggregateVersion::new(value).ok())
            .ok_or_else(|| unreadable("version"))?,
    })
}

fn check_from_row(row: &PgRow) -> Result<WatchCheck> {
    let failure: Option<String> = row.try_get("failure").map_err(database_error)?;
    let outcome = match failure {
        Some(detail) => Err(detail),
        None => Ok(CheckedContent {
            verdict: verdict(
                row.try_get::<&str, _>("verdict")
                    .map_err(|_| unreadable("verdict"))?,
            )?,
            observation: column(row, "observation")?.ok_or_else(|| unreadable("observation"))?,
        }),
    };
    Ok(WatchCheck {
        id: CheckId::new(row.try_get::<Uuid, _>("id").map_err(database_error)?),
        read_id: row.try_get("read_id").map_err(database_error)?,
        outcome,
        is_notice_due: row.try_get("is_notice_due").map_err(database_error)?,
        checked_at: row.try_get("checked_at").map_err(database_error)?,
    })
}
