use std::sync::Mutex;

use chrono::{DateTime, TimeDelta, Utc};

use super::clock::Clock;

#[derive(Debug)]
pub struct MemoryClock {
    now: Mutex<DateTime<Utc>>,
}

impl MemoryClock {
    pub fn at(now: DateTime<Utc>) -> Self {
        Self {
            now: Mutex::new(now),
        }
    }

    pub fn advance(&self, delta: TimeDelta) {
        let mut now = self
            .now
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *now += delta;
    }
}

impl Clock for MemoryClock {
    fn now(&self) -> DateTime<Utc> {
        *self
            .now
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
