use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use xplory_address::WebAddress;

use crate::browsing::domain::{BrowseFailure, BrowseFailureKind, DestinationGuard};
use crate::kernel::{DomainError, Result};

const MAX_HEAD_BYTES: usize = 64 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const DROPPED_HEADERS: [&str; 4] = [
    "proxy-connection",
    "proxy-authorization",
    "connection",
    "keep-alive",
];

pub struct PolicyForwardProxy {
    local_address: SocketAddr,
    task: JoinHandle<()>,
}

struct Target {
    host: String,
    port: u16,
    forwarded_head: Option<Vec<u8>>,
}

impl PolicyForwardProxy {
    pub async fn start(listen: SocketAddr, guard: Arc<dyn DestinationGuard>) -> Result<Self> {
        let listener = TcpListener::bind(listen).await.map_err(|error| {
            DomainError::unavailable(format!(
                "the browser proxy could not listen on {listen}: {error}"
            ))
        })?;
        let local_address = listener.local_addr().map_err(|error| {
            DomainError::unavailable(format!("the browser proxy has no address: {error}"))
        })?;
        let task = tokio::spawn(async move {
            loop {
                let Ok((client, _)) = listener.accept().await else {
                    continue;
                };
                let guard = Arc::clone(&guard);
                tokio::spawn(async move {
                    let _ = serve(client, guard).await;
                });
            }
        });
        Ok(Self {
            local_address,
            task,
        })
    }

    pub fn local_address(&self) -> SocketAddr {
        self.local_address
    }
}

impl Drop for PolicyForwardProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(mut client: TcpStream, guard: Arc<dyn DestinationGuard>) -> std::io::Result<()> {
    let Ok(Ok((head, rest))) = timeout(HEAD_TIMEOUT, read_head(&mut client)).await else {
        return refuse(
            &mut client,
            400,
            "bad_request",
            "the request head is not readable",
        )
        .await;
    };
    let Some(target) = parse_target(&head) else {
        return refuse(
            &mut client,
            400,
            "bad_request",
            "the proxy accepts CONNECT and absolute http requests",
        )
        .await;
    };
    let addresses = match guard.admit_connection(&target.host, target.port).await {
        Ok(addresses) => addresses,
        Err(failure) => return refuse_with(&mut client, &failure).await,
    };
    let Some(mut origin) = connect(&addresses, target.port).await else {
        return refuse(
            &mut client,
            502,
            "unreachable",
            "the destination did not accept the connection",
        )
        .await;
    };
    match target.forwarded_head {
        Some(forwarded) => {
            origin.write_all(&forwarded).await?;
            origin.write_all(&rest).await?;
        }
        None => {
            client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await?;
            origin.write_all(&rest).await?;
        }
    }
    copy_bidirectional(&mut client, &mut origin)
        .await
        .map(|_| ())
}

async fn read_head(client: &mut TcpStream) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let mut buffer = Vec::with_capacity(2048);
    let mut chunk = [0_u8; 2048];
    loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let rest = buffer.split_off(end + 4);
            return Ok((buffer, rest));
        }
        if buffer.len() > MAX_HEAD_BYTES {
            return Err(std::io::Error::other("the request head is too large"));
        }
        let read = client.read(&mut chunk).await?;
        if read == 0 {
            return Err(std::io::Error::other(
                "the client closed before sending a request",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}

fn parse_target(head: &[u8]) -> Option<Target> {
    let head = std::str::from_utf8(head).ok()?;
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next()?.split(' ');
    let (method, target, version) = (
        request_line.next()?,
        request_line.next()?,
        request_line.next()?,
    );
    if request_line.next().is_some() || !version.starts_with("HTTP/1.") {
        return None;
    }
    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = target.rsplit_once(':')?;
        return Some(Target {
            host: host.to_owned(),
            port: port.parse().ok()?,
            forwarded_head: None,
        });
    }
    let address = WebAddress::new(target)
        .ok()
        .filter(WebAddress::is_insecure)?;
    let path = match address.query() {
        Some(query) => format!("{}?{query}", address.path()),
        None => address.path().to_owned(),
    };
    let mut forwarded = format!("{method} {path} HTTP/1.1\r\n");
    for line in lines.filter(|line| !line.is_empty()) {
        let name = line.split(':').next()?.trim().to_ascii_lowercase();
        if DROPPED_HEADERS.contains(&name.as_str()) {
            continue;
        }
        forwarded.push_str(line);
        forwarded.push_str("\r\n");
    }
    forwarded.push_str("Connection: close\r\n\r\n");
    Some(Target {
        host: address.host().to_owned(),
        port: address.port(),
        forwarded_head: Some(forwarded.into_bytes()),
    })
}

async fn connect(addresses: &[IpAddr], port: u16) -> Option<TcpStream> {
    for address in addresses {
        if let Ok(Ok(stream)) = timeout(
            CONNECT_TIMEOUT,
            TcpStream::connect(SocketAddr::new(*address, port)),
        )
        .await
        {
            return Some(stream);
        }
    }
    None
}

async fn refuse_with(client: &mut TcpStream, failure: &BrowseFailure) -> std::io::Result<()> {
    let status = if failure.kind() == BrowseFailureKind::BlockedAddress {
        403
    } else {
        502
    };
    refuse(client, status, failure.kind().as_str(), failure.detail()).await
}

async fn refuse(
    client: &mut TcpStream,
    status: u16,
    code: &str,
    detail: &str,
) -> std::io::Result<()> {
    let reason = match status {
        400 => "Bad Request",
        403 => "Forbidden",
        _ => "Bad Gateway",
    };
    let body: String = detail.chars().filter(|c| !c.is_control()).collect();
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\
         X-Xplory-Refusal: {code}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    client.write_all(response.as_bytes()).await?;
    client.shutdown().await
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use async_trait::async_trait;
    use axum::Router;
    use axum::http::HeaderMap;
    use axum::routing::get;

    use crate::browsing::domain::BrowseResult;

    use super::*;

    struct NamedOriginGuard {
        origin_port: u16,
    }

    #[async_trait]
    impl DestinationGuard for NamedOriginGuard {
        async fn admit_connection(&self, host: &str, port: u16) -> BrowseResult<Vec<IpAddr>> {
            if host == "site.test" && port == self.origin_port {
                return Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]);
            }
            Err(BrowseFailure::new(
                BrowseFailureKind::BlockedAddress,
                format!("{host} resolves to a private or reserved address"),
            ))
        }

        async fn admit_navigation(
            &self,
            _address: &WebAddress,
            _should_obey_robots: bool,
        ) -> BrowseResult<()> {
            Ok(())
        }
    }

    async fn show_headers(headers: HeaderMap) -> String {
        let mut names: Vec<String> = headers
            .keys()
            .map(|name| name.as_str().to_owned())
            .collect();
        names.sort();
        format!(
            "host={} names={}",
            headers["host"].to_str().unwrap(),
            names.join(",")
        )
    }

    async fn start() -> (PolicyForwardProxy, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_port = listener.local_addr().unwrap().port();
        let router = Router::new().route("/page", get(show_headers));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let proxy = PolicyForwardProxy::start(
            "127.0.0.1:0".parse().unwrap(),
            Arc::new(NamedOriginGuard { origin_port }),
        )
        .await
        .unwrap();
        (proxy, origin_port)
    }

    async fn exchange(proxy: &PolicyForwardProxy, request: String) -> String {
        let mut stream = TcpStream::connect(proxy.local_address()).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        let _ = timeout(Duration::from_secs(5), stream.read_to_end(&mut answer)).await;
        String::from_utf8_lossy(&answer).into_owned()
    }

    #[tokio::test]
    async fn a_plain_request_to_an_admitted_host_is_forwarded_without_proxy_headers() {
        let (proxy, port) = start().await;
        let answer = exchange(
            &proxy,
            format!(
                "GET http://site.test:{port}/page?x=1 HTTP/1.1\r\nHost: site.test:{port}\r\n\
                 Proxy-Connection: keep-alive\r\nProxy-Authorization: Basic abc\r\nAccept: */*\r\n\r\n"
            ),
        )
        .await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(
            answer.contains(&format!("host=site.test:{port}")),
            "{answer}"
        );
        assert!(answer.contains("names=accept,connection,host"), "{answer}");
    }

    #[tokio::test]
    async fn a_request_to_a_refused_host_is_answered_with_forbidden() {
        let (proxy, _) = start().await;
        for target in [
            "http://127.0.0.1:9/",
            "http://169.254.169.254/latest/meta-data",
            "http://intranet.test/",
        ] {
            let answer =
                exchange(&proxy, format!("GET {target} HTTP/1.1\r\nHost: x\r\n\r\n")).await;
            assert!(answer.starts_with("HTTP/1.1 403"), "{target}: {answer}");
            assert!(
                answer.contains("X-Xplory-Refusal: blocked_address"),
                "{answer}"
            );
        }
    }

    #[tokio::test]
    async fn a_tunnel_is_opened_only_to_an_admitted_host() {
        let (proxy, port) = start().await;
        let mut stream = TcpStream::connect(proxy.local_address()).await.unwrap();
        stream
            .write_all(
                format!("CONNECT site.test:{port} HTTP/1.1\r\nHost: site.test:{port}\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut established = [0_u8; 39];
        stream.read_exact(&mut established).await.unwrap();
        assert_eq!(
            &established[..],
            b"HTTP/1.1 200 Connection Established\r\n\r\n"
        );
        stream
            .write_all(b"GET /page HTTP/1.1\r\nHost: inner\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.unwrap();
        assert!(String::from_utf8_lossy(&answer).contains("host=inner"));
        let refused = exchange(
            &proxy,
            "CONNECT 10.0.0.1:443 HTTP/1.1\r\nHost: 10.0.0.1:443\r\n\r\n".to_owned(),
        )
        .await;
        assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    }

    #[tokio::test]
    async fn anything_that_is_not_a_proxy_request_is_a_bad_request() {
        let (proxy, _) = start().await;
        for request in [
            "GET /relative HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET https://site.test/ HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET file:///etc/passwd HTTP/1.1\r\n\r\n",
            "NONSENSE\r\n\r\n",
        ] {
            let answer = exchange(&proxy, request.to_owned()).await;
            assert!(answer.starts_with("HTTP/1.1 400"), "{request}: {answer}");
        }
    }
}
