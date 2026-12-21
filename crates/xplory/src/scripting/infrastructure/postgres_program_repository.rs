use std::sync::Arc;

use async_trait::async_trait;
use eventuary::AggregateVersion;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::access::contract::KeyId;
use crate::event_log::PostgresEventLog;
use crate::kernel::{DomainError, Result};
use crate::postgres::{PostgresDatabase, database_error, version_column};
use crate::scripting::contract::ProgramId;
use crate::scripting::domain::{
    Program, ProgramName, ProgramRepository, ProgramSource, RestoreProgram, SourceVersion,
};

const COLUMNS: &str =
    "id, name, owner, description, source, source_version, saved_at, removed_at, version";

pub struct PostgresProgramRepository {
    pool: PgPool,
    events: Arc<PostgresEventLog>,
}

impl PostgresProgramRepository {
    pub fn new(database: &PostgresDatabase) -> Self {
        Self {
            pool: database.pool().clone(),
            events: database.events(),
        }
    }
}

#[async_trait]
impl ProgramRepository for PostgresProgramRepository {
    async fn find_by_name(&self, name: &ProgramName) -> Result<Option<Program>> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM scripting.programs WHERE name = $1"
        )))
        .bind(name.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(database_error)?
        .as_ref()
        .map(program_from_row)
        .transpose()
    }

    async fn list(&self) -> Result<Vec<Program>> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM scripting.programs WHERE removed_at IS NULL ORDER BY name"
        )))
        .fetch_all(&self.pool)
        .await
        .map_err(database_error)?
        .iter()
        .map(program_from_row)
        .collect()
    }

    async fn save(&self, program: &mut Program) -> Result<()> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let Some(changes) = program.take_changes() else {
            return Ok(());
        };
        let written = match changes.expected() {
            None => sqlx::query(sqlx::AssertSqlSafe(format!(
                "INSERT INTO scripting.programs ({COLUMNS}) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
                 ON CONFLICT DO NOTHING"
            )))
            .bind(program.id().as_uuid())
            .bind(program.name().as_str())
            .bind(program.owner().as_uuid())
            .bind(program.description())
            .bind(program.source().as_str())
            .bind(program.version().as_str())
            .bind(program.saved_at())
            .bind(program.removed_at())
            .bind(version_column(changes.version())?)
            .execute(&mut *transaction)
            .await,
            Some(expected) => sqlx::query(
                "UPDATE scripting.programs SET description = $2, source = $3, source_version = $4, saved_at = $5, \
                 removed_at = $6, version = $7 WHERE id = $1 AND version = $8",
            )
            .bind(program.id().as_uuid())
            .bind(program.description())
            .bind(program.source().as_str())
            .bind(program.version().as_str())
            .bind(program.saved_at())
            .bind(program.removed_at())
            .bind(version_column(changes.version())?)
            .bind(version_column(expected)?)
            .execute(&mut *transaction)
            .await,
        }
        .map_err(database_error)?;
        if written.rows_affected() == 0 {
            return Err(DomainError::conflict(
                "the program changed since it was loaded",
            ));
        }
        self.events
            .append(&mut transaction, changes.events())
            .await?;
        transaction.commit().await.map_err(database_error)
    }
}

fn program_from_row(row: &PgRow) -> Result<Program> {
    let version: i64 = row.try_get("version").map_err(database_error)?;
    Program::new(RestoreProgram {
        id: ProgramId::new(row.try_get::<Uuid, _>("id").map_err(database_error)?),
        name: ProgramName::new(row.try_get::<&str, _>("name").map_err(database_error)?)?,
        owner: KeyId::new(row.try_get::<Uuid, _>("owner").map_err(database_error)?),
        description: row.try_get("description").map_err(database_error)?,
        source: ProgramSource::new(row.try_get::<&str, _>("source").map_err(database_error)?)?,
        version: SourceVersion::new(
            row.try_get::<&str, _>("source_version")
                .map_err(database_error)?,
        )?,
        saved_at: row.try_get("saved_at").map_err(database_error)?,
        removed_at: row.try_get("removed_at").map_err(database_error)?,
        aggregate_version: u64::try_from(version)
            .ok()
            .and_then(|value| AggregateVersion::new(value).ok())
            .ok_or_else(|| {
                DomainError::validation(
                    "version",
                    "holds a value the program cannot be restored from",
                )
            })?,
    })
}
