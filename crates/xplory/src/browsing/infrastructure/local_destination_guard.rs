use std::net::IpAddr;
use std::sync::Arc;

use async_trait::async_trait;
use xplory_address::WebAddress;

use crate::browsing::contract::{BrowseFailure, BrowseFailureKind, BrowseResult};
use crate::browsing::domain::DestinationGuard;
use crate::reading::contract::{AdmissionRefusal, DestinationAdmission};

pub struct LocalDestinationGuard {
    admission: Arc<dyn DestinationAdmission>,
}

impl LocalDestinationGuard {
    pub fn new(admission: Arc<dyn DestinationAdmission>) -> Self {
        Self { admission }
    }
}

#[async_trait]
impl DestinationGuard for LocalDestinationGuard {
    async fn admit_connection(&self, host: &str, port: u16) -> BrowseResult<Vec<IpAddr>> {
        self.admission
            .admit_connection(host, port)
            .await
            .map_err(failure)
    }

    async fn admit_navigation(
        &self,
        address: &WebAddress,
        should_obey_robots: bool,
    ) -> BrowseResult<()> {
        self.admission
            .admit_navigation(address.as_str(), should_obey_robots)
            .await
            .map_err(failure)
    }
}

fn failure(refusal: AdmissionRefusal) -> BrowseFailure {
    match refusal {
        AdmissionRefusal::BlockedAddress(detail) => {
            BrowseFailure::new(BrowseFailureKind::BlockedAddress, detail)
        }
        AdmissionRefusal::RobotsDisallowed(detail) => {
            BrowseFailure::new(BrowseFailureKind::RobotsDisallowed, detail)
        }
        AdmissionRefusal::Unreachable(detail) => {
            BrowseFailure::new(BrowseFailureKind::Navigation, detail)
        }
    }
}
