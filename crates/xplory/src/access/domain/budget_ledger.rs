use async_trait::async_trait;
use chrono::NaiveDate;

use crate::access::contract::{Cost, KeyId};
use crate::kernel::Result;

#[async_trait]
pub trait BudgetLedger: Send + Sync {
    async fn spent(&self, key_id: &KeyId, day: NaiveDate) -> Result<Cost>;
    async fn charge(&self, key_id: &KeyId, day: NaiveDate, cost: Cost) -> Result<Cost>;
}
