use std::sync::Arc;

use uuid::Uuid;

use crate::access::contract::{Caller, Cost};
use crate::access::domain::{BudgetLedger, KeyRepository};
use crate::kernel::{Clock, Result};

pub struct RemainingCost {
    keys: Arc<dyn KeyRepository>,
    ledger: Arc<dyn BudgetLedger>,
    clock: Arc<dyn Clock>,
}

impl RemainingCost {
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

    pub async fn execute(&self, caller: &Caller) -> Result<Option<Cost>> {
        let key_id = caller.key_id();
        if key_id.as_uuid() == Uuid::nil() {
            return Ok(None);
        }
        let budget = self.keys.get(&key_id).await?.limits().daily_budget();
        if budget.limit().is_none() {
            return Ok(None);
        }
        let today = self.clock.now().date_naive();
        Ok(budget.remaining(self.ledger.spent(&key_id, today).await?))
    }
}
