use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::HeaderMap;
use axum::response::Html;
use axum::routing::{get, post};
use reqwest::{Client, Method, Response, StatusCode};
use serde_json::{Value, json};
use testcontainers::GenericImage;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use tokio::net::TcpListener;
use xplory::access::application::IssueKeyCommand;
use xplory::access::contract::Cost;
use xplory::reading::domain::{DestinationPolicy, PrivateAllowance};
use xplory::watching::domain::DestinationName;
use xplory::watching::infrastructure::WebhookSettings;
use xplory::{BrowserSettings, Xplory, XplorySettings};

use super::{ApiState, IdempotentAnswers, Metrics, router};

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
        let pages = Router::new()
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
                Html(format!("<html><head><title>Nova</title></head><body><b class=price>US$ {}.50</b></body></html>", shown.load(Ordering::SeqCst)))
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
            browser,
            webhooks: vec![WebhookSettings {
                name: DestinationName::new("hook").unwrap(),
                address: format!("http://127.0.0.1:{site_port}/hook"),
                secret: "a secret of the tests".to_owned(),
            }],
            ..XplorySettings::default()
        };
        settings.fetch.per_host_pause = Duration::ZERO;
        let xplory = Arc::new(Xplory::start(settings).await.unwrap());
        let state = ApiState {
            xplory: Arc::clone(&xplory),
            is_auth_required,
            request_timeout: Duration::from_secs(30),
            session_cost: Cost::new(5),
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
        let mut request = self.client.request(method, format!("{}{path}", self.api));
        if let Some(key) = key {
            request = request.bearer_auth(key);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        request.send().await.unwrap()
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

#[tokio::test]
async fn a_page_is_read_charged_cached_and_kept_in_the_history() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 60, 0).await;
    let url = format!("{}/nova", server.site);
    let body = json!({ "url": url, "want": ["metadata", "markdown", "links", "data"] });

    let response = server
        .call(Method::POST, "/v1/read", Some(&key), Some(body.clone()))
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
    assert_eq!(
        read["content"]["metadata"]["title"]["value"],
        "Nova headphones"
    );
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

    let (_, again) = server.post("/v1/read", &key, body).await;
    assert_eq!(again["cached"], true);
    assert_eq!(again["cost"], 0);

    let batch = json!({
        "defaults": {
            "want": ["text"],
            "select": { "extract": { "name": "h1", "links": { "selector": "a", "attribute": "href", "all": true } } },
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
        let (status, read) = server.post("/v1/read", &key, json!({ "url": url })).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(read["ok"], false, "{read}");
        assert_eq!(read["failure"]["code"], code, "{read}");
    }
    let (status, missing) = server
        .post(
            "/v1/read",
            &key,
            json!({ "url": format!("{}/nothing", server.site) }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(missing["failure"]["code"], "http_error");

    for body in [
        json!({ "url": "not a url" }),
        json!({ "url": "https://example.com/", "want": ["everything"] }),
        json!({ "url": "https://example.com/", "surprise": true }),
        json!({ "url": "https://example.com/", "via": "browser" }),
        json!({ "url": "https://example.com/", "request": { "ignore_robots": true } }),
        json!({ "url": "https://example.com/", "ignore_robots": true }),
        json!({ "url": "https://example.com/", "via": "fetch", "page": { "wait_for": "main" } }),
        json!({ "url": "https://example.com/", "via": "partial", "want": ["metadata"], "select": { "include": "main" } }),
    ] {
        let response = server
            .call(Method::POST, "/v1/read", Some(&key), Some(body.clone()))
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
    let source = "async (xplory: Xplory, input: { url: string }) => {\n  const page = await xplory.read(input.url, { want: ['metadata', 'data'] });\n  const refused = await xplory.read('http://10.0.0.1/');\n  console.log('read', page.ok, refused.failure.code);\n  return { title: page.content.metadata.title.value, refused: refused.failure.code };\n}";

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

    let (_, through) = server
        .post(
            "/v1/read",
            &key,
            json!({ "url": url, "via": "program:product-title" }),
        )
        .await;
    assert_eq!(through["ok"], true, "{through}");
    assert_eq!(through["content"]["program"]["title"], "Nova headphones");

    let api = server
        .call(Method::GET, "/v1/run/api", Some(&key), None)
        .await;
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
        .post("/v1/read", &frugal, json!({ "url": url }))
        .await;
    assert_eq!((status, read["cost"].as_u64()), (StatusCode::OK, Some(1)));
    assert_eq!(read["usage"]["remaining_cost_today"], 0);
    let spent = server
        .call(
            Method::POST,
            "/v1/read",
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
async fn an_administrator_manages_keys_and_missing_parts_say_they_are_unavailable() {
    let server = Server::start(true).await;
    let admin = server
        .key(&["admin", "read", "search", "render"], 120, 0)
        .await;
    let reader = server.key(&["read"], 60, 0).await;

    let (status, capabilities) = server.get("/v1/capabilities", &admin).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(capabilities["search"], false);
    assert_eq!(capabilities["render"], false);
    assert_eq!(capabilities["run"], true);
    let ways = capabilities["ways"].as_array().unwrap();
    let way = |name: &str| ways.iter().find(|way| way["way"] == name).unwrap();
    assert_eq!(way("fetch")["via"], "fetch");
    assert_eq!(way("fetch")["selects_content"], true);
    assert_eq!(way("fetch")["drives_a_page"], false);
    assert_eq!(way("partial")["answers"], json!(["metadata", "http"]));
    let browser = ways.iter().find(|way| way["via"] == "browser").unwrap();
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
            "/v1/read",
            &admin,
            json!({ "url": format!("{}/nova", server.site), "via": "browser" }),
        )
        .await;
    assert_eq!(
        rendered["failure"]["code"], "render_unavailable",
        "{rendered}"
    );

    let (status, _) = server.get("/v1/keys", &reader).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = server
        .post(
            "/v1/keys",
            &reader,
            json!({ "name": "x", "capabilities": ["admin"] }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, issued) = server
        .post(
            "/v1/keys",
            &admin,
            json!({ "name": "agents", "capabilities": ["read"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let token = issued["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("xpl_"));
    assert_eq!(
        server.get("/v1/capabilities", &token).await.0,
        StatusCode::OK
    );
    let (_, keys) = server.get("/v1/keys", &admin).await;
    assert_eq!(keys["items"].as_array().unwrap().len(), 3);
    assert!(!keys.to_string().contains(&token));
    let (status, _) = server
        .post(
            "/v1/keys",
            &admin,
            json!({ "name": "x", "capabilities": ["fly"] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let path = format!("/v1/keys/{}", issued["key"]["id"].as_str().unwrap());
    let revoked = server.call(Method::DELETE, &path, Some(&admin), None).await;
    assert_eq!(revoked.status(), StatusCode::OK);
    let refused = server
        .call(Method::GET, "/v1/capabilities", Some(&token), None)
        .await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);

    let state = json!({
        "cookies": [
            { "name": "a", "value": "b", "domain": ".shop.example", "path": "/", "expires": 1893456000.5, "httpOnly": true, "secure": true, "sameSite": "Lax" },
            { "name": "s", "value": "1", "domain": "shop.example", "expires": -1 }
        ],
        "origins": []
    });
    let (status, saved) = server
        .call(Method::PUT, "/v1/profiles/shop", Some(&admin), Some(state))
        .await
        .json::<Value>()
        .await
        .map(|saved| (StatusCode::OK, saved))
        .unwrap();
    assert_eq!((status, &saved["cookies"]), (StatusCode::OK, &json!(2)));
    let cookies = json!([{ "name": "sid", "value": "1", "domain": "shop.example", "path": "/" }]);
    let imported = server
        .call(
            Method::PUT,
            "/v1/profiles/shop",
            Some(&admin),
            Some(cookies.clone()),
        )
        .await;
    let imported: Value = imported.json().await.unwrap();
    assert_eq!(
        (&imported["name"], &imported["cookies"]),
        (&json!("shop"), &json!(1))
    );
    assert_eq!(
        server.get("/v1/profiles", &admin).await.1["items"],
        json!(["shop"])
    );
    let refused = server
        .call(
            Method::PUT,
            "/v1/profiles/shop",
            Some(&reader),
            Some(cookies),
        )
        .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let removed = server
        .call(Method::DELETE, "/v1/profiles/shop", Some(&admin), None)
        .await;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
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
        "/v1/read",
        "/v1/reads/{id}",
        "/v1/search",
        "/v1/run",
        "/v1/programs/{name}",
        "/v1/sessions/{id}/steps",
        "/v1/sessions/{id}/read",
        "/v1/run/api",
        "/v1/reads/{id}/screenshot",
        "/v1/keys",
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
        "SessionStepAnswerDto",
        "OpenPageDto",
        "ReadOpenPageRequest",
        "ProfileCookiesRequest",
        "ProfileCookie",
        "UsageDto",
        "KeyDto",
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
    assert!(
        metrics.contains("xplory_requests_refused_total 1"),
        "{metrics}"
    );

    let large = "x".repeat(100 * 1024);
    let refused = server
        .call(
            Method::POST,
            "/v1/read",
            None,
            Some(json!({ "url": large })),
        )
        .await;
    assert!(refused.status().is_client_error());
}

#[tokio::test]
async fn a_real_browser_renders_pages_holds_sessions_and_serves_scripts() {
    let chromium = GenericImage::new("docker.io/chromedp/headless-shell", "162.0.8222.0")
        .with_exposed_port(9222.tcp())
        .with_wait_for(WaitFor::seconds(2))
        .start()
        .await
        .expect("the Chromium test container starts");
    let devtools = chromium.get_host_port_ipv4(9222).await.unwrap();
    let proxy_port = std::net::TcpListener::bind("0.0.0.0:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let server = Server::start_with(
        true,
        Some(BrowserSettings {
            endpoint: format!("http://127.0.0.1:{devtools}"),
            proxy_listen: format!("0.0.0.0:{proxy_port}").parse().unwrap(),
            proxy_address: Some(format!("host.containers.internal:{proxy_port}")),
            user_agent: None,
            connect_timeout: Duration::from_secs(20),
            command_timeout: Duration::from_secs(30),
        }),
    )
    .await;
    let key = server.key(&["read", "render", "run"], 240, 0).await;
    let url = format!("{}/nova", server.site);
    assert_eq!(server.get("/v1/capabilities", &key).await.1["render"], true);

    let mut rendered = Value::Null;
    for _ in 0..20 {
        let body = json!({ "url": url, "via": "browser", "want": ["metadata", "text", "screenshot"], "limits": { "max_age_seconds": 0 } });
        rendered = server.post("/v1/read", &key, body).await.1;
        if rendered["ok"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(rendered["ok"], true, "{rendered}");
    assert_eq!(rendered["via"], "browser:cdp");
    assert_eq!(rendered["trace"][0]["step"], "browser:cdp");
    assert_eq!(rendered["cost"], 5);
    assert_eq!(
        rendered["content"]["metadata"]["title"]["value"],
        "Nova headphones"
    );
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
            "/v1/read",
            &key,
            json!({ "url": "http://10.0.0.1/", "via": "browser" }),
        )
        .await;
    assert_eq!(private["failure"]["code"], "blocked_address", "{private}");

    let opened = server
        .call(Method::POST, "/v1/sessions", Some(&key), Some(json!({})))
        .await;
    assert_eq!(opened.status(), StatusCode::CREATED);
    assert_eq!(opened.headers()["x-xplory-cost"], "5");
    let session: Value = opened.json().await.unwrap();
    let steps = format!("/v1/sessions/{}/steps", session["id"].as_str().unwrap());
    let (status, landed) = server
        .post(&steps, &key, json!({ "step": "goto", "url": url }))
        .await;
    assert_eq!(
        (status, landed["status"].as_u64()),
        (StatusCode::OK, Some(200)),
        "{landed}"
    );
    let (_, heading) = server
        .post(&steps, &key, json!({ "step": "evaluate", "script": "(s) => document.querySelector(s).textContent", "argument": "h1" }))
        .await;
    assert_eq!(heading["value"], "Nova headphones");
    let (status, _) = server
        .post(
            &steps,
            &key,
            json!({ "step": "act", "actions": [{ "action": "click", "selector": "#missing" }] }),
        )
        .await;
    assert_ne!(status, StatusCode::OK);
    let (status, stayed) = server
        .post(
            &steps,
            &key,
            json!({ "step": "act", "actions": [{ "action": "scroll_to_bottom" }, { "action": "wait", "milliseconds": 10 }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{stayed}");
    assert_eq!(stayed["url"], url);
    let reading = format!("/v1/sessions/{}/read", session["id"].as_str().unwrap());
    let (status, page) = server
        .post(
            &reading,
            &key,
            json!({ "want": ["metadata", "text", "screenshot"], "select": { "extract": { "heading": "h1" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["url"], url);
    assert_eq!(
        page["content"]["metadata"]["title"]["value"],
        "Nova headphones"
    );
    assert_eq!(page["content"]["fields"]["heading"], "Nova headphones");
    assert!(
        page["content"]["text"]
            .as_str()
            .unwrap()
            .contains("thirty hours")
    );
    assert!(page["content"]["screenshot"]["bytes"].as_u64().unwrap() > 1000);
    assert!(page["content"]["screenshot"]["base64"].is_string());
    let (status, _) = server
        .post(&reading, &key, json!({ "want": ["network"] }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = server.post(&steps, &key, json!({ "step": "dance" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, refused) = server
        .post(
            &steps,
            &key,
            json!({ "step": "goto", "url": "http://10.0.0.1/" }),
        )
        .await;
    assert_ne!(status, StatusCode::OK, "{refused}");
    assert_eq!(
        server.get("/v1/sessions", &key).await.1["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let other = server.key(&["render"], 60, 0).await;
    let (status, _) = server
        .post(&steps, &other, json!({ "step": "find", "text": "Nova" }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let path = format!("/v1/sessions/{}", session["id"].as_str().unwrap());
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
        (json!({ "want": ["text"] }), "url", "missing field `url`"),
        (
            json!({ "url": "https://example.com", "wants": [] }),
            "wants",
            "unknown field `wants`",
        ),
        (
            json!({ "url": "https://example.com", "select": { "max_chars": "many" } }),
            "select.max_chars",
            "invalid type",
        ),
        (
            json!({ "url": "https://example.com", "select": { "limit": 1 } }),
            "select.limit",
            "unknown field `limit`",
        ),
        (
            json!({ "url": "https://example.com", "want": ["everything"] }),
            "want[0]",
            "unknown variant `everything`",
        ),
    ] {
        let (status, problem) = server.post("/v1/read", &key, body).await;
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
        .post(format!("{}/v1/read", server.api))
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
async fn the_tools_are_served_to_agents_over_the_model_context_protocol() {
    let server = Server::start(true).await;
    let key = server.key(&["read", "run"], 120, 0).await;
    let url = format!("{}/nova", server.site);
    let send = |headers: Vec<(&'static str, &'static str)>, body: Value| {
        let request = server
            .client
            .post(format!("{}/mcp", server.api))
            .bearer_auth(&key)
            .json(&body);
        headers
            .into_iter()
            .fold(request, |request, (name, value)| {
                request.header(name, value)
            })
            .send()
    };
    let current = |method: &'static str| {
        vec![
            ("mcp-protocol-version", "2026-07-28"),
            ("mcp-method", method),
        ]
    };

    let discovered = send(
        current("server/discover"),
        json!({ "jsonrpc": "2.0", "id": "d", "method": "server/discover" }),
    )
    .await
    .unwrap();
    assert_eq!(discovered.status(), StatusCode::OK);
    let discovered: Value = discovered.json().await.unwrap();
    assert_eq!(discovered["id"], "d");
    assert!(discovered.get("usage").is_none());
    assert_eq!(discovered["result"]["resultType"], "complete");
    assert_eq!(discovered["result"]["supportedVersions"][0], "2026-07-28");
    assert!(discovered["result"]["capabilities"]["tools"].is_object());
    assert_eq!(
        discovered["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "xplory"
    );

    let listed: Value = send(
        current("tools/list"),
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let tools = listed["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "read",
            "batch",
            "crawl",
            "search",
            "run",
            "watch",
            "list_watches",
            "remove_watch"
        ]
    );
    assert!(!listed.to_string().contains("$ref"));
    assert_eq!(tools[0]["inputSchema"]["type"], "object");
    assert_eq!(tools[0]["inputSchema"]["required"], json!(["url"]));
    assert!(tools[0]["inputSchema"]["properties"]["select"]["properties"]["extract"].is_object());
    assert!(listed["result"]["ttlMs"].is_u64());

    let call = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "read", "arguments": { "url": url, "want": ["metadata"] } }
    });
    let mut naming = current("tools/call");
    naming.push(("mcp-name", "read"));
    let called = send(naming, call.clone()).await.unwrap();
    assert_eq!(called.status(), StatusCode::OK);
    assert_eq!(called.headers()["x-xplory-cost"], "1");
    let called: Value = called.json().await.unwrap();
    assert_eq!(called["result"]["isError"], false, "{called}");
    assert_eq!(
        called["result"]["structuredContent"]["content"]["metadata"]["title"]["value"],
        "Nova headphones"
    );
    let text: Value =
        serde_json::from_str(called["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, called["result"]["structuredContent"]);

    let mut misnamed = current("tools/call");
    misnamed.push(("mcp-name", "search"));
    let mismatched = send(misnamed, call.clone()).await.unwrap();
    assert_eq!(mismatched.status(), StatusCode::BAD_REQUEST);
    let mismatched: Value = mismatched.json().await.unwrap();
    assert_eq!(mismatched["error"]["code"], -32020);

    let unsupported = send(
        vec![
            ("mcp-protocol-version", "1900-01-01"),
            ("mcp-method", "tools/list"),
        ],
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
    )
    .await
    .unwrap();
    assert_eq!(unsupported.status(), StatusCode::BAD_REQUEST);
    let unsupported: Value = unsupported.json().await.unwrap();
    assert_eq!(unsupported["error"]["code"], -32022);
    assert_eq!(unsupported["error"]["data"]["requested"], "1900-01-01");

    let unknown = send(
        current("resources/list"),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" }),
    )
    .await
    .unwrap();
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        unknown.json::<Value>().await.unwrap()["error"]["code"],
        -32601
    );

    let greeted: Value = send(
        Vec::new(),
        json!({ "jsonrpc": "2.0", "id": 5, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "tests", "version": "1" } } }),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(greeted["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(greeted["result"]["serverInfo"]["name"], "xplory");
    let noted = send(
        Vec::new(),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await
    .unwrap();
    assert_eq!(noted.status(), StatusCode::ACCEPTED);

    let failing: Value = send(
        Vec::new(),
        json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": { "name": "read", "arguments": { "url": "not a url" } } }),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(failing["result"]["isError"], true);
    assert_eq!(
        failing["result"]["structuredContent"]["failure"]["code"],
        "validation"
    );
    let forbidden: Value = send(
        Vec::new(),
        json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": "search", "arguments": { "query": "nova" } } }),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(
        forbidden["result"]["structuredContent"]["failure"]["code"],
        "forbidden"
    );
    let missing: Value = send(
        Vec::new(),
        json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": { "name": "dance" } }),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(missing["error"]["code"], -32602);

    let anonymous = server
        .call(
            Method::POST,
            "/mcp",
            None,
            Some(json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/list" })),
        )
        .await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let browsed = server
        .client
        .post(format!("{}/mcp", server.api))
        .bearer_auth(&key)
        .header("origin", "https://elsewhere.example")
        .json(&json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/list" }))
        .send()
        .await
        .unwrap();
    assert_eq!(browsed.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        server
            .call(Method::GET, "/mcp", Some(&key), None)
            .await
            .status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
}

#[tokio::test]
async fn a_site_is_crawled_within_the_paths_pages_and_cost_given() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 60, 0).await;
    let start = format!("{}/docs/", server.site);

    let (status, crawl) = server
        .post(
            "/v1/crawl",
            &key,
            json!({ "url": start, "follow": { "include": ["/docs/*"] }, "read": { "want": ["metadata"] } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{crawl}");
    assert_eq!(crawl["stopped"], "finished");
    assert_eq!(crawl["unread_links"], 0);
    let pages = crawl["pages"].as_array().unwrap();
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
    assert_eq!(pages[1]["found_on"], start);
    assert_eq!(pages[1]["content"]["metadata"]["title"]["value"], "Install");
    assert!(pages[0]["content"].get("links").is_none());
    assert_eq!(crawl["usage"]["cost"], crawl["cost"]);

    let (_, short) = server
        .post(
            "/v1/crawl",
            &key,
            json!({ "url": start, "follow": { "max_pages": 1 } }),
        )
        .await;
    assert_eq!(short["stopped"], "max_pages");
    assert_eq!(short["pages"].as_array().unwrap().len(), 1);
    assert_eq!(short["unread_links"], 3);

    let (_, listed) = server
        .post(
            "/v1/crawl",
            &key,
            json!({
                "url": format!("{}/list/1", server.site),
                "follow": { "next": "a[rel=next]" },
                "read": { "select": { "extract": { "items": { "selector": ".item", "all": true } } } }
            }),
        )
        .await;
    let pages: Vec<&Value> = listed["pages"]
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
    assert_eq!(listed["stopped"], "finished");

    let (status, refused) = server
        .post(
            "/v1/crawl",
            &key,
            json!({ "url": start, "follow": { "max_pages": 0 } }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused["errors"][0]["field"], "follow.max_pages");
}

#[tokio::test]
async fn a_watched_price_is_checked_told_once_and_forgotten_when_removed() {
    let server = Server::start(true).await;
    let key = server.key(&["read", "saved"], 60, 0).await;
    let other = server.key(&["read", "saved"], 60, 0).await;
    let watch = json!({
        "url": format!("{}/price", server.site),
        "name": "Nova",
        "read": { "select": { "extract": { "price": ".price" } } },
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
        let (status, checked) = server.post(&format!("{path}/check"), &key, json!({})).await;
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
    wordless["read"] = json!({ "select": { "extract": { "price": "title" } } });
    let (status, refused) = server.post("/v1/watches", &key, wordless).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused["errors"][0]["field"], "condition");

    let paused = server
        .call(
            Method::PUT,
            &format!("{path}/state"),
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
            "/v1/read",
            &key,
            json!({ "url": format!("{}/logo", server.site), "want": ["file"] }),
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
