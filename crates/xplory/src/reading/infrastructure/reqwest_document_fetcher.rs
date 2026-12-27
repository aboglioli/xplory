use std::collections::HashMap;
use std::error::Error;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use bytes::{Bytes, BytesMut};
use reqwest::header::{ACCEPT, COOKIE, HeaderMap, HeaderName, HeaderValue, LOCATION, USER_AGENT};
use reqwest::redirect::Policy;
use reqwest::{Client, Proxy, Response};
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::timeout;
use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};
use crate::reading::domain::{
    DestinationPolicy, DocumentExtent, DocumentFetcher, DocumentRequest, FailureCode,
    FetchedDocument, HostResolver, ReadFailure, Reuse, RobotsRule,
};

use super::answer_reuse::reuse_of;
use super::fetch_settings::FetchSettings;
use super::host_pacer::HostPacer;
use super::reqwest_policy_resolver::ReqwestPolicyResolver;
use super::robots_rules::RobotsRules;

const REFUSAL_HEADER: &str = "x-xplory-refusal";
const MAX_CACHED_ROBOTS: usize = 10_000;
const DEFAULT_ACCEPT: &str = "text/html,application/xhtml+xml,application/json;q=0.9,*/*;q=0.8";
const HEAD_END_MARKERS: [&[u8]; 2] = [b"</head", b"<body"];

pub struct ReqwestDocumentFetcher {
    client: Client,
    client_by_proxy: HashMap<String, Client>,
    policy: Arc<DestinationPolicy>,
    settings: FetchSettings,
    pacer: HostPacer,
    robots_by_origin: Mutex<HashMap<String, CachedRobots>>,
}

struct CachedRobots {
    rules: Arc<RobotsRules>,
    stored_at: Instant,
}

struct Hops {
    response: Response,
    final_address: WebAddress,
    redirects: u32,
    reuse: Reuse,
    host_slot: Option<OwnedSemaphorePermit>,
}

type FetchResult<T> = std::result::Result<T, ReadFailure>;

impl ReqwestDocumentFetcher {
    pub fn new(
        policy: Arc<DestinationPolicy>,
        resolver: Arc<dyn HostResolver>,
        settings: FetchSettings,
    ) -> Result<Self> {
        let policy_resolver = Arc::new(ReqwestPolicyResolver::new(
            resolver,
            Arc::clone(&policy),
            settings.max_dns_answers,
        ));
        let client = Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .referer(false)
            .dns_resolver(policy_resolver)
            .connect_timeout(settings.connect_timeout)
            .read_timeout(settings.read_timeout)
            .build()
            .map_err(|error| {
                DomainError::unavailable(format!("the fetch client could not be built: {error}"))
            })?;
        let client_by_proxy = settings
            .proxies
            .iter()
            .map(|(name, address)| {
                let client = Proxy::all(format!("http://{address}"))
                    .and_then(|proxy| {
                        Client::builder()
                            .redirect(Policy::none())
                            .referer(false)
                            .proxy(proxy)
                            .connect_timeout(settings.connect_timeout)
                            .read_timeout(settings.read_timeout)
                            .build()
                    })
                    .map_err(|error| {
                        DomainError::unavailable(format!(
                            "the client of the proxy {name} could not be built: {error}"
                        ))
                    })?;
                Ok((name.clone(), client))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            client,
            client_by_proxy,
            policy,
            pacer: HostPacer::new(
                settings.per_host_concurrency,
                settings.per_host_pause,
                settings.sites.clone(),
            ),
            settings,
            robots_by_origin: Mutex::new(HashMap::new()),
        })
    }

    async fn fetch_within_deadline(
        &self,
        request: &DocumentRequest,
    ) -> FetchResult<FetchedDocument> {
        let started = Instant::now();
        let should_check_robots =
            self.settings.should_respect_robots && request.robots == RobotsRule::Obey;
        let hops = self.follow(request, should_check_robots).await?;
        let status = hops.response.status().as_u16();
        let headers = response_headers(hops.response.headers());
        let _host_slot = hops.host_slot;
        let limit = request.max_bytes.map_or(self.settings.max_bytes, |asked| {
            asked.min(self.settings.max_bytes)
        });
        let (body, is_truncated) = match request.extent {
            DocumentExtent::Partial => {
                read_start(hops.response, self.settings.partial_max_bytes.min(limit)).await?
            }
            DocumentExtent::Whole => (read_whole(hops.response, limit).await?, false),
        };
        Ok(FetchedDocument {
            final_address: hops.final_address,
            status,
            headers,
            body,
            redirects: hops.redirects,
            elapsed: started.elapsed(),
            is_truncated,
            reuse: hops.reuse,
        })
    }

    async fn follow(
        &self,
        request: &DocumentRequest,
        should_check_robots: bool,
    ) -> FetchResult<Hops> {
        let mut current = request.address.without_fragment();
        let mut visited = vec![current.cache_key()];
        let mut redirects = 0;
        let mut reuse = Reuse::Anyone;
        loop {
            self.policy.admit(&current)?;
            if should_check_robots {
                self.ensure_robots_allow(&current).await?;
            }
            let host_slot = self.pacer.enter(current.host()).await;
            let client = match &request.proxy {
                Some(name) => self.client_by_proxy.get(name).ok_or_else(|| {
                    ReadFailure::new(
                        FailureCode::Unreachable,
                        format!("this server has no proxy named {name}"),
                    )
                })?,
                None => &self.client,
            };
            let response = client
                .get(current.as_str())
                .headers(self.request_headers(request, &current)?)
                .send()
                .await
                .map_err(|error| failure_from(&error, &current))?;
            if request.proxy.is_some() && response.headers().contains_key(REFUSAL_HEADER) {
                let is_blocked = response.status().as_u16() == 403;
                return Err(ReadFailure::new(
                    if is_blocked {
                        FailureCode::BlockedAddress
                    } else {
                        FailureCode::Unreachable
                    },
                    format!("{} could not be reached through the proxy", current.host()),
                ));
            }
            reuse = reuse.min(reuse_of(&response_headers(response.headers())));
            let Some(location) = redirect_target(&response) else {
                return Ok(Hops {
                    response,
                    final_address: current,
                    redirects,
                    reuse,
                    host_slot,
                });
            };
            let next = current.join(&location).map_err(|error| {
                ReadFailure::new(
                    FailureCode::HttpError,
                    format!("the redirect target is invalid: {error}"),
                )
            })?;
            if is_downgrade(&current, &next) {
                return Err(ReadFailure::new(
                    FailureCode::BlockedAddress,
                    "a redirect from https to http is refused",
                ));
            }
            redirects += 1;
            if redirects > self.settings.max_redirects {
                return Err(ReadFailure::new(
                    FailureCode::HttpError,
                    "too many redirects",
                ));
            }
            let next = next.without_fragment();
            if visited.contains(&next.cache_key()) {
                return Err(ReadFailure::new(
                    FailureCode::HttpError,
                    "the redirects form a loop",
                ));
            }
            visited.push(next.cache_key());
            current = next;
        }
    }

    async fn ensure_robots_allow(&self, address: &WebAddress) -> FetchResult<()> {
        let rules = self.robots_for(address).await?;
        let target = match address.query() {
            Some(query) => format!("{}?{query}", address.path()),
            None => address.path().to_owned(),
        };
        if rules.allows(&target) {
            return Ok(());
        }
        Err(ReadFailure::new(
            FailureCode::RobotsDisallowed,
            format!("robots.txt of {} disallows this address", address.host()),
        ))
    }

    async fn robots_for(&self, address: &WebAddress) -> FetchResult<Arc<RobotsRules>> {
        let origin = address.origin();
        if let Some(rules) = self.cached_robots(&origin) {
            return Ok(rules);
        }
        let rules = Arc::new(self.load_robots(address).await?);
        let mut cache = self
            .robots_by_origin
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cache.len() >= MAX_CACHED_ROBOTS {
            cache.clear();
        }
        cache.insert(
            origin,
            CachedRobots {
                rules: Arc::clone(&rules),
                stored_at: Instant::now(),
            },
        );
        Ok(rules)
    }

    fn cached_robots(&self, origin: &str) -> Option<Arc<RobotsRules>> {
        let cache = self
            .robots_by_origin
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache
            .get(origin)
            .filter(|cached| cached.stored_at.elapsed() < self.settings.robots_cache_time)
            .map(|cached| Arc::clone(&cached.rules))
    }

    async fn load_robots(&self, address: &WebAddress) -> FetchResult<RobotsRules> {
        let Ok(robots_address) = address.join("/robots.txt") else {
            return Ok(RobotsRules::closed());
        };
        let request = DocumentRequest::whole(robots_address);
        let hops = match Box::pin(self.follow(&request, false)).await {
            Ok(hops) => hops,
            Err(failure) if is_about_the_origin(&failure) => return Err(failure),
            Err(_) => return Ok(RobotsRules::closed()),
        };
        let status = hops.response.status();
        if status.is_client_error() {
            return Ok(RobotsRules::open());
        }
        if !status.is_success() {
            return Ok(RobotsRules::closed());
        }
        Ok(
            match read_whole(hops.response, self.settings.robots_max_bytes).await {
                Ok(body) => RobotsRules::parse(
                    &String::from_utf8_lossy(&body),
                    &self.settings.robots_product,
                ),
                Err(_) => RobotsRules::closed(),
            },
        )
    }

    fn request_headers(
        &self,
        request: &DocumentRequest,
        destination: &WebAddress,
    ) -> FetchResult<HeaderMap> {
        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, header_value(&self.settings.user_agent)?);
        headers.insert(ACCEPT, HeaderValue::from_static(DEFAULT_ACCEPT));
        for header in &request.headers {
            if !request.scope.admits_header(header.name(), destination) {
                continue;
            }
            let name = HeaderName::from_bytes(header.name().as_bytes()).map_err(|_| {
                ReadFailure::new(FailureCode::HttpError, "a request header name is invalid")
            })?;
            headers.insert(name, header_value(header.value())?);
        }
        if request.scope.is_home(destination) && !request.cookies.is_empty() {
            let cookies = request
                .cookies
                .iter()
                .map(|cookie| format!("{}={}", cookie.name(), cookie.value()))
                .collect::<Vec<_>>()
                .join("; ");
            headers.insert(COOKIE, header_value(&cookies)?);
        }
        Ok(headers)
    }
}

#[async_trait]
impl DocumentFetcher for ReqwestDocumentFetcher {
    async fn fetch(&self, request: &DocumentRequest) -> FetchResult<FetchedDocument> {
        let deadline = request.timeout.map_or(self.settings.timeout, |asked| {
            asked.min(self.settings.timeout)
        });
        match timeout(deadline, self.fetch_within_deadline(request)).await {
            Ok(outcome) => outcome,
            Err(_) => Err(ReadFailure::new(
                FailureCode::Timeout,
                format!("the read took longer than {} ms", deadline.as_millis()),
            )),
        }
    }

    async fn admit(&self, address: &WebAddress, robots: RobotsRule) -> FetchResult<()> {
        self.policy.admit(address)?;
        if robots == RobotsRule::Ignore || !self.settings.should_respect_robots {
            return Ok(());
        }
        match timeout(self.settings.timeout, self.ensure_robots_allow(address)).await {
            Ok(outcome) => outcome,
            Err(_) => Err(ReadFailure::new(
                FailureCode::RobotsDisallowed,
                format!("robots.txt of {} did not answer in time", address.host()),
            )),
        }
    }
}

fn redirect_target(response: &Response) -> Option<String> {
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    response
        .headers()
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn is_about_the_origin(failure: &ReadFailure) -> bool {
    matches!(
        failure.code(),
        FailureCode::BlockedAddress | FailureCode::Unreachable
    )
}

fn is_downgrade(from: &WebAddress, to: &WebAddress) -> bool {
    !from.is_insecure() && to.is_insecure()
}

fn header_value(text: &str) -> FetchResult<HeaderValue> {
    HeaderValue::from_str(text)
        .map_err(|_| ReadFailure::new(FailureCode::HttpError, "a request header value is invalid"))
}

fn response_headers(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect()
}

async fn read_whole(mut response: Response, limit: u64) -> FetchResult<Bytes> {
    if response
        .content_length()
        .is_some_and(|length| length > limit)
    {
        return Err(too_large(limit));
    }
    let mut body = BytesMut::new();
    while let Some(chunk) = next_chunk(&mut response).await? {
        if (body.len() + chunk.len()) as u64 > limit {
            return Err(too_large(limit));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body.freeze())
}

async fn read_start(mut response: Response, limit: u64) -> FetchResult<(Bytes, bool)> {
    let longest_marker = HEAD_END_MARKERS
        .iter()
        .map(|marker| marker.len())
        .max()
        .unwrap_or(0);
    let mut body = BytesMut::new();
    while let Some(chunk) = next_chunk(&mut response).await? {
        let scan_from = body.len().saturating_sub(longest_marker);
        let room = (limit as usize).saturating_sub(body.len());
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if contains_head_end(&body[scan_from..]) || body.len() as u64 >= limit {
            return Ok((body.freeze(), true));
        }
    }
    Ok((body.freeze(), false))
}

async fn next_chunk(response: &mut Response) -> FetchResult<Option<Bytes>> {
    response.chunk().await.map_err(|error| {
        let code = if error.is_timeout() {
            FailureCode::Timeout
        } else {
            FailureCode::Unreachable
        };
        ReadFailure::new(
            code,
            format!("the response body could not be read: {error}"),
        )
    })
}

fn contains_head_end(window: &[u8]) -> bool {
    let lowered = window.to_ascii_lowercase();
    HEAD_END_MARKERS.iter().any(|marker| {
        lowered
            .windows(marker.len())
            .any(|candidate| candidate == *marker)
    })
}

fn too_large(limit: u64) -> ReadFailure {
    ReadFailure::new(
        FailureCode::TooLarge,
        format!("the response is larger than {limit} bytes"),
    )
}

fn failure_from(error: &reqwest::Error, address: &WebAddress) -> ReadFailure {
    let mut source: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(current) = source {
        if let Some(failure) = current.downcast_ref::<ReadFailure>() {
            return failure.clone();
        }
        source = current.source();
    }
    if error.is_timeout() {
        return ReadFailure::new(
            FailureCode::Timeout,
            format!("{} did not answer in time", address.host()),
        );
    }
    ReadFailure::new(
        FailureCode::Unreachable,
        format!("{} could not be reached", address.host()),
    )
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::time::Duration;

    use axum::Router;
    use axum::body::Body;
    use axum::extract::Path;
    use axum::http::{HeaderMap as AxumHeaders, StatusCode, header};
    use axum::response::{IntoResponse, Redirect};
    use axum::routing::get;
    use futures::stream;
    use tokio::net::TcpListener;

    use crate::kernel::OriginScope;
    use crate::reading::domain::{PrivateAllowance, RequestCookie, RequestHeader};
    use crate::reading::infrastructure::MemoryHostResolver;

    use super::*;

    const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    struct Fixture {
        port: u16,
        resolver: Arc<MemoryHostResolver>,
    }

    impl Fixture {
        async fn start(robots: &'static str, robots_status: StatusCode) -> Self {
            let router = Router::new()
                .route(
                    "/robots.txt",
                    get(move || async move { (robots_status, robots) }),
                )
                .route(
                    "/page",
                    get(|| async {
                        (
                            [(header::CONTENT_TYPE, "text/html")],
                            "<title>Hello</title>",
                        )
                    }),
                )
                .route("/echo", get(echo))
                .route(
                    "/to/{*target}",
                    get(|Path(target): Path<String>| async move {
                        Redirect::temporary(&format!("/{target}"))
                    }),
                )
                .route("/away/{host}/{*target}", get(away))
                .route("/loop", get(|| async { Redirect::temporary("/loop") }))
                .route("/chain/{left}", get(chain))
                .route("/large", get(|| async { "x".repeat(4096) }))
                .route("/large-stream", get(large_stream))
                .route("/head-then-body", get(head_then_body))
                .route("/slow", get(slow))
                .route("/private/secret", get(|| async { "secret" }));
            let listener = TcpListener::bind(SocketAddr::new(LOOPBACK, 0))
                .await
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            let resolver = Arc::new(MemoryHostResolver::new());
            resolver.point("site.test", &[LOOPBACK]);
            resolver.point("other.test", &[LOOPBACK]);
            resolver.point("internal.test", &["10.0.0.5".parse().unwrap()]);
            resolver.point("mixed.test", &[LOOPBACK, "10.0.0.5".parse().unwrap()]);
            resolver.point("metadata.test", &["169.254.169.254".parse().unwrap()]);
            Self { port, resolver }
        }

        async fn open() -> Self {
            Self::start("", StatusCode::NOT_FOUND).await
        }

        fn fetcher(&self, settings: FetchSettings) -> ReqwestDocumentFetcher {
            let policy = DestinationPolicy::new(
                vec![PrivateAllowance::new("127.0.0.1").unwrap()],
                vec![self.port],
            )
            .unwrap();
            let resolver: Arc<dyn HostResolver> = Arc::<MemoryHostResolver>::clone(&self.resolver);
            ReqwestDocumentFetcher::new(Arc::new(policy), resolver, settings).unwrap()
        }

        fn request(&self, host: &str, path: &str) -> DocumentRequest {
            DocumentRequest::whole(
                WebAddress::new(&format!("http://{host}:{}{path}", self.port)).unwrap(),
            )
        }
    }

    fn settings() -> FetchSettings {
        FetchSettings {
            per_host_pause: Duration::ZERO,
            timeout: Duration::from_secs(5),
            should_respect_robots: true,
            ..FetchSettings::default()
        }
    }

    async fn echo(headers: AxumHeaders) -> String {
        let mut lines: Vec<String> = headers
            .iter()
            .map(|(name, value)| format!("{}: {}", name, value.to_str().unwrap_or_default()))
            .collect();
        lines.sort();
        lines.join("\n")
    }

    async fn away(Path((host, target)): Path<(String, String)>, headers: AxumHeaders) -> Redirect {
        let port = headers
            .get(header::HOST)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.rsplit(':').next())
            .unwrap_or_default()
            .to_owned();
        Redirect::temporary(&format!("http://{host}:{port}/{target}"))
    }

    async fn chain(Path(left): Path<u32>) -> axum::response::Response {
        if left == 0 {
            return "arrived".into_response();
        }
        Redirect::temporary(&format!("/chain/{}", left - 1)).into_response()
    }

    async fn large_stream() -> Body {
        Body::from_stream(stream::iter(
            (0..64).map(|_| Ok::<_, std::io::Error>(Bytes::from(vec![b'x'; 1024]))),
        ))
    }

    async fn head_then_body() -> Body {
        let head = Bytes::from_static(b"<html><head><title>Fast head</title></HEAD>");
        let body = stream::unfold(0_u32, |sent| async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            (sent < 1000).then(|| {
                (
                    Ok::<_, std::io::Error>(Bytes::from(vec![b'y'; 1024])),
                    sent + 1,
                )
            })
        });
        Body::from_stream(stream::iter([Ok(head)]).chain(body))
    }

    async fn slow() -> &'static str {
        tokio::time::sleep(Duration::from_secs(30)).await;
        "late"
    }

    use futures::StreamExt;

    #[tokio::test]
    async fn a_document_is_fetched_with_its_status_headers_and_body() {
        let fixture = Fixture::open().await;
        let document = fixture
            .fetcher(settings())
            .fetch(&fixture.request("site.test", "/page"))
            .await
            .unwrap();
        assert_eq!(document.status, 200);
        assert_eq!(document.content_type(), Some("text/html"));
        assert_eq!(&document.body[..], b"<title>Hello</title>");
        assert_eq!(document.redirects, 0);
        assert!(!document.is_truncated);
    }

    #[tokio::test]
    async fn the_configured_user_agent_is_sent_and_a_caller_header_overrides_a_default() {
        let fixture = Fixture::open().await;
        let mut request = fixture.request("site.test", "/echo");
        request
            .headers
            .push(RequestHeader::new("Accept", "text/plain").unwrap());
        request
            .headers
            .push(RequestHeader::new("Accept-Language", "es-AR").unwrap());
        let document = fixture.fetcher(settings()).fetch(&request).await.unwrap();
        let echoed = String::from_utf8_lossy(&document.body).into_owned();
        assert!(echoed.contains("user-agent: xplory/"), "{echoed}");
        assert!(echoed.contains("accept: text/plain"), "{echoed}");
        assert!(echoed.contains("accept-language: es-AR"), "{echoed}");
        assert!(!echoed.contains("referer"), "{echoed}");
    }

    #[tokio::test]
    async fn a_private_literal_address_is_refused() {
        let fixture = Fixture::open().await;
        let request = DocumentRequest::whole(
            WebAddress::new(&format!("http://10.0.0.5:{}/page", fixture.port)).unwrap(),
        );
        let failure = fixture
            .fetcher(settings())
            .fetch(&request)
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::BlockedAddress);
    }

    #[tokio::test]
    async fn a_name_that_resolves_to_a_private_address_is_refused() {
        let fixture = Fixture::open().await;
        for host in ["internal.test", "metadata.test"] {
            let failure = fixture
                .fetcher(settings())
                .fetch(&fixture.request(host, "/page"))
                .await
                .unwrap_err();
            assert_eq!(failure.code(), FailureCode::BlockedAddress, "{host}");
        }
    }

    #[tokio::test]
    async fn an_answer_set_mixing_allowed_and_private_addresses_is_refused() {
        let fixture = Fixture::open().await;
        let failure = fixture
            .fetcher(settings())
            .fetch(&fixture.request("mixed.test", "/page"))
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::BlockedAddress);
    }

    #[tokio::test]
    async fn an_answer_set_larger_than_the_limit_is_refused() {
        let fixture = Fixture::open().await;
        fixture.resolver.point("many.test", &[LOOPBACK; 20]);
        let failure = fixture
            .fetcher(settings())
            .fetch(&fixture.request("many.test", "/page"))
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::BlockedAddress);
    }

    #[tokio::test]
    async fn an_unknown_name_is_unreachable() {
        let fixture = Fixture::open().await;
        let failure = fixture
            .fetcher(settings())
            .fetch(&fixture.request("nowhere.test", "/page"))
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::Unreachable);
    }

    #[tokio::test]
    async fn a_port_outside_the_policy_is_refused() {
        let fixture = Fixture::open().await;
        let request = DocumentRequest::whole(WebAddress::new("http://site.test:1/page").unwrap());
        let failure = fixture
            .fetcher(settings())
            .fetch(&request)
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::BlockedAddress);
    }

    #[tokio::test]
    async fn a_redirect_is_followed_and_counted() {
        let fixture = Fixture::open().await;
        let document = fixture
            .fetcher(settings())
            .fetch(&fixture.request("site.test", "/to/page"))
            .await
            .unwrap();
        assert_eq!(document.redirects, 1);
        assert!(document.final_address.as_str().ends_with("/page"));
        assert_eq!(&document.body[..], b"<title>Hello</title>");
    }

    #[tokio::test]
    async fn a_redirect_into_a_private_address_is_refused() {
        let fixture = Fixture::open().await;
        let failure = fixture
            .fetcher(settings())
            .fetch(&fixture.request("site.test", "/away/internal.test/page"))
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::BlockedAddress);
    }

    #[tokio::test]
    async fn a_redirect_loop_is_refused() {
        let fixture = Fixture::open().await;
        let failure = fixture
            .fetcher(settings())
            .fetch(&fixture.request("site.test", "/loop"))
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::HttpError);
    }

    #[tokio::test]
    async fn more_redirects_than_the_limit_are_refused() {
        let fixture = Fixture::open().await;
        let fetcher = fixture.fetcher(settings());
        let arrived = fetcher
            .fetch(&fixture.request("site.test", "/chain/5"))
            .await
            .unwrap();
        assert_eq!(arrived.redirects, 5);
        let failure = fetcher
            .fetch(&fixture.request("site.test", "/chain/6"))
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::HttpError);
    }

    #[tokio::test]
    async fn credentials_reach_the_first_origin_only() {
        let fixture = Fixture::open().await;
        let fetcher = fixture.fetcher(settings());
        let mut same = fixture.request("site.test", "/to/echo");
        same.headers
            .push(RequestHeader::new("Authorization", "Bearer secret").unwrap());
        same.cookies
            .push(RequestCookie::new("session", "abc").unwrap());
        same.cookies
            .push(RequestCookie::new("currency", "EUR").unwrap());
        let echoed =
            String::from_utf8_lossy(&fetcher.fetch(&same).await.unwrap().body).into_owned();
        assert!(echoed.contains("authorization: Bearer secret"), "{echoed}");
        assert!(
            echoed.contains("cookie: session=abc; currency=EUR"),
            "{echoed}"
        );

        let mut cross = fixture.request("site.test", "/away/other.test/echo");
        cross.headers = same.headers.clone();
        cross
            .headers
            .push(RequestHeader::new("X-Api-Key", "secret").unwrap());
        cross
            .headers
            .push(RequestHeader::new("Accept-Language", "es").unwrap());
        cross.cookies = same.cookies.clone();
        let echoed =
            String::from_utf8_lossy(&fetcher.fetch(&cross).await.unwrap().body).into_owned();
        assert!(!echoed.contains("authorization"), "{echoed}");
        assert!(!echoed.contains("cookie"), "{echoed}");
        assert!(!echoed.contains("x-api-key"), "{echoed}");
        assert!(echoed.contains("accept-language: es"), "{echoed}");
    }

    #[tokio::test]
    async fn an_address_outside_the_home_origin_receives_no_secret_from_the_first_request() {
        let fixture = Fixture::open().await;
        let mut request = fixture.request("other.test", "/echo");
        request.scope = OriginScope::new(fixture.request("site.test", "/").address);
        request
            .headers
            .push(RequestHeader::new("X-Api-Key", "secret").unwrap());
        request
            .cookies
            .push(RequestCookie::new("session", "abc").unwrap());
        let document = fixture.fetcher(settings()).fetch(&request).await.unwrap();
        let echoed = String::from_utf8_lossy(&document.body).into_owned();
        assert!(!echoed.contains("secret"), "{echoed}");
        assert!(!echoed.contains("session"), "{echoed}");
    }

    #[tokio::test]
    async fn a_host_slot_is_held_until_the_body_has_been_read() {
        let fixture = Fixture::open().await;
        let fetcher = Arc::new(fixture.fetcher(FetchSettings {
            per_host_concurrency: 1,
            max_bytes: 10_000_000,
            ..settings()
        }));
        let mut slow = fixture.request("site.test", "/head-then-body");
        slow.timeout = Some(Duration::from_millis(900));
        let reading = tokio::spawn({
            let fetcher = Arc::clone(&fetcher);
            async move { fetcher.fetch(&slow).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut second = fixture.request("site.test", "/page");
        second.timeout = Some(Duration::from_millis(200));
        assert_eq!(
            fetcher.fetch(&second).await.unwrap_err().code(),
            FailureCode::Timeout
        );
        assert!(reading.await.unwrap().is_err());
        assert!(
            fetcher
                .fetch(&fixture.request("site.test", "/page"))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn a_body_larger_than_the_limit_is_refused_whether_or_not_its_length_is_declared() {
        let fixture = Fixture::open().await;
        let fetcher = fixture.fetcher(FetchSettings {
            max_bytes: 2048,
            ..settings()
        });
        for path in ["/large", "/large-stream"] {
            let failure = fetcher
                .fetch(&fixture.request("site.test", path))
                .await
                .unwrap_err();
            assert_eq!(failure.code(), FailureCode::TooLarge, "{path}");
        }
    }

    #[tokio::test]
    async fn a_caller_may_lower_the_size_limit_but_not_raise_it() {
        let fixture = Fixture::open().await;
        let fetcher = fixture.fetcher(FetchSettings {
            max_bytes: 8192,
            ..settings()
        });
        let mut lowered = fixture.request("site.test", "/large");
        lowered.max_bytes = Some(100);
        assert_eq!(
            fetcher.fetch(&lowered).await.unwrap_err().code(),
            FailureCode::TooLarge
        );
        let mut raised = fixture.request("site.test", "/large-stream");
        raised.max_bytes = Some(10_000_000);
        assert_eq!(
            fetcher.fetch(&raised).await.unwrap_err().code(),
            FailureCode::TooLarge
        );
    }

    #[tokio::test]
    async fn a_head_read_stops_at_the_end_of_the_head() {
        let fixture = Fixture::open().await;
        let mut request = fixture.request("site.test", "/head-then-body");
        request.extent = DocumentExtent::Partial;
        let started = Instant::now();
        let document = fixture.fetcher(settings()).fetch(&request).await.unwrap();
        assert!(document.is_truncated);
        assert!(String::from_utf8_lossy(&document.body).contains("Fast head"));
        assert!(document.body.len() < 4096);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[tokio::test]
    async fn a_read_slower_than_the_deadline_times_out() {
        let fixture = Fixture::open().await;
        let mut request = fixture.request("site.test", "/slow");
        request.timeout = Some(Duration::from_millis(300));
        let failure = fixture
            .fetcher(settings())
            .fetch(&request)
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::Timeout);
    }

    #[tokio::test]
    async fn a_disallowed_address_is_refused_and_an_ignoring_request_is_served() {
        let fixture = Fixture::start("User-agent: *\nDisallow: /private\n", StatusCode::OK).await;
        let fetcher = fixture.fetcher(settings());
        let failure = fetcher
            .fetch(&fixture.request("site.test", "/private/secret"))
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::RobotsDisallowed);
        assert!(
            fetcher
                .fetch(&fixture.request("site.test", "/page"))
                .await
                .is_ok()
        );
        let mut ignoring = fixture.request("site.test", "/private/secret");
        ignoring.robots = RobotsRule::Ignore;
        assert_eq!(&fetcher.fetch(&ignoring).await.unwrap().body[..], b"secret");
    }

    #[tokio::test]
    async fn a_redirect_target_is_checked_against_its_own_robots_file() {
        let fixture = Fixture::start("User-agent: *\nDisallow: /private\n", StatusCode::OK).await;
        let failure = fixture
            .fetcher(settings())
            .fetch(&fixture.request("site.test", "/to/private/secret"))
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::RobotsDisallowed);
    }

    #[tokio::test]
    async fn a_missing_robots_file_allows_and_a_failing_one_refuses() {
        let missing = Fixture::start("", StatusCode::NOT_FOUND).await;
        assert!(
            missing
                .fetcher(settings())
                .fetch(&missing.request("site.test", "/page"))
                .await
                .is_ok()
        );
        let failing = Fixture::start("", StatusCode::INTERNAL_SERVER_ERROR).await;
        let failure = failing
            .fetcher(settings())
            .fetch(&failing.request("site.test", "/page"))
            .await
            .unwrap_err();
        assert_eq!(failure.code(), FailureCode::RobotsDisallowed);
    }

    #[tokio::test]
    async fn robots_are_not_consulted_unless_the_service_is_configured_to_respect_them() {
        let fixture = Fixture::start("User-agent: *\nDisallow: /\n", StatusCode::OK).await;
        let fetcher = fixture.fetcher(FetchSettings {
            per_host_pause: Duration::ZERO,
            timeout: Duration::from_secs(5),
            ..FetchSettings::default()
        });
        assert!(
            fetcher
                .fetch(&fixture.request("site.test", "/page"))
                .await
                .is_ok()
        );
    }

    #[test]
    fn only_a_move_from_https_to_http_is_a_downgrade() {
        let secure = WebAddress::new("https://example.com/").unwrap();
        let plain = WebAddress::new("http://example.com/").unwrap();
        assert!(is_downgrade(&secure, &plain));
        assert!(!is_downgrade(&plain, &secure));
        assert!(!is_downgrade(&secure, &secure));
    }
}
