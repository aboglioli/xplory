use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use serde_json::{Value, json};
use uuid::Uuid;
use xplory_address::WebAddress;

use crate::access::contract::ProfileName;
use crate::browsing::contract::{BrowseFailureKind, NetworkFilter, PageAction, Viewport};
use crate::browsing::domain::{
    BrowserCookie, BrowserEngine, PageOptions, ProfileStore, ScopedHeaders,
};
use crate::kernel::OriginScope;

use super::{
    DisabledBrowserEngine, DiskProfileStore, MemoryBrowserEngine, MemoryPageScript,
    MemoryProfileStore,
};

fn options(home: &WebAddress, network: Option<NetworkFilter>) -> PageOptions {
    PageOptions {
        viewport: Viewport {
            width: 900,
            height: 600,
        },
        timeout: Duration::from_secs(2),
        headers: ScopedHeaders::new(OriginScope::new(home.clone()), Vec::new()),
        cookies: vec![BrowserCookie {
            name: "member".to_owned(),
            value: "yes".to_owned(),
            domain: home.host().to_owned(),
            path: "/".to_owned(),
            expires: None,
            http_only: false,
            secure: false,
            same_site: None,
        }],
        blocked: Vec::new(),
        network,
        should_include_frames: false,
        proxy: None,
    }
}

pub(super) async fn browser_engine_scenarios(engine: &dyn BrowserEngine, home: &WebAddress) {
    assert!(engine.is_available());
    assert!(!engine.name().is_empty());
    let page = engine
        .open(&options(home, Some(NetworkFilter::everything())))
        .await
        .unwrap();
    assert_eq!(page.address().await.unwrap(), None);

    let landing = page.goto(home).await.unwrap();
    assert_eq!((landing.status, landing.redirects), (200, 0));
    assert_eq!(page.address().await.unwrap().as_ref(), Some(home));
    assert!(
        page.content()
            .await
            .unwrap()
            .contains("<title>Shop</title>")
    );

    assert_eq!(page.invalid_selector(&["h1", "#go"]).await.unwrap(), None);
    let malformed = ["h1", "h1[", "#go"];
    assert_eq!(page.invalid_selector(&malformed).await.unwrap(), Some(1));
    let argument = json!({ "names": ["ñandú", null], "total": 2 });
    assert_eq!(
        page.evaluate("(argument) => ({ argument })", &argument)
            .await
            .unwrap(),
        json!({ "argument": argument })
    );
    let thrown = page
        .evaluate("() => { throw new Error('no'); }", &Value::Null)
        .await
        .unwrap_err();
    assert_eq!(thrown.kind(), BrowseFailureKind::Script);

    let click = |selector: &str| PageAction::Click {
        selector: selector.to_owned(),
    };
    page.perform(&click("#go")).await.unwrap();
    let missing = page.perform(&click("#missing")).await.unwrap_err();
    assert_eq!(missing.kind(), BrowseFailureKind::ElementNotFound);

    assert!(!page.screenshot(false).await.unwrap().is_empty());
    assert!(!page.accessibility().await.unwrap().is_empty());
    let exchanges = page.exchanges().await;
    let own = exchanges
        .iter()
        .find(|exchange| exchange.address == home.as_str())
        .unwrap();
    assert_eq!((own.method.as_str(), own.status), ("GET", Some(200)));
    assert!(
        page.cookies()
            .await
            .unwrap()
            .iter()
            .any(|cookie| cookie.name == "member" && cookie.value == "yes")
    );
    page.close().await.unwrap();
    page.close().await.unwrap();
    assert!(page.goto(home).await.is_err());
    assert!(page.address().await.is_err());
    assert!(page.content().await.is_err());
    assert!(page.evaluate("() => 1", &Value::Null).await.is_err());
    assert!(page.perform(&click("#go")).await.is_err());
    assert!(page.screenshot(false).await.is_err());
    assert!(page.accessibility().await.is_err());
    assert!(page.cookies().await.is_err());
    assert!(page.invalid_selector(&["h1"]).await.is_err());

    let quiet = engine.open(&options(home, None)).await.unwrap();
    quiet.goto(home).await.unwrap();
    assert!(quiet.exchanges().await.is_empty());
    quiet.close().await.unwrap();
}

pub(super) async fn unavailable_engine_scenarios(engine: &dyn BrowserEngine) {
    assert!(!engine.is_available());
    assert!(!engine.name().is_empty());
    let home = WebAddress::new("https://shop.example/").unwrap();
    let refused = engine.open(&options(&home, None)).await.err().unwrap();
    assert_eq!(refused.kind(), BrowseFailureKind::Unavailable);
}

#[tokio::test]
async fn the_memory_browser_engine_conforms() {
    let engine = MemoryBrowserEngine::new();
    let home = WebAddress::new("https://shop.example/").unwrap();
    engine.serve(
        home.as_str(),
        MemoryPageScript {
            status: 200,
            content: "<html><head><title>Shop</title></head></html>".to_owned(),
            ..MemoryPageScript::default()
        },
    );
    browser_engine_scenarios(&engine, &home).await;
    assert_eq!(engine.open_pages(), 0);
}

#[tokio::test]
async fn an_engine_that_is_not_there_says_so_the_same_way() {
    unavailable_engine_scenarios(&DisabledBrowserEngine).await;
}

fn cookie(name: &str, value: &str) -> BrowserCookie {
    BrowserCookie {
        name: name.to_owned(),
        value: value.to_owned(),
        domain: "shop.example".to_owned(),
        path: "/".to_owned(),
        expires: Some(1_900_000_000),
        http_only: true,
        secure: true,
        same_site: Some("Lax".to_owned()),
    }
}

async fn profile_store_scenarios(profiles: &dyn ProfileStore) {
    let name = |text: &str| ProfileName::new(text).unwrap();
    let shop = name("shop");
    assert!(profiles.list().await.unwrap().is_empty());
    assert_eq!(profiles.load(&shop).await.unwrap(), None);
    profiles.remove(&shop).await.unwrap();

    let first = [cookie("session", "a1"), cookie("cart", "b2")];
    profiles.save(&shop, &first).await.unwrap();
    assert_eq!(profiles.load(&shop).await.unwrap().unwrap(), first);
    let second = [cookie("session", "a2")];
    profiles.save(&shop, &second).await.unwrap();
    assert_eq!(profiles.load(&shop).await.unwrap().unwrap(), second);

    for text in ["zeta", "alpha"] {
        profiles.save(&name(text), &[]).await.unwrap();
    }
    assert_eq!(
        profiles.load(&name("zeta")).await.unwrap(),
        Some(Vec::new())
    );
    assert_eq!(
        profiles.list().await.unwrap(),
        [name("alpha"), name("shop"), name("zeta")]
    );
    profiles.remove(&shop).await.unwrap();
    assert_eq!(profiles.load(&shop).await.unwrap(), None);
    assert_eq!(
        profiles.list().await.unwrap(),
        [name("alpha"), name("zeta")]
    );
}

#[tokio::test]
async fn the_memory_profile_store_conforms() {
    profile_store_scenarios(&MemoryProfileStore::new()).await;
}

#[tokio::test]
async fn the_disk_profile_store_conforms_and_keeps_its_files_private() {
    let root = std::env::temp_dir().join(format!("xplory-profiles-{}", Uuid::now_v7()));
    profile_store_scenarios(&DiskProfileStore::new(&root)).await;
    for entry in std::fs::read_dir(&root).unwrap() {
        let mode = entry.unwrap().metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    std::fs::remove_dir_all(&root).unwrap();
}
