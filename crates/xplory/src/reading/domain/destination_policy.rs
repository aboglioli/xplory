use std::net::IpAddr;

use xplory_address::{WebAddress, is_public_address};

use crate::kernel::{DomainError, Result};

use super::read_failure::{FailureCode, ReadFailure};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationPolicy {
    private_allowances: Vec<PrivateAllowance>,
    allowed_ports: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrivateAllowance {
    Host(String),
    HostSuffix(String),
    Network { network: IpAddr, prefix: u8 },
}

impl DestinationPolicy {
    pub fn new(private_allowances: Vec<PrivateAllowance>, allowed_ports: Vec<u16>) -> Result<Self> {
        if allowed_ports.is_empty() {
            return Err(DomainError::validation(
                "allowed_ports",
                "must name at least one port",
            ));
        }
        Ok(Self {
            private_allowances,
            allowed_ports,
        })
    }

    pub fn public_only() -> Self {
        Self {
            private_allowances: Vec::new(),
            allowed_ports: vec![80, 443],
        }
    }

    pub fn admit(&self, address: &WebAddress) -> std::result::Result<(), ReadFailure> {
        if !self.allowed_ports.contains(&address.port()) {
            return Err(ReadFailure::new(
                FailureCode::BlockedAddress,
                format!("port {} is not allowed", address.port()),
            ));
        }
        match address.host_address() {
            Some(literal) => self.admit_destination(address.host(), literal),
            None => Ok(()),
        }
    }

    pub fn admit_destination(
        &self,
        host: &str,
        destination: IpAddr,
    ) -> std::result::Result<(), ReadFailure> {
        if self.permits(host, destination) {
            return Ok(());
        }
        Err(ReadFailure::new(
            FailureCode::BlockedAddress,
            format!("{host} resolves to a private or reserved address"),
        ))
    }

    pub fn permits(&self, host: &str, destination: IpAddr) -> bool {
        is_public_address(destination)
            || self
                .private_allowances
                .iter()
                .any(|allowance| allowance.covers(host, destination))
    }
}

impl PrivateAllowance {
    pub fn new(text: &str) -> Result<Self> {
        let text = text.trim().to_ascii_lowercase();
        if text.is_empty() {
            return Err(Self::invalid("must not be empty"));
        }
        if let Some((network, prefix)) = text.split_once('/') {
            let network: IpAddr = network
                .parse()
                .map_err(|_| Self::invalid("has an invalid network address"))?;
            let prefix: u8 = prefix
                .parse()
                .map_err(|_| Self::invalid("has an invalid prefix length"))?;
            let longest = if network.is_ipv4() { 32 } else { 128 };
            if prefix > longest {
                return Err(Self::invalid("has a prefix longer than the address"));
            }
            return Ok(Self::Network { network, prefix });
        }
        if let Ok(address) = text.parse::<IpAddr>() {
            let prefix = if address.is_ipv4() { 32 } else { 128 };
            return Ok(Self::Network {
                network: address,
                prefix,
            });
        }
        if let Some(suffix) = text.strip_prefix("*.") {
            if suffix.is_empty() {
                return Err(Self::invalid("has an empty host suffix"));
            }
            return Ok(Self::HostSuffix(suffix.to_owned()));
        }
        Ok(Self::Host(text))
    }

    fn covers(&self, host: &str, destination: IpAddr) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        match self {
            Self::Host(allowed) => host == *allowed,
            Self::HostSuffix(suffix) => host
                .strip_suffix(suffix.as_str())
                .is_some_and(|rest| rest.ends_with('.')),
            Self::Network { network, prefix } => is_within(destination, *network, *prefix),
        }
    }

    fn invalid(message: &str) -> DomainError {
        DomainError::validation("allow_private", message)
    }
}

fn is_within(address: IpAddr, network: IpAddr, prefix: u8) -> bool {
    match (address, network) {
        (IpAddr::V4(address), IpAddr::V4(network)) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
            u32::from(address) & mask == u32::from(network) & mask
        }
        (IpAddr::V6(address), IpAddr::V6(network)) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);
            u128::from(address) & mask == u128::from(network) & mask
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> WebAddress {
        WebAddress::new(text).unwrap()
    }

    fn policy(allowances: &[&str]) -> DestinationPolicy {
        DestinationPolicy::new(
            allowances
                .iter()
                .map(|text| PrivateAllowance::new(text).unwrap())
                .collect(),
            vec![80, 443],
        )
        .unwrap()
    }

    #[test]
    fn a_public_destination_is_admitted() {
        let policy = DestinationPolicy::public_only();
        assert!(policy.admit(&address("https://93.184.216.34/")).is_ok());
        assert!(policy.permits("example.com", "93.184.216.34".parse().unwrap()));
    }

    #[test]
    fn a_private_literal_is_refused_by_default() {
        let policy = DestinationPolicy::public_only();
        for text in [
            "http://127.0.0.1/",
            "http://10.0.0.8/",
            "http://169.254.169.254/",
            "http://[::1]/",
        ] {
            let failure = policy.admit(&address(text)).unwrap_err();
            assert_eq!(failure.code(), FailureCode::BlockedAddress, "{text}");
        }
    }

    #[test]
    fn a_port_outside_the_list_is_refused() {
        let failure = DestinationPolicy::public_only()
            .admit(&address("https://example.com:8443/"))
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::BlockedAddress);
    }

    #[test]
    fn an_allowed_network_opens_only_its_own_addresses() {
        let policy = policy(&["192.168.1.0/24"]);
        assert!(policy.permits("nas", "192.168.1.20".parse().unwrap()));
        assert!(!policy.permits("nas", "192.168.2.20".parse().unwrap()));
        assert!(!policy.permits("nas", "127.0.0.1".parse().unwrap()));
    }

    #[test]
    fn an_allowed_host_opens_whatever_it_resolves_to() {
        let policy = policy(&["nas.lan", "*.home.arpa"]);
        assert!(policy.permits("NAS.lan.", "10.0.0.5".parse().unwrap()));
        assert!(policy.permits("printer.home.arpa", "10.0.0.6".parse().unwrap()));
        assert!(!policy.permits("home.arpa", "10.0.0.6".parse().unwrap()));
        assert!(!policy.permits("evilhome.arpa", "10.0.0.6".parse().unwrap()));
        assert!(!policy.permits("other.lan", "10.0.0.5".parse().unwrap()));
    }

    #[test]
    fn a_single_address_allowance_is_a_full_length_network() {
        let policy = policy(&["127.0.0.1", "::1"]);
        assert!(policy.permits("localhost", "127.0.0.1".parse().unwrap()));
        assert!(!policy.permits("localhost", "127.0.0.2".parse().unwrap()));
        assert!(policy.permits("localhost", "::1".parse().unwrap()));
    }

    #[test]
    fn a_zero_prefix_covers_the_whole_family() {
        let policy = policy(&["0.0.0.0/0"]);
        assert!(policy.permits("x", "10.1.2.3".parse().unwrap()));
        assert!(!policy.permits("x", "::1".parse().unwrap()));
    }

    #[test]
    fn a_malformed_allowance_is_refused() {
        for text in ["", "10.0.0.0/33", "10.0.0.0/x", "nope/8", "*."] {
            assert!(PrivateAllowance::new(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_policy_without_ports_is_refused() {
        assert!(DestinationPolicy::new(Vec::new(), Vec::new()).is_err());
    }
}
