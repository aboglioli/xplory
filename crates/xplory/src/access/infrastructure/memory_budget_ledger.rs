use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use chrono::NaiveDate;

use crate::access::contract::{Cost, KeyId};
use crate::access::domain::{BudgetLedger, takeable};
use crate::kernel::Result;

#[derive(Debug, Default)]
pub struct MemoryBudgetLedger {
    spent_by_day: Mutex<HashMap<(KeyId, NaiveDate), Cost>>,
}

impl MemoryBudgetLedger {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl BudgetLedger for MemoryBudgetLedger {
    async fn spent(&self, key_id: &KeyId, day: NaiveDate) -> Result<Cost> {
        let spent = self
            .spent_by_day
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(spent.get(&(*key_id, day)).copied().unwrap_or(Cost::FREE))
    }

    async fn take(
        &self,
        key_id: &KeyId,
        day: NaiveDate,
        least: Cost,
        most: Cost,
        limit: Option<Cost>,
    ) -> Result<Option<Cost>> {
        let mut spent = self
            .spent_by_day
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let total = spent.entry((*key_id, day)).or_insert(Cost::FREE);
        let taken = takeable(*total, least, most, limit);
        if let Some(taken) = taken {
            *total = *total + taken;
        }
        Ok(taken)
    }

    async fn give_back(&self, key_id: &KeyId, day: NaiveDate, unused: Cost) -> Result<()> {
        let mut spent = self
            .spent_by_day
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(total) = spent.get_mut(&(*key_id, day)) {
            *total = total.less(unused);
        }
        Ok(())
    }
}
