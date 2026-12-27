use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use chrono::DateTime;

use crate::access::contract::{BudgetKeeper, Cost, KeyId, TakenCost};
use crate::access::domain::takeable;
use crate::kernel::{DomainError, Result};

#[derive(Debug, Default)]
pub struct MemoryBudgetKeeper {
    limit: Option<Cost>,
    spent: Mutex<Cost>,
}

impl MemoryBudgetKeeper {
    pub fn unlimited() -> Self {
        Self::default()
    }

    pub fn limited_to(limit: Cost) -> Self {
        Self {
            limit: Some(limit),
            ..Self::default()
        }
    }

    pub fn spent(&self) -> Cost {
        *self
            .spent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[async_trait]
impl BudgetKeeper for MemoryBudgetKeeper {
    async fn take(&self, key_id: KeyId, least: Cost, most: Cost) -> Result<TakenCost> {
        let mut spent = self
            .spent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cost = if most.is_free() {
            most
        } else {
            takeable(*spent, least, most, self.limit).ok_or_else(|| {
                DomainError::limited("the budget is spent", Duration::from_secs(60))
            })?
        };
        *spent = *spent + cost;
        Ok(TakenCost {
            key_id,
            day: DateTime::UNIX_EPOCH.date_naive(),
            cost,
        })
    }

    async fn give_back(&self, _taken: TakenCost, unused: Cost) -> Result<()> {
        let mut spent = self
            .spent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *spent = spent.less(unused);
        Ok(())
    }
}
