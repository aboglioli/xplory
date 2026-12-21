use eventuary::Event;
use eventuary::postgres::relation::PgRelationName;
use eventuary::postgres::writer::{PgWriter, PgWriterConfig};
use sqlx::{PgConnection, PgPool};

use crate::kernel::{DomainError, Result};

const EVENTS_RELATION: &str = "events.events";

pub struct PostgresEventLog {
    writer: PgWriter,
}

impl PostgresEventLog {
    pub async fn connect(pool: PgPool) -> Result<Self> {
        sqlx::query("CREATE SCHEMA IF NOT EXISTS events")
            .execute(&pool)
            .await
            .map_err(|error| {
                DomainError::unavailable(format!("the event schema could not be created: {error}"))
            })?;
        let writer = PgWriter::connect(pool, Self::config()?).await?;
        Ok(Self { writer })
    }

    pub async fn append(&self, connection: &mut PgConnection, events: &[Event]) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        self.writer.write_all_with(connection, events).await?;
        Ok(())
    }

    fn config() -> Result<PgWriterConfig> {
        Ok(PgWriterConfig {
            events_relation: PgRelationName::new(EVENTS_RELATION)?,
            ..PgWriterConfig::default()
        })
    }
}
