use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use eventuary::AggregateVersion;
use serde::{Deserialize, Serialize};
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use uuid::Uuid;
use xplory_address::WebAddress;

use crate::access::contract::{Cost, KeyId};
use crate::event_log::PostgresEventLog;
use crate::kernel::{DomainError, Result};
use crate::postgres::{PostgresDatabase, database_error, version_column};
use crate::reading::contract::ReadId;
use crate::reading::domain::{
    BodyDigest, FailureCode, Part, ReadEffort, ReadFailure, ReadIntent, ReadOutcome, ReadRecord,
    ReadRecordQuery, ReadRecordRepository, ReadRetention, ReadWay, RequestHash, RequestedParts,
    RestoreReadRecord, StepReason, StoredContent, TraceOutcome, TraceStep,
};

const COLUMNS: &str = "id, key_id, address, parts, request_hash, outcome, step, final_address, status, \
    content_digest, content_bytes, failure_code, failure_detail, source_read_id, cost, elapsed_ms, trace, \
    recorded_at, version";

pub struct PostgresReadRecordRepository {
    pool: PgPool,
    events: Arc<PostgresEventLog>,
}

#[derive(Serialize, Deserialize)]
struct TraceRow {
    step: String,
    outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chosen_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    judged_by: Option<String>,
    detail: String,
    elapsed_ms: u64,
    cost: u64,
}

impl PostgresReadRecordRepository {
    pub fn new(database: &PostgresDatabase) -> Self {
        Self {
            pool: database.pool().clone(),
            events: database.events(),
        }
    }
}

#[async_trait]
impl ReadRecordRepository for PostgresReadRecordRepository {
    async fn find(&self, id: &ReadId) -> Result<Option<ReadRecord>> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM reading.reads WHERE id = $1"
        )))
        .bind(id.as_uuid())
        .fetch_optional(&self.pool)
        .await
        .map_err(database_error)?
        .as_ref()
        .map(record_from_row)
        .transpose()
    }

    async fn find_fresh(
        &self,
        request_hash: &RequestHash,
        not_before: DateTime<Utc>,
    ) -> Result<Option<ReadRecord>> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM reading.reads \
             WHERE request_hash = $1 AND outcome = 'resolved' AND recorded_at >= $2 \
             ORDER BY recorded_at DESC LIMIT 1"
        )))
        .bind(request_hash.as_str())
        .bind(not_before)
        .fetch_optional(&self.pool)
        .await
        .map_err(database_error)?
        .as_ref()
        .map(record_from_row)
        .transpose()
    }

    async fn search(&self, query: &ReadRecordQuery) -> Result<Vec<ReadRecord>> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM reading.reads \
             WHERE ($1::uuid IS NULL OR key_id = $1) AND ($2::uuid IS NULL OR id < $2) \
             ORDER BY id DESC LIMIT $3"
        )))
        .bind(query.key_id.map(|key_id| key_id.as_uuid()))
        .bind(query.before.map(|before| before.as_uuid()))
        .bind(i64::try_from(query.limit).unwrap_or(i64::MAX))
        .fetch_all(&self.pool)
        .await
        .map_err(database_error)?
        .iter()
        .map(record_from_row)
        .collect()
    }

    async fn save(&self, record: &mut ReadRecord) -> Result<()> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let Some(changes) = record.take_changes() else {
            return Ok(());
        };
        let intent = record.intent();
        let effort = record.effort();
        let (outcome, step, content, failure, source) = match record.outcome() {
            ReadOutcome::Resolved { way, content } => {
                ("resolved", Some(way.to_string()), Some(content), None, None)
            }
            ReadOutcome::Failed(failure) => ("failed", None, None, Some(failure), None),
            ReadOutcome::ServedFromCache { source, content } => (
                "served_from_cache",
                None,
                Some(content),
                None,
                Some(source.as_uuid()),
            ),
        };
        let trace: Vec<TraceRow> = effort
            .trace
            .iter()
            .map(|step| TraceRow {
                step: step.step.clone(),
                outcome: step.outcome.as_str().to_owned(),
                reason: step.reason.map(|reason| reason.as_str().to_owned()),
                chosen_by: step.chosen_by.clone(),
                judged_by: step.judged_by.clone(),
                detail: step.detail.clone(),
                elapsed_ms: step.elapsed_ms,
                cost: step.cost.units(),
            })
            .collect();
        let parts: Vec<String> = intent
            .parts
            .iter()
            .map(|part| part.as_str().to_owned())
            .collect();
        let written = sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO reading.reads ({COLUMNS}) VALUES \
             ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19) \
             ON CONFLICT DO NOTHING"
        )))
        .bind(record.id().as_uuid())
        .bind(intent.key_id.as_uuid())
        .bind(intent.address.as_str())
        .bind(&parts)
        .bind(intent.request_hash.as_ref().map(RequestHash::as_str))
        .bind(outcome)
        .bind(step)
        .bind(content.map(|content| content.final_address.as_str()))
        .bind(content.map(|content| i32::from(content.status)))
        .bind(content.map(|content| content.digest.as_str()))
        .bind(content.map(|content| i64::try_from(content.bytes).unwrap_or(i64::MAX)))
        .bind(failure.map(|failure| failure.code().as_str()))
        .bind(failure.map(ReadFailure::detail))
        .bind(source)
        .bind(i64::try_from(effort.cost.units()).unwrap_or(i64::MAX))
        .bind(i64::try_from(effort.elapsed_ms).unwrap_or(i64::MAX))
        .bind(sqlx::types::Json(&trace))
        .bind(record.recorded_at())
        .bind(version_column(changes.version())?)
        .execute(&mut *transaction)
        .await
        .map_err(database_error)?;
        if written.rows_affected() == 0 {
            return Err(DomainError::conflict("the read was already recorded"));
        }
        self.events
            .append(&mut transaction, changes.events())
            .await?;
        transaction.commit().await.map_err(database_error)
    }
}

#[async_trait]
impl ReadRetention for PostgresReadRecordRepository {
    async fn expire(&self, before: DateTime<Utc>, limit: usize) -> Result<usize> {
        let removed = sqlx::query(
            "DELETE FROM reading.reads WHERE id IN (\
             SELECT id FROM reading.reads WHERE recorded_at < $1 ORDER BY recorded_at LIMIT $2)",
        )
        .bind(before)
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .execute(&self.pool)
        .await
        .map_err(database_error)?
        .rows_affected();
        Ok(usize::try_from(removed).unwrap_or(usize::MAX))
    }

    async fn referenced(&self, digests: &[BodyDigest]) -> Result<Vec<BodyDigest>> {
        let asked: Vec<&str> = digests.iter().map(BodyDigest::as_str).collect();
        let referenced: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT content_digest FROM reading.reads WHERE content_digest = ANY($1)",
        )
        .bind(&asked)
        .fetch_all(&self.pool)
        .await
        .map_err(database_error)?;
        referenced
            .iter()
            .map(|digest| BodyDigest::new(digest))
            .collect()
    }
}

fn record_from_row(row: &PgRow) -> Result<ReadRecord> {
    let corrupt = |column: &str| {
        DomainError::validation(column, "holds a value the read cannot be restored from")
    };
    let text = |column: &str| {
        row.try_get::<Option<String>, _>(column)
            .map_err(database_error)
    };
    let parts: Vec<String> = row.try_get("parts").map_err(database_error)?;
    let trace: sqlx::types::Json<Vec<TraceRow>> = row.try_get("trace").map_err(database_error)?;
    let content = |row: &PgRow| -> Result<StoredContent> {
        let status: Option<i32> = row.try_get("status").map_err(database_error)?;
        let bytes: Option<i64> = row.try_get("content_bytes").map_err(database_error)?;
        Ok(StoredContent {
            final_address: WebAddress::new(
                &text("final_address")?.ok_or_else(|| corrupt("final_address"))?,
            )?,
            status: status
                .and_then(|status| u16::try_from(status).ok())
                .ok_or_else(|| corrupt("status"))?,
            digest: BodyDigest::new(
                &text("content_digest")?.ok_or_else(|| corrupt("content_digest"))?,
            )?,
            bytes: bytes
                .and_then(|bytes| u64::try_from(bytes).ok())
                .ok_or_else(|| corrupt("content_bytes"))?,
        })
    };
    let outcome = match row.try_get::<&str, _>("outcome").map_err(database_error)? {
        "resolved" => ReadOutcome::Resolved {
            way: text("step")?
                .and_then(|way| ReadWay::from_str(&way).ok())
                .ok_or_else(|| corrupt("step"))?,
            content: content(row)?,
        },
        "served_from_cache" => ReadOutcome::ServedFromCache {
            source: ReadId::new(
                row.try_get::<Option<Uuid>, _>("source_read_id")
                    .map_err(database_error)?
                    .ok_or_else(|| corrupt("source_read_id"))?,
            ),
            content: content(row)?,
        },
        "failed" => {
            let code = text("failure_code")?.ok_or_else(|| corrupt("failure_code"))?;
            let code: FailureCode = serde_json::from_value(serde_json::Value::String(code))
                .map_err(|_| corrupt("failure_code"))?;
            ReadOutcome::Failed(ReadFailure::new(
                code,
                text("failure_detail")?.unwrap_or_default(),
            ))
        }
        _ => return Err(corrupt("outcome")),
    };
    let cost: i64 = row.try_get("cost").map_err(database_error)?;
    let elapsed_ms: i64 = row.try_get("elapsed_ms").map_err(database_error)?;
    let version: i64 = row.try_get("version").map_err(database_error)?;
    ReadRecord::new(RestoreReadRecord {
        id: ReadId::new(row.try_get::<Uuid, _>("id").map_err(database_error)?),
        intent: ReadIntent {
            key_id: KeyId::new(row.try_get::<Uuid, _>("key_id").map_err(database_error)?),
            address: WebAddress::new(row.try_get::<&str, _>("address").map_err(database_error)?)?,
            parts: RequestedParts::new(
                parts
                    .iter()
                    .map(|part| Part::from_str(part))
                    .collect::<Result<Vec<_>>>()?,
            )?,
            request_hash: text("request_hash")?
                .map(|hash| RequestHash::new(&hash))
                .transpose()?,
        },
        outcome,
        effort: ReadEffort {
            cost: Cost::new(u64::try_from(cost).map_err(|_| corrupt("cost"))?),
            elapsed_ms: u64::try_from(elapsed_ms).map_err(|_| corrupt("elapsed_ms"))?,
            trace: trace
                .0
                .into_iter()
                .map(|step| {
                    Ok(TraceStep {
                        step: step.step,
                        outcome: TraceOutcome::new(&step.outcome)?,
                        reason: step.reason.as_deref().map(StepReason::new).transpose()?,
                        chosen_by: step.chosen_by,
                        judged_by: step.judged_by,
                        detail: step.detail,
                        elapsed_ms: step.elapsed_ms,
                        cost: Cost::new(step.cost),
                    })
                })
                .collect::<Result<_>>()?,
        },
        recorded_at: row.try_get("recorded_at").map_err(database_error)?,
        version: u64::try_from(version)
            .ok()
            .and_then(|value| AggregateVersion::new(value).ok())
            .ok_or_else(|| corrupt("version"))?,
    })
}
