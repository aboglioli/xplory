use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use eventuary::AggregateVersion;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use tracing::warn;
use uuid::Uuid;

use crate::access::contract::{Capability, KeyId, ProfileName};
use crate::access::domain::{
    Key, KeyLimits, KeyName, KeyPrefix, KeyRepository, KeyTokenHash, RestoreKey,
};
use crate::event_log::PostgresEventLog;
use crate::kernel::{DomainError, Result};
use crate::postgres::{PostgresDatabase, database_error, version_column};

const COLUMNS: &str = "id, name, prefix, token_hash, capabilities, profiles, requests_per_minute, \
    concurrent_requests, daily_cost, expires_at, issued_at, revoked_at, version";

pub struct PostgresKeyRepository {
    pool: PgPool,
    events: Arc<PostgresEventLog>,
}

impl PostgresKeyRepository {
    pub fn new(database: &PostgresDatabase) -> Self {
        Self {
            pool: database.pool().clone(),
            events: database.events(),
        }
    }
}

#[async_trait]
impl KeyRepository for PostgresKeyRepository {
    async fn find(&self, id: &KeyId) -> Result<Option<Key>> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM access.keys WHERE id = $1"
        )))
        .bind(id.as_uuid())
        .fetch_optional(&self.pool)
        .await
        .map_err(database_error)?
        .as_ref()
        .map(key_from_row)
        .transpose()
    }

    async fn find_by_prefix(&self, prefix: &KeyPrefix) -> Result<Option<Key>> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM access.keys WHERE prefix = $1"
        )))
        .bind(prefix.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(database_error)?
        .as_ref()
        .map(key_from_row)
        .transpose()
    }

    async fn list(&self) -> Result<Vec<Key>> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM access.keys ORDER BY id"
        )))
        .fetch_all(&self.pool)
        .await
        .map_err(database_error)?
        .iter()
        .map(key_from_row)
        .collect()
    }

    async fn save(&self, key: &mut Key) -> Result<()> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let Some(changes) = key.take_changes() else {
            return Ok(());
        };
        let capabilities: Vec<String> = key
            .capabilities()
            .iter()
            .map(|c| c.as_str().to_owned())
            .collect();
        let profiles: Vec<String> = key.profiles().iter().map(ToString::to_string).collect();
        let written = match changes.expected() {
            None => sqlx::query(sqlx::AssertSqlSafe(format!(
                "INSERT INTO access.keys ({COLUMNS}) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
                 ON CONFLICT DO NOTHING"
            )))
            .bind(key.id().as_uuid())
            .bind(key.name().as_str())
            .bind(key.prefix().as_str())
            .bind(key.token_hash().as_str())
            .bind(&capabilities)
            .bind(&profiles)
            .bind(i64::from(key.limits().requests_per_minute()))
            .bind(i64::from(key.limits().concurrent_requests()))
            .bind(i64::try_from(key.limits().daily_cost()).unwrap_or(i64::MAX))
            .bind(key.expires_at())
            .bind(key.issued_at())
            .bind(key.revoked_at())
            .bind(version_column(changes.version())?)
            .execute(&mut *transaction)
            .await,
            Some(expected) => sqlx::query(
                "UPDATE access.keys SET revoked_at = $2, version = $3 WHERE id = $1 AND version = $4",
            )
            .bind(key.id().as_uuid())
            .bind(key.revoked_at())
            .bind(version_column(changes.version())?)
            .bind(version_column(expected)?)
            .execute(&mut *transaction)
            .await,
        }
        .map_err(database_error)?;
        if written.rows_affected() == 0 {
            return Err(DomainError::conflict("the key changed since it was loaded"));
        }
        self.events
            .append(&mut transaction, changes.events())
            .await?;
        transaction.commit().await.map_err(database_error)
    }
}

fn key_from_row(row: &PgRow) -> Result<Key> {
    let corrupt = |column: &str| {
        DomainError::validation(column, "holds a value the key cannot be restored from")
    };
    let capabilities: Vec<String> = row.try_get("capabilities").map_err(database_error)?;
    let profiles: Vec<String> = row.try_get("profiles").map_err(database_error)?;
    let requests_per_minute: i32 = row.try_get("requests_per_minute").map_err(database_error)?;
    let concurrent_requests: i32 = row.try_get("concurrent_requests").map_err(database_error)?;
    let daily_cost: i64 = row.try_get("daily_cost").map_err(database_error)?;
    let version: i64 = row.try_get("version").map_err(database_error)?;
    let id = KeyId::new(row.try_get::<Uuid, _>("id").map_err(database_error)?);
    Key::new(RestoreKey {
        id,
        name: KeyName::new(row.try_get::<&str, _>("name").map_err(database_error)?)?,
        prefix: KeyPrefix::new(row.try_get::<&str, _>("prefix").map_err(database_error)?)
            .map_err(|_| corrupt("prefix"))?,
        token_hash: KeyTokenHash::new(
            row.try_get::<&str, _>("token_hash")
                .map_err(database_error)?,
        )?,
        capabilities: capabilities
            .iter()
            .map(|text| Capability::from_str(text))
            .collect::<Result<_>>()?,
        profiles: profiles
            .iter()
            .filter_map(|name| match ProfileName::new(name) {
                Ok(name) => Some(name),
                Err(_) => {
                    warn!(%id, "a stored key grants a profile no profile can be named");
                    None
                }
            })
            .collect(),
        limits: KeyLimits::new(
            u32::try_from(requests_per_minute).map_err(|_| corrupt("requests_per_minute"))?,
            u32::try_from(concurrent_requests).map_err(|_| corrupt("concurrent_requests"))?,
            u64::try_from(daily_cost).map_err(|_| corrupt("daily_cost"))?,
        )?,
        expires_at: row
            .try_get::<Option<DateTime<Utc>>, _>("expires_at")
            .map_err(database_error)?,
        issued_at: row.try_get("issued_at").map_err(database_error)?,
        revoked_at: row.try_get("revoked_at").map_err(database_error)?,
        version: u64::try_from(version)
            .ok()
            .and_then(|value| AggregateVersion::new(value).ok())
            .ok_or_else(|| corrupt("version"))?,
    })
}
