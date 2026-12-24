use std::sync::Mutex;

use async_trait::async_trait;

use crate::access::contract::KeyId;
use crate::kernel::Result;
use crate::watching::domain::{OwnerStanding, WatchOwnerDirectory};

pub struct MemoryWatchOwnerDirectory {
    standing: Mutex<OwnerStanding>,
    charged: Mutex<u64>,
}

impl MemoryWatchOwnerDirectory {
    pub fn new(standing: OwnerStanding) -> Self {
        Self {
            standing: Mutex::new(standing),
            charged: Mutex::new(0),
        }
    }

    pub fn set(&self, standing: OwnerStanding) {
        *self
            .standing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = standing;
    }

    pub fn charged(&self) -> u64 {
        *self
            .charged
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[async_trait]
impl WatchOwnerDirectory for MemoryWatchOwnerDirectory {
    async fn caller(&self, _owner: KeyId) -> Result<OwnerStanding> {
        Ok(self
            .standing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone())
    }

    async fn charge(&self, _owner: KeyId, cost: u64) -> Result<()> {
        *self
            .charged
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) += cost;
        Ok(())
    }
}
