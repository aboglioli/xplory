use std::sync::Arc;
use std::time::Duration;

use crate::access::contract::{Caller, KeyId};
use crate::access::domain::{BudgetLedger, KeyRepository};
use crate::kernel::{Clock, DomainError, Result};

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
        let daily_cost = key.limits().daily_cost();
        if daily_cost > 0
            && self.ledger.spent(&key_id, now.date_naive()).await?.units() >= daily_cost
        {
            return Err(DomainError::limited(
                format!("the daily budget of {daily_cost} is spent"),
                Duration::from_secs(3600),
            ));
        }
        Ok(caller)
    }
}
