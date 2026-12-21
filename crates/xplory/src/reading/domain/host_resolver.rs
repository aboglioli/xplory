use std::net::IpAddr;

use async_trait::async_trait;

use super::read_failure::ReadFailure;

#[async_trait]
pub trait HostResolver: Send + Sync {
    async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, ReadFailure>;
}
