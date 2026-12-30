use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::Server;

async fn rendered(server: &Server, key: &str, options: Value) -> Value {
    let mut body =
        json!({ "url": format!("{}/app", server.site), "limits": { "max_age_seconds": 0 } });
    body.as_object_mut()
        .unwrap()
        .extend(options.as_object().unwrap().clone());
    for _ in 0..20 {
        let (status, read) = server.post("/v1/reads", key, body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{read}");
        if read["failure"]["code"] != "render_unavailable" {
            return read;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("the browser never answered");
}

#[tokio::test]
async fn direct_reads_batches_crawls_scripts_and_watches_take_the_same_route() {
    let (_chromium, server) = Server::start_with_a_browser().await;
    let key = server
        .key(&["read", "render", "run", "saved"], 600, 0)
        .await;
    let url = format!("{}/app", server.site);
    let options = json!({"select":{"fields":{"label":"#more"}}});
    let direct = rendered(&server, &key, options.clone()).await;
    assert_eq!(direct["content"]["fields"]["label"], "More", "{direct}");
    assert_eq!(direct["via"], "browser:cdp");
    let route = |read: &Value| {
        read["trace"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| json!([step["step"], step["outcome"], step["reason"]]))
            .collect::<Vec<_>>()
    };
    let same = |read: &Value| {
        assert_eq!(read["via"], direct["via"], "{read}");
        assert_eq!(read["content"], direct["content"]);
        assert_eq!(read["cost"], direct["cost"]);
        assert_eq!(route(read), route(&direct));
    };
    let mut fresh = options.clone();
    fresh["limits"] = json!({"max_age_seconds":0});
    for follow in [false, true] {
        let mut batch = json!({"defaults":fresh,"reads":[{"url":url}]});
        if follow {
            batch["follow"] = json!({"max_pages":1});
        }
        let (status, answer) = server.post("/v1/batch", &key, batch).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        same(&answer["reads"][0]);
    }
    let (_, run) = server.post("/v1/run", &key, json!({"source":"async (xplory, input) => xplory.read(input.url, input.options)","input":{"url":url,"options":fresh}})).await;
    same(&run["value"]);
    let (status, watch) = server
        .post(
            "/v1/watches",
            &key,
            json!({"url":url,"read":options,"condition":{"when":"changes"},"every_minutes":5}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{watch}");
    assert_eq!(watch["last_seen"], "More");
    let checks = format!("/v1/watches/{}/checks", watch["id"].as_str().unwrap());
    let (_, history) = server.get(&checks, &key).await;
    let id = history["items"][0]["read_id"].as_str().unwrap();
    let (_, watched) = server.get(&format!("/v1/reads/{id}"), &key).await;
    same(&watched);
}

#[tokio::test]
async fn a_browser_answers_every_page_option_and_every_step() {
    let (_chromium, server) = Server::start_with_a_browser().await;
    let key = server
        .key(&["read", "render", "run", "saved"], 600, 0)
        .await;
    every_page_option(&server, &key).await;
    every_step(&server, &key).await;
    a_script_drives_the_page(&server, &key).await;
    a_session_without_a_page(&server, &key).await;
    two_batches_of_steps_never_mix(&server, &key).await;
}

async fn every_page_option(server: &Server, key: &str) {
    let items = json!({ "names": [".item"] });
    let automatic = rendered(server, key, json!({ "select": { "fields": items } })).await;
    assert_eq!(automatic["via"], "browser:cdp", "{automatic}");
    assert_eq!(automatic["trace"][0]["outcome"], "insufficient");
    let read = rendered(
        server,
        key,
        json!({
            "page": {
                "wait_for": ".item",
                "actions": [{ "do": "click", "selector": "#more" }, { "do": "wait", "milliseconds": 5 }, { "do": "scroll_to_bottom" }],
                "viewport": { "width": 400, "height": 300 },
                "block": ["image", "font"],
                "include_frames": true,
            },
            "select": {
                "metadata": true, "text": true, "html": true, "links": true, "http": true, "accessibility": true,
                "network": { "url_contains": ["/api/"], "body": true },
                "screenshot": { "full_page": true, "inline": true },
                "fields": items,
                "matches": { "query": "One Two" },
            },
        }),
    )
    .await;
    assert_eq!(read["ok"], true, "{read}");
    let content = &read["content"];
    assert_eq!(content["fields"], json!({ "names": ["One", "Two"] }));
    assert!(content["text"].as_str().unwrap().contains("Done"));
    let network = content["network"].as_array().unwrap();
    assert_eq!(network.len(), 1, "{network:?}");
    assert!(network[0]["body"].as_str().unwrap().contains("\"total\":2"));
    assert!(content["screenshot"]["base64"].is_string());
    assert!(content.get("accessibility").is_some());
    assert!(content["http"]["headers"].is_array());

    let projected = rendered(
        server,
        key,
        json!({
            "page": { "wait_for": ".item" },
            "select": { "network": { "url_contains": ["/api/items"], "body": { "fields": {
                "names": ["$.items[*].name"], "total": "$.total", "missing": "$.missing"
            } } } },
        }),
    )
    .await;
    assert_eq!(
        projected["content"]["network"][0]["body"],
        json!({ "names": ["One", "Two"], "total": 2, "missing": null }),
        "{projected}"
    );
    assert_eq!(
        projected["notes"],
        json!([{ "option": "select.network.body.fields.missing", "code": "no_match" }])
    );
    let grouped = rendered(server, key, json!({"page":{"wait_for":".item"},"select":{"network":{"filters":{
        "all":true,"items":{"url_contains":["/api/items"],"body":{"fields":{"total":"$.total"}}},
        "raw":{"url_contains":["/api/items"],"body":true},"missing":{"url_contains":["/never"]}
    }}}})).await;
    let groups = &grouped["content"]["network"];
    assert!(groups["all"].as_array().unwrap().len() >= 2);
    assert!(
        groups["all"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e.get("body").is_none())
    );
    assert_eq!(groups["items"][0]["body"], json!({"total":2}));
    assert!(groups["raw"][0]["body"].is_string());
    assert_eq!(groups["missing"], json!([]));
    let everything = rendered(server, key, json!({ "select": { "network": true } })).await;
    let everything = everything["content"]["network"].as_array().unwrap().clone();
    assert!(everything.len() >= 2);
    assert!(
        everything
            .iter()
            .all(|exchange| exchange.get("body").is_none())
    );
    let nothing = rendered(
        server,
        key,
        json!({ "select": { "network": { "url_contains": ["/never"], "body": true } } }),
    )
    .await;
    assert_eq!(nothing["content"], json!({ "network": [] }));

    let heavy = rendered(
        server,
        key,
        json!({
            "url": format!("{}/heavy", server.site),
            "page": { "wait_for": ".done" },
            "select": { "network": { "url_contains": ["/api/"], "body": true } },
        }),
    )
    .await;
    let kept = heavy["content"]["network"].as_array().unwrap();
    assert_eq!(kept.len(), 2, "{heavy}");
    assert!(kept[0]["body"].is_string(), "{}", kept[0]);
    assert!(
        kept[1].get("body").is_none(),
        "the browser kept a body larger than its buffer"
    );
    assert_eq!(
        heavy["notes"],
        json!([{ "option": "select.network.body", "code": "unavailable" }])
    );

    let (_, document) = server
        .post(
            "/v1/reads",
            key,
            json!({ "url": format!("{}/api/items", server.site), "page": { "render": true }, "select": { "fields": { "ids": ["$.items[*].id"] } } }),
        )
        .await;
    assert_eq!(document["content"], json!({ "fields": { "ids": [1, 2] } }));

    let failed = rendered(
        server,
        key,
        json!({ "page": { "actions": [{ "do": "click", "selector": "#none" }] }, "limits": { "max_age_seconds": 0, "timeout_ms": 3000 } }),
    )
    .await;
    assert_eq!(failed["ok"], false, "{failed}");
}

async fn every_step(server: &Server, key: &str) {
    let url = format!("{}/app", server.site);
    let (status, session) = server
        .post(
            "/v1/sessions",
            key,
            json!({ "viewport": { "width": 800, "height": 600 } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    assert!(session.get("url").is_none() && session.get("profile").is_none());
    let path = format!("/v1/sessions/{}", session["id"].as_str().unwrap());
    let (status, empty) = server.post(&path, key, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{empty}");
    let value = |selector: &str| json!({ "do": "evaluate", "script": "(s) => { const e = document.querySelector(s); return e.type === 'checkbox' ? e.checked : (e.value || e.textContent); }", "argument": selector });
    let (status, _) = server
        .post(
            &path,
            key,
            json!({"steps":[{"do":"goto","url":url},{"do":"wait_for","selector":"#more"}]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    for selector in [
        "li:nth-child(2n+)",
        "a[id=x invalid]",
        "li:nth-child(2n+) >> text=Go",
    ] {
        let (status, refusal) = server.post(&path, key, json!({"steps":[{"do":"click","selector":"#more"},{"do":"click","selector":selector}]})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refusal}");
        assert_eq!(refusal["errors"][0]["field"], "steps[1].selector");
        let (_, page) = server
            .post(&path, key, json!({"select":{"fields":{"label":"#more"}}}))
            .await;
        assert_eq!(page["content"]["fields"]["label"], "More");
    }
    let (status, driven) = server
        .post(
            &path,
            key,
            json!({
                "steps": [
                    { "do": "goto", "url": url },
                    { "do": "wait_for_response", "contains": "/api/items" },
                    { "do": "wait_for", "selector": "#more" },
                    { "do": "hover", "selector": "#more" },
                    { "do": "click", "selector": "#more" },
                    value("#more"),
                    { "do": "fill", "selector": "#name", "value": "Nova" },
                    { "do": "type", "selector": "#name", "text": "!" },
                    { "do": "press", "key": "Tab" },
                    value("#name"),
                    { "do": "select", "selector": "#size", "value": "m" },
                    value("#size"),
                    { "do": "check", "selector": "#gift" },
                    value("#gift"),
                    { "do": "uncheck", "selector": "#gift" },
                    value("#gift"),
                    { "do": "scroll_to", "selector": "#gift" },
                    { "do": "scroll_to_bottom" },
                    { "do": "wait", "milliseconds": 1 },
                    { "do": "goto", "url": format!("{}/nova", server.site) },
                    { "do": "wait_for_url", "contains": "/nova" },
                    { "do": "find", "text": "specifications" },
                    { "do": "go_back" },
                    { "do": "reload" },
                    { "do": "wait_for", "selector": ".item" },
                ],
                "select": { "screenshot": { "full_page": true }, "fields": { "names": [".item"] } },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{driven}");
    let steps = driven["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 25);
    let values: Vec<&Value> = steps.iter().filter_map(|step| step.get("value")).collect();
    assert_eq!(values[..2], [&json!("Done"), &json!("Nova!")]);
    assert_eq!(values[2..5], [&json!("m"), &json!(true), &json!(false)]);
    assert_eq!(values[5][0]["tag"], "a");
    assert_eq!(steps[0], json!({ "status": 200 }));
    assert_eq!(steps[3], json!({}));
    assert_eq!(driven["url"], url);
    assert_eq!(driven["content"]["fields"]["names"], json!(["One", "Two"]));
    assert!(driven["content"]["screenshot"]["base64"].is_string());

    let (status, uploaded) = server
        .post(
            &path,
            key,
            json!({ "steps": [
                { "do": "evaluate", "script": "() => { document.body.innerHTML = '<input type=file id=file>'; }" },
                { "do": "upload", "selector": "#file", "file_name": "a.txt", "base64": "aGk=", "media_type": "text/plain" },
                { "do": "evaluate", "script": "async () => { const file = document.querySelector('#file').files[0]; return [file.name, file.type, await file.text()]; }" },
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{uploaded}");
    assert_eq!(
        uploaded["steps"][2]["value"],
        json!(["a.txt", "text/plain", "hi"])
    );

    let (status, stopped) = server
        .post(
            &path,
            key,
            json!({ "steps": [
                { "do": "evaluate", "script": "() => { document.title = 'Changed'; }" },
                { "do": "evaluate", "script": "() => { throw new Error('boom'); }" },
                { "do": "evaluate", "script": "() => { document.title = 'Never'; }" },
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(stopped["errors"][0]["field"], "steps[1]");
    let (_, after) = server
        .post(&path, key, json!({ "select": { "metadata": true } }))
        .await;
    assert_eq!(after["content"]["metadata"]["title"], "Changed");
    let (_, open) = server.get("/v1/sessions", key).await;
    assert_eq!(open["items"][0]["url"], url);
    let closed = server.call(Method::DELETE, &path, Some(key), None).await;
    assert_eq!(closed.status(), StatusCode::NO_CONTENT);
    let (status, _) = server.post(&path, key, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

async fn a_script_drives_the_page(server: &Server, key: &str) {
    let source = r#"async (xplory, input) => {
      const page = await xplory.browser.open();
      const landed = await page.goto(input);
      await page.waitFor('#more');
      await page.click('#more');
      await page.fill('#name', 'Nova');
      await page.type('#name', '!');
      await page.select('#size', 'm');
      await page.check('#gift');
      await page.scrollToBottom();
      const found = await page.find('Done');
      const read = await page.read({ select: { fields: { items: ['.item'], more: '#more' } } });
      return { read: [read.content.fields.items.length, read.content.fields.more], status: landed.status, more: await page.textContent('#more'), name: await page.evaluate(() => document.querySelector('#name').value), found: found.length, items: await page.count('.item'), text: (await page.text()).includes('Two'), picture: (await page.screenshot()).length > 100 };
    }"#;
    let input = format!("{}/app", server.site);
    let (_, run) = server
        .post("/v1/run", key, json!({ "source": source, "input": input }))
        .await;
    assert_eq!(
        run["value"],
        json!({ "read": [2, "Done"], "status": 200, "more": "Done", "name": "Nova!", "found": 1, "items": 2, "text": true, "picture": true }),
        "{run}"
    );
}

async fn a_session_without_a_page(server: &Server, key: &str) {
    let (_, session) = server.post("/v1/sessions", key, json!({})).await;
    let path = format!("/v1/sessions/{}", session["id"].as_str().unwrap());
    let (status, broken) = server
        .post(
            &path,
            key,
            json!({ "steps": [{ "do": "goto", "url": format!("{}/nova", server.site) }], "select": { "http": true } }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{broken}");
    let (_, open) = server.get("/v1/sessions", key).await;
    assert!(
        open["items"][0].get("url").is_none(),
        "a request that is not valid does nothing: {open}"
    );
}

async fn two_batches_of_steps_never_mix(server: &Server, key: &str) {
    let (_, session) = server.post("/v1/sessions", key, json!({})).await;
    let path = format!("/v1/sessions/{}", session["id"].as_str().unwrap());
    let (status, opened) = server
        .post(
            &path,
            key,
            json!({ "steps": [{ "do": "goto", "url": format!("{}/nova", server.site) }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let batch = |name: &str| {
        let set = json!({ "do": "evaluate", "script": "(name) => { document.title = name; }", "argument": name });
        let read = json!({ "do": "evaluate", "script": "() => document.title" });
        json!({
            "steps": [set, { "do": "wait", "milliseconds": 150 }, read],
            "select": { "metadata": true }
        })
    };
    let (first, second) = tokio::join!(
        server.post(&path, key, batch("First")),
        server.post(&path, key, batch("Second"))
    );
    let mut answered = 0;
    for (name, (status, driven)) in [("First", first), ("Second", second)] {
        if status == StatusCode::CONFLICT {
            continue;
        }
        assert_eq!(status, StatusCode::OK, "{driven}");
        assert_eq!(driven["steps"][2]["value"], name);
        assert_eq!(driven["content"]["metadata"]["title"], name);
        answered += 1;
    }
    assert!(answered >= 1);
}
