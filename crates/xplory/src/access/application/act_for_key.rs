use std::sync::Arc;

use crate::access::contract::{Caller, Cost, KeyId};
use crate::access::domain::{BudgetLedger, KeyRepository};
use crate::kernel::{Clock, Result};

pub struct ActForKey {
    keys: Arc<dyn KeyRepository>,
    ledger: Arc<dyn BudgetLedger>,
    clock: Arc<dyn Clock>,
}

impl ActForKey {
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

    pub async fn execute(&self, key_id: KeyId) -> Result<Caller> {
        let now = self.clock.now();
        let key = self.keys.get(&key_id).await?;
        let caller = key.caller_at(now)?;
        let budget = key.limits().daily_budget();
        if budget.limit().is_some()
            && budget.is_spent(self.ledger.spent(&key_id, now.date_naive()).await?)
        {
            return Err(budget.refusal(Cost::FREE, now));
        }
        Ok(caller)
    }
}
