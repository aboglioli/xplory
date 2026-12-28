use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use xplory::SearchSettings;
use xplory::access::contract::Cost;

use super::Server;

#[tokio::test]
async fn a_batch_answers_in_order_and_a_group_replaces_the_default_group_whole() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 60, 0).await;
    let page = |path: &str| format!("{}{path}", server.site);
    let (status, batch) = server
        .post(
            "/v1/batch",
            &key,
            json!({
                "defaults": { "select": { "metadata": true, "fields": { "title": "h1", "price": "$..price" } } },
                "reads": [
                    { "key": "shop", "url": page("/shop/headphones") },
                    { "key": "own", "url": page("/nova"), "select": { "metadata": true, "fields": { "links": ["a@href"] } } },
                    { "key": "json", "url": page("/api/items"), "select": { "fields": { "total": "$.total" } } },
                    { "key": "wrong", "url": page("/nova"), "select": { "fields": { "a": { "selector": "b", "at": 1 } } } },
                    { "url": page("/nova"), "page": { "render": false, "wait_for": "h1" } },
                    {},
                ],
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let reads = batch["reads"].as_array().unwrap();
    assert_eq!(reads[0]["key"], "shop");
    assert_eq!(
        reads[0]["content"]["fields"],
        json!({ "title": "Nova X", "price": "1.234,56" })
    );
    assert_eq!(reads[1]["content"]["metadata"]["title"], "Nova headphones");
    assert_eq!(
        reads[1]["content"]["fields"],
        json!({ "links": [page("/specs")] })
    );
    assert_eq!(reads[2]["content"], json!({ "fields": { "total": 2 } }));
    for (index, place) in [(3, "select.fields.a"), (4, "page.wait_for"), (5, "url")] {
        assert_eq!(reads[index]["ok"], false);
        assert_eq!(reads[index]["failure"]["code"], "validation");
        let detail = reads[index]["failure"]["detail"].as_str().unwrap();
        assert!(detail.contains(place), "{detail}");
        assert_eq!(reads[index]["cost"], 0);
    }
    assert!(reads[5].get("url").is_none());
}

#[tokio::test]
async fn a_crawl_stops_where_it_is_told_and_keeps_going_past_a_page_that_fails() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 60, 0).await;
    let start = format!("{}/docs/", server.site);
    let crawl = async |follow: Value, limits: Value| {
        let body = json!({ "reads": [{ "url": start, "select": { "links": true } }], "follow": follow, "limits": limits });
        server.post("/v1/batch", &key, body).await.1
    };
    let shallow = crawl(json!({ "max_depth": 0 }), json!({})).await;
    assert_eq!(shallow["reads"].as_array().unwrap().len(), 1);
    assert_eq!(shallow["follow"]["stopped"], "finished");
    let excluded = crawl(
        json!({ "exclude_paths": ["/docs/install", "/nova"] }),
        json!({}),
    )
    .await;
    assert_eq!(excluded["reads"].as_array().unwrap().len(), 2, "{excluded}");
    let broke = crawl(json!(true), json!({ "max_cost": 1 })).await;
    assert!(["max_cost", "finished"].contains(&broke["follow"]["stopped"].as_str().unwrap()));
    let whole = crawl(json!(true), json!({})).await;
    let failed: Vec<&Value> = whole["reads"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|page| page["ok"] == false)
        .map(|page| &page["failure"]["code"])
        .collect();
    assert!(!failed.is_empty() && failed.iter().all(|code| *code == "http_error"));
}

#[tokio::test]
async fn a_watch_follows_one_thing_whatever_it_is() {
    let server = Server::start(true).await;
    let key = server
        .key(&["read", "saved", "run", "programs"], 120, 0)
        .await;
    let page = |path: &str| format!("{}{path}", server.site);
    let saved = server
        .call(
            Method::PUT,
            "/v1/programs/count",
            Some(&key),
            Some(json!({ "source": "async (xplory, input) => 7", "description": "seven" })),
        )
        .await;
    assert_eq!(saved.status(), StatusCode::OK);
    let mut paths = Vec::new();
    for (url, read, condition, number) in [
        (page("/nova"), json!({}), json!({ "when": "changes" }), None),
        (
            page("/nova"),
            json!({ "select": { "metadata": true } }),
            json!({ "when": "changes" }),
            None,
        ),
        (
            page("/nova"),
            json!({ "select": { "links": true } }),
            json!({ "when": "changes" }),
            None,
        ),
        (
            page("/nova"),
            json!({ "select": { "matches": { "query": "thirty hours" } } }),
            json!({ "when": "disappears", "text": "thirty" }),
            None,
        ),
        (
            page("/nova"),
            json!({ "select": { "fields": { "price": "$..price" } } }),
            json!({ "when": "rises_above", "value": 500.0 }),
            Some(120.0),
        ),
        (
            page("/api/items"),
            json!({ "select": { "fields": { "total": "$.total" } } }),
            json!({ "when": "moves_by", "percent": 10.0 }),
            Some(2.0),
        ),
    ] {
        let body = json!({ "url": url, "read": read, "condition": condition });
        let (status, watch) = server.post("/v1/watches", &key, body).await;
        assert_eq!(status, StatusCode::CREATED, "{read} {watch}");
        assert_eq!(watch["last_number"].as_f64(), number, "{read} {watch}");
        assert_eq!(watch["condition"], condition);
        assert!(!watch["last_seen"].as_str().unwrap().contains("sources"));
        paths.push(format!("/v1/watches/{}", watch["id"].as_str().unwrap()));
    }
    for path in &paths {
        let (_, checked) = server
            .post(&format!("{path}/checks"), &key, json!({}))
            .await;
        assert_eq!(checked["failures"], 0, "{checked}");
        let (_, checks) = server.get(&format!("{path}/checks"), &key).await;
        assert_eq!(checks["items"][0]["result"], "same", "{checks}");
        let read = checks["items"][0]["read_id"].as_str().unwrap();
        assert_eq!(
            server.get(&format!("/v1/reads/{read}"), &key).await.0,
            StatusCode::OK
        );
    }
    let (status, ran) = server
        .post(
            "/v1/watches",
            &key,
            json!({
                "run": { "program": "count", "input": { "token": "private-token" } },
                "condition": { "when": "falls_below", "value": 5.0 }
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{ran}");
    assert_eq!(ran["run"], json!({ "program": "count" }));
    assert_eq!(
        (&ran["name"], &ran["last_number"]),
        (&json!("count"), &json!(7.0))
    );
    assert!(ran.get("url").is_none() && ran.get("read").is_none());
    paths.push(format!("/v1/watches/{}", ran["id"].as_str().unwrap()));
    let (_, checked) = server
        .post(
            &format!("{}/checks", paths.last().unwrap()),
            &key,
            json!({}),
        )
        .await;
    assert_eq!(checked["failures"], 0, "{checked}");
    let (_, listed) = server.get("/v1/watches", &key).await;
    assert!(!listed.to_string().contains("private-token"));
    assert_eq!(listed["items"].as_array().unwrap().len(), paths.len());
}

#[tokio::test]
async fn a_watch_never_answers_the_secrets_it_reads_with() {
    let server = Server::start(true).await;
    let key = server.key(&["read", "saved"], 120, 0).await;
    let (status, created) = server
        .post(
            "/v1/watches",
            &key,
            json!({
                "url": format!("{}/nova", server.site),
                "read": {
                    "request": { "headers": { "x-token": "secret-header" }, "cookies": { "sid": "secret-cookie" } },
                    "scope": { "include": "h1" },
                    "select": { "text": { "max_chars": 50 } }
                },
                "condition": { "when": "changes" }
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        created["read"],
        json!({
            "request": { "headers": { "x-token": "redacted" }, "cookies": { "sid": "redacted" } },
            "scope": { "include": "h1" },
            "select": { "text": { "max_chars": 50 } }
        })
    );
    let path = format!("/v1/watches/{}", created["id"].as_str().unwrap());
    for path in [path.as_str(), "/v1/watches"] {
        let (_, answered) = server.get(path, &key).await;
        assert!(!answered.to_string().contains("secret-"), "{answered}");
    }
    let (_, checked) = server
        .post(&format!("{path}/checks"), &key, json!({}))
        .await;
    assert_eq!(checked["failures"], 0, "{checked}");
}

#[tokio::test]
async fn a_crawl_that_asks_only_for_http_facts_or_files_still_follows_links() {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 120, 0).await;
    for part in ["http", "file"] {
        let (status, crawl) = server
            .post(
                "/v1/batch",
                &key,
                json!({
                    "reads": [{ "url": format!("{}/docs/", server.site), "select": { part: true } }],
                    "follow": { "include_paths": ["/docs/*"] }
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{crawl}");
        let pages = crawl["reads"].as_array().unwrap();
        assert_eq!(pages.len(), 4, "{part} {crawl}");
        assert!(pages[0]["content"][part].is_object());
    }
}

#[tokio::test]
async fn a_search_answers_what_the_engine_found_and_leaves_out_what_it_does_not_know() {
    let server = Server::start_shaped(true, |settings, site| {
        settings.search = Some(SearchSettings {
            searxng_address: site.to_owned(),
            timeout: Duration::from_secs(5),
            cost: Cost::new(2),
            default_limit: 10,
        });
    })
    .await;
    let key = server.key(&["search", "run"], 60, 0).await;
    let (status, found) = server
        .post(
            "/v1/search",
            &key,
            json!({ "query": "nova", "limit": 5, "language": "es", "freshness": "week", "site": "a.example" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        found["results"],
        json!([
            { "url": "https://a.example/", "title": "A", "snippet": "nova site:a.example", "source": "brave", "published_at": "2026-01-01" },
            { "url": "https://b.example/", "title": "week", "snippet": "" },
        ])
    );
    assert_eq!(
        (&found["provider"], &found["cost"]),
        (&json!("searxng"), &json!(2))
    );
    let (_, one) = server
        .post("/v1/search", &key, json!({ "query": "nova", "limit": 1 }))
        .await;
    assert_eq!(one["results"].as_array().unwrap().len(), 1);
    let (_, none) = server
        .post("/v1/search", &key, json!({ "query": "nothing" }))
        .await;
    assert_eq!(none["results"], json!([]));
    let (_, run) = server
        .post(
            "/v1/run",
            &key,
            json!({ "source": "async (xplory, input) => (await xplory.search(input, { limit: 1 })).results[0].source", "input": "nova" }),
        )
        .await;
    assert_eq!(run["value"], "brave", "{run}");
}

#[tokio::test]
async fn a_script_gets_the_same_reads_and_the_same_refusals() {
    let server = Server::start(true).await;
    let key = server.key(&["read", "run"], 60, 0).await;
    let source = r#"async (xplory, input) => {
      const read = await xplory.read(input + '/shop/headphones', { select: { metadata: true, fields: { price: { selector: '$..price', as: 'number' } } } });
      const refusals = [];
      for (const options of [{ page: { render: false, wait_for: 'h1' } }, { want: ['text'] }, { select: { one: 1 } }]) {
        try { await xplory.read(input + '/nova', options); } catch (error) { refusals.push(error.message.split(' ').slice(0, 2).join(' ')); }
      }
      return { title: read.content.metadata.title, source: read.content.metadata.sources.title, price: read.content.fields.price, refusals };
    }"#;
    let (_, run) = server
        .post(
            "/v1/run",
            &key,
            json!({ "source": source, "input": server.site }),
        )
        .await;
    assert_eq!(
        run["value"],
        json!({
            "title": "Auriculares Nova",
            "source": "open_graph",
            "price": 1234.56,
            "refusals": ["validation: page.wait_for", "validation: want:", "validation: select.one:"],
        }),
        "{run}"
    );
    for (source, value) in [
        ("() => null", json!(null)),
        ("() => undefined", json!(null)),
        ("() => [1, { a: 'b' }]", json!([1, { "a": "b" }])),
    ] {
        let (_, run) = server
            .post("/v1/run", &key, json!({ "source": source }))
            .await;
        assert_eq!(run["ok"], true);
        assert_eq!(run.get("value"), Some(&value), "{source}");
        assert!(run.get("failure").is_none() && run.get("program").is_none());
    }
    let (_, failed) = server
        .post(
            "/v1/run",
            &key,
            json!({ "source": "() => { while (true) {} }", "timeout_ms": 200 }),
        )
        .await;
    assert_eq!(
        (&failed["ok"], &failed["failure"]["code"]),
        (&json!(false), &json!("timeout"))
    );
    assert!(failed.get("value").is_none());
}
