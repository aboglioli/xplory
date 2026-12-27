use std::num::NonZeroU32;

use crate::kernel::{DomainError, Result};

use super::daily_budget::DailyBudget;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyLimits {
    requests_per_minute: NonZeroU32,
    concurrent_requests: NonZeroU32,
    daily_cost: u64,
}

impl KeyLimits {
    pub fn new(
        requests_per_minute: u32,
        concurrent_requests: u32,
        daily_cost: u64,
    ) -> Result<Self> {
        let requests_per_minute = NonZeroU32::new(requests_per_minute)
            .ok_or_else(|| DomainError::validation("requests_per_minute", "must be at least 1"))?;
        let concurrent_requests = NonZeroU32::new(concurrent_requests)
            .ok_or_else(|| DomainError::validation("concurrent", "must be at least 1"))?;
        Ok(Self {
            requests_per_minute,
            concurrent_requests,
            daily_cost,
        })
    }

    pub fn requests_per_minute(&self) -> u32 {
        self.requests_per_minute.get()
    }

    pub fn concurrent_requests(&self) -> u32 {
        self.concurrent_requests.get()
    }

    pub fn daily_budget(&self) -> DailyBudget {
        DailyBudget::new(self.daily_cost)
    }

    pub fn daily_cost(&self) -> u64 {
        self.daily_cost
    }
}
