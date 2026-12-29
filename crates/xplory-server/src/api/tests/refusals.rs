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
        (json!({ "want": ["text"] }), "want"),
        (json!({ "via": "browser" }), "via"),
        (json!({ "include": "main" }), "include"),
        (json!({ "select": "text" }), "select"),
        (json!({ "scope": ["main"] }), "scope"),
        (json!({ "page": null }), "page"),
        (json!({ "select": { "matches": ["a"] } }), "select.matches"),
        (json!({ "select": ["text"] }), "select"),
        (
            json!({ "select": { "everything": true } }),
            "select.everything",
        ),
        (json!({ "select": { "program": true } }), "select.program"),
        (json!({ "select": { "captured": true } }), "select.captured"),
        (
            json!({ "select": { "metadata": false } }),
            "select.metadata",
        ),
        (json!({ "select": { "text": false } }), "select.text"),
        (json!({ "select": { "text": null } }), "select.text"),
        (json!({ "select": { "text": {} } }), "select.text"),
        (
            json!({ "select": { "text": { "offset": 0 } } }),
            "select.text",
        ),
        (
            json!({ "select": { "screenshot": { "inline": false } } }),
            "select.screenshot",
        ),
        (json!({ "page": { "wait_for": "[" } }), "page.wait_for"),
        (
            json!({ "select": { "text": { "main_content": false } } }),
            "select.text",
        ),
        (
            json!({ "select": { "links": { "limit": 5 } } }),
            "select.links.limit",
        ),
        (json!({ "select": { "fields": true } }), "select.fields"),
        (json!({ "select": { "matches": true } }), "select.matches"),
        (
            json!({ "select": { "matches": { "limit": 1 } } }),
            "select.matches.query",
        ),
        (
            json!({ "select": { "file": true, "screenshot": true } }),
            "select.file",
        ),
        (json!({ "page": { "render": "auto" } }), "page.render"),
        (json!({ "page": { "render": null } }), "page.render"),
        (
            json!({ "page": { "render": false }, "select": { "screenshot": true } }),
            "select.screenshot",
        ),
        (
            json!({ "page": { "render": false }, "select": { "network": true } }),
            "select.network",
        ),
        (
            json!({ "page": { "render": false }, "select": { "accessibility": true } }),
            "select.accessibility",
        ),
        (
            json!({ "page": { "render": true }, "select": { "file": true } }),
            "select.file",
        ),
        (
            json!({ "page": { "render": false, "wait_for": "h1" } }),
            "page.wait_for",
        ),
        (
            json!({ "page": { "render": false, "actions": [{ "do": "reload" }] } }),
            "page.actions",
        ),
        (
            json!({ "page": { "render": false, "viewport": { "width": 1, "height": 1 } } }),
            "page.viewport",
        ),
        (
            json!({ "page": { "render": false, "profile": "shop" } }),
            "page.profile",
        ),
        (
            json!({ "page": { "render": false, "block": ["image"] } }),
            "page.block",
        ),
        (
            json!({ "page": { "render": false, "include_frames": true } }),
            "page.include_frames",
        ),
        (json!({ "page": { "capture": ["/api"] } }), "page.capture"),
        (json!({ "page": { "full_page": true } }), "page.full_page"),
        (json!({ "page": { "wait_for": " " } }), "page.wait_for"),
        (
            json!({ "page": { "actions": [{ "do": "wait", "milliseconds": 1 }, { "do": "wait", "milliseconds": 0 }] } }),
            "page.actions[1].milliseconds",
        ),
        (
            json!({ "page": { "actions": [{ "do": "click", "selector": " " }] } }),
            "page.actions[0].selector",
        ),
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
        (json!({ "scope": "main" }), "scope"),
        (json!({ "scope": { "include": "main[" } }), "scope.include"),
        (json!({ "scope": { "exclude": "" } }), "scope.exclude"),
        (
            json!({ "scope": { "main_content": true } }),
            "scope.main_content",
        ),
        (
            json!({ "scope": { "exclude": "nav" }, "select": { "metadata": true } }),
            "scope",
        ),
        (
            json!({ "scope": { "include": "main" }, "select": { "data": true } }),
            "scope",
        ),
        (
            json!({ "scope": { "include": "main" }, "select": { "fields": { "a": "$..a" } } }),
            "scope",
        ),
        (
            json!({ "select": { "matches": { "query": "" } } }),
            "select.matches.query",
        ),
        (
            json!({ "select": { "matches": { "query": { "a": " " } } } }),
            "select.matches.query.a",
        ),
        (
            json!({ "select": { "matches": { "query": "a", "limit": 6 } } }),
            "select.matches.limit",
        ),
        (
            json!({ "select": { "matches": { "query": "a", "max_chars": 601 } } }),
            "select.matches.max_chars",
        ),
        (
            json!({ "select": { "text": { "max_chars": 0 } } }),
            "select.text.max_chars",
        ),
        (
            json!({ "select": { "text": { "length": 5 } } }),
            "select.text.length",
        ),
        (
            json!({ "select": { "html": { "main_content": true } } }),
            "select.html.main_content",
        ),
        (
            json!({ "select": { "network": { "url_contains": [""] } } }),
            "select.network.url_contains[0]",
        ),
        (
            json!({ "select": { "network": { "body": true } } }),
            "select.network.body",
        ),
        (
            json!({ "select": { "network": { "url_contains": ["/api"], "body": { "fields": { "a": "h1" } } } } }),
            "select.network.body.fields",
        ),
        (
            json!({ "select": { "screenshot": { "quality": 5 } } }),
            "select.screenshot.quality",
        ),
        (
            json!({ "select": { "fields": { "a": { "selector": "li", "exclude": "b[" } } } }),
            "select.fields.a",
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
    ] {
        let mut body = json!({ "url": "https://example.com/" });
        body.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        let problem = refused(&server, &key, Method::POST, "/v1/reads", body.clone()).await;
        if problem["errors"][0]["field"] != field {
            wrong.push(format!("{body} should name {field}: {}", problem["detail"]));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn every_other_request_is_refused_naming_its_field_too() {
    let server = Server::start(true).await;
    let key = server.key(&EVERYTHING, 1000, 0).await;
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
            "/v1/batch",
            json!({ "reads": [], "defaults": { "scope": ["main"] } }),
            "defaults.scope",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url }, { "url": url }], "follow": true }),
            "reads",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url }], "follow": false }),
            "follow",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url }], "follow": {} }),
            "follow",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url }], "follow": [3] }),
            "follow",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": "nowhere" }], "follow": true }),
            "reads[0].url",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url }], "follow": { "depth": 1 } }),
            "follow.depth",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url }], "follow": { "max_pages": 201 } }),
            "follow.max_pages",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url }], "follow": { "max_depth": 11 } }),
            "follow.max_depth",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url }], "follow": { "next": "a", "max_depth": 1 } }),
            "follow.max_depth",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url }], "follow": { "next": "a[" } }),
            "follow.next",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url }], "limits": { "max_seconds": 0 } }),
            "limits.max_seconds",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url, "select": { "file": true }, "page": { "render": true } }], "follow": true }),
            "reads[0].select.file",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url, "via": "browser" }], "follow": true }),
            "reads[0].via",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url, "page": { "render": false, "wait_for": "a" } }], "follow": true }),
            "reads[0].page.wait_for",
        ),
        (
            Method::POST,
            "/v1/batch",
            json!({ "reads": [{ "url": url, "select": { "fields": { "a": "b[" } } }], "follow": true }),
            "reads[0].select.fields.a",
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
            json!({ "url": url, "condition": changes, "read": { "select": { "text": true, "links": true } } }),
            "read.select",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "select": { "http": true } } }),
            "read.select",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "select": { "matches": { "query": "a" }, "fields": { "a": "b" } } } }),
            "read.select",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "select": { "screenshot": { "full_page": true } } } }),
            "read.select",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "limits": { "max_age_seconds": 5 } } }),
            "read.limits.max_age_seconds",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "condition": changes }),
            "url",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "condition": changes, "read": { "select": { "text": true } } }),
            "url",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "run": { "program": "p" } }),
            "run",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "condition": changes, "read": {}, "run": { "program": "p" } }),
            "run",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "condition": changes, "run": {} }),
            "run.program",
        ),
        (
            Method::POST,
            "/v1/watches",
            json!({ "url": url, "condition": changes, "read": { "select": { "fields": { "a": "$[" } } } }),
            "read.select.fields.a",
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
            Method::PATCH,
            "/v1/watches/x",
            json!({ "state": "asleep" }),
            "state",
        ),
        (
            Method::PATCH,
            "/v1/watches/x",
            json!({ "name": "other" }),
            "name",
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
            "steps[0].deep",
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
            json!({ "steps": [{ "do": "reload" }, { "do": "click", "selector": "" }] }),
            "steps[1].selector",
        ),
        (
            Method::POST,
            "/v1/sessions/x",
            json!({ "steps": [{ "do": "reload" }, { "do": "wait_for", "selector": "div:foo((" }] }),
            "steps[1].selector",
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
            json!({ "select": { "file": true } }),
            "select.file",
        ),
        (
            Method::POST,
            "/v1/sessions/x",
            json!({ "page": { "wait_for": "a" } }),
            "page",
        ),
        (
            Method::POST,
            "/v1/sessions/x",
            json!({ "select": { "screenshot": { "inline": true } } }),
            "select.screenshot.inline",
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
        ("read", Method::POST, "/v1/reads", json!({ "url": url })),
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
    ] {
        let others: Vec<&str> = EVERYTHING
            .into_iter()
            .filter(|capability| *capability != needed)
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

#[tokio::test]
async fn a_refusal_says_its_reason_in_a_word_a_program_can_read() {
    let server = Server::start(true).await;
    let key = server.key(&EVERYTHING, 60, 0).await;
    let url = "https://example.com/";
    for (path, body, reason, conflicts_with) in [
        ("/v1/reads", json!({}), "missing", None),
        (
            "/v1/reads",
            json!({ "url": url, "wants": 1 }),
            "unknown",
            None,
        ),
        ("/v1/reads", json!({ "url": 5 }), "invalid", None),
        (
            "/v1/reads",
            json!({ "url": url, "page": { "render": false, "wait_for": "a" } }),
            "conflict",
            Some("page.render"),
        ),
        (
            "/v1/reads",
            json!({ "url": url, "page": { "wait_for": "a" }, "select": { "file": true } }),
            "conflict",
            Some("page.wait_for"),
        ),
        (
            "/v1/batch",
            json!({ "reads": [{ "url": url, "page": { "render": false, "wait_for": "a" } }], "follow": true }),
            "conflict",
            Some("reads[0].page.render"),
        ),
        (
            "/v1/batch",
            json!({ "reads": [{ "url": url }], "follow": { "next": "a", "max_depth": 1 } }),
            "conflict",
            Some("follow.next"),
        ),
        (
            "/v1/run",
            json!({ "source": "() => 1", "program": "p" }),
            "conflict",
            Some("program"),
        ),
    ] {
        let problem = refused(&server, &key, Method::POST, path, body.clone()).await;
        let error = &problem["errors"][0];
        assert_eq!(error["reason"], reason, "{body} {problem}");
        assert_eq!(
            error.get("conflicts_with").and_then(Value::as_str),
            conflicts_with,
            "{body} {problem}"
        );
    }
}
