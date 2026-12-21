use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};

use crate::access::contract::KeyId;
use crate::access::domain::{KeyLimits, RequestLimiter, RequestPermit};
use crate::kernel::{DomainError, Result};

const WINDOW: TimeDelta = TimeDelta::minutes(1);

#[derive(Debug, Default)]
pub struct MemoryRequestLimiter {
    usage_by_key: Mutex<HashMap<KeyId, KeyUsage>>,
}

#[derive(Debug)]
struct KeyUsage {
    window_started_at: DateTime<Utc>,
    requests_in_window: u32,
    in_flight: Arc<AtomicU32>,
}

impl MemoryRequestLimiter {
    pub fn new() -> Self {
        Self::default()
    }
}

impl RequestLimiter for MemoryRequestLimiter {
    fn admit(
        &self,
        key_id: &KeyId,
        limits: &KeyLimits,
        now: DateTime<Utc>,
    ) -> Result<RequestPermit> {
        let mut usage_by_key = self
            .usage_by_key
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let usage = usage_by_key.entry(*key_id).or_insert_with(|| KeyUsage {
            window_started_at: now,
            requests_in_window: 0,
            in_flight: Arc::new(AtomicU32::new(0)),
        });
        if now - usage.window_started_at >= WINDOW {
            usage.window_started_at = now;
            usage.requests_in_window = 0;
        }
        if usage.requests_in_window >= limits.requests_per_minute() {
            let wait = (usage.window_started_at + WINDOW - now)
                .to_std()
                .unwrap_or(Duration::from_secs(1));
            return Err(DomainError::limited(
                format!(
                    "more than {} requests in a minute",
                    limits.requests_per_minute()
                ),
                wait,
            ));
        }
        if usage.in_flight.load(Ordering::SeqCst) >= limits.concurrent_requests() {
            return Err(DomainError::limited(
                format!(
                    "more than {} requests at once",
                    limits.concurrent_requests()
                ),
                Duration::from_secs(1),
            ));
        }
        usage.requests_in_window += 1;
        usage.in_flight.fetch_add(1, Ordering::SeqCst);
        let in_flight = Arc::clone(&usage.in_flight);
        let remaining = limits.requests_per_minute() - usage.requests_in_window;
        let resets_after = (usage.window_started_at + WINDOW - now)
            .to_std()
            .unwrap_or(Duration::ZERO);
        Ok(RequestPermit::new(
            move || {
                in_flight.fetch_sub(1, Ordering::SeqCst);
            },
            remaining,
            resets_after,
        ))
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    fn now() -> DateTime<Utc> {
        "2026-12-21T10:00:00Z".parse().unwrap()
    }

    fn key() -> KeyId {
        KeyId::new(Uuid::from_u128(7))
    }

    #[test]
    fn requests_beyond_the_minute_limit_wait_for_the_next_window() {
        let limiter = MemoryRequestLimiter::new();
        let limits = KeyLimits::new(2, 10, 0).unwrap();
        drop(limiter.admit(&key(), &limits, now()).unwrap());
        drop(
            limiter
                .admit(&key(), &limits, now() + TimeDelta::seconds(10))
                .unwrap(),
        );
        let refused = limiter
            .admit(&key(), &limits, now() + TimeDelta::seconds(20))
            .err()
            .unwrap();
        assert_eq!(
            refused,
            DomainError::limited("more than 2 requests in a minute", Duration::from_secs(40))
        );
        assert!(
            limiter
                .admit(&key(), &limits, now() + TimeDelta::seconds(60))
                .is_ok()
        );
    }

    #[test]
    fn a_dropped_permit_frees_its_concurrency_slot() {
        let limiter = MemoryRequestLimiter::new();
        let limits = KeyLimits::new(100, 1, 0).unwrap();
        let first = limiter.admit(&key(), &limits, now()).unwrap();
        assert!(limiter.admit(&key(), &limits, now()).is_err());
        drop(first);
        assert!(limiter.admit(&key(), &limits, now()).is_ok());
    }

    #[test]
    fn a_refused_request_does_not_count_against_the_window() {
        let limiter = MemoryRequestLimiter::new();
        let limits = KeyLimits::new(2, 1, 0).unwrap();
        let held = limiter.admit(&key(), &limits, now()).unwrap();
        assert!(limiter.admit(&key(), &limits, now()).is_err());
        drop(held);
        assert!(limiter.admit(&key(), &limits, now()).is_ok());
    }

    #[test]
    fn keys_are_limited_apart() {
        let limiter = MemoryRequestLimiter::new();
        let limits = KeyLimits::new(1, 1, 0).unwrap();
        let _held = limiter.admit(&key(), &limits, now()).unwrap();
        assert!(
            limiter
                .admit(&KeyId::new(Uuid::from_u128(8)), &limits, now())
                .is_ok()
        );
    }
}
