use std::fmt;
use std::net::IpAddr;

use async_trait::async_trait;

#[async_trait]
pub trait DestinationAdmission: Send + Sync {
    async fn admit_connection(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Vec<IpAddr>, AdmissionRefusal>;
    async fn admit_navigation(
        &self,
        url: &str,
        should_obey_robots: bool,
    ) -> Result<(), AdmissionRefusal>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionRefusal {
    BlockedAddress(String),
    RobotsDisallowed(String),
    Unreachable(String),
}

impl fmt::Display for AdmissionRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BlockedAddress(detail)
            | Self::RobotsDisallowed(detail)
            | Self::Unreachable(detail) => formatter.write_str(detail),
        }
    }
}

impl std::error::Error for AdmissionRefusal {}
