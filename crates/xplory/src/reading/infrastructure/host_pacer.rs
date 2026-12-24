use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, sleep_until};

use crate::reading::domain::SiteRules;

const MAX_TRACKED_HOSTS: usize = 10_000;

pub(crate) struct HostPacer {
    concurrency: usize,
    pause: Duration,
    sites: SiteRules,
    lanes_by_host: Mutex<HashMap<String, Arc<HostLane>>>,
}

struct HostLane {
    slots: Arc<Semaphore>,
    next_start: AsyncMutex<Instant>,
    pause: Duration,
}

impl HostPacer {
    pub(crate) fn new(concurrency: usize, pause: Duration, sites: SiteRules) -> Self {
        Self {
            concurrency: concurrency.max(1),
            pause,
            sites,
            lanes_by_host: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) async fn enter(&self, host: &str) -> Option<OwnedSemaphorePermit> {
        let lane = self.lane(host);
        let permit = Arc::clone(&lane.slots).acquire_owned().await.ok()?;
        let start = {
            let mut next_start = lane.next_start.lock().await;
            let start = (*next_start).max(Instant::now());
            *next_start = start + lane.pause;
            start
        };
        sleep_until(start).await;
        Some(permit)
    }

    fn lane(&self, host: &str) -> Arc<HostLane> {
        let mut lanes = self
            .lanes_by_host
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if lanes.len() >= MAX_TRACKED_HOSTS {
            lanes.retain(|_, lane| Arc::strong_count(lane) > 1);
        }
        Arc::clone(lanes.entry(host.to_owned()).or_insert_with(|| {
            let rule = self.sites.for_host(host);
            let concurrency = rule.and_then(|rule| rule.concurrency);
            Arc::new(HostLane {
                slots: Arc::new(Semaphore::new(
                    concurrency.unwrap_or(self.concurrency).max(1),
                )),
                next_start: AsyncMutex::new(Instant::now()),
                pause: rule.and_then(|rule| rule.pause).unwrap_or(self.pause),
            })
        }))
    }
}

#[cfg(test)]
mod tests {
    use crate::reading::domain::SiteRule;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_site_with_its_own_rule_is_paced_by_it() {
        let mut slow = SiteRule::new("slow.example").unwrap();
        slow.pause = Some(Duration::from_secs(3));
        let pacer = HostPacer::new(4, Duration::ZERO, SiteRules::new(vec![slow]));
        let started = Instant::now();
        let _first = pacer.enter("www.slow.example").await;
        let _second = pacer.enter("www.slow.example").await;
        assert_eq!(started.elapsed(), Duration::from_secs(3));
    }

    #[tokio::test(start_paused = true)]
    async fn requests_to_one_host_are_spaced_by_the_pause() {
        let pacer = HostPacer::new(4, Duration::from_millis(500), SiteRules::default());
        let started = Instant::now();
        let _first = pacer.enter("example.com").await;
        let _second = pacer.enter("example.com").await;
        let _third = pacer.enter("example.com").await;
        assert_eq!(started.elapsed(), Duration::from_millis(1000));
    }

    #[tokio::test(start_paused = true)]
    async fn another_host_does_not_wait() {
        let pacer = HostPacer::new(1, Duration::from_secs(5), SiteRules::default());
        let started = Instant::now();
        let _first = pacer.enter("one.example").await;
        let _second = pacer.enter("two.example").await;
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_host_admits_only_its_concurrency_at_once() {
        let pacer = Arc::new(HostPacer::new(1, Duration::ZERO, SiteRules::default()));
        let first = pacer.enter("example.com").await;
        let waiting = {
            let pacer = Arc::clone(&pacer);
            tokio::spawn(async move { pacer.enter("example.com").await.is_some() })
        };
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!waiting.is_finished());
        drop(first);
        assert!(waiting.await.unwrap());
    }
}
