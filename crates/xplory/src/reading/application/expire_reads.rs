use std::sync::Arc;
use std::time::Duration;

use chrono::TimeDelta;

use crate::kernel::{Clock, Result};
use crate::reading::domain::{BodyStore, ReadRecordRepository};

pub struct ExpireReads {
    records: Arc<dyn ReadRecordRepository>,
    bodies: Arc<dyn BodyStore>,
    clock: Arc<dyn Clock>,
    retention: Duration,
}

impl ExpireReads {
    pub fn new(
        records: Arc<dyn ReadRecordRepository>,
        bodies: Arc<dyn BodyStore>,
        clock: Arc<dyn Clock>,
        retention: Duration,
    ) -> Self {
        Self {
            records,
            bodies,
            clock,
            retention,
        }
    }

    pub async fn execute(&self) -> Result<usize> {
        let before =
            self.clock.now() - TimeDelta::from_std(self.retention).unwrap_or(TimeDelta::MAX);
        let digests = self.records.expire(before).await?;
        for digest in &digests {
            self.bodies.remove(digest).await?;
        }
        Ok(digests.len())
    }
}
