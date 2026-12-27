use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;

use crate::access::contract::{BudgetKeeper, Cost, KeyId, TakenCost};
use crate::access::domain::{BudgetLedger, KeyRepository};
use crate::kernel::{Clock, Result};

pub struct KeepBudget {
    keys: Arc<dyn KeyRepository>,
    ledger: Arc<dyn BudgetLedger>,
    clock: Arc<dyn Clock>,
}

impl KeepBudget {
    pub fn new(
        keys: Arc<dyn KeyRepository>,
        ledger: Arc<dyn BudgetLedger>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            keys,
            ledger,
            clock,
        }
    }
}

#[async_trait]
impl BudgetKeeper for KeepBudget {
    async fn take(&self, key_id: KeyId, least: Cost, most: Cost) -> Result<TakenCost> {
        let now = self.clock.now();
        let day = now.date_naive();
        let taken = |cost| TakenCost { key_id, day, cost };
        if most.is_free() || key_id.as_uuid() == Uuid::nil() {
            return Ok(taken(most));
        }
        let budget = self.keys.get(&key_id).await?.limits().daily_budget();
        self.ledger
            .take(&key_id, day, least, most, budget.limit())
            .await?
            .map(taken)
            .ok_or_else(|| budget.refusal(least, now))
    }

    async fn give_back(&self, taken: TakenCost, unused: Cost) -> Result<()> {
        if unused.is_free() || taken.key_id.as_uuid() == Uuid::nil() {
            return Ok(());
        }
        self.ledger
            .give_back(&taken.key_id, taken.day, unused)
            .await
    }
}
