use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};

pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;

    fn before_now(&self, span: Duration) -> DateTime<Utc> {
        TimeDelta::from_std(span)
            .ok()
            .and_then(|span| self.now().checked_sub_signed(span))
            .unwrap_or(DateTime::UNIX_EPOCH)
            .max(DateTime::UNIX_EPOCH)
    }
}

#[cfg(test)]
mod tests {
    use crate::kernel::MemoryClock;

    use super::*;

    #[test]
    fn a_span_longer_than_history_reaches_back_to_the_first_instant() {
        let clock = MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap());
        assert_eq!(
            clock.before_now(Duration::from_secs(3600)),
            "2026-12-21T09:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        for span in [Duration::from_secs(10_000_000_000_000), Duration::MAX] {
            assert_eq!(clock.before_now(span), DateTime::UNIX_EPOCH);
        }
    }
}
