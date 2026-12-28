use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::Server;

async fn reader() -> (Server, String) {
    let server = Server::start(true).await;
    let key = server.key(&["read"], 600, 0).await;
    (server, key)
}

impl Server {
    async fn read(&self, key: &str, path: &str, options: Value) -> Value {
        let mut body = json!({ "url": format!("{}{path}", self.site) });
        body.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        let (status, read) = self.post("/v1/reads", key, body).await;
        assert_eq!(status, StatusCode::OK, "{read}");
        read
    }
}

fn parts(read: &Value) -> Vec<&str> {
    let mut parts: Vec<&str> = read["content"]
        .as_object()
        .unwrap_or_else(|| panic!("{read}"))
        .keys()
        .map(String::as_str)
        .collect();
    parts.sort_unstable();
    parts
}

#[tokio::test]
async fn every_part_an_http_read_can_answer_comes_back_alone_and_in_its_shape() {
    let (server, key) = reader().await;
    for part in [
        "metadata", "text", "markdown", "html", "links", "data", "assets", "http", "file",
    ] {
        let read = server
            .read(
                &key,
                "/shop/headphones",
                json!({ "select": { part: true } }),
            )
            .await;
        assert_eq!(read["ok"], true, "{part} {read}");
        assert_eq!(parts(&read), [part]);
    }
    let read = server
        .read(
            &key,
            "/shop/headphones",
            json!({ "select": { "metadata": true, "text": true, "markdown": true, "html": true, "links": true, "data": true, "assets": true, "http": true } }),
        )
        .await;
    let content = &read["content"];
    let address = |path: &str| format!("{}{path}", server.site);
    assert_eq!(content["metadata"]["title"], "Auriculares Nova");
    assert_eq!(content["metadata"]["description"], "Los mejores");
    assert_eq!(content["metadata"]["language"], "es");
    assert_eq!(content["metadata"]["image"], address("/shop/nova.png"));
    assert_eq!(
        content["metadata"]["canonical"],
        address("/shop/headphones")
    );
    assert_eq!(content["metadata"]["sources"]["title"], "open_graph");
    assert_eq!(content["metadata"]["sources"]["description"], "twitter");
    assert!(content["metadata"].get("author").is_none());
    assert!(content["metadata"]["sources"].get("author").is_none());
    assert!(content["text"].as_str().unwrap().contains("Nova X"));
    assert!(
        content["markdown"]
            .as_str()
            .unwrap()
            .contains("# Nova **X**")
    );
    assert!(content["html"].as_str().unwrap().contains("data-cents"));
    assert_eq!(
        content["data"]["linked_data"][0]["@graph"][1]["name"],
        "Nova X"
    );
    assert_eq!(content["assets"].as_array().unwrap().len(), 2);
    let http = content["http"].as_object().unwrap();
    assert_eq!(http["redirects"], 0);
    assert!(!http.contains_key("status") && !http.contains_key("final_url"));
}

#[tokio::test]
async fn an_answer_never_holds_a_null_outside_fields() {
    fn nulls(value: &Value, path: String, found: &mut Vec<String>) {
        match value {
            Value::Null => found.push(path),
            Value::Object(fields) => fields
                .iter()
                .for_each(|(name, value)| nulls(value, format!("{path}.{name}"), found)),
            Value::Array(items) => items
                .iter()
                .for_each(|value| nulls(value, format!("{path}[]"), found)),
            _ => {}
        }
    }
    let (server, key) = reader().await;
    let mut found = Vec::new();
    for (path, options) in [
        ("/nova", json!({})),
        ("/nothing", json!({})),
        (
            "/nova",
            json!({ "select": { "metadata": true, "links": true, "http": true } }),
        ),
        (
            "/notes.txt",
            json!({ "select": { "metadata": true, "text": true } }),
        ),
        (
            "/nova",
            json!({ "select": { "fields": { "none": ".none" } } }),
        ),
    ] {
        nulls(
            &server.read(&key, path, options).await,
            String::new(),
            &mut found,
        );
    }
    nulls(
        &server.get("/v1/reads", &key).await.1,
        String::new(),
        &mut found,
    );
    nulls(
        &server.get("/v1/capabilities", &key).await.1,
        String::new(),
        &mut found,
    );
    assert_eq!(found, [".content.fields.none"]);
}

#[tokio::test]
async fn fields_mix_selectors_and_paths_in_every_shape() {
    let (server, key) = reader().await;
    let read = server
        .read(
            &key,
            "/shop/headphones",
            json!({ "scope": { "exclude": ".ad" }, "select": { "fields": {
                "title": "h1",
                "plain": { "selector": "h1", "exclude": "b" },
                "cents": { "selector": ".price@data-cents", "as": "number" },
                "price": { "selector": ".price", "as": "number" },
                "markup": { "selector": "h1", "as": "html" },
                "words": { "selector": "h1", "as": "markdown" },
                "stores": ["li a"],
                "offers": [{ "selector": "li.offer", "fields": {
                    "id": "@data-id", "all": ":scope", "url": "a@href", "price": { "selector": "i", "as": "number" }
                } }],
                "name": "$..[?@['@type'] == 'Product'].name",
                "prices": [{ "selector": "$..price", "as": "number" }],
                "sellers": [{ "selector": "$..offers[*]", "fields": { "name": "$.seller.name", "raw": "$.price" } }],
                "social": "$.open_graph.title",
                "units": { "selector": "script#state", "fields": { "left": "$.stock.units" } },
                "missing": ".none",
                "absent": ["$..colour"]
            } } }),
        )
        .await;
    assert_eq!(
        read["content"]["fields"],
        json!({
            "title": "Nova X",
            "plain": "Nova",
            "cents": 123456,
            "price": 1234.56,
            "markup": "<h1>Nova <b>X</b></h1>",
            "words": "# Nova **X**",
            "stores": ["Store A", "Store B"],
            "offers": [
                { "id": "1", "all": "Store A90", "url": format!("{}/shop/a", server.site), "price": 90 },
                { "id": "2", "all": "Store Bsold out", "url": format!("{}/shop/b", server.site), "price": null },
            ],
            "name": "Nova X",
            "prices": [1234.56, 99],
            "sellers": [{ "name": "A", "raw": "1.234,56" }, { "name": "B", "raw": 99 }],
            "social": "Auriculares Nova",
            "units": { "left": 3 },
            "missing": null,
            "absent": [],
        }),
        "{read}"
    );
    assert_eq!(
        read["notes"],
        json!([
            { "option": "select.fields.absent", "code": "no_match" },
            { "option": "select.fields.missing", "code": "no_match" },
            { "option": "select.fields.offers.price", "code": "not_a_number" },
        ])
    );
}

#[tokio::test]
async fn an_address_that_answers_json_is_read_with_paths() {
    let (server, key) = reader().await;
    let read = server
        .read(
            &key,
            "/api/items",
            json!({ "select": { "data": true, "fields": {
                "ids": ["$.items[*].id"],
                "second": "$.items[1]",
                "items": [{ "selector": "$.items[*]", "fields": { "name": "$.name" } }],
                "total": "$.total",
                "title": "h1"
            } } }),
        )
        .await;
    assert_eq!(
        read["content"]["fields"],
        json!({
            "ids": [1, 2],
            "second": { "id": 2, "name": "Two" },
            "items": [{ "name": "One" }, { "name": "Two" }],
            "total": 2,
            "title": null,
        })
    );
    assert_eq!(
        read["notes"],
        json!([{ "option": "select.fields.title", "code": "not_markup" }])
    );
    assert_eq!(read["content"]["data"]["linked_data"][0]["total"], 2);
}

#[tokio::test]
async fn a_selection_bounds_searches_and_pages_the_text() {
    let (server, key) = reader().await;
    let read = server
        .read(
            &key,
            "/shop/headphones",
            json!({ "scope": { "include": "ul", "exclude": "[data-id='2']" }, "select": { "text": true, "links": true } }),
        )
        .await;
    let text = read["content"]["text"].as_str().unwrap();
    assert!(text.contains("Store A") && !text.contains("Store B") && !text.contains("Home"));
    assert_eq!(read["content"]["links"].as_array().unwrap().len(), 1);

    let read = server
        .read(
            &key,
            "/nova",
            json!({ "select": { "matches": { "query": "battery thirty hours", "main_content": true } } }),
        )
        .await;
    assert_eq!(parts(&read), ["matches"]);
    assert!(
        read["content"]["matches"][0]
            .as_str()
            .unwrap()
            .contains("thirty hours")
    );
    let read = server
        .read(
            &key,
            "/nova",
            json!({ "select": { "matches": { "query": { "battery": "thirty hours", "boat": "submarine" }, "limit": 1, "max_chars": 60 } } }),
        )
        .await;
    let matches = &read["content"]["matches"];
    assert_eq!(matches["battery"].as_array().unwrap().len(), 1);
    assert!(matches["battery"][0].as_str().unwrap().chars().count() <= 60);
    assert_eq!(matches["boat"], json!([]));
    assert_eq!(
        read["notes"],
        json!([{ "option": "select.matches.query.boat", "code": "no_match" }])
    );

    let whole = server
        .read(&key, "/nova", json!({ "select": { "text": true } }))
        .await;
    let whole = whole["content"]["text"].as_str().unwrap();
    let (mut pieces, mut offset) = (String::new(), 0);
    loop {
        let read = server
            .read(
                &key,
                "/nova",
                json!({ "select": { "text": { "max_chars": 60, "offset": offset } } }),
            )
            .await;
        pieces.push_str(read["content"]["text"].as_str().unwrap());
        let cut = &read["notes"][0];
        assert_eq!(
            (&cut["option"], &cut["code"]),
            (&json!("select.text"), &json!("cut"))
        );
        assert_eq!(cut["offset"], offset);
        assert_eq!(cut["total_chars"], whole.chars().count());
        match cut["next_offset"].as_u64() {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(pieces, whole);
}

#[tokio::test]
async fn each_part_has_its_own_options_and_a_page_is_read_as_a_whole_by_default() {
    let (server, key) = reader().await;
    let read = server
        .read(
            &key,
            "/shop/headphones",
            json!({ "select": { "text": { "max_chars": 10 }, "html": true, "markdown": { "offset": 3, "max_chars": 4 } } }),
        )
        .await;
    let content = &read["content"];
    assert_eq!(content["text"].as_str().unwrap().chars().count(), 10);
    assert_eq!(content["markdown"].as_str().unwrap().chars().count(), 4);
    assert!(content["html"].as_str().unwrap().len() > 200);
    let notes = read["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 2, "{read}");
    assert_eq!(notes[1]["option"], "select.markdown");
    assert_eq!(notes[1]["next_offset"], 7);
    let plain = server.read(&key, "/nova", json!({})).await;
    assert_eq!(parts(&plain), ["markdown", "metadata"]);
    assert!(plain.get("notes").is_none());
}

#[tokio::test]
async fn a_history_that_ends_with_a_full_page_says_there_is_nothing_after_it() {
    let (server, key) = reader().await;
    for path in ["/nova", "/shop/headphones"] {
        server.read(&key, path, json!({})).await;
    }
    let (_, whole) = server.get("/v1/reads?limit=2", &key).await;
    assert_eq!(whole["items"].as_array().unwrap().len(), 2);
    assert!(whole.get("next_cursor").is_none(), "{whole}");
    let (_, first) = server.get("/v1/reads?limit=1", &key).await;
    let cursor = first["next_cursor"].as_str().unwrap();
    let (_, second) = server
        .get(&format!("/v1/reads?limit=1&cursor={cursor}"), &key)
        .await;
    assert_ne!(first["items"][0]["id"], second["items"][0]["id"]);
    assert!(second.get("next_cursor").is_none());
}

#[tokio::test]
async fn the_request_group_reaches_the_site_and_nothing_secret_comes_back() {
    let (server, key) = reader().await;
    let read = server
        .read(
            &key,
            "/echo?page=2",
            json!({
                "request": { "headers": { "X-Trace": "one", "accept-language": "es" }, "cookies": { "sid": "abc" } },
                "select": { "fields": {
                    "trace": "$.headers['x-trace']", "language": "$.headers['accept-language']",
                    "cookie": "$.headers.cookie", "query": "$.query", "key": "$.headers.authorization"
                } },
            }),
        )
        .await;
    assert_eq!(
        read["content"]["fields"],
        json!({ "trace": "one", "language": "es", "cookie": "sid=abc", "query": "page=2", "key": null })
    );
    let received = |read: &Value| {
        read["content"]["http"]["headers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|header| header["name"] == "set-cookie")
            .unwrap()["value"]
            .clone()
    };
    let open = server
        .read(&key, "/cookies", json!({ "select": { "http": true } }))
        .await;
    assert_eq!(received(&open), "sid=secret");
    let private = server
        .read(
            &key,
            "/cookies",
            json!({ "select": { "http": true }, "request": { "cookies": { "a": "b" } } }),
        )
        .await;
    assert_eq!(received(&private), "[redacted]");
}

#[tokio::test]
async fn each_way_says_itself_and_a_redirect_says_where_it_ended() {
    let (server, key) = reader().await;
    let partial = server
        .read(
            &key,
            "/nova",
            json!({ "select": { "metadata": true, "http": true } }),
        )
        .await;
    assert_eq!(partial["via"], "partial");
    assert_eq!(parts(&partial), ["http", "metadata"]);
    let moved = server
        .read(
            &key,
            "/moved",
            json!({ "page": { "render": false }, "select": { "http": true } }),
        )
        .await;
    assert_eq!(moved["url"], format!("{}/moved", server.site));
    assert_eq!(moved["final_url"], format!("{}/nova", server.site));
    assert_eq!(
        (&moved["status"], &moved["content"]["http"]["redirects"]),
        (&json!(200), &json!(1))
    );
    assert_eq!(moved["trace"][0]["outcome"], "answered");
}

#[tokio::test]
async fn documents_that_are_not_pages_are_read_too() {
    let (server, key) = reader().await;
    let text = server
        .read(
            &key,
            "/notes.txt",
            json!({ "scope": { "include": "main" }, "select": { "text": true } }),
        )
        .await;
    assert_eq!(text["content"]["text"], "Plain notes about Nova");
    assert_eq!(
        text["notes"],
        json!([{ "option": "scope.include", "code": "not_markup" }])
    );
    let feed = server
        .read(
            &key,
            "/feed",
            json!({ "select": { "metadata": true, "fields": { "entries": ["article h2"] } } }),
        )
        .await;
    assert_eq!(feed["content"]["metadata"]["title"], "News");
    assert_eq!(
        feed["content"]["fields"]["entries"],
        json!(["First entry", "Second entry"]),
        "{feed}"
    );
    let image = server
        .read(&key, "/logo", json!({ "select": { "text": true } }))
        .await;
    assert_eq!(image["failure"]["code"], "unsupported_content");
}

#[tokio::test]
async fn a_read_that_fails_says_why_and_what_to_do_and_keeps_its_place_in_the_history() {
    let (server, key) = reader().await;
    for (path, options, code, retry) in [
        ("/nothing", json!({}), "http_error", "never"),
        ("/broken", json!({}), "http_error", "later"),
        (
            "/slow",
            json!({ "limits": { "timeout_ms": 200 } }),
            "timeout",
            "later",
        ),
        ("/large", json!({ "limits": { "max_bytes": 1000 } }), "", ""),
        (
            "/nova",
            json!({ "limits": { "max_cost": 0 } }),
            "budget_exceeded",
            "with_changes",
        ),
    ] {
        let read = server.read(&key, path, options).await;
        if code.is_empty() {
            assert!(
                read["ok"] == true || read["failure"]["code"] == "too_large",
                "{read}"
            );
            continue;
        }
        assert_eq!(read["ok"], false);
        assert_eq!(read["failure"]["code"], code, "{read}");
        assert_eq!(read["failure"]["retry"], retry, "{read}");
        assert!(read.get("content").is_none());
        let (_, kept) = server
            .get(&format!("/v1/reads/{}", read["id"].as_str().unwrap()), &key)
            .await;
        assert_eq!(kept["failure"]["code"], code);
    }
}

#[tokio::test]
async fn the_cache_answers_the_same_question_and_only_that_one() {
    let (server, key) = reader().await;
    let ask = |options: Value, age: u64| json!({ "scope": options["scope"], "select": options["select"], "limits": { "max_age_seconds": age } });
    let text = || json!({ "scope": {}, "select": { "text": true } });
    let first = server.read(&key, "/nova", ask(text(), 300)).await;
    let again = server.read(&key, "/nova", ask(text(), 300)).await;
    assert_eq!(
        (&again["cached"], &again["cost"]),
        (&json!(true), &json!(0))
    );
    assert_eq!(again["cached_from"], first["id"]);
    assert_eq!(again["content"], first["content"]);
    for other in [
        ask(text(), 0),
        ask(
            json!({ "scope": { "include": "h1" }, "select": { "text": true } }),
            300,
        ),
        ask(
            json!({ "scope": {}, "select": { "text": { "main_content": true } } }),
            300,
        ),
        ask(
            json!({ "scope": {}, "select": { "text": true, "fields": { "a": "h1" } } }),
            300,
        ),
        ask(
            json!({ "scope": {}, "select": { "text": true, "fields": { "a": { "selector": "h1", "exclude": "b" } } } }),
            300,
        ),
        ask(
            json!({ "scope": {}, "select": { "text": { "offset": 5 } } }),
            300,
        ),
    ] {
        let read = server.read(&key, "/nova", other.clone()).await;
        assert_eq!(read["cached"], false, "{other}");
    }
}

#[tokio::test]
async fn a_stored_read_is_found_by_its_id_and_a_wrong_one_is_a_problem() {
    let (server, key) = reader().await;
    for (path, status, code) in [
        (
            "/v1/reads/nonsense",
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
        ),
        (
            "/v1/reads/0198c0de-0000-7000-8000-000000000000",
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            "/v1/reads?limit=0",
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
        ),
        (
            "/v1/reads?limit=201",
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
        ),
        (
            "/v1/reads?limit=many",
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
        ),
        (
            "/v1/reads?cursor=nonsense",
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
        ),
    ] {
        let (answered, problem) = server.get(path, &key).await;
        assert_eq!(
            (answered, &problem["code"]),
            (status, &json!(code)),
            "{path}"
        );
    }
    let read = server
        .read(&key, "/nova", json!({ "select": { "text": true } }))
        .await;
    let id = read["id"].as_str().unwrap();
    for attachment in ["screenshot", "file", "markdown"] {
        let (status, _) = server
            .get(&format!("/v1/reads/{id}/{attachment}"), &key)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{attachment}");
    }
    let wrong = server
        .call(Method::DELETE, &format!("/v1/reads/{id}"), Some(&key), None)
        .await;
    assert_eq!(wrong.status(), StatusCode::METHOD_NOT_ALLOWED);
}
