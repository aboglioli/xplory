use std::net::SocketAddr;
use std::sync::Arc;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

use crate::reading::domain::{DestinationPolicy, FailureCode, HostResolver, ReadFailure};

pub(crate) struct ReqwestPolicyResolver {
    resolver: Arc<dyn HostResolver>,
    policy: Arc<DestinationPolicy>,
    max_answers: usize,
}

impl ReqwestPolicyResolver {
    pub(crate) fn new(
        resolver: Arc<dyn HostResolver>,
        policy: Arc<DestinationPolicy>,
        max_answers: usize,
    ) -> Self {
        Self {
            resolver,
            policy,
            max_answers,
        }
    }
}

impl Resolve for ReqwestPolicyResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let resolver = Arc::clone(&self.resolver);
        let policy = Arc::clone(&self.policy);
        let max_answers = self.max_answers;
        Box::pin(async move {
            let host = name.as_str().to_owned();
            let addresses = resolver.resolve(&host).await?;
            if addresses.is_empty() {
                return Err(ReadFailure::new(
                    FailureCode::Unreachable,
                    format!("{host} has no address"),
                )
                .into());
            }
            if addresses.len() > max_answers {
                return Err(ReadFailure::new(
                    FailureCode::BlockedAddress,
                    format!("{host} resolves to too many addresses"),
                )
                .into());
            }
            for address in &addresses {
                policy.admit_destination(&host, *address)?;
            }
            let checked: Addrs = Box::new(
                addresses
                    .into_iter()
                    .map(|address| SocketAddr::new(address, 0)),
            );
            Ok(checked)
        })
    }
}
