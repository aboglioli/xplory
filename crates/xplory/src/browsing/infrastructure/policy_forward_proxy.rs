use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use xplory_address::WebAddress;

use crate::browsing::contract::{BrowseFailure, BrowseFailureKind, BrowserTrafficDto};
use crate::browsing::domain::DestinationGuard;
use crate::kernel::{DomainError, Result};

use super::upstream_proxy::UpstreamProxy;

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
    traffic: Arc<Traffic>,
    task: JoinHandle<()>,
}

#[derive(Default)]
struct Traffic {
    forwarded: AtomicU64,
    refused: AtomicU64,
    unreachable: AtomicU64,
    malformed: AtomicU64,
    bytes_sent: AtomicU64,
    bytes_received: AtomicU64,
}

struct Passage {
    host: String,
    port: u16,
    is_tunnel: bool,
    outcome: &'static str,
    bytes_sent: u64,
    bytes_received: u64,
}

struct Target {
    host: String,
    port: u16,
    forwarded_head: Option<Vec<u8>>,
}

impl PolicyForwardProxy {
    pub async fn start(
        listen: SocketAddr,
        guard: Arc<dyn DestinationGuard>,
        upstream: Option<UpstreamProxy>,
    ) -> Result<Self> {
        let listener = TcpListener::bind(listen).await.map_err(|error| {
            DomainError::unavailable(format!(
                "the browser proxy could not listen on {listen}: {error}"
            ))
        })?;
        let local_address = listener.local_addr().map_err(|error| {
            DomainError::unavailable(format!("the browser proxy has no address: {error}"))
        })?;
        let traffic = Arc::new(Traffic::default());
        let recorded = Arc::clone(&traffic);
        let task = tokio::spawn(async move {
            loop {
                let Ok((client, _)) = listener.accept().await else {
                    continue;
                };
                let guard = Arc::clone(&guard);
                let traffic = Arc::clone(&recorded);
                let upstream = upstream.clone();
                tokio::spawn(async move {
                    let started = Instant::now();
                    let passage = serve(client, guard, upstream).await;
                    traffic.record(&passage, started.elapsed());
                });
            }
        });
        Ok(Self {
            local_address,
            traffic,
            task,
        })
    }

    pub fn traffic(&self) -> BrowserTrafficDto {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        BrowserTrafficDto {
            forwarded: read(&self.traffic.forwarded),
            refused: read(&self.traffic.refused),
            unreachable: read(&self.traffic.unreachable),
            malformed: read(&self.traffic.malformed),
            bytes_sent: read(&self.traffic.bytes_sent),
            bytes_received: read(&self.traffic.bytes_received),
        }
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

impl Traffic {
    fn record(&self, passage: &Passage, elapsed: Duration) {
        let counter = match passage.outcome {
            "forwarded" => &self.forwarded,
            "unreachable" => &self.unreachable,
            "malformed" => &self.malformed,
            _ => &self.refused,
        };
        counter.fetch_add(1, Ordering::Relaxed);
        self.bytes_sent
            .fetch_add(passage.bytes_sent, Ordering::Relaxed);
        self.bytes_received
            .fetch_add(passage.bytes_received, Ordering::Relaxed);
        tracing::info!(
            target: "xplory::browser_proxy",
            host = %passage.host,
            port = passage.port,
            tunnel = passage.is_tunnel,
            outcome = passage.outcome,
            bytes_sent = passage.bytes_sent,
            bytes_received = passage.bytes_received,
            elapsed_ms = elapsed.as_millis() as u64,
            "browser connection"
        );
    }
}

impl Passage {
    fn ended(target: Option<&Target>, outcome: &'static str) -> Self {
        Self {
            host: target.map(|target| target.host.clone()).unwrap_or_default(),
            port: target.map(|target| target.port).unwrap_or_default(),
            is_tunnel: target.is_some_and(|target| target.forwarded_head.is_none()),
            outcome,
            bytes_sent: 0,
            bytes_received: 0,
        }
    }
}

async fn serve(
    mut client: TcpStream,
    guard: Arc<dyn DestinationGuard>,
    upstream: Option<UpstreamProxy>,
) -> Passage {
    let Ok(Ok((head, rest))) = timeout(HEAD_TIMEOUT, read_start(&mut client)).await else {
        let _ = refuse(
            &mut client,
            400,
            "bad_request",
            "the request head is not readable",
        )
        .await;
        return Passage::ended(None, "malformed");
    };
    let Some(target) = parse_target(&head) else {
        let _ = refuse(
            &mut client,
            400,
            "bad_request",
            "the proxy accepts CONNECT and absolute http requests",
        )
        .await;
        return Passage::ended(None, "malformed");
    };
    let addresses = match guard.admit_connection(&target.host, target.port).await {
        Ok(addresses) => addresses,
        Err(failure) => {
            let _ = refuse_with(&mut client, &failure).await;
            return Passage::ended(Some(&target), "refused");
        }
    };
    let connected = match &upstream {
        Some(upstream) => upstream.tunnel(&target.host, target.port).await,
        None => connect(&addresses, target.port).await,
    };
    let Some(mut origin) = connected else {
        let _ = refuse(
            &mut client,
            502,
            "unreachable",
            "the destination did not accept the connection",
        )
        .await;
        return Passage::ended(Some(&target), "unreachable");
    };
    let opened = match &target.forwarded_head {
        Some(forwarded) => origin.write_all(forwarded).await,
        None => {
            client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
        }
    };
    let (bytes_sent, bytes_received) = match opened {
        Ok(()) if origin.write_all(&rest).await.is_ok() => {
            copy_bidirectional(&mut client, &mut origin)
                .await
                .unwrap_or_default()
        }
        _ => (0, 0),
    };
    Passage {
        bytes_sent,
        bytes_received,
        ..Passage::ended(Some(&target), "forwarded")
    }
}

async fn read_start(client: &mut TcpStream) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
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

    use crate::browsing::contract::BrowseResult;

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
            None,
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
    async fn an_upstream_proxy_carries_what_the_policy_admits_and_nothing_else() {
        let (inner, port) = start().await;
        let upstream =
            UpstreamProxy::new("eu", &format!("http://me:secret@{}", inner.local_address()))
                .unwrap();
        let outer = PolicyForwardProxy::start(
            "127.0.0.1:0".parse().unwrap(),
            Arc::new(NamedOriginGuard { origin_port: port }),
            Some(upstream),
        )
        .await
        .unwrap();
        let ask = |host: &str| {
            format!("GET http://{host}:{port}/page HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n")
        };
        let answer = exchange(&outer, ask("site.test")).await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(
            exchange(&outer, ask("private.test"))
                .await
                .starts_with("HTTP/1.1 403")
        );
        let recorded = async {
            while inner.traffic().forwarded == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_secs(5), recorded).await.unwrap();
        assert_eq!((inner.traffic().forwarded, inner.traffic().refused), (1, 0));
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
    async fn every_connection_is_counted_by_how_it_ended() {
        let (proxy, port) = start().await;
        exchange(
            &proxy,
            format!("GET http://site.test:{port}/page HTTP/1.1\r\nHost: site.test:{port}\r\n\r\n"),
        )
        .await;
        exchange(
            &proxy,
            "GET http://127.0.0.1:9/ HTTP/1.1\r\n\r\n".to_owned(),
        )
        .await;
        exchange(&proxy, "HELLO\r\n\r\n".to_owned()).await;
        let mut traffic = proxy.traffic();
        for _ in 0..50 {
            if traffic.forwarded + traffic.refused + traffic.malformed == 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            traffic = proxy.traffic();
        }
        assert_eq!(
            (
                traffic.forwarded,
                traffic.refused,
                traffic.malformed,
                traffic.unreachable
            ),
            (1, 1, 1, 0)
        );
        assert!(traffic.bytes_received > 0);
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
