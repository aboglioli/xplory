use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;

use async_trait::async_trait;

use crate::reading::domain::{FailureCode, HostResolver, ReadFailure};

#[derive(Debug, Default)]
pub struct MemoryHostResolver {
    addresses_by_host: Mutex<HashMap<String, Vec<IpAddr>>>,
}

impl MemoryHostResolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn point(&self, host: &str, addresses: &[IpAddr]) {
        self.addresses_by_host
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(host.to_ascii_lowercase(), addresses.to_vec());
    }
}

#[async_trait]
impl HostResolver for MemoryHostResolver {
    async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, ReadFailure> {
        self.addresses_by_host
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&host.trim_end_matches('.').to_ascii_lowercase())
            .cloned()
            .ok_or_else(|| {
                ReadFailure::new(
                    FailureCode::Unreachable,
                    format!("{host} could not be resolved"),
                )
            })
    }
}
