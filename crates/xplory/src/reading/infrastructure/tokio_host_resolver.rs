use std::net::IpAddr;

use async_trait::async_trait;
use tokio::net::lookup_host;

use crate::reading::domain::{FailureCode, HostResolver, ReadFailure};

#[derive(Debug, Default, Clone, Copy)]
pub struct TokioHostResolver;

#[async_trait]
impl HostResolver for TokioHostResolver {
    async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, ReadFailure> {
        let absolute = if host.ends_with('.') {
            host.to_owned()
        } else {
            format!("{host}.")
        };
        let addresses = lookup_host((absolute.as_str(), 0)).await.map_err(|error| {
            ReadFailure::new(
                FailureCode::Unreachable,
                format!("{host} could not be resolved: {error}"),
            )
        })?;
        Ok(addresses.map(|address| address.ip()).collect())
    }
}
