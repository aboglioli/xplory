use async_trait::async_trait;
use chrono::NaiveDate;
use sqlx::PgPool;

use crate::access::contract::{Cost, KeyId};
use crate::access::domain::{BudgetLedger, takeable};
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

    async fn take(
        &self,
        key_id: &KeyId,
        day: NaiveDate,
        least: Cost,
        most: Cost,
        limit: Option<Cost>,
    ) -> Result<Option<Cost>> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let spent: i64 = sqlx::query_scalar(
            "INSERT INTO access.daily_cost (key_id, day, spent) VALUES ($1, $2, 0) \
             ON CONFLICT (key_id, day) DO UPDATE SET spent = access.daily_cost.spent \
             RETURNING spent",
        )
        .bind(key_id.as_uuid())
        .bind(day)
        .fetch_one(&mut *transaction)
        .await
        .map_err(database_error)?;
        let spent = Cost::new(u64::try_from(spent).unwrap_or(0));
        let taken = takeable(spent, least, most, limit);
        if let Some(taken) = taken {
            sqlx::query("UPDATE access.daily_cost SET spent = $3 WHERE key_id = $1 AND day = $2")
                .bind(key_id.as_uuid())
                .bind(day)
                .bind(stored(spent + taken))
                .execute(&mut *transaction)
                .await
                .map_err(database_error)?;
        }
        transaction.commit().await.map_err(database_error)?;
        Ok(taken)
    }

    async fn give_back(&self, key_id: &KeyId, day: NaiveDate, unused: Cost) -> Result<()> {
        sqlx::query(
            "UPDATE access.daily_cost SET spent = GREATEST(spent - $3, 0) \
             WHERE key_id = $1 AND day = $2",
        )
        .bind(key_id.as_uuid())
        .bind(day)
        .bind(stored(unused))
        .execute(&self.pool)
        .await
        .map_err(database_error)?;
        Ok(())
    }
}

fn stored(cost: Cost) -> i64 {
    i64::try_from(cost.units()).unwrap_or(i64::MAX)
}
