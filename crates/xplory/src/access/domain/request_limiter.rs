use std::time::Duration;

use chrono::{DateTime, Utc};

use crate::access::contract::KeyId;
use crate::kernel::Result;

use super::key_limits::KeyLimits;

pub trait RequestLimiter: Send + Sync {
    fn admit(
        &self,
        key_id: &KeyId,
        limits: &KeyLimits,
        now: DateTime<Utc>,
    ) -> Result<RequestPermit>;
}

#[must_use = "dropping the permit frees the caller's concurrency slot at once"]
pub struct RequestPermit {
    release: Option<Box<dyn FnOnce() + Send>>,
    remaining: u32,
    resets_after: Duration,
}

impl RequestPermit {
    pub fn new(
        release: impl FnOnce() + Send + 'static,
        remaining: u32,
        resets_after: Duration,
    ) -> Self {
        Self {
            release: Some(Box::new(release)),
            remaining,
            resets_after,
        }
    }

    pub fn unlimited() -> Self {
        Self {
            release: None,
            remaining: u32::MAX,
            resets_after: Duration::ZERO,
        }
    }

    pub fn remaining(&self) -> u32 {
        self.remaining
    }

    pub fn resets_after(&self) -> Duration {
        self.resets_after
    }
}

impl Drop for RequestPermit {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}
