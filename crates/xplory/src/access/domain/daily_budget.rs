use std::time::Duration;

use chrono::{DateTime, NaiveTime, TimeDelta, Utc};

use crate::access::contract::Cost;
use crate::kernel::DomainError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyBudget {
    limit: Option<Cost>,
}

impl DailyBudget {
    pub fn new(units: u64) -> Self {
        Self {
            limit: (units > 0).then(|| Cost::new(units)),
        }
    }

    pub fn limit(&self) -> Option<Cost> {
        self.limit
    }

    pub fn remaining(&self, spent: Cost) -> Option<Cost> {
        self.limit.map(|limit| limit.less(spent))
    }

    pub fn is_spent(&self, spent: Cost) -> bool {
        self.remaining(spent).is_some_and(|left| left.is_free())
    }

    pub fn refusal(&self, asked: Cost, now: DateTime<Utc>) -> DomainError {
        let tomorrow = (now.date_naive() + TimeDelta::days(1))
            .and_time(NaiveTime::MIN)
            .and_utc();
        let limit = self.limit.unwrap_or(Cost::FREE);
        DomainError::limited(
            if asked.is_free() {
                format!("the daily budget of {limit} is spent")
            } else {
                format!(
                    "what is left of the daily budget of {limit} does not cover a cost of {asked}"
                )
            },
            (tomorrow - now).to_std().unwrap_or(Duration::from_secs(60)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_budget_of_zero_has_no_limit() {
        let budget = DailyBudget::new(0);
        assert_eq!(budget.limit(), None);
        assert_eq!(budget.remaining(Cost::new(1_000_000)), None);
        assert!(!budget.is_spent(Cost::new(1_000_000)));
    }

    #[test]
    fn a_budget_is_spent_when_nothing_is_left() {
        let budget = DailyBudget::new(10);
        assert_eq!(budget.remaining(Cost::new(4)), Some(Cost::new(6)));
        assert!(!budget.is_spent(Cost::new(9)));
        assert!(budget.is_spent(Cost::new(10)));
        assert!(budget.is_spent(Cost::new(11)));
    }

    #[test]
    fn a_refusal_lasts_until_the_next_day() {
        let refusal =
            DailyBudget::new(10).refusal(Cost::FREE, "2026-12-21T23:00:00Z".parse().unwrap());
        assert_eq!(refusal.retry_after(), Some(Duration::from_secs(3600)));
    }
}
