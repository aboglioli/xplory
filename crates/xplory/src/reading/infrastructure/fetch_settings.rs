use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use crate::reading::domain::SiteRules;

#[derive(Debug, Clone)]
pub struct FetchSettings {
    pub user_agent: String,
    pub robots_product: String,
    pub should_respect_robots: bool,
    pub timeout: Duration,
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    pub max_bytes: u64,
    pub partial_max_bytes: u64,
    pub robots_max_bytes: u64,
    pub max_redirects: u32,
    pub max_dns_answers: usize,
    pub per_host_concurrency: usize,
    pub per_host_pause: Duration,
    pub robots_cache_time: Duration,
    pub sites: SiteRules,
    pub proxies: HashMap<String, SocketAddr>,
}

impl Default for FetchSettings {
    fn default() -> Self {
        Self {
            user_agent: format!(
                "xplory/{} (+https://github.com/aboglioli/xplory)",
                env!("CARGO_PKG_VERSION")
            ),
            robots_product: "xplory".to_owned(),
            should_respect_robots: false,
            timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(3),
            read_timeout: Duration::from_secs(5),
            max_bytes: 10 * 1024 * 1024,
            partial_max_bytes: 2 * 1024 * 1024,
            robots_max_bytes: 512 * 1024,
            max_redirects: 5,
            max_dns_answers: 16,
            per_host_concurrency: 2,
            per_host_pause: Duration::from_millis(500),
            robots_cache_time: Duration::from_secs(3600),
            sites: SiteRules::default(),
            proxies: HashMap::new(),
        }
    }
}
