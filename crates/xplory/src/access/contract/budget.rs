use std::sync::Arc;

use async_trait::async_trait;
use chrono::NaiveDate;
use tokio::runtime::Handle;
use tracing::warn;

use crate::kernel::Result;

use super::caller::Caller;
use super::cost::Cost;
use super::key_id::KeyId;

#[async_trait]
pub trait BudgetKeeper: Send + Sync {
    async fn take(&self, key_id: KeyId, least: Cost, most: Cost) -> Result<TakenCost>;
    async fn give_back(&self, taken: TakenCost, unused: Cost) -> Result<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakenCost {
    pub key_id: KeyId,
    pub day: NaiveDate,
    pub cost: Cost,
}

#[derive(Clone)]
pub struct Budget {
    keeper: Arc<dyn BudgetKeeper>,
}

#[must_use = "dropping a hold ends it: what was not spent goes back to the budget"]
pub struct CostHold {
    keeper: Arc<dyn BudgetKeeper>,
    taken: TakenCost,
    spent: Cost,
    is_settled: bool,
}

impl Budget {
    pub fn new(keeper: Arc<dyn BudgetKeeper>) -> Self {
        Self { keeper }
    }

    pub async fn hold(&self, caller: &Caller, least: Cost, most: Cost) -> Result<CostHold> {
        let taken = self
            .keeper
            .take(caller.key_id(), least.min(most), most)
            .await?;
        Ok(CostHold {
            keeper: Arc::clone(&self.keeper),
            taken,
            spent: Cost::FREE,
            is_settled: false,
        })
    }

    pub async fn hold_exactly(&self, caller: &Caller, cost: Cost) -> Result<CostHold> {
        self.hold(caller, cost, cost).await
    }
}

impl CostHold {
    pub fn can_spend(&self, cost: Cost) -> bool {
        self.spent + cost <= self.taken.cost
    }

    pub fn spend(&mut self, cost: Cost) {
        self.spent = (self.spent + cost).min(self.taken.cost);
    }

    pub fn take_back(&mut self, cost: Cost) {
        self.spent = self.spent.less(cost);
    }

    pub fn spent(&self) -> Cost {
        self.spent
    }

    pub async fn settle(mut self) -> Cost {
        give_back(Arc::clone(&self.keeper), self.taken, self.spent).await;
        self.is_settled = true;
        self.spent
    }
}

impl Drop for CostHold {
    fn drop(&mut self) {
        if self.is_settled {
            return;
        }
        if let Ok(runtime) = Handle::try_current() {
            runtime.spawn(give_back(Arc::clone(&self.keeper), self.taken, self.spent));
        }
    }
}

async fn give_back(keeper: Arc<dyn BudgetKeeper>, taken: TakenCost, spent: Cost) {
    let unused = taken.cost.less(spent);
    if unused.is_free() {
        return;
    }
    if let Err(error) = keeper.give_back(taken, unused).await {
        warn!(%error, "the unused part of a budget hold could not be given back");
    }
}
