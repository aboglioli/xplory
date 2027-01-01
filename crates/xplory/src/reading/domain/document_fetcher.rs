use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use xplory_address::WebAddress;

use crate::kernel::{DomainError, OriginScope, Result};

use super::acquired_page::is_successful_status;
use super::read_failure::ReadFailure;

#[async_trait]
pub trait DocumentFetcher: Send + Sync {
    async fn fetch(
        &self,
        request: &DocumentRequest,
    ) -> std::result::Result<FetchedDocument, ReadFailure>;
    async fn admit(
        &self,
        address: &WebAddress,
        robots: RobotsRule,
    ) -> std::result::Result<(), ReadFailure>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentExtent {
    Partial,
    Whole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RobotsRule {
    Obey,
    Ignore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestHeader {
    name: String,
    value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestCookie {
    name: String,
    value: String,
}

#[derive(Debug, Clone)]
pub struct DocumentRequest {
    pub address: WebAddress,
    pub scope: OriginScope,
    pub extent: DocumentExtent,
    pub headers: Vec<RequestHeader>,
    pub cookies: Vec<RequestCookie>,
    pub timeout: Option<Duration>,
    pub max_bytes: Option<u64>,
    pub robots: RobotsRule,
    pub proxy: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FetchedDocument {
    pub final_address: WebAddress,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
    pub redirects: u32,
    pub elapsed: Duration,
    pub is_truncated: bool,
    pub reuse: Reuse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reuse {
    Nobody,
    SameCaller,
    Anyone,
}

const FORBIDDEN_HEADERS: [&str; 12] = [
    "host",
    "content-length",
    "connection",
    "keep-alive",
    "transfer-encoding",
    "upgrade",
    "te",
    "trailer",
    "proxy-authorization",
    "proxy-authenticate",
    "proxy-connection",
    "cookie",
];

const CREDENTIAL_HEADERS: [&str; 2] = ["authorization", "cookie"];

impl RequestHeader {
    pub fn new(name: &str, value: &str) -> Result<Self> {
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty() || !name.bytes().all(is_token_byte) {
            return Err(DomainError::validation(
                "request.headers",
                format!("has an invalid header name: {name}"),
            ));
        }
        if FORBIDDEN_HEADERS.contains(&name.as_str()) {
            return Err(DomainError::validation(
                "request.headers",
                format!("may not set {name}"),
            ));
        }
        let value = value.trim();
        if value.chars().any(|c| c.is_control()) || value.len() > 8192 {
            return Err(DomainError::validation(
                "request.headers",
                format!("has an invalid value for {name}"),
            ));
        }
        Ok(Self {
            name,
            value: value.to_owned(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn is_credential(&self) -> bool {
        CREDENTIAL_HEADERS.contains(&self.name.as_str())
    }
}

impl RequestCookie {
    pub fn new(name: &str, value: &str) -> Result<Self> {
        let name = name.trim();
        if name.is_empty() || !name.bytes().all(is_token_byte) {
            return Err(DomainError::validation(
                "request.cookies",
                "has an invalid cookie name",
            ));
        }
        let is_valid_value = value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !matches!(byte, b'"' | b',' | b';' | b'\\'));
        if !is_valid_value || value.len() > 4096 {
            return Err(DomainError::validation(
                "request.cookies",
                format!("has an invalid value for {name}"),
            ));
        }
        Ok(Self {
            name: name.to_owned(),
            value: value.to_owned(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn value(&self) -> &str {
        &self.value
    }
}

impl DocumentRequest {
    pub fn whole(address: WebAddress) -> Self {
        Self {
            scope: OriginScope::new(address.clone()),
            address,
            extent: DocumentExtent::Whole,
            headers: Vec::new(),
            cookies: Vec::new(),
            timeout: None,
            max_bytes: None,
            robots: RobotsRule::Obey,
            proxy: None,
        }
    }

    pub fn carries_credentials(&self) -> bool {
        !self.cookies.is_empty() || self.headers.iter().any(RequestHeader::is_credential)
    }
}

impl FetchedDocument {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn content_type(&self) -> Option<&str> {
        self.header("content-type")
    }

    pub fn is_success(&self) -> bool {
        is_successful_status(self.status)
    }
}

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_name_is_lowercased_and_its_value_trimmed() {
        let header = RequestHeader::new(" Accept-Language ", " es-AR ").unwrap();
        assert_eq!(header.name(), "accept-language");
        assert_eq!(header.value(), "es-AR");
    }

    #[test]
    fn hop_by_hop_and_host_headers_are_refused() {
        for name in [
            "Host",
            "Connection",
            "Transfer-Encoding",
            "Content-Length",
            "Cookie",
        ] {
            assert!(RequestHeader::new(name, "x").is_err(), "{name}");
        }
    }

    #[test]
    fn a_header_value_with_a_line_break_is_refused() {
        assert!(RequestHeader::new("x-test", "a\r\nInjected: 1").is_err());
        assert!(RequestHeader::new("bad name", "a").is_err());
    }

    #[test]
    fn an_authorization_header_is_a_credential() {
        assert!(
            RequestHeader::new("Authorization", "Bearer x")
                .unwrap()
                .is_credential()
        );
        assert!(!RequestHeader::new("Accept", "*/*").unwrap().is_credential());
    }

    #[test]
    fn a_cookie_with_a_separator_in_its_value_is_refused() {
        assert!(RequestCookie::new("currency", "EUR").is_ok());
        assert!(RequestCookie::new("currency", "EUR; admin=1").is_err());
        assert!(RequestCookie::new("bad name", "x").is_err());
    }

    #[test]
    fn a_fetched_document_is_successful_only_on_a_2xx_status() {
        let document = |status| FetchedDocument {
            final_address: WebAddress::new("https://example.com/").unwrap(),
            status,
            headers: Vec::new(),
            body: Bytes::new(),
            redirects: 0,
            elapsed: Duration::ZERO,
            is_truncated: false,
            reuse: Reuse::Nobody,
        };
        for status in [0, 99, 100, 199, 300, 304, 399, 400, 500, u16::MAX] {
            assert!(!document(status).is_success(), "{status}");
        }
        for status in [200, 204, 206, 299] {
            assert!(document(status).is_success(), "{status}");
        }
    }

    #[test]
    fn a_request_with_a_cookie_carries_credentials() {
        let mut request = DocumentRequest::whole(WebAddress::new("https://example.com/").unwrap());
        assert!(!request.carries_credentials());
        request
            .cookies
            .push(RequestCookie::new("session", "abc").unwrap());
        assert!(request.carries_credentials());
    }
}
