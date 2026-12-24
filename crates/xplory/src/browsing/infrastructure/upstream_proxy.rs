use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use url::Url;

use crate::kernel::{DomainError, Result};

const MAX_ANSWER_BYTES: usize = 16 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct UpstreamProxy {
    name: String,
    host: String,
    port: u16,
    authorization: Option<String>,
}

impl UpstreamProxy {
    pub fn new(name: &str, address: &str) -> Result<Self> {
        let refuse =
            |message: &str| DomainError::validation("proxies", format!("{name}: {message}"));
        let is_name = !name.is_empty()
            && name.len() <= 40
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !is_name {
            return Err(refuse("a name has lowercase letters, digits and dashes"));
        }
        let address = Url::parse(address)
            .map_err(|_| refuse("needs an address such as http://user:password@host:8080"))?;
        if address.scheme() != "http" {
            return Err(refuse("only http:// proxies are supported"));
        }
        let host = address
            .host_str()
            .ok_or_else(|| refuse("the address has no host"))?
            .to_owned();
        let decoded = |text: &str| {
            url::form_urlencoded::parse(format!("v={}", text.replace('+', "%2B")).as_bytes())
                .next()
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default()
        };
        let authorization = (!address.username().is_empty()).then(|| {
            STANDARD.encode(format!(
                "{}:{}",
                decoded(address.username()),
                decoded(address.password().unwrap_or_default())
            ))
        });
        Ok(Self {
            name: name.to_owned(),
            host,
            port: address.port_or_known_default().unwrap_or(80),
            authorization,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub(super) async fn tunnel(&self, host: &str, port: u16) -> Option<TcpStream> {
        timeout(CONNECT_TIMEOUT, self.open_tunnel(host, port))
            .await
            .ok()?
            .ok()
    }

    async fn open_tunnel(&self, host: &str, port: u16) -> std::io::Result<TcpStream> {
        let mut stream = TcpStream::connect((self.host.as_str(), self.port)).await?;
        let authorization = self
            .authorization
            .as_ref()
            .map(|credentials| format!("Proxy-Authorization: Basic {credentials}\r\n"))
            .unwrap_or_default();
        let request =
            format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n{authorization}\r\n");
        stream.write_all(request.as_bytes()).await?;
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n\r\n") {
            if answer.len() > MAX_ANSWER_BYTES {
                return Err(std::io::Error::other("the answer of the proxy is too long"));
            }
            answer.push(stream.read_u8().await?);
        }
        let is_open = answer
            .split(|byte| *byte == b' ')
            .nth(1)
            .is_some_and(|status| status.starts_with(b"2"));
        if is_open {
            return Ok(stream);
        }
        Err(std::io::Error::other("the proxy refused the connection"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_gives_its_host_port_and_decoded_credentials() {
        let proxy = UpstreamProxy::new("eu-1", "http://me:p%40ss+1@proxy.example:3128").unwrap();
        assert_eq!((proxy.host.as_str(), proxy.port), ("proxy.example", 3128));
        assert_eq!(
            proxy.authorization.as_deref(),
            Some(STANDARD.encode("me:p@ss+1").as_str())
        );
        assert!(
            UpstreamProxy::new("eu", "http://proxy.example")
                .unwrap()
                .authorization
                .is_none()
        );
        for (name, address) in [
            ("EU", "http://proxy.example"),
            ("eu", "socks5://proxy.example"),
            ("eu", "proxy.example:80"),
        ] {
            assert!(UpstreamProxy::new(name, address).is_err(), "{address}");
        }
    }
}
