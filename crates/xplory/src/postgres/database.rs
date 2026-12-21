use std::sync::Arc;

use eventuary::AggregateVersion;
use sqlx::PgPool;
use sqlx::migrate::Migrator;
use sqlx::postgres::PgPoolOptions;

use crate::event_log::PostgresEventLog;
use crate::kernel::{DomainError, Result};

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

#[derive(Clone)]
pub struct PostgresDatabase {
    pool: PgPool,
    events: Arc<PostgresEventLog>,
}

impl PostgresDatabase {
    pub async fn connect(url: &str, max_connections: u32) -> Result<Self> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .connect(url)
            .await
            .map_err(database_error)?;
        Self::from_pool(pool).await
    }

    pub async fn from_pool(pool: PgPool) -> Result<Self> {
        let events = Arc::new(PostgresEventLog::connect(pool.clone()).await?);
        Ok(Self { pool, events })
    }

    pub async fn migrate(&self) -> Result<()> {
        MIGRATOR.run(&self.pool).await.map_err(|error| {
            DomainError::unavailable(format!("the migrations could not be applied: {error}"))
        })
    }

    pub async fn pending_migrations(&self) -> Result<Vec<String>> {
        let applied: Vec<i64> = sqlx::query_scalar(
            "SELECT version FROM _sqlx_migrations WHERE success ORDER BY version",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();
        Ok(MIGRATOR
            .iter()
            .filter(|migration| !applied.contains(&migration.version))
            .map(|migration| format!("{} {}", migration.version, migration.description))
            .collect())
    }

    pub async fn is_reachable(&self) -> bool {
        sqlx::query("SELECT 1").execute(&self.pool).await.is_ok()
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn events(&self) -> Arc<PostgresEventLog> {
        Arc::clone(&self.events)
    }
}

pub fn database_error(error: sqlx::Error) -> DomainError {
    DomainError::unavailable(format!("the database request failed: {error}"))
}

pub fn version_column(version: AggregateVersion) -> Result<i64> {
    i64::try_from(version.value())
        .map_err(|_| DomainError::unavailable("the aggregate version does not fit the column"))
}
