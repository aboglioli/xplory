use std::time::Duration;

use crate::access::contract::Cost;

#[derive(Debug, Clone)]
pub struct BrowsingSettings {
    pub max_pages: usize,
    pub page_timeout: Duration,
    pub session_idle_time: Duration,
    pub max_sessions_per_key: usize,
    pub max_content_chars: usize,
    pub session_cost: Cost,
}

impl Default for BrowsingSettings {
    fn default() -> Self {
        Self {
            max_pages: 4,
            page_timeout: Duration::from_secs(30),
            session_idle_time: Duration::from_secs(30 * 60),
            max_sessions_per_key: 4,
            max_content_chars: 2_000_000,
            session_cost: Cost::new(5),
        }
    }
}
