use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::result::Result as StdResult;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{from_value, json};
use xplory::access::contract::Caller;
use xplory::reading::contract::{ReadPageRequest, ReadingFacade};
use xplory::reading::domain::{
    AcquiredPage, DocumentKind, PageRequest, PageSource, ReadFailure, ReadStep,
};
use xplory::{Xplory, XplorySettings};

const KNOWN_MISSES: [&str; 2] = [
    "complete/comments_that_need_scripting",
    "needs_a_browser/intro_above_an_empty_list",
];

struct SavedPage(String);

#[async_trait]
impl PageSource for SavedPage {
    fn takes(&self, step: ReadStep) -> bool {
        matches!(step, ReadStep::Fetch | ReadStep::Browser)
    }

    fn name(&self) -> Option<String> {
        None
    }

    async fn acquire(
        &self,
        _step: ReadStep,
        request: &PageRequest,
    ) -> StdResult<AcquiredPage, ReadFailure> {
        Ok(AcquiredPage::landed(request.address.clone(), 200)?
            .with_document(DocumentKind::Markup, self.0.clone()))
    }
}

async fn opens_a_browser(page: String) -> bool {
    let xplory = Xplory::builder(XplorySettings {
        should_ask_sites_for_metadata: false,
        ..XplorySettings::default()
    })
    .page_source(Arc::new(SavedPage(page)))
    .start()
    .await
    .unwrap();
    let request: ReadPageRequest = from_value(json!({
        "url": "https://saved.example/page",
        "select": { "markdown": true },
    }))
    .unwrap();
    let read = xplory
        .reading
        .read_page(Caller::trusted("corpus"), request)
        .await
        .unwrap();
    assert!(read.ok, "{:?}", read.failure);
    read.trace
        .iter()
        .any(|step| step.step.starts_with("browser"))
}

#[tokio::test]
async fn saved_pages_open_a_browser_only_when_they_need_one() {
    let pages = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pages");
    let mut misses = BTreeSet::new();
    for (folder, needs_a_browser) in [("needs_a_browser", true), ("complete", false)] {
        let mut seen = 0;
        for entry in fs::read_dir(pages.join(folder)).unwrap() {
            let path = entry.unwrap().path();
            let page = fs::read_to_string(&path).unwrap();
            seen += 1;
            if opens_a_browser(page).await != needs_a_browser {
                let name = path.file_stem().unwrap().to_string_lossy();
                misses.insert(format!("{folder}/{name}"));
            }
        }
        assert!(seen > 0, "{folder} holds no pages");
    }
    assert_eq!(misses, KNOWN_MISSES.map(str::to_owned).into());
}
