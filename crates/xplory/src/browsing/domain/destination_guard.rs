use std::net::IpAddr;

use async_trait::async_trait;
use xplory_address::WebAddress;

use crate::browsing::contract::BrowseResult;

#[async_trait]
pub trait DestinationGuard: Send + Sync {
    async fn admit_connection(&self, host: &str, port: u16) -> BrowseResult<Vec<IpAddr>>;
    async fn admit_navigation(
        &self,
        address: &WebAddress,
        should_obey_robots: bool,
    ) -> BrowseResult<()>;
}
