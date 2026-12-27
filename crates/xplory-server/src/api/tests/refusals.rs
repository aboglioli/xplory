use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::Server;

const EVERYTHING: [&str; 7] = [
    "read", "search", "run", "render", "programs", "saved", "profile",
];

async fn refused(server: &Server, key: &str, method: Method, path: &str, body: Value) -> Value {
    let response = server
        .call(method, path, Some(key), Some(body.clone()))
        .await;
    let status = response.status();
    let problem: Value = response.json().await.unwrap();
    if status == StatusCode::UNPROCESSABLE_ENTITY {
        assert_eq!(problem["code"], "validation");
        assert_eq!(problem["retry"], "with_changes");
    }
    problem
}

#[tokio::test]
async fn a_read_that_cannot_work_is_refused_naming_exactly_what_was_sent() {
    let server = Server::start(true).await;
    let key = server.key(&EVERYTHING, 1000, 0).await;
    let mut wrong = Vec::new();
    for (options, field) in [
        (json!({ "url": 5 }), "url"),
        (json!({ "url": "ftp://example.com/" }), "url"),
        (json!({ "want": "text" }), "want"),
        (json!({ "want": ["text", "everything"] }), "want[1]"),
        (json!({ "want": ["fields"] }), "want[0]"),
        (json!({ "want": ["matches"] }), "want[0]"),
        (json!({ "want": ["captured"] }), "want[0]"),
        (json!({ "want": ["file", "screenshot"] }), "want"),
        (json!({ "via": "http" }), "via"),
        (json!({ "via": "program:" }), "via"),
        (json!({ "via": "partial", "want": ["text"] }), "want"),
        (
            json!({ "via": "partial", "want": ["metadata"], "select": { "exclude": "nav" } }),
            "select.exclude",
        ),
        (
            json!({ "via": "partial", "select": { "query": "a" } }),
            "select.query",
        ),
        (
            json!({ "via": "partial", "select": { "fields": { "a": "a" } } }),
            "select.fields",
        ),
        (json!({ "via": "fetch", "want": ["screenshot"] }), "want"),
        (json!({ "via": "fetch", "want": ["network"] }), "want"),
        (json!({ "via": "fetch", "want": ["accessibility"] }), "want"),
        (json!({ "via": "browser", "want": ["file"] }), "want"),
        (
            json!({ "via": "fetch", "page": { "wait_for": "h1" } }),
            "page.wait_for",
        ),
        (
            json!({ "via": "fetch", "page": { "actions": [{ "do": "reload" }] } }),
            "page.actions",
        ),
        (
            json!({ "via": "fetch", "page": { "viewport": { "width": 1, "height": 1 } } }),
            "page.viewport",
        ),
        (
            json!({ "via": "fetch", "page": { "profile": "shop" } }),
            "page.profile",
        ),
        (
            json!({ "via": "fetch", "page": { "block": ["image"] } }),
            "page.block",
        ),
        (
            json!({ "via": "fetch", "page": { "include_frames": true } }),
            "page.include_frames",
        ),
        (
            json!({ "via": "fetch", "page": { "capture": ["/api"] } }),
            "page.capture",
        ),
        (
            json!({ "via": "fetch", "page": { "full_page": true } }),
            "page.full_page",
        ),
        (
            json!({ "via": "fetch", "page": { "inline_screenshot": true } }),
            "page.inline_screenshot",
        ),
        (json!({ "page": { "capture": [""] } }), "page.capture"),
        (json!({ "page": { "block": ["ads"] } }), "page.block[0]"),
        (
            json!({ "page": { "viewport": { "width": 1, "height": 1, "scale": 2 } } }),
            "page.viewport.scale",
        ),
        (
            json!({ "page": { "actions": [{ "action": "reload" }] } }),
            "page.actions[0].do",
        ),
        (
            json!({ "page": { "actions": [{ "do": "reload" }, { "do": "jump" }] } }),
            "page.actions[1].do",
        ),
        (
            json!({ "page": { "actions": [{ "do": "click" }] } }),
            "page.actions[0].selector",
        ),
        (
            json!({ "page": { "actions": vec![json!({ "do": "reload" }); 51] } }),
            "page.actions",
        ),
        (json!({ "page": { "wait": "h1" } }), "page.wait"),
        (
            json!({ "request": { "headers": { "host": "a" } } }),
            "request.headers",
        ),
        (
            json!({ "request": { "headers": { "bad name": "a" } } }),
            "request.headers",
        ),
        (
            json!({ "request": { "cookies": { "a b": "a" } } }),
            "request.cookies",
        ),
        (json!({ "request": { "proxy": "home" } }), "request.proxy"),
        (json!({ "request": { "method": "POST" } }), "request.method"),
        (
            json!({ "select": { "include": "main[" } }),
            "select.include",
        ),
        (json!({ "select": { "exclude": "" } }), "select.exclude"),
        (json!({ "select": { "query": "" } }), "select.query"),
        (
            json!({ "want": ["text"], "select": { "max_chars": 0 } }),
            "select.max_chars",
        ),
        (
            json!({ "want": ["links"], "select": { "max_chars": 5 } }),
            "select.max_chars",
        ),
        (
            json!({ "want": ["links"], "select": { "offset": 5 } }),
            "select.offset",
        ),
        (
            json!({ "want": ["html"], "select": { "main_content": true } }),
            "select.main_content",
        ),
        (
            json!({ "want": ["data"], "select": { "include": "main" } }),
            "select.include",
        ),
        (
            json!({ "select": { "include": "main", "fields": { "a": "$..a" } } }),
            "select.include",
        ),
        (json!({ "select": { "fields": {} } }), "select.fields"),
        (
            json!({ "select": { "fields": { "a": 5 } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": "" } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": "b[" } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": [] } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": ["b", "c"] } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": { "selector": "b" } } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": { "selector": "b", "as": "date" } } } }),
            "select.fields.a.as",
        ),
        (
            json!({ "select": { "fields": { "a": "$..a[" } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": "$..a..b..c" } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": { "selector": "$..a", "as": "html" } } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": [{ "selector": "$..a", "fields": { "b": "h1" } }] } } }),
            "select.fields.a",
        ),
        (
            json!({ "select": { "fields": { "a": { "selector": "li", "fields": { "b": "$.[" } } } } }),
            "select.fields.a.b",
        ),
        (
            json!({ "limits": { "timeout_ms": 0 } }),
            "limits.timeout_ms",
        ),
        (json!({ "limits": { "max_bytes": 0 } }), "limits.max_bytes"),
        (json!({ "limits": { "max_cost": -1 } }), "limits.max_cost"),
        (json!({ "via": "program:p", "want": ["text"] }), "want"),
        (
            json!({ "via": "program:p", "request": { "cookies": { "a": "b" } } }),
            "request.cookies",
        ),
        (
            json!({ "via": "program:p", "page": { "full_page": true } }),
            "page.full_page",
        ),
        (
            json!({ "via": "program:p", "select": { "main_content": true } }),
            "select.main_content",
        ),
        (
            json!({ "via": "program:p", "limits": { "max_bytes": 5 } }),
            "limits.max_bytes",
        ),
    ] {
        let mut body = json!({ "url": "https://example.com/" });
        body.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        let problem = refused(&server, &key, Method::POST, "/v1/read", body.clone()).await;
        if problem["errors"][0]["field"] != field {
            wrong.push(format!("{body} should name {field}: {}", problem["detail"]));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn a_part_an_option_names_says_which_option_when_it_is_asked_for_in_want() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 60, 0).await;
    for (part, option) in [
        ("fields", "select.fields"),
        ("matches", "select.query"),
        ("captured", "page.capture"),
    ] {
        let body = json!({ "url": "https://example.com/", "want": [part] });
        let problem = refused(&server, &key, Method::POST, "/v1/read", body).await;
        assert!(
            problem["detail"].as_str().unwrap().contains(option),
            "{problem}"
        );
    }
}

#[tokio::test]
async fn every_other_request_is_refused_naming_its_field_too() {
    let server = Server::start(true).await;
    let mut capabilities = EVERYTHING.to_vec();
    capabilities.push("admin");
    let key = server.key(&capabilities, 1000, 0).await;
    let url = format!("{}/nova", server.site);
    let changes = json!({ "when": "changes" });
    let mut wrong = Vec::new();
    for (method, path, body, field) in [
        (Method::POST, "/v1/batch", json!({}), "reads"),
        (Method::POST, "/v1/batch", json!({ "reads": [] }), "reads"),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": vec![json!({ "url": url }); 21] }),
            "reads",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [], "defaults": { "select": { "one": 1 } } }),
            "defaults.select.one",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [], "limits": { "max_age_seconds": 1 } }),
            "limits.max_age_seconds",
        ),
        (
            Method::POST,
            "/v1/crawl",
            json!({ "url": "nowhere" }),
            "url",
        ),
        (
            Method::POST,
            "/v1/crawl",
            json!({ "url": url, "follow": { "depth": 1 } }),
            "follow.depth",
        ),
        (
            Method::POST,
            "/v1/crawl",
            json!({ "url": url, "follow": { "max_pages": 201 } }),
            "follow.max_pages",
        ),
        (
            Method::POST,
            "/v1/crawl",
            json!({ "url": url, "follow": { "max_depth": 11 } }),
            "follow.max_depth",
        ),
        (
            Method::POST,
            "/v1/crawl",
            json!({ "url": url, "follow": { "next": "a", "max_depth": 1 } }),
            "follow.max_depth",
        ),
        (
            Method::POST,
            "/v1/crawl",
            json!({ "url": url, "follow": { "next": "a[" } }),
            "follow.next",
        ),
        (
            Method::POST,
            "/v1/crawl",
            json!({ "url": url, "limits": { "max_seconds": 0 } }),
            "limits.max_seconds",
        ),
        (
            Method::POST,
            "/v1/crawl",
            json!({ "url": url, "read": { "via": "partial", "want": ["metadata"] } }),
            "read.via",
        ),
        (
            Method::POST,
            "/v1/crawl",
            json!({ "url": url, "read": { "via": "program:p" } }),
            "read.via",
        ),
        (
            Method::POST,
            "/v1/crawl",
            json!({ "url": url, "read": { "via": "fetch", "page": { "wait_for": "a" } } }),
            "read.page.wait_for",
        ),
        (
            Method::POST,
            "/v1/crawl",
            json!({ "url": url, "read": { "select": { "fields": { "a": "b[" } } } }),
            "read.select.fields.a",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url }),
            "condition",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": { "when": "falls_below" } }),
            "condition.value",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": { "when": "moves_by", "percent": 0 } }),
            "condition",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": { "when": "appears", "text": " " } }),
            "condition",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": { "when": "falls_below", "value": 5 }, "read": { "select": { "fields": { "a": "h1", "b": "$..price" } } } }),
            "condition",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "every_minutes": 1 }),
            "every_minutes",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "want": ["text", "links"] } }),
            "read.want",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "want": ["http"] } }),
            "read.want",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "want": ["text"], "select": { "query": "a" } } }),
            "read.want",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "select": { "query": "a", "fields": { "a": "b" } } } }),
            "read.select",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "page": { "full_page": true } } }),
            "read.page.full_page",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "page": { "capture": ["/a"] } } }),
            "read.page.capture",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "select": { "fields": { "a": "$[" } } } }),
            "read.select.fields.a",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "via": "program:p", "want": ["text"] } }),
            "read.want",
        ),
        (Method::POST, "/v1/search", json!({}), "query"),
        (Method::POST, "/v1/search", json!({ "query": " " }), "query"),
        (
            Method::POST,
            "/v1/search",
            json!({ "query": "a", "limit": 0 }),
            "limit",
        ),
        (
            Method::POST,
            "/v1/search",
            json!({ "query": "a", "freshness": "hour" }),
            "freshness",
        ),
        (
            Method::POST,
            "/v1/search",
            json!({ "query": "a", "language": "spanish!" }),
            "language",
        ),
        (
            Method::POST,
            "/v1/search",
            json!({ "query": "a", "site": "a b" }),
            "site",
        ),
        (Method::POST, "/v1/run", json!({}), "source"),
        (
            Method::POST,
            "/v1/run",
            json!({ "source": "() => 1", "program": "p" }),
            "source",
        ),
        (
            Method::POST,
            "/v1/run",
            json!({ "source": "() => 1", "timeout_ms": 0 }),
            "timeout_ms",
        ),
        (
            Method::POST,
            "/v1/run",
            json!({ "source": "() => 1", "code": 1 }),
            "code",
        ),
        (
            Method::PUT,
            "/v1/programs/Bad%20Name",
            json!({ "source": "() => 1", "description": "a" }),
            "name",
        ),
        (
            Method::PUT,
            "/v1/programs/good",
            json!({ "source": "", "description": "a" }),
            "source",
        ),
        (
            Method::PUT,
            "/v1/profiles/good",
            json!([{ "name": "", "value": "a", "domain": "a" }]),
            "cookies",
        ),
        (
            Method::POST,
            "/v1/keys",
            json!({ "name": "a", "capabilities": [] }),
            "capabilities",
        ),
        (
            Method::POST,
            "/v1/keys",
            json!({ "name": "A b", "capabilities": ["read"] }),
            "name",
        ),
        (
            Method::POST,
            "/v1/keys",
            json!({ "name": "a", "capabilities": ["read"], "expires_at": "soon" }),
            "expires_at",
        ),
        (
            Method::POST,
            "/v1/sessions",
            json!({ "viewport": { "width": 5 } }),
            "viewport.height",
        ),
        (
            Method::POST,
            "/v1/sessions/x",
            json!({ "step": "goto" }),
            "step",
        ),
        (
            Method::POST,
            "/v1/sessions/x",
            json!({ "steps": [{ "do": "goto" }] }),
            "steps[0].url",
        ),
        (
            Method::POST,
            "/v1/sessions/x",
            json!({ "steps": [{ "do": "find", "text": "a", "deep": true }] }),
            "steps[0]",
        ),
        (
            Method::POST,
            "/v1/sessions/x",
            json!({ "steps": [{ "do": "goto", "url": "x" }] }),
            "steps[0].url",
        ),
        (
            Method::POST,
            "/v1/sessions/x",
            json!({ "steps": vec![json!({ "do": "reload" }); 51] }),
            "steps",
        ),
        (
            Method::POST,
            "/v1/sessions/x",
            json!({ "want": ["file"] }),
            "want",
        ),
        (
            Method::POST,
            "/v1/sessions/x",
            json!({ "page": { "wait_for": "a" } }),
            "page.wait_for",
        ),
        (
            Method::POST,
            "/v1/sessions/x",
            json!({ "select": { "main_content": true, "fields": { "a": "a" } } }),
            "select.main_content",
        ),
    ] {
        let problem = refused(&server, &key, method.clone(), path, body.clone()).await;
        if problem["errors"][0]["field"] != field {
            wrong.push(format!(
                "{path} {body} should name {field}: {}",
                problem["detail"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn each_capability_opens_its_own_part_of_the_api() {
    let server = Server::start(true).await;
    let url = format!("{}/nova", server.site);
    for (needed, method, path, body) in [
        ("read", Method::POST, "/v1/read", json!({ "url": url })),
        (
            "search",
            Method::POST,
            "/v1/search",
            json!({ "query": "a" }),
        ),
        (
            "run",
            Method::POST,
            "/v1/run",
            json!({ "source": "() => 1" }),
        ),
        (
            "programs",
            Method::PUT,
            "/v1/programs/p",
            json!({ "source": "() => 1", "description": "a" }),
        ),
        ("render", Method::POST, "/v1/sessions", json!({})),
        (
            "saved",
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": { "when": "changes" } }),
        ),
        (
            "admin",
            Method::POST,
            "/v1/keys",
            json!({ "name": "a", "capabilities": ["read"] }),
        ),
    ] {
        let others: Vec<&str> = EVERYTHING
            .into_iter()
            .chain(["admin"])
            .filter(|capability| *capability != needed)
            .filter(|capability| needed == "admin" || *capability != "admin")
            .collect();
        let without = server.key(&others, 60, 0).await;
        let response = server
            .call(method.clone(), path, Some(&without), Some(body.clone()))
            .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{needed} {path}");
        let problem: Value = response.json().await.unwrap();
        assert!(
            problem["detail"].as_str().unwrap().contains(needed),
            "{problem}"
        );
        assert_eq!(problem["retry"], "never");
    }
}
