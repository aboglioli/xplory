use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::http::HeaderMap;
use axum::response::Html;
use axum::routing::get;
use serde_json::{Value, json};
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::timeout;
use xplory_address::WebAddress;

use crate::browsing::contract::{
    BlockedResource, BrowseFailure, BrowseFailureKind, BrowseResult, NetworkFilter, PageAction,
    Viewport,
};
use crate::browsing::domain::{
    BrowserCookie, BrowserEngine, BrowserPage, DestinationGuard, PageOptions, ScopedHeaders,
};
use crate::kernel::OriginScope;

use super::conformance::browser_engine_scenarios;
use super::{CdpBrowserEngine, CdpSettings, PolicyForwardProxy, TestChromium};

const APP: &str = r#"<!doctype html><html><head><title>Shop</title></head><body>
<h1 id="title">Loading</h1>
<input id="q" placeholder="Search">
<button id="go" onclick="document.getElementById('out').textContent = 'searched ' + document.getElementById('q').value">Go</button>
<p id="out"></p>
<label><input type="checkbox" id="agree"> I agree</label>
<input id="live" aria-label="Live" oninput="document.getElementById('typed').textContent = this.value.length + ':' + this.value">
<p id="typed"></p>
<a href="/second" id="next">Second page</a>
<form action="/order" method="get"><input name="who"><select name="size"><option value="s">Small</option><option value="l">Large</option></select>
<input type="radio" name="pay" value="card"><input type="radio" name="pay" value="cash"><textarea name="memo"></textarea>
<button type="submit">Send order</button></form>
<img src="/pixel.png">
<script>
  setTimeout(() => { document.getElementById('title').textContent = 'Ready ' + document.cookie; }, 150);
  setTimeout(() => { const late = document.createElement('div'); late.id = 'late'; late.textContent = 'late content'; document.body.appendChild(late); }, 600);
  fetch('http://internal.test:9/secret').then(() => document.body.dataset.leak = 'yes').catch(() => document.body.dataset.leak = 'no');
</script></body></html>"#;

const FRAMED: &str = r#"<!doctype html><html><body style="margin:40px"><h1>Outside</h1>
<input type="file" id="file" onchange="this.files[0].text().then((text) => { document.getElementById('sent').textContent = this.files[0].name + ':' + this.files[0].type + ':' + text; })">
<p id="sent"></p>
<button id="load" onclick="setTimeout(() => fetch('/data.json').then((r) => r.json()).then((d) => { document.getElementById('price').textContent = d.price; }), 700)">Load</button>
<p id="price"></p>
<iframe id="pay" src="/inner" width="400" height="200" style="border:5px solid"></iframe>
<iframe id="ad" src="http://OTHER/inner"></iframe></body></html>"#;
const INNER: &str = r#"<!doctype html><html><body><p>Card details</p><a href="/second">Terms</a><input id="card">
<select id="plan"><option value="m">Month</option><option value="y">Year</option></select>
<button onclick="document.getElementById('paid').textContent = 'paid ' + document.getElementById('card').value + ' ' + document.getElementById('plan').value">Pay now</button>
<p id="paid"></p></body></html>"#;

struct TestSiteGuard {
    origin_port: u16,
}

#[async_trait]
impl DestinationGuard for TestSiteGuard {
    async fn admit_connection(&self, host: &str, port: u16) -> BrowseResult<Vec<IpAddr>> {
        if ["site.test", "cdn.site.test", "other.test"].contains(&host) && port == self.origin_port
        {
            return Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]);
        }
        Err(BrowseFailure::new(
            BrowseFailureKind::BlockedAddress,
            format!("{host} is not public"),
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

type Seen = Arc<Mutex<Vec<(String, Option<String>, Option<String>)>>>;

struct Stage {
    engine: CdpBrowserEngine,
    settings: CdpSettings,
    seen: Seen,
    origin_port: u16,
    _proxy: PolicyForwardProxy,
    _container: TestChromium,
}

async fn app(headers: HeaderMap) -> Html<String> {
    let extra = headers
        .get("x-extra")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("none");
    let port = headers
        .get("host")
        .and_then(|value| value.to_str().ok())
        .and_then(|host| host.split(':').nth(1))
        .unwrap_or_default();
    Html(APP.replace(
        "</body>",
        &format!(
            "<p id=\"extra\">{extra}</p><img src=\"http://cdn.site.test:{port}/pixel.png\">\
             <img src=\"http://other.test:{port}/pixel.png\"></body>"
        ),
    ))
}

async fn stage() -> Stage {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_port = listener.local_addr().unwrap().port();
    let seen = Seen::default();
    let recorded = Arc::clone(&seen);
    let router = Router::new()
        .route("/", get(app))
        .route(
            "/order",
            get(|uri: axum::http::Uri| async move {
                Html(format!(
                    "<html><body><h1>Ordered</h1><p id=\"sent\">{}</p></body></html>",
                    uri.query().unwrap_or_default()
                ))
            }),
        )
        .route(
            "/second",
            get(|| async {
                Html("<html><head><title>Second</title></head><body><h1>Second</h1></body></html>")
            }),
        )
        .route(
            "/framed",
            get(|headers: HeaderMap| async move {
                let host = headers["host"]
                    .to_str()
                    .unwrap()
                    .replace("site.test", "other.test");
                Html(FRAMED.replace("OTHER", &host))
            }),
        )
        .route("/inner", get(|| async { Html(INNER) }))
        .route(
            "/data.json",
            get(|| async { ([("content-type", "application/json")], r#"{"price":100}"#) })
                .post(|| async { ([("content-type", "application/json")], r#"{"price":100}"#) }),
        )
        .route(
            "/pixel.png",
            get(move |headers: HeaderMap| async move {
                let read = |name: &str| {
                    headers
                        .get(name)
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_owned)
                };
                let host = read("host").unwrap_or_default();
                let host = host.split(':').next().unwrap_or_default().to_owned();
                recorded
                    .lock()
                    .unwrap()
                    .push((host, read("x-extra"), read("authorization")));
                ""
            }),
        );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let proxy = PolicyForwardProxy::start(
        "0.0.0.0:0".parse().unwrap(),
        Arc::new(TestSiteGuard { origin_port }),
        None,
    )
    .await
    .unwrap();
    let container = TestChromium::start().await;
    let port = container.port;
    let settings = CdpSettings {
        endpoint: format!("http://127.0.0.1:{port}"),
        proxy: Some(format!(
            "http://host.containers.internal:{}",
            proxy.local_address().port()
        )),
        named_proxies: HashMap::new(),
        user_agent: Some("xplory-test/1.0".to_owned()),
        connect_timeout: Duration::from_secs(20),
        command_timeout: Duration::from_secs(20),
    };
    let engine = CdpBrowserEngine::new(settings.clone());
    for _ in 0..40 {
        if engine.is_reachable().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Stage {
        engine,
        settings,
        seen,
        origin_port,
        _proxy: proxy,
        _container: container,
    }
}

#[tokio::test]
async fn a_browser_that_went_away_is_reached_again_by_the_next_page() {
    let stage = stage().await;
    let browser = stage.settings.endpoint.replace("http://", "");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let relays = Arc::new(Mutex::new(JoinSet::new()));
    let opened = Arc::clone(&relays);
    tokio::spawn(async move {
        while let Ok((mut near, _)) = listener.accept().await {
            let mut far = TcpStream::connect(&browser).await.unwrap();
            opened.lock().unwrap().spawn(async move {
                let _ = copy_bidirectional(&mut near, &mut far).await;
            });
        }
    });
    let engine = CdpBrowserEngine::new(CdpSettings {
        endpoint,
        ..stage.settings.clone()
    });
    let home = WebAddress::new(&format!("http://site.test:{}/", stage.origin_port)).unwrap();
    let wanted = options(&home, Vec::new(), false);
    let first = engine.open(&wanted).await.unwrap();
    let interrupt = async {
        loop {
            if first
                .evaluate("() => window.started === true", &Value::Null)
                .await
                .unwrap()
                == true
            {
                break;
            }
            tokio::task::yield_now().await;
        }
        relays.lock().unwrap().abort_all();
    };
    let running = first.evaluate(
        "() => { window.started = true; return new Promise(() => {}); }",
        &Value::Null,
    );
    let (result, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(running, interrupt)
    })
    .await
    .expect("a command in progress fails when the connection is lost");
    assert!(result.is_err());
    assert!(
        timeout(Duration::from_secs(5), first.content())
            .await
            .expect("a page of the lost browser fails instead of waiting")
            .is_err()
    );
    let (second, third) = timeout(Duration::from_secs(30), async {
        tokio::try_join!(engine.open(&wanted), engine.open(&wanted))
    })
    .await
    .expect("concurrent pages reconnect")
    .unwrap();
    tokio::try_join!(second.goto(&home), third.goto(&home)).unwrap();
    tokio::try_join!(second.close(), third.close()).unwrap();
}

fn options(
    home: &WebAddress,
    cookies: Vec<BrowserCookie>,
    should_record_exchanges: bool,
) -> PageOptions {
    PageOptions {
        viewport: Viewport {
            width: 900,
            height: 600,
        },
        timeout: Duration::from_secs(20),
        headers: ScopedHeaders::new(
            OriginScope::new(home.clone()),
            vec![
                ("x-extra".to_owned(), "from-xplory".to_owned()),
                ("authorization".to_owned(), "Bearer secret".to_owned()),
            ],
        ),
        cookies,
        blocked: Vec::new(),
        network: should_record_exchanges.then(NetworkFilter::everything),
        should_include_frames: false,
        proxy: None,
    }
}

async fn text_of(page: &dyn BrowserPage, selector: &str) -> Value {
    page.evaluate(
        "(selector) => document.querySelector(selector).textContent",
        &json!(selector),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn the_cdp_browser_engine_conforms() {
    let stage = stage().await;
    let home = WebAddress::new(&format!("http://site.test:{}/", stage.origin_port)).unwrap();
    browser_engine_scenarios(&stage.engine, &home).await;
}

#[tokio::test]
async fn a_real_browser_renders_acts_and_stays_behind_the_destination_policy() {
    let stage = stage().await;
    let home = WebAddress::new(&format!("http://site.test:{}/", stage.origin_port)).unwrap();
    let cookie = BrowserCookie {
        name: "member".to_owned(),
        value: "yes".to_owned(),
        domain: "site.test".to_owned(),
        path: "/".to_owned(),
        expires: None,
        http_only: false,
        secure: false,
        same_site: Some("Lax".to_owned()),
    };
    let page = stage
        .engine
        .open(&options(&home, vec![cookie], true))
        .await
        .unwrap();

    let landing = page.goto(&home).await.unwrap();
    assert_eq!((landing.status, landing.redirects), (200, 0));
    assert!(
        landing
            .headers
            .iter()
            .any(|(name, value)| name == "content-type" && value.starts_with("text/html")),
        "{landing:?}"
    );
    assert_eq!(page.address().await.unwrap().unwrap(), home);
    assert_eq!(text_of(&*page, "#title").await, json!("Ready member=yes"));
    assert_eq!(text_of(&*page, "#extra").await, json!("from-xplory"));
    assert_eq!(
        page.evaluate("() => navigator.userAgent", &Value::Null)
            .await
            .unwrap(),
        json!("xplory-test/1.0")
    );
    assert_eq!(
        page.evaluate("() => [innerWidth, innerHeight]", &Value::Null)
            .await
            .unwrap(),
        json!([900, 600])
    );

    page.perform(&PageAction::WaitFor {
        selector: "#late".to_owned(),
    })
    .await
    .unwrap();
    page.perform(&PageAction::Fill {
        selector: "#q".to_owned(),
        value: "nova".to_owned(),
    })
    .await
    .unwrap();
    page.perform(&PageAction::Click {
        selector: "#go".to_owned(),
    })
    .await
    .unwrap();
    assert_eq!(text_of(&*page, "#out").await, json!("searched nova"));
    assert!(page.content().await.unwrap().contains("late content"));

    assert_eq!(
        page.evaluate("() => document.body.dataset.leak", &Value::Null)
            .await
            .unwrap(),
        json!("no")
    );
    let missing = page
        .perform(&PageAction::Click {
            selector: "#nothing".to_owned(),
        })
        .await;
    let thrown = page
        .evaluate("() => { throw new Error('boom'); }", &Value::Null)
        .await
        .unwrap_err();
    assert_eq!(thrown.kind(), BrowseFailureKind::Script);
    assert!(thrown.detail().contains("boom"), "{thrown}");
    assert_eq!(
        page.evaluate(
            "async (n) => { await new Promise((r) => setTimeout(r, 20)); return n * 2; }",
            &json!(21)
        )
        .await
        .unwrap(),
        json!(42)
    );

    let seen = stage.seen.lock().unwrap().clone();
    let sent_to = |host: &str| {
        seen.iter()
            .find(|(seen_host, _, _)| seen_host == host)
            .map(|(_, extra, authorization)| (extra.clone(), authorization.clone()))
            .unwrap_or_else(|| panic!("{host} was never asked: {seen:?}"))
    };
    assert_eq!(
        sent_to("site.test"),
        (
            Some("from-xplory".to_owned()),
            Some("Bearer secret".to_owned())
        )
    );
    assert_eq!(sent_to("cdn.site.test"), (None, None));
    assert_eq!(sent_to("other.test"), (None, None));

    let screenshot = page.screenshot(true).await.unwrap();
    assert_eq!(&screenshot[..8], b"\x89PNG\r\n\x1a\n");
    let tree = page.accessibility().await.unwrap();
    assert!(
        tree.iter()
            .any(|node| node.role == "button" && node.name.as_deref() == Some("Go"))
    );
    let exchanges = page.exchanges().await;
    assert!(
        exchanges
            .iter()
            .any(|exchange| exchange.address == home.as_str() && exchange.status == Some(200))
    );
    assert!(
        exchanges
            .iter()
            .any(|exchange| exchange.address.ends_with("/pixel.png"))
    );
    let cookies = page.cookies().await.unwrap();
    assert!(
        cookies
            .iter()
            .any(|cookie| cookie.name == "member" && cookie.value == "yes")
    );

    let private = WebAddress::new("http://internal.test:9/").unwrap();
    let outcome = page.goto(&private).await;
    assert!(
        outcome
            .as_ref()
            .map_or(true, |landing| landing.status == 403),
        "a private address must not load: {outcome:?}"
    );
    assert!(!page.content().await.unwrap_or_default().contains("secret"));
    page.close().await.unwrap();
    page.close().await.unwrap();

    let fresh = stage
        .engine
        .open(&options(&home, Vec::new(), false))
        .await
        .unwrap();
    fresh.goto(&home).await.unwrap();
    assert_eq!(text_of(&*fresh, "#title").await, json!("Ready "));
    fresh.close().await.unwrap();

    let driven = stage
        .engine
        .open(&options(&home, Vec::new(), false))
        .await
        .unwrap();
    driven.goto(&home).await.unwrap();
    let act = async |action: PageAction| driven.perform(&action).await;
    act(PageAction::Fill {
        selector: "role=textbox[name=\"Search\"]".to_owned(),
        value: "hera".to_owned(),
    })
    .await
    .unwrap();
    act(PageAction::Click {
        selector: "role=button[name=\"Go\"]".to_owned(),
    })
    .await
    .unwrap();
    assert_eq!(text_of(&*driven, "#out").await, json!("searched hera"));
    act(PageAction::Type {
        selector: "#live".to_owned(),
        text: "abc".to_owned(),
    })
    .await
    .unwrap();
    assert_eq!(text_of(&*driven, "#typed").await, json!("3:abc"));
    let is_checked = async || {
        driven
            .evaluate(
                "() => document.getElementById('agree').checked",
                &Value::Null,
            )
            .await
            .unwrap()
    };
    for (action, expected) in [
        (
            PageAction::Check {
                selector: "#agree".to_owned(),
            },
            true,
        ),
        (
            PageAction::Check {
                selector: "#agree".to_owned(),
            },
            true,
        ),
        (
            PageAction::Uncheck {
                selector: "#agree".to_owned(),
            },
            false,
        ),
    ] {
        act(action).await.unwrap();
        assert_eq!(is_checked().await, json!(expected));
    }
    act(PageAction::Click {
        selector: "text=second page".to_owned(),
    })
    .await
    .unwrap();
    act(PageAction::WaitForUrl {
        contains: "/second".to_owned(),
    })
    .await
    .unwrap();
    assert_eq!(text_of(&*driven, "h1").await, json!("Second"));
    act(PageAction::GoBack {}).await.unwrap();
    act(PageAction::WaitFor {
        selector: "#late".to_owned(),
    })
    .await
    .unwrap();
    act(PageAction::Reload {}).await.unwrap();
    assert_eq!(text_of(&*driven, "#out").await, json!(""));
    let fill = |selector: &str, value: &str| PageAction::Fill {
        selector: selector.to_owned(),
        value: value.to_owned(),
    };
    for action in [
        fill("input[name=who]", "Ada"),
        PageAction::Select {
            selector: "select[name=size]".to_owned(),
            value: "l".to_owned(),
        },
        PageAction::Check {
            selector: "input[name=pay][value=cash]".to_owned(),
        },
        fill("textarea[name=memo]", "ring twice"),
        PageAction::Click {
            selector: "role=button[name=\"Send order\"]".to_owned(),
        },
        PageAction::WaitForUrl {
            contains: "/order?".to_owned(),
        },
        PageAction::WaitFor {
            selector: "#sent".to_owned(),
        },
    ] {
        act(action).await.unwrap();
    }
    assert!(driven.content().await.unwrap().contains("Ordered"));
    assert_eq!(
        text_of(&*driven, "#sent").await,
        json!("who=Ada&size=l&pay=cash&memo=ring+twice")
    );
    act(PageAction::GoBack {}).await.unwrap();

    let unknown = act(PageAction::Click {
        selector: "text=nothing says this".to_owned(),
    })
    .await
    .unwrap_err();
    assert_eq!(unknown.kind(), BrowseFailureKind::ElementNotFound);
    let nowhere = act(PageAction::WaitForUrl {
        contains: "/never".to_owned(),
    })
    .await
    .unwrap_err();
    assert_eq!(nowhere.kind(), BrowseFailureKind::Timeout);
    driven.close().await.unwrap();

    stage.seen.lock().unwrap().clear();
    let light = stage
        .engine
        .open(&PageOptions {
            blocked: vec![BlockedResource::Image],
            network: Some(
                NetworkFilter::matching(&["/data.json".to_owned()])
                    .unwrap()
                    .with_bodies()
                    .unwrap(),
            ),
            ..options(&home, Vec::new(), false)
        })
        .await
        .unwrap();
    light.goto(&home).await.unwrap();
    light
        .evaluate(
            "() => fetch('/data.json', { method: 'POST' }).then((r) => r.json())",
            &Value::Null,
        )
        .await
        .unwrap();
    let mut captured = Vec::new();
    for _ in 0..40 {
        captured = light.exchanges().await;
        if captured.iter().any(|exchange| exchange.body.is_some()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(captured.len(), 1, "{captured:?}");
    assert!(captured[0].address.ends_with("/data.json"));
    assert_eq!(captured[0].method, "POST");
    assert_eq!(captured[0].body.as_deref(), Some(r#"{"price":100}"#));
    assert_eq!(
        captured[0].content_type.as_deref(),
        Some("application/json")
    );
    assert!(stage.seen.lock().unwrap().is_empty(), "an image was loaded");
    light.close().await.unwrap();
    assert_eq!(
        missing.unwrap_err().kind(),
        BrowseFailureKind::ElementNotFound
    );
}

#[tokio::test]
async fn a_page_with_frames_a_file_input_and_late_responses_can_be_driven() {
    let stage = stage().await;
    let home = WebAddress::new(&format!("http://site.test:{}/framed", stage.origin_port)).unwrap();
    let mut options = options(&home, Vec::new(), false);
    options.should_include_frames = true;
    let page = stage.engine.open(&options).await.unwrap();
    page.goto(&home).await.unwrap();

    for action in [
        PageAction::Type {
            selector: "iframe#pay >> #card".to_owned(),
            text: "4242".to_owned(),
        },
        PageAction::Select {
            selector: "iframe#pay >> #plan".to_owned(),
            value: "y".to_owned(),
        },
        PageAction::Click {
            selector: "iframe#pay >> role=button[name=\"Pay now\"]".to_owned(),
        },
        PageAction::WaitFor {
            selector: "iframe#pay >> text=paid 4242 y".to_owned(),
        },
        PageAction::Upload {
            selector: "#file".to_owned(),
            file_name: "note.txt".to_owned(),
            base64: "aG9sYQ==".to_owned(),
            media_type: Some("text/plain".to_owned()),
        },
        PageAction::Click {
            selector: "#load".to_owned(),
        },
        PageAction::WaitForResponse {
            contains: "/data.json".to_owned(),
        },
    ] {
        page.perform(&action)
            .await
            .unwrap_or_else(|failure| panic!("{action:?}: {failure}"));
    }
    assert_eq!(
        text_of(&*page, "#sent").await,
        json!("note.txt:text/plain:hola")
    );
    assert_eq!(text_of(&*page, "#price").await, json!("100"));

    let content = page.content().await.unwrap();
    assert!(content.contains("<h1>Outside</h1>"), "{content}");
    assert!(content.contains("paid 4242 y"), "{content}");
    let terms = format!("href=\"http://site.test:{}/second\"", stage.origin_port);
    assert!(content.contains(&terms), "{content}");
    assert_eq!(content.matches("Card details").count(), 1, "{content}");

    let foreign = page
        .perform(&PageAction::Click {
            selector: "iframe#ad >> button".to_owned(),
        })
        .await
        .unwrap_err();
    assert!(foreign.detail().contains("another site"), "{foreign}");
    page.close().await.unwrap();
}
