use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use scraper::Selector;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::task::yield_now;
use xplory_address::WebAddress;

use crate::browsing::contract::{
    AccessibleNode, BrowseFailure, BrowseFailureKind, BrowseResult, NetworkFilter, PageAction,
};
use crate::browsing::domain::{
    BrowserCookie, BrowserEngine, BrowserPage, Landing, PageExchange, PageOptions,
};

#[derive(Debug, Clone, Default)]
pub struct MemoryPageScript {
    pub status: u16,
    pub content: String,
    pub content_after_actions: Option<String>,
    pub cookies_set: Vec<BrowserCookie>,
}

#[derive(Default)]
pub struct MemoryBrowserEngine {
    script_by_address: Mutex<HashMap<String, MemoryPageScript>>,
    journal: Arc<Mutex<Vec<String>>>,
    open_pages: Arc<Mutex<usize>>,
    are_openings_held: watch::Sender<bool>,
}

struct MemoryBrowserPage {
    script_by_address: HashMap<String, MemoryPageScript>,
    journal: Arc<Mutex<Vec<String>>>,
    open_pages: Arc<Mutex<usize>>,
    network: Option<NetworkFilter>,
    state: Mutex<MemoryPageState>,
}

#[derive(Default)]
struct MemoryPageState {
    address: Option<WebAddress>,
    actions: usize,
    cookies: Vec<BrowserCookie>,
    is_closed: bool,
}

impl MemoryBrowserEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn serve(&self, address: &str, script: MemoryPageScript) {
        self.script_by_address
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(address.to_owned(), script);
    }

    pub fn hold_openings(&self) {
        self.are_openings_held.send_replace(true);
    }

    pub fn let_openings_through(&self) {
        self.are_openings_held.send_replace(false);
    }

    pub fn journal(&self) -> Vec<String> {
        self.journal
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn open_pages(&self) -> usize {
        *self
            .open_pages
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl MemoryBrowserPage {
    fn note(&self, entry: String) {
        self.journal
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(entry);
    }

    fn require_open(&self) -> BrowseResult<()> {
        let is_closed = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_closed;
        if is_closed {
            return Err(BrowseFailure::new(
                BrowseFailureKind::Unavailable,
                "the page is closed",
            ));
        }
        Ok(())
    }

    fn script(&self) -> BrowseResult<MemoryPageScript> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .address
            .as_ref()
            .and_then(|address| self.script_by_address.get(address.as_str()))
            .cloned()
            .ok_or_else(|| BrowseFailure::new(BrowseFailureKind::Navigation, "the page is blank"))
    }
}

#[async_trait]
impl BrowserEngine for MemoryBrowserEngine {
    fn name(&self) -> &str {
        "memory"
    }

    fn is_available(&self) -> bool {
        true
    }

    async fn open(&self, options: &PageOptions) -> BrowseResult<Box<dyn BrowserPage>> {
        let _ = self
            .are_openings_held
            .subscribe()
            .wait_for(|is_held| !is_held)
            .await;
        *self
            .open_pages
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) += 1;
        self.journal
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(format!("open cookies={}", options.cookies.len()));
        Ok(Box::new(MemoryBrowserPage {
            script_by_address: self
                .script_by_address
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            journal: Arc::clone(&self.journal),
            open_pages: Arc::clone(&self.open_pages),
            network: options.network.clone(),
            state: Mutex::new(MemoryPageState {
                cookies: options.cookies.clone(),
                ..MemoryPageState::default()
            }),
        }))
    }
}

#[async_trait]
impl BrowserPage for MemoryBrowserPage {
    async fn invalid_selector(&self, selectors: &[&str]) -> BrowseResult<Option<usize>> {
        self.require_open()?;
        Ok(selectors
            .iter()
            .position(|selector| Selector::parse(selector).is_err()))
    }

    async fn goto(&self, address: &WebAddress) -> BrowseResult<Landing> {
        self.require_open()?;
        yield_now().await;
        self.note(format!("goto {address}"));
        let Some(script) = self.script_by_address.get(address.as_str()) else {
            return Err(BrowseFailure::new(
                BrowseFailureKind::Navigation,
                format!("{address} could not be loaded"),
            ));
        };
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.address = Some(address.clone());
        state.actions = 0;
        state.cookies.extend(script.cookies_set.clone());
        Ok(Landing::with_status(script.status))
    }

    async fn address(&self) -> BrowseResult<Option<WebAddress>> {
        self.require_open()?;
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .address
            .clone())
    }

    async fn content(&self) -> BrowseResult<String> {
        self.require_open()?;
        let script = self.script()?;
        let has_acted = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .actions
            > 0;
        Ok(match script.content_after_actions {
            Some(content) if has_acted => content,
            _ => script.content,
        })
    }

    async fn evaluate(&self, script: &str, argument: &Value) -> BrowseResult<Value> {
        self.require_open()?;
        yield_now().await;
        self.note(format!(
            "evaluate {}",
            script.chars().take(24).collect::<String>()
        ));
        if script.contains("throw") {
            return Err(BrowseFailure::new(
                BrowseFailureKind::Script,
                "the script threw",
            ));
        }
        Ok(json!({ "argument": argument }))
    }

    async fn perform(&self, action: &PageAction) -> BrowseResult<()> {
        self.require_open()?;
        yield_now().await;
        self.note(format!(
            "perform {}",
            serde_json::to_string(action).unwrap_or_default()
        ));
        if let PageAction::Click { selector } | PageAction::WaitFor { selector } = action
            && selector == "#missing"
        {
            return Err(BrowseFailure::new(
                BrowseFailureKind::ElementNotFound,
                format!("no element matches {selector}"),
            ));
        }
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .actions += 1;
        Ok(())
    }

    async fn screenshot(&self, should_capture_full_page: bool) -> BrowseResult<Bytes> {
        self.require_open()?;
        self.note(format!("screenshot full_page={should_capture_full_page}"));
        Ok(Bytes::from_static(b"png"))
    }

    async fn accessibility(&self) -> BrowseResult<Vec<AccessibleNode>> {
        self.require_open()?;
        Ok(vec![AccessibleNode {
            role: "document".to_owned(),
            name: None,
            value: None,
        }])
    }

    async fn exchanges(&self) -> Vec<PageExchange> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .address
            .iter()
            .filter(|address| {
                self.network
                    .as_ref()
                    .is_some_and(|filter| filter.admits(address.as_str()))
            })
            .map(|address| PageExchange {
                address: address.as_str().to_owned(),
                method: "GET".to_owned(),
                status: Some(200),
                resource_kind: "document".to_owned(),
                content_type: None,
                body: None,
                is_truncated: false,
            })
            .collect()
    }

    async fn cookies(&self) -> BrowseResult<Vec<BrowserCookie>> {
        self.require_open()?;
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cookies
            .clone())
    }

    async fn close(&self) -> BrowseResult<()> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.is_closed {
            state.is_closed = true;
            *self
                .open_pages
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) -= 1;
            self.note("close".to_owned());
        }
        Ok(())
    }
}
