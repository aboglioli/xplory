use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::address_error::AddressError;

const MAX_LENGTH: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct QueryPair {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct WebAddress(Url);

impl WebAddress {
    pub fn new(text: &str) -> Result<Self, AddressError> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(AddressError::Empty);
        }
        if trimmed.chars().count() > MAX_LENGTH {
            return Err(AddressError::TooLong { limit: MAX_LENGTH });
        }
        if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(AddressError::ForbiddenCharacter);
        }
        let url = Url::parse(trimmed).map_err(|error| AddressError::Malformed {
            reason: error.to_string(),
        })?;
        Self::from_url(url)
    }

    pub fn join(&self, reference: &str) -> Result<Self, AddressError> {
        let reference = reference.trim();
        if reference.chars().any(char::is_control) {
            return Err(AddressError::ForbiddenCharacter);
        }
        let url = self
            .0
            .join(reference)
            .map_err(|error| AddressError::Malformed {
                reason: error.to_string(),
            })?;
        Self::from_url(url)
    }

    pub fn with_query(&self, pairs: &[QueryPair]) -> Result<Self, AddressError> {
        if pairs.is_empty() {
            return Ok(self.clone());
        }
        let mut merged: Vec<QueryPair> = self
            .query_pairs()
            .into_iter()
            .filter(|own| !pairs.iter().any(|given| given.name == own.name))
            .collect();
        merged.extend(pairs.iter().cloned());
        let mut url = self.0.clone();
        url.query_pairs_mut()
            .clear()
            .extend_pairs(merged.iter().map(|pair| (&pair.name, &pair.value)));
        Self::from_url(url)
    }

    pub fn without_fragment(&self) -> Self {
        let mut url = self.0.clone();
        url.set_fragment(None);
        Self(url)
    }

    pub fn cache_key(&self) -> String {
        self.without_fragment().0.into()
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn as_url(&self) -> &Url {
        &self.0
    }

    pub fn scheme(&self) -> &str {
        self.0.scheme()
    }

    pub fn host(&self) -> &str {
        self.0.host_str().unwrap_or_default()
    }

    pub fn host_address(&self) -> Option<IpAddr> {
        match self.0.host() {
            Some(Host::Ipv4(address)) => Some(IpAddr::V4(address)),
            Some(Host::Ipv6(address)) => Some(IpAddr::V6(address)),
            _ => None,
        }
    }

    pub fn registrable_domain(&self) -> Option<&str> {
        if self.host_address().is_some() {
            return None;
        }
        psl::domain_str(self.host())
    }

    pub fn port(&self) -> u16 {
        self.0.port_or_known_default().unwrap_or(80)
    }

    pub fn origin(&self) -> String {
        self.0.origin().ascii_serialization()
    }

    pub fn path(&self) -> &str {
        self.0.path()
    }

    pub fn path_segments(&self) -> Vec<&str> {
        self.0
            .path_segments()
            .map(|segments| segments.filter(|segment| !segment.is_empty()).collect())
            .unwrap_or_default()
    }

    pub fn query(&self) -> Option<&str> {
        self.0.query()
    }

    pub fn query_pairs(&self) -> Vec<QueryPair> {
        self.0
            .query_pairs()
            .map(|(name, value)| QueryPair {
                name: name.into_owned(),
                value: value.into_owned(),
            })
            .collect()
    }

    pub fn fragment(&self) -> Option<&str> {
        self.0.fragment()
    }

    pub fn has_route_in_fragment(&self) -> bool {
        self.fragment()
            .is_some_and(|fragment| fragment.starts_with('/') || fragment.starts_with("!/"))
    }

    pub fn is_insecure(&self) -> bool {
        self.0.scheme() == "http"
    }

    pub fn is_same_site(&self, other: &Self) -> bool {
        match (self.registrable_domain(), other.registrable_domain()) {
            (Some(own), Some(theirs)) => own == theirs,
            _ => self.host() == other.host(),
        }
    }

    fn from_url(url: Url) -> Result<Self, AddressError> {
        if url.scheme() != "http" && url.scheme() != "https" {
            return Err(AddressError::UnsupportedScheme {
                scheme: url.scheme().to_owned(),
            });
        }
        if url.host_str().is_none_or(str::is_empty) {
            return Err(AddressError::MissingHost);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(AddressError::Credentials);
        }
        if url.as_str().chars().count() > MAX_LENGTH {
            return Err(AddressError::TooLong { limit: MAX_LENGTH });
        }
        Ok(Self(url))
    }
}

impl FromStr for WebAddress {
    type Err = AddressError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::new(text)
    }
}

impl TryFrom<String> for WebAddress {
    type Error = AddressError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::new(&text)
    }
}

impl From<WebAddress> for String {
    fn from(address: WebAddress) -> Self {
        address.0.into()
    }
}

impl fmt::Display for WebAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(name: &str, value: &str) -> QueryPair {
        QueryPair {
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }

    #[test]
    fn scheme_and_host_are_lowercased_and_the_default_port_is_dropped() {
        let address = WebAddress::new("  HTTPS://Example.COM:443/Path?Q=1#Top  ").unwrap();
        assert_eq!(address.as_str(), "https://example.com/Path?Q=1#Top");
        assert_eq!(address.port(), 443);
    }

    #[test]
    fn an_empty_path_is_written_as_a_slash() {
        assert_eq!(
            WebAddress::new("http://example.com").unwrap().as_str(),
            "http://example.com/"
        );
    }

    #[test]
    fn other_schemes_are_refused() {
        for text in [
            "ftp://example.com/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,x",
        ] {
            assert!(
                matches!(
                    WebAddress::new(text),
                    Err(AddressError::UnsupportedScheme { .. })
                ),
                "{text}"
            );
        }
    }

    #[test]
    fn credentials_are_refused() {
        assert_eq!(
            WebAddress::new("https://user:secret@example.com/"),
            Err(AddressError::Credentials)
        );
        assert_eq!(
            WebAddress::new("https://user@example.com/"),
            Err(AddressError::Credentials)
        );
    }

    #[test]
    fn whitespace_and_control_characters_are_refused() {
        assert_eq!(
            WebAddress::new("https://example.com/a b"),
            Err(AddressError::ForbiddenCharacter)
        );
        assert_eq!(
            WebAddress::new("https://example.com/\u{7}"),
            Err(AddressError::ForbiddenCharacter)
        );
    }

    #[test]
    fn an_empty_or_relative_address_is_refused() {
        assert_eq!(WebAddress::new("   "), Err(AddressError::Empty));
        assert!(matches!(
            WebAddress::new("/only/a/path"),
            Err(AddressError::Malformed { .. })
        ));
    }

    #[test]
    fn an_address_longer_than_the_limit_is_refused() {
        let text = format!("https://example.com/{}", "a".repeat(2048));
        assert_eq!(
            WebAddress::new(&text),
            Err(AddressError::TooLong { limit: 2048 })
        );
    }

    #[test]
    fn the_registrable_domain_ignores_subdomains_and_knows_public_suffixes() {
        let address = WebAddress::new("https://shop.example.co.uk/").unwrap();
        assert_eq!(address.registrable_domain(), Some("example.co.uk"));
        let literal = WebAddress::new("http://192.0.2.1/").unwrap();
        assert_eq!(literal.registrable_domain(), None);
    }

    #[test]
    fn given_query_pairs_replace_the_address_own_values_and_keep_the_rest_in_order() {
        let address = WebAddress::new("https://example.com/p?a=1&b=2&c=3").unwrap();
        let merged = address
            .with_query(&[pair("b", "9"), pair("d", "x y")])
            .unwrap();
        assert_eq!(merged.as_str(), "https://example.com/p?a=1&c=3&b=9&d=x+y");
    }

    #[test]
    fn no_given_query_pairs_leave_the_address_unchanged() {
        let address = WebAddress::new("https://example.com/p?a=%20b").unwrap();
        assert_eq!(address.with_query(&[]).unwrap(), address);
    }

    #[test]
    fn the_cache_key_drops_the_fragment_and_keeps_the_query() {
        let address = WebAddress::new("https://example.com/p?b=2&a=1#section").unwrap();
        assert_eq!(address.cache_key(), "https://example.com/p?b=2&a=1");
    }

    #[test]
    fn a_fragment_that_is_a_path_names_a_route_and_a_section_does_not() {
        let is_route = |text: &str| WebAddress::new(text).unwrap().has_route_in_fragment();
        assert!(is_route("https://example.com/#/products/123"));
        assert!(is_route("https://example.com/#!/products/123"));
        assert!(!is_route("https://example.com/#section"));
        assert!(!is_route("https://example.com/#"));
        assert!(!is_route("https://example.com/"));
    }

    #[test]
    fn a_relative_reference_resolves_against_the_address() {
        let address = WebAddress::new("https://example.com/a/b").unwrap();
        assert_eq!(
            address.join("../img/icon.png").unwrap().as_str(),
            "https://example.com/img/icon.png"
        );
        assert_eq!(
            address.join("//cdn.example.net/x").unwrap().as_str(),
            "https://cdn.example.net/x"
        );
        assert!(address.join("javascript:alert(1)").is_err());
    }

    #[test]
    fn two_hosts_of_one_registrable_domain_are_the_same_site() {
        let one = WebAddress::new("https://a.example.com/").unwrap();
        let other = WebAddress::new("https://b.example.com/").unwrap();
        let foreign = WebAddress::new("https://example.org/").unwrap();
        assert!(one.is_same_site(&other));
        assert!(!one.is_same_site(&foreign));
    }

    #[test]
    fn an_ip_literal_host_is_exposed_as_an_address() {
        let address = WebAddress::new("http://[::1]:8080/").unwrap();
        assert_eq!(address.host_address(), Some("::1".parse().unwrap()));
        assert_eq!(address.port(), 8080);
    }

    #[test]
    fn it_serializes_as_a_string_and_validates_on_the_way_back() {
        let address = WebAddress::new("https://example.com/x").unwrap();
        let json = serde_json::to_string(&address).unwrap();
        assert_eq!(json, "\"https://example.com/x\"");
        assert_eq!(serde_json::from_str::<WebAddress>(&json).unwrap(), address);
        assert!(serde_json::from_str::<WebAddress>("\"ftp://example.com\"").is_err());
    }
}
