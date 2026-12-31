use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::HeaderMap;
use axum::response::Html;
use axum::routing::{get, post};
use reqwest::{Client, Method, Response, StatusCode};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use xplory::access::application::IssueKeyCommand;
use xplory::browsing::infrastructure::TestChromium;
use xplory::reading::domain::{DestinationPolicy, PrivateAllowance};
use xplory::watching::domain::DestinationName;
use xplory::watching::infrastructure::WebhookSettings;
use xplory::{BrowserSettings, Xplory, XplorySettings};

use super::{ApiState, IdempotentAnswers, Metrics, router};

mod browsing;
mod contract;
mod jobs;
mod reading;
mod refusals;
mod site;

const ARTICLE: &str = r#"<!doctype html><html lang="en"><head><title>Nova headphones</title>
<meta name="description" content="Wireless headphones with a long battery">
<script type="application/ld+json">{"@type":"Product","name":"Nova","offers":{"price":"120","priceCurrency":"USD"}}</script>
</head><body><article><h1>Nova headphones</h1>
<p>The Nova headphones last thirty hours on one charge and fold flat for travel, which makes them a good companion.</p>
<p>They cost one hundred and twenty dollars and ship in two colours. <a href="/specs">Full specifications</a></p>
</article></body></html>"#;

struct Server {
    api: String,
    site: String,
    price: Arc<AtomicU32>,
    notices: Arc<Mutex<Vec<(String, Value)>>>,
    client: Client,
    xplory: Arc<Xplory>,
}

impl Server {
    async fn start(is_auth_required: bool) -> Self {
        Self::start_with(is_auth_required, None).await
    }

    async fn start_with(is_auth_required: bool, browser: Option<BrowserSettings>) -> Self {
        Self::start_shaped(is_auth_required, |settings, _| settings.browser = browser).await
    }

    async fn start_shaped(
        is_auth_required: bool,
        shape: impl FnOnce(&mut XplorySettings, &str),
    ) -> Self {
        let site = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site_port = site.local_addr().unwrap().port();
        let price = Arc::new(AtomicU32::new(120));
        let notices = Arc::new(Mutex::new(Vec::new()));
        let (shown, received) = (Arc::clone(&price), Arc::clone(&notices));
        let guide = |name: &str, links: &str| {
            Html(format!(
                "<html><head><title>{name}</title></head><body><article><h1>{name}</h1><p>{}</p>{links}</article></body></html>",
                "This guide explains one part of the product in enough words to be a page. "
                    .repeat(4)
            ))
        };
        let pages = site::pages()
            .route("/nova", get(|| async { Html(ARTICLE) }))
            .route("/docs/", get(move || async move {
                guide("Start", r#"<a href="/docs/install">Install</a> <a href="/docs/use#top">Use</a> <a href="/nova">Shop</a>"#)
            }))
            .route("/docs/install", get(move || async move {
                guide("Install", r#"<a href="/docs/">Start</a> <a href="/docs/missing">Gone</a>"#)
            }))
            .route("/list/1", get(|| async { Html(r#"<title>One</title><p class=item>a</p><a href="/nova">x</a><a rel=next href="2">Next</a>"#) }))
            .route("/list/2", get(|| async { Html(r#"<title>Two</title><p class=item>b</p><a rel=prev href="1">Back</a>"#) }))
            .route("/logo", get(|| async {
                ([("content-type", "image/png"), ("content-disposition", "attachment; filename=\"logo.png\"")], vec![137_u8, 80, 78, 71])
            }))
            .route("/docs/use", get(move || async move { guide("Use", "") }))
            .route("/price", get(move || async move {
                let price = match shown.load(Ordering::SeqCst) {
                    u32::MAX => "Loading...".to_owned(),
                    value => format!("US$ {value}.50"),
                };
                Html(format!("<html><head><title>Nova</title></head><body><b class=price>{price}</b></body></html>"))
            }))
            .route("/hook", post(move |headers: HeaderMap, body: String| async move {
                let signature = headers["xplory-signature"].to_str().unwrap().to_owned();
                received.lock().unwrap().push((signature, serde_json::from_str(&body).unwrap()));
            }));
        tokio::spawn(async move { axum::serve(site, pages).await.unwrap() });

        let mut settings = XplorySettings {
            policy: DestinationPolicy::new(
                vec![PrivateAllowance::new("127.0.0.1/32").unwrap()],
                vec![site_port],
            )
            .unwrap(),
            webhooks: vec![WebhookSettings {
                name: DestinationName::new("hook").unwrap(),
                address: format!("http://127.0.0.1:{site_port}/hook"),
                secret: "a secret of the tests".to_owned(),
            }],
            ..XplorySettings::default()
        };
        settings.fetch.per_host_pause = Duration::ZERO;
        shape(&mut settings, &format!("http://127.0.0.1:{site_port}"));
        let xplory = Arc::new(Xplory::start(settings).await.unwrap());
        let state = ApiState {
            xplory: Arc::clone(&xplory),
            is_auth_required,
            request_timeout: Duration::from_secs(30),
            metrics: Arc::new(Metrics::default()),
            idempotent: Arc::new(IdempotentAnswers::new(64 * 1024)),
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, router(state, 64 * 1024, true))
                .await
                .unwrap()
        });
        Self {
            api,
            site: format!("http://127.0.0.1:{site_port}"),
            price,
            notices,
            client: Client::new(),
            xplory,
        }
    }

    async fn start_with_a_browser() -> (TestChromium, Self) {
        let chromium = TestChromium::start().await;
        let devtools = chromium.port;
        let proxy_port = std::net::TcpListener::bind("0.0.0.0:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let browser = BrowserSettings {
            endpoint: format!("http://127.0.0.1:{devtools}"),
            proxy_listen: format!("0.0.0.0:{proxy_port}").parse().unwrap(),
            proxy_address: Some(format!("host.containers.internal:{proxy_port}")),
            user_agent: None,
            connect_timeout: Duration::from_secs(20),
            command_timeout: Duration::from_secs(30),
        };
        (chromium, Self::start_with(true, Some(browser)).await)
    }

    async fn key(
        &self,
        capabilities: &[&str],
        requests_per_minute: u32,
        daily_cost: u64,
    ) -> String {
        self.xplory
            .access
            .issue_key
            .execute(IssueKeyCommand {
                name: "tests".to_owned(),
                capabilities: capabilities.iter().map(|c| (*c).to_owned()).collect(),
                profiles: Vec::new(),
                requests_per_minute,
                concurrent_requests: 4,
                daily_cost,
                expires_at: None,
            })
            .await
            .unwrap()
            .token
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        key: Option<&str>,
        body: Option<Value>,
    ) -> Response {
        let mut request = self
            .client
            .request(method.clone(), format!("{}{path}", self.api));
        if let Some(key) = key {
            request = request.bearer_auth(key);
        }
        if let Some(body) = &body {
            request = request.json(body);
        }
        let response = request.send().await.unwrap();
        let (status, headers) = (response.status(), response.headers().clone());
        let bytes = response.bytes().await.unwrap();
        let media_type = headers
            .get("content-type")
            .map(|value| value.to_str().unwrap());
        contract::check_answer(&method, path, status, media_type, &bytes);
        if let Some(body) = &body
            && status.is_success()
            && !String::from_utf8_lossy(&bytes).contains(r#""code":"validation""#)
        {
            let violations = contract::request_violations(&method, path, body);
            assert!(
                violations.is_empty(),
                "{method} {path} takes a body its schema does not allow: {violations:#?}\n{body:#}"
            );
        }
        let mut answer = axum::http::Response::new(bytes);
        *answer.status_mut() = status;
        *answer.headers_mut() = headers;
        Response::from(answer)
    }

    async fn post(&self, path: &str, key: &str, body: Value) -> (StatusCode, Value) {
        let response = self.call(Method::POST, path, Some(key), Some(body)).await;
        (response.status(), response.json().await.unwrap())
    }

    async fn get(&self, path: &str, key: &str) -> (StatusCode, Value) {
        let response = self.call(Method::GET, path, Some(key), None).await;
        (response.status(), response.json().await.unwrap())
    }
}

#[tokio::test]
async fn a_request_without_a_valid_key_is_refused_as_a_problem() {
    let server = Server::start(true).await;
    for key in [
        None,
        Some("nonsense"),
        Some("xpl_aaaa1111_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
    ] {
        let response = server
            .call(Method::GET, "/v1/capabilities", key, None)
            .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response.headers()["content-type"],
            "application/problem+json"
        );
        assert!(
            response.headers()["www-authenticate"]
                .to_str()
                .unwrap()
                .starts_with("Bearer")
        );
        assert!(response.headers().contains_key("x-request-id"));
        let problem: Value = response.json().await.unwrap();
        assert_eq!(problem["code"], "unauthorized");
        assert_eq!(problem["status"], 401);
    }
    assert_eq!(
        server
            .call(Method::GET, "/livez", None, None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        server
            .call(Method::GET, "/readyz", None, None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run the sustained local fixture workload with just endurance"]
async fn concurrent_readers_can_page_through_the_same_snapshot() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 10_000, 0).await;
    let (_, first) = server
        .post(
            "/v1/reads",
            &key,
            json!({
                "url":format!("{}/nova",server.site), "select":{"text":{"max_chars":1}},
                "limits":{"snapshot_chars":10000}
            }),
        )
        .await;
    let id = first["id"].as_str().unwrap();
    let url = format!(
        "{}/v1/reads/{id}?part=text&offset=1&max_chars=100",
        server.api
    );
    let reader = async || {
        let mut samples = Vec::with_capacity(1000);
        for _ in 0..1000 {
            let start = Instant::now();
            let response = server
                .client
                .get(&url)
                .bearer_auth(&key)
                .send()
                .await
                .unwrap();
            let body: Value = response.error_for_status().unwrap().json().await.unwrap();
            samples.push(start.elapsed().as_micros());
            assert_eq!(body["id"], id);
            assert_eq!(body["usage"]["cost"], 0);
            assert!(!body["content"]["text"].as_str().unwrap().is_empty());
        }
        samples
    };
    let start = Instant::now();
    let (a, b, c, d) = tokio::join!(reader(), reader(), reader(), reader());
    let elapsed = start.elapsed();
    let mut samples = [a, b, c, d].concat();
    samples.sort_unstable();
    println!(
        "{} requests in {elapsed:?}, p50={}us p95={}us p99={}us",
        samples.len(),
        samples[samples.len() / 2],
        samples[samples.len() * 95 / 100],
        samples[samples.len() * 99 / 100]
    );
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status
            .lines()
            .filter(|line| line.starts_with("VmHWM:") || line.starts_with("VmRSS:"))
        {
            println!("test process {line}");
        }
    }
}

#[tokio::test]
async fn a_snapshot_pages_through_only_the_selected_region_without_another_charge() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 60, 0).await;
    let stranger = server.key(&["read"], 60, 0).await;
    let mut body = json!({
        "url": format!("{}/unicode", server.site),
        "scope": {"include":"main"},
        "select": {"text":{"max_chars":4},"markdown":{"max_chars":2},"html":{"max_chars":3},"links":true},
        "limits":{"max_age_seconds":60}
    });
    let (_, ordinary) = server.post("/v1/reads", &key, body.clone()).await;
    let path = |read: &Value| format!("/v1/reads/{}", read["id"].as_str().unwrap());
    assert_eq!(
        server
            .get(&format!("{}?part=text", path(&ordinary)), &key)
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    body["limits"]["snapshot_chars"] = json!(7);
    let (_, first) = server.post("/v1/reads", &key, body.clone()).await;
    assert_eq!(first["cached"], false, "{first}");
    assert_eq!(first["content"]["text"], "Été ");
    assert_eq!(first["notes"][0]["retained_chars"], 7);
    assert_eq!(first["notes"][0]["next_offset"], 4);
    let (_, cached) = server.post("/v1/reads", &key, body).await;
    assert_eq!(cached["cached"], true);
    for read in [&first, &cached] {
        let url = path(read);
        let slice = format!("{url}?part=text&offset=4&max_chars=2");
        assert_eq!(server.get(&slice, &stranger).await.0, StatusCode::NOT_FOUND);
        let (status, page) = server.get(&slice, &key).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert_eq!(page["id"], read["id"]);
        assert_eq!(page["usage"]["cost"], 0);
        assert_eq!(page["content"], json!({"text":"🌿東"}));
        assert_eq!(page["notes"][0]["next_offset"], 6);
        let (_, end) = server.get(&format!("{url}?part=text&offset=6"), &key).await;
        assert_eq!(end["content"], json!({"text":"京"}));
        assert!(end["notes"][0].get("next_offset").is_none());
        for note in [&page["notes"][0], &end["notes"][0]] {
            assert_eq!(note["retained_chars"], 7);
            assert_eq!(note["total_chars"], first["notes"][0]["total_chars"]);
        }
        for part in ["markdown", "html"] {
            let (_, all) = server.get(&format!("{url}?part={part}"), &key).await;
            assert_eq!(all["content"][part].as_str().unwrap().chars().count(), 7);
            let note = &all["notes"][0];
            assert_eq!(note["option"], format!("select.{part}"));
            assert_eq!(
                (&note["retained_chars"], &note["offset"]),
                (&json!(7), &json!(0))
            );
            assert!(note["total_chars"].as_u64().unwrap() > 7, "{all}");
            assert!(!all["content"].to_string().contains("Outside"));
        }
        for invalid in ["part=text&max_chars=0", "offset=1", "part=links"] {
            assert_eq!(
                server.get(&format!("{url}?{invalid}"), &key).await.0,
                StatusCode::UNPROCESSABLE_ENTITY
            );
        }
        let (_, original) = server.get(&url, &key).await;
        assert_eq!(original["content"], read["content"]);
        assert_eq!(original["notes"], read["notes"]);
    }
}

#[tokio::test]
async fn a_page_is_read_charged_cached_and_kept_in_the_history() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 60, 0).await;
    let url = format!("{}/nova", server.site);
    let body = json!({ "url": url, "select": { "metadata": true, "markdown": true, "links": true, "data": true } });

    let response = server
        .call(Method::POST, "/v1/reads", Some(&key), Some(body.clone()))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-xplory-cost"], "1");
    assert_eq!(response.headers()["ratelimit-limit"], "60");
    assert_eq!(response.headers()["ratelimit-remaining"], "59");
    let read: Value = response.json().await.unwrap();
    assert_eq!(read["ok"], true, "{read}");
    assert_eq!(
        read["usage"],
        json!({ "cost": 1, "remaining_requests": 59, "resets_in_seconds": 60 })
    );
    assert_eq!(read["via"], "fetch");
    assert_eq!(read["content"]["metadata"]["title"], "Nova headphones");
    assert!(
        read["content"]["markdown"]
            .as_str()
            .unwrap()
            .contains("thirty hours")
    );
    assert!(read["content"]["links"].to_string().contains("/specs"));
    assert!(
        read["content"]["data"]
            .to_string()
            .contains("priceCurrency")
    );

    let (_, again) = server.post("/v1/reads", &key, body).await;
    assert_eq!(again["cached"], true);
    assert_eq!(again["cost"], 0);

    let batch = json!({
        "defaults": {
            "select": { "text": true, "fields": { "name": "h1", "links": ["a@href"] } },
        },
        "reads": [
            { "key": "nova", "url": url },
            { "url": "not a url" },
            { "url": format!("{}/missing", server.site), "select": {} },
            { "url": url, "wait_for": "h1" },
        ],
    });
    let response = server
        .call(Method::POST, "/v1/batch", Some(&key), Some(batch))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let spent = response.headers()["x-xplory-cost"]
        .to_str()
        .unwrap()
        .to_owned();
    let batch: Value = response.json().await.unwrap();
    let reads = batch["reads"].as_array().unwrap();
    assert_eq!(reads.len(), 4);
    assert_eq!(reads[0]["key"], "nova", "{batch}");
    assert_eq!(reads[0]["ok"], true);
    assert!(reads[0]["content"]["fields"]["name"].is_string());
    assert!(reads[0]["content"]["text"].is_string());
    assert!(
        reads[0]["content"]["fields"]["links"]
            .to_string()
            .contains("/specs")
    );
    assert_eq!(reads[1]["ok"], false);
    assert_eq!(reads[1]["url"], "not a url");
    assert_eq!(reads[1]["failure"]["code"], "validation");
    assert_eq!(reads[1]["failure"]["retry"], "with_changes");
    assert_eq!(reads[1]["cost"], 0);
    assert!(reads[1].get("id").is_none());
    assert_eq!(reads[2]["failure"]["code"], "http_error");
    assert_eq!(reads[3]["failure"]["code"], "validation");
    assert_eq!(batch["cost"].to_string(), spent);

    let fresh = json!({ "url": url, "limits": { "max_age_seconds": 0 } });
    let (_, bounded) = server
        .post(
            "/v1/batch",
            &key,
            json!({ "limits": { "max_cost": 1 }, "reads": [fresh, fresh, fresh, fresh, fresh] }),
        )
        .await;
    assert_eq!(bounded["cost"], 4, "{bounded}");
    assert_eq!(bounded["reads"][4]["failure"]["code"], "budget_exceeded");
    for refused in [
        json!({ "reads": [] }),
        json!({ "defaults": { "url": url }, "reads": [{ "url": url }] }),
        json!({ "defaults": { "wait_for": "h1" }, "reads": [{ "url": url }] }),
    ] {
        let (status, _) = server.post("/v1/batch", &key, refused).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    let (status, history) = server.get("/v1/reads?limit=10", &key).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history["items"].as_array().unwrap().len(), 8);
    assert!(history.get("next_cursor").is_none());
    let (_, first_page) = server.get("/v1/reads?limit=5", &key).await;
    assert_eq!(first_page["items"].as_array().unwrap().len(), 5);
    let cursor = first_page["next_cursor"].as_str().unwrap();
    let (_, second_page) = server
        .get(&format!("/v1/reads?limit=5&cursor={cursor}"), &key)
        .await;
    assert_eq!(second_page["items"].as_array().unwrap().len(), 3);
    assert!(second_page.get("next_cursor").is_none());
    let (status, stored) = server
        .get(&format!("/v1/reads/{}", read["id"].as_str().unwrap()), &key)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        stored["content"]["markdown"]
            .as_str()
            .unwrap()
            .contains("thirty hours")
    );

    let other = server.key(&["read"], 60, 0).await;
    let (status, _) = server
        .get(
            &format!("/v1/reads/{}", read["id"].as_str().unwrap()),
            &other,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, theirs) = server.get("/v1/reads", &other).await;
    assert!(theirs["items"].as_array().unwrap().is_empty());
    let (status, _) = server.get("/v1/reads?all=true", &other).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_page_that_cannot_be_read_is_an_answer_and_a_bad_request_is_a_problem() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 60, 0).await;
    for (url, code) in [
        ("http://10.0.0.1/", "blocked_address"),
        ("http://127.0.0.1:1/", "blocked_address"),
        (
            "http://169.254.169.254/latest/meta-data/",
            "blocked_address",
        ),
    ] {
        let (status, read) = server.post("/v1/reads", &key, json!({ "url": url })).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(read["ok"], false, "{read}");
        assert_eq!(read["failure"]["code"], code, "{read}");
    }
    let (status, missing) = server
        .post(
            "/v1/reads",
            &key,
            json!({ "url": format!("{}/nothing", server.site) }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(missing["failure"]["code"], "http_error");

    for body in [
        json!({ "url": "not a url" }),
        json!({ "url": "https://example.com/", "select": { "everything": true } }),
        json!({ "url": "https://example.com/", "surprise": true }),
        json!({ "url": "https://example.com/", "page": { "render": true } }),
        json!({ "url": "https://example.com/", "request": { "ignore_robots": true } }),
        json!({ "url": "https://example.com/", "ignore_robots": true }),
        json!({ "url": "https://example.com/", "page": { "render": false, "wait_for": "main" } }),
        json!({ "url": "https://example.com/", "scope": { "include": "main" }, "select": { "metadata": true } }),
    ] {
        let response = server
            .call(Method::POST, "/v1/reads", Some(&key), Some(body.clone()))
            .await;
        let status = response.status();
        assert!(
            status == StatusCode::UNPROCESSABLE_ENTITY || status == StatusCode::FORBIDDEN,
            "{body} answered {status}"
        );
        assert_eq!(
            response.headers()["content-type"],
            "application/problem+json"
        );
    }
    let unknown = server
        .call(Method::GET, "/v1/nothing", Some(&key), None)
        .await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(unknown.json::<Value>().await.unwrap()["code"], "not_found");
}

#[tokio::test]
async fn scripts_read_through_the_same_rules_and_programs_are_stored_and_reused() {
    let server = Server::start(true).await;
    let key = server.key(&["read", "run", "programs"], 120, 0).await;
    let url = format!("{}/nova", server.site);
    let source = "async (xplory: Xplory, input: { url: string }) => {\n  const page = await xplory.read(input.url, { select: { metadata: true, data: true } });\n  const refused = await xplory.read('http://10.0.0.1/');\n  console.log('read', page.ok, refused.failure.code);\n  return { title: page.content.metadata.title, refused: refused.failure.code };\n}";

    let response = server
        .call(
            Method::POST,
            "/v1/run",
            Some(&key),
            Some(json!({ "source": source, "input": { "url": url } })),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let cost: u64 = response.headers()["x-xplory-cost"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let run: Value = response.json().await.unwrap();
    assert_eq!(run["ok"], true, "{run}");
    assert_eq!(
        run["value"],
        json!({ "title": "Nova headphones", "refused": "blocked_address" })
    );
    assert_eq!(run["logs"], json!(["read true blocked_address"]));
    assert_eq!(run["calls"], 2);
    assert_eq!(run["runtime"], "quickjs");
    assert!(
        cost >= 2,
        "a run costs itself plus what it read, got {cost}"
    );

    let (_, thrown) = server
        .post(
            "/v1/run",
            &key,
            json!({ "source": "() => { throw new Error('boom') }" }),
        )
        .await;
    assert_eq!(
        thrown["failure"],
        json!({ "code": "script_threw", "detail": "boom", "retry": "with_changes" })
    );
    let (_, broken) = server
        .post("/v1/run", &key, json!({ "source": "async ( => {" }))
        .await;
    assert_eq!(broken["failure"]["code"], "syntax_error");

    let saved = server
        .call(
            Method::PUT,
            "/v1/programs/product-title",
            Some(&key),
            Some(json!({ "description": "The title of a product page", "source": source })),
        )
        .await;
    assert_eq!(saved.status(), StatusCode::OK);
    let saved: Value = saved.json().await.unwrap();
    let (_, listed) = server.get("/v1/programs", &key).await;
    assert_eq!(listed["items"][0]["name"], "product-title");
    assert_eq!(listed["items"][0]["version"], saved["version"]);

    let (_, by_name) = server
        .post(
            "/v1/run",
            &key,
            json!({ "program": "product-title", "input": { "url": url } }),
        )
        .await;
    assert_eq!(by_name["value"]["title"], "Nova headphones");
    assert_eq!(by_name["program"]["version"], saved["version"]);

    let api = server.call(Method::GET, "/v1/run", Some(&key), None).await;
    assert!(api.text().await.unwrap().contains("interface Xplory"));

    let removed = server
        .call(
            Method::DELETE,
            "/v1/programs/product-title",
            Some(&key),
            None,
        )
        .await;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    let (status, _) = server
        .post("/v1/run", &key, json!({ "program": "product-title" }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let reader = server.key(&["read"], 60, 0).await;
    let (status, _) = server
        .post("/v1/run", &reader, json!({ "source": "() => 1" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn limits_and_budgets_answer_too_many_requests() {
    let server = Server::start(true).await;
    let url = format!("{}/nova", server.site);
    let hurried = server.key(&["read"], 2, 0).await;
    for _ in 0..2 {
        let response = server
            .call(Method::GET, "/v1/capabilities", Some(&hurried), None)
            .await;
        assert_eq!(response.status(), StatusCode::OK);
    }
    let limited = server
        .call(Method::GET, "/v1/capabilities", Some(&hurried), None)
        .await;
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(
        limited.headers()["retry-after"]
            .to_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            >= 1
    );
    let limited: Value = limited.json().await.unwrap();
    assert_eq!(limited["code"], "limited");
    assert_eq!(limited["retry"], "later");
    assert!(limited["retry_after_seconds"].as_u64().unwrap() >= 1);

    let frugal = server.key(&["read"], 60, 1).await;
    let (status, read) = server
        .post("/v1/reads", &frugal, json!({ "url": url }))
        .await;
    assert_eq!((status, read["cost"].as_u64()), (StatusCode::OK, Some(1)));
    assert_eq!(read["usage"]["remaining_cost_today"], 0);
    let spent = server
        .call(
            Method::POST,
            "/v1/reads",
            Some(&frugal),
            Some(json!({ "url": url })),
        )
        .await;
    assert_eq!(spent.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(
        spent.json::<Value>().await.unwrap()["detail"]
            .as_str()
            .unwrap()
            .contains("daily budget")
    );
}

#[tokio::test]
async fn the_capabilities_say_what_there_is_and_missing_parts_say_they_are_unavailable() {
    let server = Server::start(true).await;
    let admin = server
        .key(&["admin", "read", "search", "render"], 120, 0)
        .await;

    let (status, capabilities) = server.get("/v1/capabilities", &admin).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(capabilities["search"], false);
    assert_eq!(capabilities["render"], false);
    assert_eq!(capabilities["run"], true);
    let ways = capabilities["ways"].as_array().unwrap();
    let way = |name: &str| ways.iter().find(|way| way["way"] == name).unwrap();
    assert_eq!(way("fetch")["scopes_content"], true);
    assert_eq!(way("fetch")["drives_a_page"], false);
    assert_eq!(way("partial")["answers"], json!(["metadata", "http"]));
    let browser = ways.iter().find(|way| way["way"] == "browser").unwrap();
    assert_eq!(browser["available"], false);
    assert_eq!(browser["drives_a_page"], true);
    assert_eq!(browser["answers"].as_array().unwrap().len(), 13);
    assert_eq!(
        capabilities["capabilities"],
        json!(["read", "search", "render", "admin"])
    );

    let (status, _) = server
        .post("/v1/search", &admin, json!({ "query": "headphones" }))
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (status, _) = server.post("/v1/sessions", &admin, json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (_, rendered) = server
        .post(
            "/v1/reads",
            &admin,
            json!({ "url": format!("{}/nova", server.site), "page": { "render": true } }),
        )
        .await;
    assert_eq!(
        rendered["failure"]["code"], "render_unavailable",
        "{rendered}"
    );

    for path in ["/v1/keys", "/v1/profiles"] {
        assert_eq!(
            server.get(path, &admin).await.0,
            StatusCode::NOT_FOUND,
            "keys and profiles are managed on the server"
        );
    }
    let limits = &capabilities["limits"];
    assert_eq!(limits["batch"]["reads"], 20);
    assert_eq!(limits["batch"]["follow.max_pages"], 200);
    assert_eq!(limits["batch"]["reads.content.bytes"], 16 * 1024 * 1024);
    assert_eq!(limits["read"]["page.actions"], 50);
    assert_eq!(limits["session"]["steps"], 50);
    assert_eq!(limits["search"]["limit"], 50);
    assert!(limits["run"]["timeout_ms"].as_u64().unwrap() > 0);
    assert_eq!(capabilities["profiles"], json!([]));
}

#[tokio::test]
async fn the_description_and_the_metrics_are_served_and_a_trusting_server_needs_no_key() {
    let server = Server::start(false).await;
    let response = server
        .call(Method::GET, "/v1/capabilities", None, None)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let capabilities: Value = response.json().await.unwrap();
    assert_eq!(capabilities["caller"], "local");
    assert_eq!(capabilities["capabilities"].as_array().unwrap().len(), 9);
    let wrong = server
        .call(Method::GET, "/v1/capabilities", Some("nonsense"), None)
        .await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    let openapi: Value = server
        .call(Method::GET, "/openapi.json", None, None)
        .await
        .json()
        .await
        .unwrap();
    assert!(openapi["openapi"].as_str().unwrap().starts_with("3.1"));
    for answer in [
        "ReadDto",
        "ReadBatchDto",
        "SearchDto",
        "RunDto",
        "ProblemBody",
    ] {
        assert_eq!(
            openapi["components"]["schemas"][answer]["properties"]["usage"]["$ref"],
            "#/components/schemas/UsageDto",
            "{answer}"
        );
    }
    for path in [
        "/v1/reads",
        "/v1/reads/{id}",
        "/v1/search",
        "/v1/run",
        "/v1/programs/{name}",
        "/v1/sessions/{id}",
        "/v1/reads/{id}/{attachment}",
    ] {
        assert!(openapi["paths"][path].is_object(), "{path} is described");
    }
    for schema in [
        "ReadPageRequest",
        "ReadDto",
        "ReadContentDto",
        "SearchDto",
        "RunDto",
        "ProgramDto",
        "SessionStepRequest",
        "DriveSessionRequest",
        "DrivenSessionDto",
        "UsageDto",
        "ProblemBody",
        "PageAction",
    ] {
        assert!(
            openapi["components"]["schemas"][schema].is_object(),
            "{schema} is described"
        );
    }
    assert_eq!(
        openapi["components"]["securitySchemes"]["key"]["scheme"],
        "bearer"
    );

    let metrics = server
        .call(Method::GET, "/metrics", None, None)
        .await
        .text()
        .await
        .unwrap();
    assert!(metrics.contains("xplory_requests_total 2"), "{metrics}");
    for counter in [
        "reads_expired",
        "bodies_removed",
        "retention_errors",
        "idle_sessions_closed",
        "idle_sessions_failed",
    ] {
        assert!(
            metrics.contains(&format!("xplory_{counter}_total 0\n")),
            "{metrics}"
        );
    }
    assert!(
        metrics.contains("xplory_requests_refused_total 1"),
        "{metrics}"
    );

    let large = "x".repeat(100 * 1024);
    let refused = server
        .call(
            Method::POST,
            "/v1/reads",
            None,
            Some(json!({ "url": large })),
        )
        .await;
    assert!(refused.status().is_client_error());
}

#[tokio::test]
async fn a_real_browser_renders_pages_holds_sessions_and_serves_scripts() {
    let (_chromium, server) = Server::start_with_a_browser().await;
    let key = server.key(&["read", "render", "run"], 240, 0).await;
    let url = format!("{}/nova", server.site);
    assert_eq!(server.get("/v1/capabilities", &key).await.1["render"], true);

    let mut rendered = Value::Null;
    for _ in 0..20 {
        let body = json!({ "url": url, "page": { "render": true }, "select": { "metadata": true, "text": true, "screenshot": true }, "limits": { "max_age_seconds": 0 } });
        rendered = server.post("/v1/reads", &key, body).await.1;
        if rendered["ok"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(rendered["ok"], true, "{rendered}");
    assert_eq!(rendered["via"], "browser:cdp");
    assert_eq!(rendered["trace"][0]["step"], "browser:cdp");
    assert_eq!(rendered["cost"], 5);
    assert_eq!(rendered["content"]["metadata"]["title"], "Nova headphones");
    assert!(
        rendered["content"]["text"]
            .as_str()
            .unwrap()
            .contains("thirty hours")
    );
    let screenshot = &rendered["content"]["screenshot"];
    assert!(screenshot.get("base64").is_none());
    assert_eq!(screenshot["media_type"], "image/png");
    assert!(screenshot["bytes"].as_u64().unwrap() > 1000);
    let image = server
        .call(
            Method::GET,
            screenshot["url"].as_str().unwrap(),
            Some(&key),
            None,
        )
        .await;
    assert_eq!(image.status(), StatusCode::OK);
    assert_eq!(image.headers()["content-type"], "image/png");
    assert_eq!(
        image.bytes().await.unwrap().len() as u64,
        screenshot["bytes"].as_u64().unwrap()
    );

    let (_, private) = server
        .post(
            "/v1/reads",
            &key,
            json!({ "url": "http://10.0.0.1/", "page": { "render": true } }),
        )
        .await;
    assert_eq!(private["failure"]["code"], "blocked_address", "{private}");

    let opened = server
        .call(Method::POST, "/v1/sessions", Some(&key), Some(json!({})))
        .await;
    assert_eq!(opened.status(), StatusCode::CREATED);
    assert_eq!(opened.headers()["x-xplory-cost"], "5");
    let session: Value = opened.json().await.unwrap();
    let path = format!("/v1/sessions/{}", session["id"].as_str().unwrap());
    let (status, driven) = server
        .post(
            &path,
            &key,
            json!({
                "steps": [
                    { "do": "goto", "url": url },
                    { "do": "evaluate", "script": "(s) => document.querySelector(s).textContent", "argument": "h1" },
                    { "do": "scroll_to_bottom" },
                    { "do": "find", "text": "Full specifications" },
                ],
                "select": { "metadata": true, "text": true, "screenshot": true, "fields": { "heading": "h1", "price": "$..price" } },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{driven}");
    assert_eq!(driven["url"], url);
    assert_eq!(
        driven["steps"],
        json!([
            { "status": 200 },
            { "value": "Nova headphones" },
            {},
            { "value": [{ "selector": "a", "tag": "a", "text": "Full specifications", "href": format!("{}/specs", server.site) }] },
        ])
    );
    let content = &driven["content"];
    assert_eq!(content["metadata"]["title"], "Nova headphones");
    assert_eq!(
        content["fields"],
        json!({ "heading": "Nova headphones", "price": "120" })
    );
    assert!(content["text"].as_str().unwrap().contains("thirty hours"));
    assert!(content["screenshot"]["bytes"].as_u64().unwrap() > 1000);
    assert!(content["screenshot"]["base64"].is_string());

    let (_, acted) = server
        .post(
            &path,
            &key,
            json!({ "steps": [{ "do": "wait", "milliseconds": 10 }] }),
        )
        .await;
    assert_eq!(
        (&acted["url"], &acted["steps"]),
        (&json!(url), &json!([{}]))
    );
    assert!(acted.get("content").is_none());
    let (_, shown) = server.post(&path, &key, json!({})).await;
    assert!(shown.get("steps").is_none());
    assert!(shown["content"]["markdown"].is_string());
    assert!(shown["content"]["metadata"].is_object());

    for (body, status, field) in [
        (
            json!({ "select": { "network": true } }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "select.network",
        ),
        (
            json!({ "steps": [{ "do": "dance" }] }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "steps[0]",
        ),
        (
            json!({ "steps": [{ "do": "reload", "now": true }] }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "steps[0].now",
        ),
        (
            json!({ "steps": [{ "do": "reload" }, { "do": "goto", "url": "nowhere" }] }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "steps[1].url",
        ),
        (
            json!({ "steps": [{ "do": "wait", "milliseconds": 1 }, { "do": "evaluate", "script": "() => missing" }] }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "steps[1]",
        ),
        (
            json!({ "steps": [{ "do": "evaluate", "script": "() => { document.title = 'Changed'; }" }], "select": { "matches": { "query": " " } } }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "select.matches.query",
        ),
    ] {
        let (answered, problem) = server.post(&path, &key, body).await;
        assert_eq!(answered, status, "{problem}");
        assert_eq!(problem["errors"][0]["field"], field, "{problem}");
    }
    let (_, title) = server
        .post(&path, &key, json!({ "select": { "metadata": true } }))
        .await;
    assert_eq!(title["content"]["metadata"]["title"], "Nova headphones");
    let (status, refused) = server
        .post(
            &path,
            &key,
            json!({ "steps": [{ "do": "goto", "url": "http://10.0.0.1/" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert!(refused["detail"].as_str().unwrap().contains("steps[0]"));
    let (status, _) = server
        .post(
            &path,
            &key,
            json!({ "steps": [{ "do": "goto", "url": url, "ignore_robots": true }] }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        server.get("/v1/sessions", &key).await.1["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let other = server.key(&["render"], 60, 0).await;
    let (status, _) = server
        .post(
            &path,
            &other,
            json!({ "steps": [{ "do": "find", "text": "Nova" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        server
            .call(Method::DELETE, &path, Some(&key), None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );

    let source = "async (xplory, input) => {\n  const page = await xplory.browser.open();\n  await page.goto(input.url);\n  const links = await page.evaluate(() => [...document.querySelectorAll('a')].map((a) => a.getAttribute('href')));\n  return { links, title: await page.evaluate(() => document.title) };\n}";
    let (_, run) = server
        .post(
            "/v1/run",
            &key,
            json!({ "source": source, "input": { "url": url } }),
        )
        .await;
    assert_eq!(
        run["value"],
        json!({ "links": ["/specs"], "title": "Nova headphones" }),
        "{run}"
    );
    assert_eq!(run["cost"], 6);
    assert!(
        server.get("/v1/sessions", &key).await.1["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_body_that_is_not_valid_names_the_field_that_is_wrong() {
    let server = Server::start(true).await;
    let key = server.key(&["read", "render"], 120, 0).await;
    for (body, field, reason) in [
        (
            json!({ "select": { "text": true } }),
            "url",
            "missing field `url`",
        ),
        (
            json!({ "url": "https://example.com", "wants": [] }),
            "wants",
            "unknown field `wants`",
        ),
        (
            json!({ "url": "https://example.com", "select": { "text": { "max_chars": "many" } } }),
            "select.text.max_chars",
            "invalid type",
        ),
        (
            json!({ "url": "https://example.com", "select": { "limit": 1 } }),
            "select.limit",
            "unknown field `limit`",
        ),
        (
            json!({ "url": "https://example.com", "select": { "everything": true } }),
            "select.everything",
            "unknown field `everything`",
        ),
    ] {
        let (status, problem) = server.post("/v1/reads", &key, body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{problem}");
        assert_eq!(problem["code"], "validation");
        assert_eq!(problem["errors"][0]["field"], field, "{problem}");
        let message = problem["errors"][0]["message"].as_str().unwrap();
        assert!(message.contains(reason), "{message}");
        assert!(!message.contains("at line"), "{message}");
        assert!(!message.contains("target type"), "{message}");
    }
    let broken = server
        .client
        .post(format!("{}/v1/reads", server.api))
        .bearer_auth(&key)
        .header("content-type", "application/json")
        .body("{ not json")
        .send()
        .await
        .unwrap();
    assert_eq!(broken.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        broken.json::<Value>().await.unwrap()["errors"][0]["field"],
        "body"
    );
    for (body, field) in [
        (
            r#"{"url":"https://a.example/","url":"https://b.example/"}"#,
            "url",
        ),
        (
            r#"{"url":"https://a.example/","select":{"fields":{"price":".a","price":".b"}}}"#,
            "select.fields.price",
        ),
    ] {
        let repeated = server
            .client
            .post(format!("{}/v1/reads", server.api))
            .bearer_auth(&key)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(repeated.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let problem: Value = repeated.json().await.unwrap();
        assert_eq!(problem["errors"][0]["field"], field, "{problem}");
        assert_eq!(problem["errors"][0]["reason"], "repeated", "{problem}");
    }
}

#[tokio::test]
async fn a_request_repeated_with_its_idempotency_key_is_answered_once() {
    let server = Server::start(true).await;
    let key = server.key(&["read", "run"], 120, 0).await;
    let send = |body: Value, idempotency_key: &'static str| {
        server
            .client
            .post(format!("{}/v1/run", server.api))
            .bearer_auth(&key)
            .header("idempotency-key", idempotency_key)
            .json(&body)
            .send()
    };
    let counting = json!({ "source": "() => Date.now() + Math.random()" });

    let first = send(counting.clone(), "attempt-1").await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    assert!(first.headers().get("idempotent-replayed").is_none());
    assert_eq!(first.headers()["x-xplory-cost"], "1");
    let first: Value = first.json().await.unwrap();

    let again = send(counting.clone(), "attempt-1").await.unwrap();
    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(again.headers()["idempotent-replayed"], "true");
    assert_eq!(again.headers()["x-xplory-cost"], "0");
    let again: Value = again.json().await.unwrap();
    assert_eq!(again["value"], first["value"]);
    assert_eq!(again["cost"], 1);
    assert_eq!(again["usage"]["cost"], 0);

    let other = send(counting.clone(), "attempt-2").await.unwrap();
    let other: Value = other.json().await.unwrap();
    assert_ne!(other["value"], first["value"]);

    let different = send(json!({ "source": "() => 1" }), "attempt-1")
        .await
        .unwrap();
    assert_eq!(different.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let different: Value = different.json().await.unwrap();
    assert_eq!(different["errors"][0]["field"], "Idempotency-Key");

    let refused = send(json!({ "nonsense": true }), "attempt-3")
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let retried = send(counting, "attempt-3").await.unwrap();
    assert_eq!(retried.status(), StatusCode::OK);
    assert!(retried.headers().get("idempotent-replayed").is_none());
}

#[tokio::test]
async fn a_site_is_crawled_within_the_paths_pages_and_cost_given() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 60, 0).await;
    let start = format!("{}/docs/", server.site);

    let (status, crawl) = server
        .post(
            "/v1/batch",
            &key,
            json!({ "reads": [{ "key": "docs", "url": start }], "defaults": { "select": { "metadata": true } }, "follow": { "include_paths": ["/docs/*"] } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{crawl}");
    assert_eq!(crawl["follow"]["stopped"], "finished");
    assert_eq!(crawl["follow"]["unread_links"], 0);
    let pages = crawl["reads"].as_array().unwrap();
    let read: Vec<(u64, &str, bool)> = pages
        .iter()
        .map(|page| {
            (
                page["depth"].as_u64().unwrap(),
                page["url"]
                    .as_str()
                    .unwrap()
                    .strip_prefix(&server.site)
                    .unwrap(),
                page["ok"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        read,
        [
            (0, "/docs/", true),
            (1, "/docs/install", true),
            (1, "/docs/use", true),
            (2, "/docs/missing", false),
        ],
        "{crawl}"
    );
    assert_eq!(pages[0]["key"], "docs");
    assert!(pages[0].get("found_on").is_none() && pages[1].get("key").is_none());
    assert_eq!(pages[1]["found_on"], start);
    assert_eq!(pages[1]["content"]["metadata"]["title"], "Install");
    assert!(pages[0]["content"].get("links").is_none());
    assert_eq!(crawl["usage"]["cost"], crawl["cost"]);

    let (_, short) = server
        .post(
            "/v1/batch",
            &key,
            json!({ "reads": [{ "url": start }], "follow": { "max_pages": 1 } }),
        )
        .await;
    assert_eq!(short["follow"]["stopped"], "max_pages");
    assert_eq!(short["reads"].as_array().unwrap().len(), 1);
    assert_eq!(short["follow"]["unread_links"], 3);

    let (_, listed) = server
        .post(
            "/v1/batch",
            &key,
            json!({
                "reads": [{
                    "url": format!("{}/list/1", server.site),
                    "scope": { "include": ".item" }, "select": { "fields": { "items": [".item"] } }
                }],
                "follow": { "next": "a[rel=next]" }
            }),
        )
        .await;
    let pages: Vec<&Value> = listed["reads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|page| &page["content"]["fields"])
        .collect();
    assert_eq!(
        pages,
        [&json!({ "items": ["a"] }), &json!({ "items": ["b"] })],
        "{listed}"
    );
    assert_eq!(listed["follow"]["stopped"], "finished");

    let (status, refused) = server
        .post(
            "/v1/batch",
            &key,
            json!({ "reads": [{ "url": start }], "follow": { "max_pages": 0 } }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused["errors"][0]["field"], "follow.max_pages");
    for (path, body, field) in [
        (
            "/v1/batch",
            json!({ "reads": [{ "url": start }], "follow": { "next": "a", "max_depth": 3 } }),
            "follow.max_depth",
        ),
        (
            "/v1/batch",
            json!({ "reads": [{ "url": start, "via": "browser" }], "follow": true }),
            "reads[0].via",
        ),
        (
            "/v1/watches",
            json!({ "url": start, "condition": { "when": "changes" }, "read": { "select": { "screenshot": true } } }),
            "read.select",
        ),
        (
            "/v1/watches",
            json!({ "url": start, "condition": { "when": "changes" }, "read": { "limits": { "max_age_seconds": 60 } } }),
            "read.limits.max_age_seconds",
        ),
    ] {
        let (status, refused) = server.post(path, &key, body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(refused["errors"][0]["field"], field, "{refused}");
    }
}

#[tokio::test]
async fn a_watch_never_uses_loading_or_unrelated_text_as_its_baseline() {
    let server = Server::start(true).await;
    let key = server.key(&["read", "saved"], 60, 0).await;
    let watch = |read: Value| json!({"url":format!("{}/loading",server.site),"read":read,"condition":{"when":"changes"},"every_minutes":5});
    for read in [
        json!({"scope":{"include":"b"},"select":{"text":true}}),
        json!({"scope":{"include":"b"},"select":{"markdown":true}}),
        json!({"select":{"text":{"include":"b"}}}),
        json!({"select":{"markdown":{"include":"b"}}}),
    ] {
        let (status, refused) = server.post("/v1/watches", &key, watch(read)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert!(refused["detail"].as_str().unwrap().contains("loading"));
    }
    let unrelated =
        watch(json!({"scope":{"include":"main"},"select":{"text":{"include":".wanted"}}}));
    let (status, refused) = server.post("/v1/watches", &key, unrelated).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let headline = watch(json!({"select":{"fields":{"headline":"h2"}}}));
    let (status, created) = server.post("/v1/watches", &key, headline).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["last_seen"], "Loading dock hours");
}

#[tokio::test]
async fn a_check_that_is_still_loading_preserves_the_last_observation() {
    let server = Server::start(true).await;
    let key = server.key(&["read", "saved"], 60, 0).await;
    let watch = json!({"url":format!("{}/price",server.site),"read":{"select":{"text":{"include":".price"}}},
        "condition":{"when":"changes"},"every_minutes":5,"notify":["hook"]});
    let (status, created) = server.post("/v1/watches", &key, watch).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let path = format!("/v1/watches/{}/checks", created["id"].as_str().unwrap());
    server.price.store(u32::MAX, Ordering::SeqCst);
    let (status, checked) = server.post(&path, &key, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{checked}");
    assert_eq!(checked["last_seen"], "US$ 120.50");
    assert_eq!(checked["failures"], 1);
    assert!(
        checked["last_failure"]
            .as_str()
            .unwrap()
            .contains("loading")
    );
    server.price.store(120, Ordering::SeqCst);
    let (_, recovered) = server.post(&path, &key, json!({})).await;
    assert_eq!(recovered["failures"], 0);
    assert!(server.notices.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_watched_price_is_checked_told_once_and_forgotten_when_removed() {
    let server = Server::start(true).await;
    let key = server.key(&["read", "saved"], 60, 0).await;
    let other = server.key(&["read", "saved"], 60, 0).await;
    let watch = json!({
        "url": format!("{}/price", server.site),
        "name": "Nova",
        "read": { "select": { "fields": { "price": ".price" } } },
        "condition": { "when": "falls_below", "value": 100 },
        "every_minutes": 5,
        "notify": ["hook"],
    });

    let (status, created) = server.post("/v1/watches", &key, watch.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["last_number"], 120.5);
    assert_eq!(created["state"], "active");
    let path = format!("/v1/watches/{}", created["id"].as_str().unwrap());

    server.price.store(90, Ordering::SeqCst);
    for _ in 0..2 {
        let (status, checked) = server
            .post(&format!("{path}/checks"), &key, json!({}))
            .await;
        assert_eq!(status, StatusCode::OK, "{checked}");
        assert_eq!(checked["last_number"], 90.5, "{checked}");
        assert_eq!(checked["notice_pending"], false);
    }
    {
        let notices = server.notices.lock().unwrap();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].0.starts_with("sha256="));
        assert_eq!(notices[0].1["watch"], "Nova");
        assert!(notices[0].1["now"].as_str().unwrap().contains("90.50"));
    }
    let (_, checks) = server.get(&format!("{path}/checks?limit=2"), &key).await;
    let results: Vec<(&str, bool)> = checks["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| {
            (
                check["result"].as_str().unwrap(),
                check["noticed"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(results, [("same", false), ("changed", true)]);
    assert!(checks["next_cursor"].is_string());

    assert_eq!(server.get(&path, &other).await.0, StatusCode::NOT_FOUND);
    let mut unknown = watch.clone();
    unknown["notify"] = json!(["nobody"]);
    let (status, _) = server.post("/v1/watches", &key, unknown).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let mut wordless = watch;
    wordless["read"] = json!({ "select": { "fields": { "price": "title" } } });
    let (status, refused) = server.post("/v1/watches", &key, wordless).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused["errors"][0]["field"], "condition");

    let optional = json!({"url":format!("{}/orders",server.site),"read":{"select":{"fields":{
        "price":{"selector":".price","optional":true},"stock":{"selector":".stock","optional":true}
    }}},"condition":{"when":"changes"},"every_minutes":5});
    let (status, refused) = server.post("/v1/watches", &key, optional).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(refused["detail"].as_str().unwrap().contains("sign-in"));
    let loading = json!({"url":format!("{}/loading",server.site),"read":{"select":{"fields":{"price":"b"}}},
        "condition":{"when":"changes"},"every_minutes":5});
    let (status, refused) = server.post("/v1/watches", &key, loading).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(refused["detail"].as_str().unwrap().contains("loading"));
    let gated = json!({
        "url": format!("{}/members", server.site),
        "read": { "select": { "text": true } },
        "condition": { "when": "changes" },
        "every_minutes": 5,
    });
    let (status, refused) = server.post("/v1/watches", &key, gated).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(
        refused["detail"].as_str().unwrap().contains("sign-in"),
        "{refused}"
    );

    let paused = server
        .call(
            Method::PATCH,
            &path,
            Some(&key),
            Some(json!({ "state": "paused" })),
        )
        .await;
    assert_eq!(paused.json::<Value>().await.unwrap()["state"], "paused");
    let removed = server.call(Method::DELETE, &path, Some(&key), None).await;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    let (_, left) = server.get("/v1/watches", &key).await;
    assert_eq!(left["items"], json!([]));
}

#[tokio::test]
async fn a_file_is_kept_as_it_came_and_served_only_as_a_download() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 60, 0).await;
    let (_, read) = server
        .post(
            "/v1/reads",
            &key,
            json!({ "url": format!("{}/logo", server.site), "select": { "file": true } }),
        )
        .await;
    assert_eq!(read["ok"], true, "{read}");
    let id = read["id"].as_str().unwrap();
    let path = format!("/v1/reads/{id}/file");
    assert_eq!(
        read["content"],
        json!({ "file": { "name": "logo.png", "media_type": "image/png", "bytes": 4, "url": path } })
    );
    let file = server.call(Method::GET, &path, Some(&key), None).await;
    assert_eq!(file.status(), StatusCode::OK);
    assert_eq!(
        file.headers()["content-disposition"],
        "attachment; filename=\"logo.png\""
    );
    assert_eq!(file.headers()["x-content-type-options"], "nosniff");
    assert_eq!(file.bytes().await.unwrap()[..], [137, 80, 78, 71]);

    let other = server.key(&["read"], 60, 0).await;
    let (status, _) = server.get(&path, &other).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let address = format!("{}/api/items", server.site);
    let sent = server.client.get(&address).send().await.unwrap();
    let sent = sent.bytes().await.unwrap();
    let (_, read) = server
        .post(
            "/v1/reads",
            &key,
            json!({ "url": address, "select": { "file": true } }),
        )
        .await;
    let path = read["content"]["file"]["url"].as_str().unwrap();
    let file = server.call(Method::GET, path, Some(&key), None).await;
    assert!(file.headers().contains_key("x-xplory-cost"));
    assert_eq!(file.bytes().await.unwrap(), sent);
}

#[tokio::test]
async fn the_web_interface_is_served_without_a_key_and_locked_to_its_own_files() {
    let server = Server::start(true).await;
    for (path, kind) in [
        ("/", "text/html"),
        ("/web/app.js", "text/javascript"),
        ("/web/style.css", "text/css"),
    ] {
        let answer = server.call(Method::GET, path, None, None).await;
        assert_eq!(answer.status(), StatusCode::OK, "{path}");
        let header = |name: &str| answer.headers()[name].to_str().unwrap().to_owned();
        assert!(header("content-type").starts_with(kind));
        assert!(header("content-security-policy").starts_with("default-src 'none'"));
    }
    let missing = server.call(Method::GET, "/web/key", None, None).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}
