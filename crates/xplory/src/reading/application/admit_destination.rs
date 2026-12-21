use std::net::IpAddr;
use std::sync::Arc;

use async_trait::async_trait;
use xplory_address::WebAddress;

use crate::reading::contract::{AdmissionRefusal, DestinationAdmission};
use crate::reading::domain::{
    DestinationPolicy, DocumentFetcher, FailureCode, HostResolver, ReadFailure, RobotsRule,
};

pub struct AdmitDestination {
    policy: Arc<DestinationPolicy>,
    resolver: Arc<dyn HostResolver>,
    fetcher: Arc<dyn DocumentFetcher>,
    max_answers: usize,
}

impl AdmitDestination {
    pub fn new(
        policy: Arc<DestinationPolicy>,
        resolver: Arc<dyn HostResolver>,
        fetcher: Arc<dyn DocumentFetcher>,
        max_answers: usize,
    ) -> Self {
        Self {
            policy,
            resolver,
            fetcher,
            max_answers,
        }
    }
}

#[async_trait]
impl DestinationAdmission for AdmitDestination {
    async fn admit_connection(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Vec<IpAddr>, AdmissionRefusal> {
        let bare_host = host.trim_start_matches('[').trim_end_matches(']');
        let literal = bare_host.parse::<IpAddr>().ok();
        let shown = match literal {
            Some(IpAddr::V6(_)) => format!("[{bare_host}]"),
            _ => bare_host.to_owned(),
        };
        let address = WebAddress::new(&format!("http://{shown}:{port}/"))
            .map_err(|error| AdmissionRefusal::BlockedAddress(error.to_string()))?;
        self.policy.admit(&address).map_err(refusal)?;
        if let Some(literal) = literal {
            return Ok(vec![literal]);
        }
        let answers = self.resolver.resolve(bare_host).await.map_err(refusal)?;
        if answers.is_empty() {
            return Err(AdmissionRefusal::Unreachable(format!(
                "{bare_host} has no address"
            )));
        }
        if answers.len() > self.max_answers {
            return Err(AdmissionRefusal::BlockedAddress(format!(
                "{bare_host} resolves to too many addresses"
            )));
        }
        for answer in &answers {
            self.policy
                .admit_destination(bare_host, *answer)
                .map_err(refusal)?;
        }
        Ok(answers)
    }

    async fn admit_navigation(
        &self,
        url: &str,
        should_obey_robots: bool,
    ) -> Result<(), AdmissionRefusal> {
        let address = WebAddress::new(url)
            .map_err(|error| AdmissionRefusal::BlockedAddress(error.to_string()))?;
        let robots = if should_obey_robots {
            RobotsRule::Obey
        } else {
            RobotsRule::Ignore
        };
        self.fetcher.admit(&address, robots).await.map_err(refusal)
    }
}

fn refusal(failure: ReadFailure) -> AdmissionRefusal {
    let detail = failure.detail().to_owned();
    match failure.code() {
        FailureCode::RobotsDisallowed => AdmissionRefusal::RobotsDisallowed(detail),
        FailureCode::Unreachable | FailureCode::Timeout => AdmissionRefusal::Unreachable(detail),
        _ => AdmissionRefusal::BlockedAddress(detail),
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use crate::reading::domain::PrivateAllowance;
    use crate::reading::infrastructure::{
        FetchSettings, MemoryHostResolver, ReqwestDocumentFetcher,
    };

    use super::*;

    fn admission(policy: DestinationPolicy) -> (AdmitDestination, Arc<MemoryHostResolver>) {
        let policy = Arc::new(policy);
        let resolver = Arc::new(MemoryHostResolver::new());
        let fetcher = ReqwestDocumentFetcher::new(
            Arc::clone(&policy),
            Arc::<MemoryHostResolver>::clone(&resolver),
            FetchSettings::default(),
        )
        .unwrap();
        (
            AdmitDestination::new(
                policy,
                Arc::<MemoryHostResolver>::clone(&resolver),
                Arc::new(fetcher),
                2,
            ),
            resolver,
        )
    }

    #[tokio::test]
    async fn a_public_name_is_admitted_with_its_addresses() {
        let (admission, resolver) = admission(DestinationPolicy::public_only());
        let public = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));
        resolver.point("example.com", &[public]);
        assert_eq!(
            admission
                .admit_connection("example.com", 443)
                .await
                .unwrap(),
            vec![public]
        );
    }

    #[tokio::test]
    async fn private_destinations_are_refused_by_name_literal_and_port() {
        let (admission, resolver) = admission(DestinationPolicy::public_only());
        resolver.point("inside.example", &[IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))]);
        resolver.point(
            "mixed.example",
            &[
                IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
                IpAddr::V4(Ipv4Addr::LOCALHOST),
            ],
        );
        for (host, port) in [
            ("inside.example", 443),
            ("mixed.example", 443),
            ("127.0.0.1", 80),
            ("[::1]", 80),
            ("169.254.169.254", 80),
            ("example.com", 22),
        ] {
            let refused = admission.admit_connection(host, port).await.unwrap_err();
            assert!(
                matches!(refused, AdmissionRefusal::BlockedAddress(_)),
                "{host}:{port} {refused:?}"
            );
        }
    }

    #[tokio::test]
    async fn an_unknown_name_is_unreachable_and_too_many_answers_are_refused() {
        let (admission, resolver) = admission(DestinationPolicy::public_only());
        assert!(matches!(
            admission
                .admit_connection("nowhere.example", 443)
                .await
                .unwrap_err(),
            AdmissionRefusal::Unreachable(_)
        ));
        let many: Vec<IpAddr> = (1..=3)
            .map(|last| IpAddr::V4(Ipv4Addr::new(93, 184, 216, last)))
            .collect();
        resolver.point("many.example", &many);
        assert!(matches!(
            admission
                .admit_connection("many.example", 443)
                .await
                .unwrap_err(),
            AdmissionRefusal::BlockedAddress(_)
        ));
    }

    #[tokio::test]
    async fn an_allowed_private_host_is_admitted() {
        let policy = DestinationPolicy::new(
            vec![PrivateAllowance::new("nas.lan").unwrap()],
            vec![80, 443],
        )
        .unwrap();
        let (admission, resolver) = admission(policy);
        let private = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10));
        resolver.point("nas.lan", &[private]);
        assert_eq!(
            admission.admit_connection("nas.lan", 80).await.unwrap(),
            vec![private]
        );
    }

    #[tokio::test]
    async fn a_navigation_to_a_private_address_is_refused_before_robots() {
        let (admission, _) = admission(DestinationPolicy::public_only());
        assert!(matches!(
            admission
                .admit_navigation("http://127.0.0.1/", true)
                .await
                .unwrap_err(),
            AdmissionRefusal::BlockedAddress(_)
        ));
        assert!(matches!(
            admission
                .admit_navigation("file:///etc/passwd", false)
                .await
                .unwrap_err(),
            AdmissionRefusal::BlockedAddress(_)
        ));
    }
}
