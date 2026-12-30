use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{Query, RawQuery};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect};
use axum::routing::get;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const SHOP: &str = r##"<!doctype html><html lang="es"><head><title>Auriculares</title>
<base href="/shop/"><meta property="og:title" content="Auriculares Nova"><meta property="og:image" content="nova.png">
<meta name="twitter:description" content="Los mejores"><link rel="canonical" href="/shop/headphones">
<link rel="stylesheet" href="shop.css"><script src="shop.js"></script>
<script type="application/ld+json">{"@graph":[{"@type":"BreadcrumbList","name":"Path"},
 {"@type":"Product","name":"Nova X","offers":[{"price":"1.234,56","seller":{"name":"A"}},{"price":99,"seller":{"name":"B"}}]}]}</script>
</head><body><nav><a href="/">Home</a></nav>
<main><h1>Nova <b>X</b></h1><p class="price" data-cents="123456">$ 1.234,56</p>
<ul><li class="offer" data-id="1"><a href="a">Store A</a><i>90</i></li><li class="offer" data-id="2"><a href="b">Store B</a><i>sold out</i></li></ul>
<script id="state" type="application/json">{"stock":{"units":3}}</script></main>
<aside class="ad"><li class="offer"><a href="/ad">Buy this</a></li></aside></body></html>"##;

const APPLICATION: &str = r#"<!doctype html><html><head><title>App</title></head><body><div id="root"></div>
<script>fetch('/api/items').then((r) => r.json()).then((data) => {
  document.getElementById('root').innerHTML = '<ul>' + data.items.map((item) => `<li class="item">${item.name}</li>`).join('') + '</ul><button id="more" onclick="this.textContent=\'Done\'">More</button><input id="name"><select id="size"><option value="s">S</option><option value="m">M</option></select><input type="checkbox" id="gift">';
});</script></body></html>"#;

const HEAVY: &str = r#"<!doctype html><html><head><title>Heavy</title></head><body>
<script>fetch('/api/items').then((r) => r.text()).then(() => fetch('/api/heavy')).then((r) => r.text()).then((text) => {
  document.body.innerHTML = '<p class="done">' + text.length + '</p>';
});</script></body></html>"#;

const FEED: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>News</title><link>https://news.example/</link>
<item><title>First entry</title><link>https://news.example/1</link><description>About the first</description></item>
<item><title>Second entry</title><link>https://news.example/2</link><description>About the second</description></item></channel></rss>"#;

pub(super) fn pages() -> Router {
    Router::new()
        .route("/shop/headphones", get(|| async { Html(SHOP) }))
        .route("/unicode", get(|| async { Html("<aside>Outside</aside><main>Été 🌿東京 notes</main>") }))
        .route("/app", get(|| async { Html(APPLICATION) }))
        .route(
            "/api/items",
            get(|| async {
                Json(json!({ "items": [{ "id": 1, "name": "One" }, { "id": 2, "name": "Two" }], "total": 2 }))
            }),
        )
        .route(
            "/feed",
            get(|| async { ([("content-type", "application/rss+xml")], FEED) }),
        )
        .route(
            "/notes.txt",
            get(|| async { ([("content-type", "text/plain")], "Plain notes about Nova") }),
        )
        .route("/echo", get(echo))
        .route("/orders", get(|| async { Html("<h1>Sign in</h1><form><input type=password></form>") }))
        .route("/loading", get(|| async { Html("<main><h2>Loading dock hours</h2><b>Loading...</b></main><aside><p class='wanted'>Removed</p></aside>") }))
        .route("/members", get(|| async { Redirect::temporary("/login") }))
        .route("/login", get(|| async { Html("<title>Welcome</title><p>Who are you?</p>") }))
        .route("/heavy", get(|| async { Html(HEAVY) }))
        .route("/api/heavy", get(|| async { Json(json!({ "filler": "a".repeat(6 * 1024 * 1024) })) }))
        .route("/moved", get(|| async { Redirect::temporary("/nova") }))
        .route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Html("<title>Late</title>")
            }),
        )
        .route(
            "/broken",
            get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "no") }),
        )
        .route(
            "/large",
            get(|| async { Html(format!("<title>Large</title>{}", "<p>word</p>".repeat(20_000))) }),
        )
        .route(
            "/cookies",
            get(|| async { ([("set-cookie", "sid=secret")], Html("<title>Cookies</title><p>set</p>")) }),
        )
        .route("/search", get(search))
}

async fn echo(headers: HeaderMap, RawQuery(query): RawQuery) -> impl IntoResponse {
    let sent: BTreeMap<&str, &str> = headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.to_str().unwrap_or_default()))
        .collect();
    let body = json!({ "headers": sent, "query": query });
    (
        [("content-type", "application/json")],
        Body::from(body.to_string()),
    )
}

async fn search(Query(asked): Query<BTreeMap<String, String>>) -> Json<Value> {
    let results = match (asked["q"].as_str(), asked["pageno"].as_str()) {
        ("nothing", _) => json!([]),
        (_, "1") => json!([
            { "url": "https://a.example/", "title": "A", "content": asked["q"], "engine": "brave", "publishedDate": "2026-01-01" },
            { "url": "https://b.example/", "title": asked.get("time_range").map_or("B", String::as_str) },
        ]),
        _ => json!([]),
    };
    Json(json!({ "results": results }))
}
