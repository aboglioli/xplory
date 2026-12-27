use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use tracing::warn;

use crate::kernel::{Clock, Result};
use crate::reading::domain::{BodyDigest, ReadRetention, StaleBodies};

const ROWS_PER_BATCH: usize = 1_000;
const MAX_BATCHES: usize = 100;
const DIGESTS_PER_BATCH: usize = 1_000;
const SWEEP_EVERY: Duration = Duration::from_secs(3600);
const YOUNGEST_ORPHAN: Duration = Duration::from_secs(3600);

pub struct ExpireReads {
    records: Arc<dyn ReadRetention>,
    bodies: Arc<dyn StaleBodies>,
    clock: Arc<dyn Clock>,
    retention: Duration,
    swept_at: Mutex<Option<DateTime<Utc>>>,
}

impl ExpireReads {
    pub fn new(
        records: Arc<dyn ReadRetention>,
        bodies: Arc<dyn StaleBodies>,
        clock: Arc<dyn Clock>,
        retention: Duration,
    ) -> Self {
        Self {
            records,
            bodies,
            clock,
            retention,
            swept_at: Mutex::new(None),
        }
    }

    pub async fn execute(&self) -> Result<usize> {
        let before = self.clock.before_now(self.retention);
        let mut expired = 0;
        for _ in 0..MAX_BATCHES {
            let removed = self.records.expire(before, ROWS_PER_BATCH).await?;
            expired += removed;
            if removed < ROWS_PER_BATCH {
                break;
            }
        }
        if self.is_time_to_sweep() {
            self.sweep_bodies(before.min(self.clock.before_now(YOUNGEST_ORPHAN)))
                .await?;
            self.remember_the_sweep();
        }
        Ok(expired)
    }

    fn is_time_to_sweep(&self) -> bool {
        let swept_at = *self
            .swept_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        swept_at.is_none_or(|at| at <= self.clock.before_now(SWEEP_EVERY))
    }

    fn remember_the_sweep(&self) {
        *self
            .swept_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(self.clock.now());
    }

    async fn sweep_bodies(&self, before: DateTime<Utc>) -> Result<()> {
        let stale = self.bodies.collect_stale(before).await?;
        for batch in stale.chunks(DIGESTS_PER_BATCH) {
            let referenced = self.records.referenced(batch).await?;
            for digest in batch.iter().filter(|digest| !referenced.contains(digest)) {
                self.remove(digest, before).await;
            }
        }
        Ok(())
    }

    async fn remove(&self, digest: &BodyDigest, before: DateTime<Utc>) {
        if let Err(error) = self.bodies.remove_stale(digest, before).await {
            warn!(%error, "an expired body stays until the next sweep");
        }
    }
}
