use async_trait::async_trait;
use chrono::NaiveDate;
use sqlx::PgPool;

use crate::access::contract::{Cost, KeyId};
use crate::access::domain::BudgetLedger;
use crate::kernel::Result;
use crate::postgres::{PostgresDatabase, database_error};

pub struct PostgresBudgetLedger {
    pool: PgPool,
}

impl PostgresBudgetLedger {
    pub fn new(database: &PostgresDatabase) -> Self {
        Self {
            pool: database.pool().clone(),
        }
    }
}

#[async_trait]
impl BudgetLedger for PostgresBudgetLedger {
    async fn spent(&self, key_id: &KeyId, day: NaiveDate) -> Result<Cost> {
        let spent: Option<i64> = sqlx::query_scalar(
            "SELECT spent FROM access.daily_cost WHERE key_id = $1 AND day = $2",
        )
        .bind(key_id.as_uuid())
        .bind(day)
        .fetch_optional(&self.pool)
        .await
        .map_err(database_error)?;
        Ok(Cost::new(
            spent
                .and_then(|value| u64::try_from(value).ok())
                .unwrap_or(0),
        ))
    }

    async fn charge(&self, key_id: &KeyId, day: NaiveDate, cost: Cost) -> Result<Cost> {
        let total: i64 = sqlx::query_scalar(
            "INSERT INTO access.daily_cost (key_id, day, spent) VALUES ($1, $2, $3) \
             ON CONFLICT (key_id, day) DO UPDATE SET spent = access.daily_cost.spent + EXCLUDED.spent \
             RETURNING spent",
        )
        .bind(key_id.as_uuid())
        .bind(day)
        .bind(i64::try_from(cost.units()).unwrap_or(i64::MAX))
        .fetch_one(&self.pool)
        .await
        .map_err(database_error)?;
        Ok(Cost::new(u64::try_from(total).unwrap_or(0)))
    }
}
