use async_trait::async_trait;
use chrono::NaiveDate;

use crate::access::contract::{Cost, KeyId};
use crate::kernel::Result;

#[async_trait]
pub trait BudgetLedger: Send + Sync {
    async fn spent(&self, key_id: &KeyId, day: NaiveDate) -> Result<Cost>;
    async fn take(
        &self,
        key_id: &KeyId,
        day: NaiveDate,
        least: Cost,
        most: Cost,
        limit: Option<Cost>,
    ) -> Result<Option<Cost>>;
    async fn give_back(&self, key_id: &KeyId, day: NaiveDate, unused: Cost) -> Result<()>;
}

pub fn takeable(spent: Cost, least: Cost, most: Cost, limit: Option<Cost>) -> Option<Cost> {
    let taken = limit.map_or(most, |limit| most.min(limit.less(spent)));
    (taken >= least && !taken.is_free()).then_some(taken)
}
