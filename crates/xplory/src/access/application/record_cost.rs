use std::sync::Arc;

use uuid::Uuid;

use crate::access::contract::{Cost, KeyId};
use crate::access::domain::BudgetLedger;
use crate::kernel::{Clock, Result};

#[derive(Debug, Clone, Copy)]
pub struct RecordCostCommand {
    pub key_id: KeyId,
    pub cost: Cost,
}

pub struct RecordCost {
    ledger: Arc<dyn BudgetLedger>,
    clock: Arc<dyn Clock>,
}

impl RecordCost {
    pub fn new(ledger: Arc<dyn BudgetLedger>, clock: Arc<dyn Clock>) -> Self {
        Self { ledger, clock }
    }

    pub async fn execute(&self, command: RecordCostCommand) -> Result<()> {
        if command.cost.is_free() || command.key_id.as_uuid() == Uuid::nil() {
            return Ok(());
        }
        self.ledger
            .charge(&command.key_id, self.clock.now().date_naive(), command.cost)
            .await?;
        Ok(())
    }
}
