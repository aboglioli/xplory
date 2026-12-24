use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;

use crate::access::application::{AccessApplication, RecordCostCommand};
use crate::access::contract::{Caller, Cost, KeyId};
use crate::kernel::{ErrorCode, Result};
use crate::watching::domain::{OwnerStanding, WatchOwnerDirectory};

pub struct LocalWatchOwnerDirectory {
    access: Arc<AccessApplication>,
}

impl LocalWatchOwnerDirectory {
    pub fn new(access: Arc<AccessApplication>) -> Self {
        Self { access }
    }
}

#[async_trait]
impl WatchOwnerDirectory for LocalWatchOwnerDirectory {
    async fn caller(&self, owner: KeyId) -> Result<OwnerStanding> {
        if owner.as_uuid() == Uuid::nil() {
            return Ok(OwnerStanding::Active(Caller::trusted("watch")));
        }
        match self.access.act_for_key.execute(owner).await {
            Ok(caller) => Ok(OwnerStanding::Active(caller)),
            Err(error) => match error.code() {
                ErrorCode::Limited => Ok(OwnerStanding::OverBudget),
                ErrorCode::NotFound | ErrorCode::Unauthorized => Ok(OwnerStanding::Gone),
                _ => Err(error),
            },
        }
    }

    async fn charge(&self, owner: KeyId, cost: u64) -> Result<()> {
        self.access
            .record_cost
            .execute(RecordCostCommand {
                key_id: owner,
                cost: Cost::new(cost),
            })
            .await
    }
}
