use std::sync::Arc;
use std::time::Duration;

use chrono::{NaiveTime, TimeDelta};

use crate::access::contract::{Caller, Cost};
use crate::access::domain::{
    BudgetLedger, KeyRepository, KeyToken, RequestLimiter, RequestPermit, TokenHasher,
};
use crate::kernel::{Clock, DomainError, Result};

#[derive(Clone)]
pub struct AdmitRequestCommand {
    pub token: String,
}

#[must_use = "dropping the admission frees the caller's concurrency slot at once"]
pub struct Admission {
    pub caller: Caller,
    pub requests_per_minute: u32,
    pub remaining_requests: u32,
    pub resets_after: Duration,
    pub remaining_cost: Option<Cost>,
    permit: RequestPermit,
}

pub struct AdmitRequest {
    keys: Arc<dyn KeyRepository>,
    hasher: Arc<dyn TokenHasher>,
    limiter: Arc<dyn RequestLimiter>,
    ledger: Arc<dyn BudgetLedger>,
    clock: Arc<dyn Clock>,
}

impl Admission {
    pub fn trusted(caller: Caller) -> Self {
        Self {
            caller,
            requests_per_minute: u32::MAX,
            remaining_requests: u32::MAX,
            resets_after: Duration::ZERO,
            remaining_cost: None,
            permit: RequestPermit::unlimited(),
        }
    }

    pub fn is_limited(&self) -> bool {
        self.permit.remaining() != u32::MAX
    }
}

impl AdmitRequest {
    pub fn new(
        keys: Arc<dyn KeyRepository>,
        hasher: Arc<dyn TokenHasher>,
        limiter: Arc<dyn RequestLimiter>,
        ledger: Arc<dyn BudgetLedger>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            keys,
            hasher,
            limiter,
            ledger,
            clock,
        }
    }

    pub async fn execute(&self, command: AdmitRequestCommand) -> Result<Admission> {
        let token = KeyToken::new(&command.token)?;
        let now = self.clock.now();
        let key = self
            .keys
            .find_by_prefix(token.prefix())
            .await?
            .ok_or_else(|| DomainError::unauthorized("the key is not valid"))?;
        let caller = key.authenticate(&self.hasher.hash(&token), now)?;
        let limits = key.limits();
        let remaining_cost = if limits.daily_cost() == 0 {
            None
        } else {
            let spent = self.ledger.spent(&key.id(), now.date_naive()).await?;
            if spent.units() >= limits.daily_cost() {
                let tomorrow = (now.date_naive() + TimeDelta::days(1))
                    .and_time(NaiveTime::MIN)
                    .and_utc();
                return Err(DomainError::limited(
                    format!("the daily budget of {} is spent", limits.daily_cost()),
                    (tomorrow - now).to_std().unwrap_or(Duration::from_secs(60)),
                ));
            }
            Some(Cost::new(limits.daily_cost() - spent.units()))
        };
        let permit = self.limiter.admit(&key.id(), limits, now)?;
        Ok(Admission {
            caller,
            requests_per_minute: limits.requests_per_minute(),
            remaining_requests: permit.remaining(),
            resets_after: permit.resets_after(),
            remaining_cost,
            permit,
        })
    }
}
