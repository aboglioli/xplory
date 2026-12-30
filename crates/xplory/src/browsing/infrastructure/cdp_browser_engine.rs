use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use chromiumoxide::cdp::browser_protocol::accessibility::GetFullAxTreeParams;
use chromiumoxide::cdp::browser_protocol::browser::BrowserContextId;
use chromiumoxide::cdp::browser_protocol::emulation::{
    SetDeviceMetricsOverrideParams, SetUserAgentOverrideParams,
};
use chromiumoxide::cdp::browser_protocol::fetch::{
    ContinueRequestParams, EnableParams as InterceptParams, EventRequestPaused, FailRequestParams,
    HeaderEntry,
};
use chromiumoxide::cdp::browser_protocol::input::InsertTextParams;
use chromiumoxide::cdp::browser_protocol::network::{
    CookieParam, EnableParams, ErrorReason, EventLoadingFinished, EventRequestWillBeSent,
    EventResponseReceived, GetResponseBodyParams, ResourceType,
};
use chromiumoxide::cdp::browser_protocol::page::CreateIsolatedWorldParams;
use chromiumoxide::cdp::browser_protocol::storage::{GetCookiesParams, SetCookiesParams};
use chromiumoxide::cdp::browser_protocol::target::{
    CreateBrowserContextParams, CreateTargetParams,
};
use chromiumoxide::cdp::js_protocol::runtime::EvaluateParams;
use chromiumoxide::error::CdpError;
use chromiumoxide::handler::HandlerConfig;
use chromiumoxide::layout::Point;
use chromiumoxide::page::ScreenshotParams;
use chromiumoxide::{Browser, Element, Page};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};
use xplory_address::WebAddress;

use crate::browsing::contract::{AccessibleNode, BlockedResource, NetworkFilter, PageAction};
use crate::browsing::domain::{
    BrowseFailure, BrowseFailureKind, BrowseResult, BrowserCookie, BrowserEngine, BrowserPage,
    Landing, PageExchange, PageOptions, ScopedHeaders,
};

use super::body_shares::BodyShares;

const FRAME_MARK: &str = " >> ";
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const MAX_EXCHANGES: usize = 2000;
const MAX_CAPTURED_BODIES: usize = 20;
const MAX_CAPTURED_CHARS: usize = 200_000;
const MAX_BODY_BUFFER_BYTES: i64 = 4 * 1024 * 1024;
const MAX_BODIES_BUFFER_BYTES: i64 = 32 * 1024 * 1024;
const MAX_ACCESSIBILITY_NODES: usize = 3000;
const MAX_WAIT_ACTION: Duration = PageAction::LONGEST_WAIT;
const MAX_WAIT_FOR_BODIES: Duration = Duration::from_secs(2);
const NAVIGATION_GRACE: Duration = Duration::from_secs(8);
const SETTLE_SCRIPT: &str = r#"() => new Promise((resolve) => {
  const quiet = 300, limit = 3000, started = Date.now();
  let timer = setTimeout(finish, quiet);
  const observer = new MutationObserver(() => {
    clearTimeout(timer);
    if (Date.now() - started > limit) return finish();
    timer = setTimeout(finish, quiet);
  });
  function finish() { observer.disconnect(); resolve(true); }
  observer.observe(document.documentElement, { childList: true, subtree: true, attributes: true });
})"#;
const WITH_FRAMES: &str = r#"const __within = (selector) => {
  const parts = selector.split(' >> ').map((part) => part.trim());
  const own = parts.pop();
  let root = document;
  for (const part of parts) {
    const frame = root.querySelector(part);
    if (!frame) return { parts, own, root: null };
    if (!frame.contentDocument) throw new Error(`the frame ${part} belongs to another site; read its own address`);
    root = frame.contentDocument;
  }
  return { parts, own, root };
};
const __find = (selector) => { const { own, root } = __within(selector); return root && root.querySelector(own); };"#;
const VISIBLE_SCRIPT: &str = r#"(selector) => {
  const element = __find(selector);
  if (!element) return false;
  const box = element.getBoundingClientRect();
  const style = getComputedStyle(element);
  return box.width > 0 && box.height > 0 && style.visibility !== 'hidden' && style.display !== 'none';
}"#;
const LOCATE_SCRIPT: &str = r#"(selector) => {
  const visible = (el) => {
    const box = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    return box.width > 0 && box.height > 0 && style.visibility !== 'hidden' && style.display !== 'none';
  };
  const squeezed = (text) => (text || '').replace(/\s+/g, ' ').trim().toLowerCase();
  const name = (el) => squeezed(el.getAttribute('aria-label') || el.innerText || el.value
    || el.getAttribute('alt') || el.getAttribute('title') || el.getAttribute('placeholder'));
  const { parts, own, root } = __within(selector);
  if (!root) return null;
  let found = null;
  if (own.startsWith('text=')) {
    const wanted = squeezed(own.slice(5));
    const holding = [...root.querySelectorAll('body *')].filter((el) =>
      !['SCRIPT', 'STYLE', 'NOSCRIPT'].includes(el.tagName) && visible(el) && squeezed(el.innerText).includes(wanted));
    found = holding.find((el) => !holding.some((other) => other !== el && el.contains(other))) || null;
  } else if (own.startsWith('role=')) {
    const parsed = /^role=([a-z]+)(?:\[name="(.*)"\])?$/i.exec(own);
    if (!parsed) throw new Error('a role selector reads role=button or role=button[name="Text"]');
    const implicit = {
      button: 'button, input[type=button], input[type=submit], input[type=reset]',
      link: 'a[href]',
      textbox: 'input:not([type]), input[type=text], input[type=email], input[type=url], input[type=tel], input[type=password], textarea',
      searchbox: 'input[type=search]',
      checkbox: 'input[type=checkbox]',
      radio: 'input[type=radio]',
      combobox: 'select',
      heading: 'h1, h2, h3, h4, h5, h6',
      img: 'img',
      listitem: 'li',
    };
    const role = parsed[1].toLowerCase();
    const css = `[role="${role}"]` + (implicit[role] ? ', ' + implicit[role] : '');
    const wanted = parsed[2] === undefined ? null : squeezed(parsed[2]);
    found = [...root.querySelectorAll(css)].find((el) => visible(el) && (wanted === null || name(el).includes(wanted))) || null;
  } else {
    return selector;
  }
  if (!found) return null;
  window.__xploryRef = (window.__xploryRef || 0) + 1;
  found.setAttribute('data-xplory-ref', String(window.__xploryRef));
  return [...parts, `[data-xplory-ref="${window.__xploryRef}"]`].join(' >> ');
}"#;
const CHECK_SCRIPT: &str = r#"([selector, wanted]) => {
  const element = __find(selector);
  if (element && element.checked !== wanted) element.click();
  return Boolean(element);
}"#;
const FILL_SCRIPT: &str = r#"([selector, value]) => {
  const element = __find(selector);
  if (!element) return false;
  element.focus();
  if (element.isContentEditable) { element.textContent = value; }
  else {
    const view = element.ownerDocument.defaultView;
    const prototype = element instanceof view.HTMLTextAreaElement ? view.HTMLTextAreaElement.prototype
      : element instanceof view.HTMLSelectElement ? view.HTMLSelectElement.prototype : view.HTMLInputElement.prototype;
    const setter = Object.getOwnPropertyDescriptor(prototype, 'value');
    if (setter && setter.set) setter.set.call(element, value); else element.value = value;
  }
  element.dispatchEvent(new Event('input', { bubbles: true }));
  element.dispatchEvent(new Event('change', { bubbles: true }));
  return true;
}"#;
const POINT_SCRIPT: &str = r#"(selector) => {
  const element = __find(selector);
  if (!element) return null;
  element.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
  const box = element.getBoundingClientRect();
  let x = box.x + box.width / 2, y = box.y + box.height / 2;
  for (let view = element.ownerDocument.defaultView; view !== window; view = view.parent) {
    const frame = view.frameElement;
    const outer = frame.getBoundingClientRect();
    x += outer.x + frame.clientLeft;
    y += outer.y + frame.clientTop;
  }
  return [x, y];
}"#;
const UPLOAD_SCRIPT: &str = r#"([selector, name, type, base64]) => {
  const input = __find(selector);
  if (!input || input.type !== 'file') throw new Error('the element is not a file input');
  const view = input.ownerDocument.defaultView;
  const bytes = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
  const files = new view.DataTransfer();
  files.items.add(new view.File([bytes], name, { type }));
  input.files = files.files;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  input.dispatchEvent(new Event('change', { bubbles: true }));
}"#;
const CONTENT_WITH_FRAMES_SCRIPT: &str = r#"() => {
  const copied = (page) => {
    const root = page.documentElement.cloneNode(true);
    for (const name of ['href', 'src']) {
      for (const element of root.querySelectorAll(`[${name}]`)) {
        if (typeof element[name] === 'string') element.setAttribute(name, element[name]);
      }
    }
    const live = [...page.documentElement.querySelectorAll('iframe')];
    const frames = [...root.querySelectorAll('iframe')];
    live.forEach((frame, index) => {
      const inner = frame.contentDocument;
      if (!inner || !inner.body || !inner.body.childNodes.length) return;
      const section = page.createElement('section');
      section.setAttribute('data-frame', inner.location.href);
      section.append(...copied(inner).querySelector('body').childNodes);
      frames[index].replaceWith(section);
    });
    return root;
  };
  return '<!doctype html>' + copied(document).outerHTML;
}"#;
const SCROLL_SCRIPT: &str = r#"async () => {
  let last = -1;
  for (let round = 0; round < 25; round++) {
    const height = document.documentElement.scrollHeight;
    if (height === last) break;
    last = height;
    window.scrollTo(0, height);
    await new Promise((resolve) => setTimeout(resolve, 400));
  }
  return last;
}"#;
const STATUS_SCRIPT: &str = "() => { const entry = performance.getEntriesByType('navigation')[0]; return entry && entry.responseStatus ? entry.responseStatus : 0; }";

#[derive(Debug, Clone)]
pub struct CdpSettings {
    pub endpoint: String,
    pub proxy: Option<String>,
    pub named_proxies: HashMap<String, String>,
    pub user_agent: Option<String>,
    pub connect_timeout: Duration,
    pub command_timeout: Duration,
}

pub struct CdpBrowserEngine {
    settings: CdpSettings,
    connection: AsyncMutex<Option<Arc<CdpConnection>>>,
}

struct CdpConnection {
    browser: Browser,
    is_alive: Arc<AtomicBool>,
    handler: JoinHandle<()>,
}

struct CdpBrowserPage {
    connection: Arc<CdpConnection>,
    context: BrowserContextId,
    page: Page,
    timeout: Duration,
    exchanges: Arc<Mutex<Vec<PageExchange>>>,
    due_bodies: Arc<AtomicUsize>,
    recorder: Option<JoinHandle<()>>,
    header_writer: Option<JoinHandle<()>>,
    landing: Arc<Mutex<Landing>>,
    landing_watcher: JoinHandle<()>,
    answered: Arc<Mutex<Vec<String>>>,
    should_include_frames: bool,
    is_closed: AtomicBool,
}

impl CdpBrowserEngine {
    pub fn new(settings: CdpSettings) -> Self {
        Self {
            settings,
            connection: AsyncMutex::new(None),
        }
    }

    pub async fn is_reachable(&self) -> bool {
        self.connection().await.is_ok()
    }

    async fn connection(&self) -> BrowseResult<Arc<CdpConnection>> {
        let mut held = self.connection.lock().await;
        if let Some(connection) = held.as_ref()
            && connection.is_alive.load(Ordering::SeqCst)
        {
            return Ok(Arc::clone(connection));
        }
        let config = HandlerConfig {
            ignore_https_errors: false,
            viewport: None,
            request_timeout: self.settings.command_timeout,
            ..HandlerConfig::default()
        };
        let connecting = Browser::connect_with_config(self.settings.endpoint.clone(), config);
        let (browser, mut handler) = timeout(self.settings.connect_timeout, connecting)
            .await
            .map_err(|_| unavailable("the browser did not answer in time"))?
            .map_err(|error| unavailable(format!("the browser could not be reached: {error}")))?;
        let is_alive = Arc::new(AtomicBool::new(true));
        let alive = Arc::clone(&is_alive);
        let handler = tokio::spawn(async move {
            while let Some(received) = handler.next().await {
                if matches!(received, Err(CdpError::Ws(_) | CdpError::Io(_))) {
                    break;
                }
            }
            drop(handler);
            alive.store(false, Ordering::SeqCst);
        });
        let connection = Arc::new(CdpConnection {
            browser,
            is_alive,
            handler,
        });
        *held = Some(Arc::clone(&connection));
        Ok(connection)
    }
}

impl Drop for CdpConnection {
    fn drop(&mut self) {
        self.handler.abort();
    }
}

#[async_trait]
impl BrowserEngine for CdpBrowserEngine {
    fn name(&self) -> &str {
        "cdp"
    }

    fn is_available(&self) -> bool {
        true
    }

    async fn open(&self, options: &PageOptions) -> BrowseResult<Box<dyn BrowserPage>> {
        let connection = self.connection().await?;
        let mut context_params = CreateBrowserContextParams::builder().dispose_on_detach(true);
        let proxy = match &options.proxy {
            Some(name) => Some(self.settings.named_proxies.get(name).ok_or_else(|| {
                unavailable(format!("the browser has no way to the proxy {name}"))
            })?),
            None => self.settings.proxy.as_ref(),
        };
        if let Some(proxy) = proxy {
            context_params = context_params
                .proxy_server(proxy.clone())
                .proxy_bypass_list("<-loopback>");
        }
        let context = connection
            .browser
            .create_browser_context(context_params.build())
            .await
            .map_err(cdp_failure)?;
        let opened = self.open_in_context(&connection, &context, options).await;
        match opened {
            Ok(page) => Ok(page),
            Err(failure) => {
                let _ = connection.browser.dispose_browser_context(context).await;
                Err(failure)
            }
        }
    }
}

impl CdpBrowserEngine {
    async fn open_in_context(
        &self,
        connection: &Arc<CdpConnection>,
        context: &BrowserContextId,
        options: &PageOptions,
    ) -> BrowseResult<Box<dyn BrowserPage>> {
        if !options.cookies.is_empty() {
            let cookies = options
                .cookies
                .iter()
                .map(cookie_param)
                .collect::<BrowseResult<Vec<_>>>()?;
            let mut params = SetCookiesParams::new(cookies);
            params.browser_context_id = Some(context.clone());
            connection
                .browser
                .execute(params)
                .await
                .map_err(cdp_failure)?;
        }
        let target = CreateTargetParams::builder()
            .url("about:blank")
            .browser_context_id(context.clone())
            .build()
            .map_err(|error| unavailable(format!("the page could not be described: {error}")))?;
        let page = connection
            .browser
            .new_page(target)
            .await
            .map_err(cdp_failure)?;
        page.execute(SetDeviceMetricsOverrideParams::new(
            i64::from(options.viewport.width),
            i64::from(options.viewport.height),
            1.0,
            false,
        ))
        .await
        .map_err(cdp_failure)?;
        if let Some(user_agent) = &self.settings.user_agent {
            page.execute(SetUserAgentOverrideParams::new(user_agent.clone()))
                .await
                .map_err(cdp_failure)?;
        }
        page.execute(
            EnableParams::builder()
                .max_total_buffer_size(MAX_BODIES_BUFFER_BYTES)
                .max_resource_buffer_size(MAX_BODY_BUFFER_BYTES)
                .build(),
        )
        .await
        .map_err(cdp_failure)?;
        let header_writer = if options.headers.is_empty() && options.blocked.is_empty() {
            None
        } else {
            let blocked = options.blocked.clone();
            Some(intercept_requests(&page, options.headers.clone(), blocked).await?)
        };
        let landing = Arc::new(Mutex::new(Landing::default()));
        let answered = Arc::new(Mutex::new(Vec::new()));
        let landing_watcher =
            watch_landing(&page, Arc::clone(&landing), Arc::clone(&answered)).await?;
        let exchanges = Arc::new(Mutex::new(Vec::new()));
        let due_bodies = Arc::new(AtomicUsize::new(0));
        let recorder = match &options.network {
            Some(filter) => {
                let recording = Recording {
                    exchanges: Arc::clone(&exchanges),
                    due_bodies: Arc::clone(&due_bodies),
                };
                Some(record_exchanges(&page, filter.clone(), recording).await?)
            }
            None => None,
        };
        Ok(Box::new(CdpBrowserPage {
            connection: Arc::clone(connection),
            context: context.clone(),
            page,
            timeout: options.timeout,
            exchanges,
            due_bodies,
            recorder,
            header_writer,
            landing,
            landing_watcher,
            answered,
            should_include_frames: options.should_include_frames,
            is_closed: AtomicBool::new(false),
        }))
    }
}

impl CdpBrowserPage {
    async fn call(&self, function: &str, argument: &Value) -> BrowseResult<Value> {
        let expression = format!(
            "(async () => {{ const __subject = ({function}); const __argument = {argument}; \
             return typeof __subject === 'function' ? await __subject(__argument) : await __subject; }})()"
        );
        let params = EvaluateParams::builder()
            .expression(expression)
            .await_promise(true)
            .return_by_value(true)
            .user_gesture(true)
            .build()
            .map_err(|error| BrowseFailure::new(BrowseFailureKind::Script, error))?;
        let deadline = Instant::now() + NAVIGATION_GRACE;
        loop {
            match self.page.evaluate_expression(params.clone()).await {
                Ok(result) => return Ok(result.value().cloned().unwrap_or(Value::Null)),
                Err(error) if is_between_documents(&error) && Instant::now() < deadline => {
                    sleep(POLL_INTERVAL).await;
                }
                Err(error) => return Err(script_failure(error)),
            }
        }
    }

    async fn call_with_frames(&self, function: &str, argument: &Value) -> BrowseResult<Value> {
        let scoped = format!("(argument) => {{ {WITH_FRAMES} return ({function})(argument); }}");
        self.call(&scoped, argument).await
    }

    async fn point(&self, selector: &str) -> BrowseResult<Point> {
        let located = self.wait_for(selector).await?;
        let point = self.call_with_frames(POINT_SCRIPT, &json!(located)).await?;
        match (point[0].as_f64(), point[1].as_f64()) {
            (Some(x), Some(y)) => Ok(Point::new(x, y)),
            _ => Err(BrowseFailure::new(
                BrowseFailureKind::ElementNotFound,
                "the element is gone",
            )),
        }
    }

    fn forget_responses(&self) {
        self.answered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    async fn wait_for_response(&self, part: &str) -> BrowseResult<()> {
        let deadline = Instant::now() + self.timeout.min(MAX_WAIT_ACTION);
        loop {
            let has_answered = self
                .answered
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .any(|address| address.contains(part));
            if has_answered {
                self.settle().await;
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(BrowseFailure::new(
                    BrowseFailureKind::Timeout,
                    format!("no response came from an address containing {part}"),
                ));
            }
            sleep(POLL_INTERVAL).await;
        }
    }

    async fn wait_for(&self, selector: &str) -> BrowseResult<String> {
        let deadline = Instant::now() + self.timeout.min(MAX_WAIT_ACTION);
        loop {
            if let Value::String(located) = self
                .call_with_frames(LOCATE_SCRIPT, &json!(selector))
                .await?
                && self
                    .call_with_frames(VISIBLE_SCRIPT, &json!(located))
                    .await?
                    == Value::Bool(true)
            {
                return Ok(located);
            }
            if Instant::now() >= deadline {
                return Err(BrowseFailure::new(
                    BrowseFailureKind::ElementNotFound,
                    format!("no visible element matches {selector}"),
                ));
            }
            sleep(POLL_INTERVAL).await;
        }
    }

    async fn element(&self, selector: &str) -> BrowseResult<Element> {
        let located = self.wait_for(selector).await?;
        let element = self.page.find_element(located).await.map_err(cdp_failure)?;
        element.scroll_into_view().await.map_err(cdp_failure)?;
        Ok(element)
    }

    async fn wait_for_address(&self, part: &str) -> BrowseResult<()> {
        let deadline = Instant::now() + self.timeout.min(MAX_WAIT_ACTION);
        loop {
            let current = self
                .page
                .url()
                .await
                .map_err(cdp_failure)?
                .unwrap_or_default();
            if current.contains(part) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(BrowseFailure::new(
                    BrowseFailureKind::Timeout,
                    format!("the address never contained {part}; it is {current}"),
                ));
            }
            sleep(POLL_INTERVAL).await;
        }
    }

    async fn settle(&self) {
        let _ = timeout(
            Duration::from_secs(4),
            self.call(SETTLE_SCRIPT, &Value::Null),
        )
        .await;
    }
}

#[async_trait]
impl BrowserPage for CdpBrowserPage {
    async fn invalid_selector(&self, selectors: &[&str]) -> BrowseResult<Option<usize>> {
        let unavailable = || {
            BrowseFailure::new(
                BrowseFailureKind::Unavailable,
                "cannot validate page selectors",
            )
        };
        let frame = self
            .page
            .mainframe()
            .await
            .map_err(cdp_failure)?
            .ok_or_else(unavailable)?;
        let world = CreateIsolatedWorldParams::builder()
            .frame_id(frame)
            .world_name("xplory-selector-check")
            .build()
            .map_err(|_| unavailable())?;
        let context = self
            .page
            .execute(world)
            .await
            .map_err(cdp_failure)?
            .result
            .execution_context_id;
        let expression = format!(
            "(() => {{ const doc = document.implementation.createHTMLDocument(''); return {}.findIndex(s => {{ try {{ doc.querySelector(s); return false; }} catch (e) {{ if (e.name === 'SyntaxError') return true; throw e; }} }}); }})()",
            json!(selectors)
        );
        let params = EvaluateParams::builder()
            .expression(expression)
            .context_id(context)
            .return_by_value(true)
            .build()
            .map_err(|_| unavailable())?;
        let result = self
            .page
            .evaluate_expression(params)
            .await
            .map_err(cdp_failure)?;
        match result.value().and_then(Value::as_i64) {
            Some(-1) => Ok(None),
            Some(index) if (0..selectors.len() as i64).contains(&index) => Ok(Some(index as usize)),
            _ => Err(unavailable()),
        }
    }

    async fn goto(&self, address: &WebAddress) -> BrowseResult<Landing> {
        *self
            .landing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Landing::default();
        self.forget_responses();
        match timeout(self.timeout, self.page.goto(address.as_str())).await {
            Err(_) => {
                return Err(BrowseFailure::new(
                    BrowseFailureKind::Timeout,
                    format!("{address} did not load in {} ms", self.timeout.as_millis()),
                ));
            }
            Ok(Err(error)) => return Err(navigation_failure(address, &error)),
            Ok(Ok(_)) => {}
        }
        self.settle().await;
        let mut landing = self
            .landing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if landing.status == 0 {
            landing.status = self
                .call(STATUS_SCRIPT, &Value::Null)
                .await
                .ok()
                .and_then(|value| value.as_u64())
                .and_then(|status| u16::try_from(status).ok())
                .filter(|status| *status > 0)
                .unwrap_or(200);
        }
        Ok(landing)
    }

    async fn address(&self) -> BrowseResult<Option<WebAddress>> {
        let current = self.page.url().await.map_err(cdp_failure)?;
        Ok(current.and_then(|url| WebAddress::new(&url).ok()))
    }

    async fn content(&self) -> BrowseResult<String> {
        if self.should_include_frames {
            let content = self.call(CONTENT_WITH_FRAMES_SCRIPT, &Value::Null).await?;
            return Ok(content.as_str().unwrap_or_default().to_owned());
        }
        let deadline = Instant::now() + NAVIGATION_GRACE;
        loop {
            match self.page.content().await {
                Ok(content) => return Ok(content),
                Err(error) if is_between_documents(&error) && Instant::now() < deadline => {
                    sleep(POLL_INTERVAL).await;
                }
                Err(error) => return Err(cdp_failure(error)),
            }
        }
    }

    async fn evaluate(&self, script: &str, argument: &Value) -> BrowseResult<Value> {
        self.call(script, argument).await
    }

    async fn perform(&self, action: &PageAction) -> BrowseResult<()> {
        let is_wait = matches!(
            action,
            PageAction::WaitFor { .. }
                | PageAction::WaitForUrl { .. }
                | PageAction::WaitForResponse { .. }
                | PageAction::Wait { .. }
        );
        if !is_wait {
            self.forget_responses();
        }
        match action {
            PageAction::Click { selector } if selector.contains(FRAME_MARK) => {
                let point = self.point(selector).await?;
                self.page.click(point).await.map_err(cdp_failure)?;
                self.settle().await;
            }
            PageAction::Type { selector, text } if selector.contains(FRAME_MARK) => {
                let point = self.point(selector).await?;
                self.page.click(point).await.map_err(cdp_failure)?;
                self.page
                    .execute(InsertTextParams::new(text.clone()))
                    .await
                    .map_err(cdp_failure)?;
            }
            PageAction::Hover { selector } | PageAction::ScrollTo { selector }
                if selector.contains(FRAME_MARK) =>
            {
                let point = self.point(selector).await?;
                self.page.move_mouse(point).await.map_err(cdp_failure)?;
            }
            PageAction::Upload {
                selector,
                file_name,
                base64,
                media_type,
            } => {
                let located = self
                    .call_with_frames(LOCATE_SCRIPT, &json!(selector))
                    .await?;
                let media_type = media_type.as_deref().unwrap_or("application/octet-stream");
                let file = json!([located, file_name, media_type, base64]);
                self.call_with_frames(UPLOAD_SCRIPT, &file).await?;
                self.settle().await;
            }
            PageAction::WaitForResponse { contains } => self.wait_for_response(contains).await?,
            PageAction::Click { selector } => {
                let element = self.element(selector).await?;
                element.click().await.map_err(cdp_failure)?;
                self.settle().await;
            }
            PageAction::Fill { selector, value } | PageAction::Select { selector, value } => {
                let located = self.wait_for(selector).await?;
                self.call_with_frames(FILL_SCRIPT, &json!([located, value]))
                    .await?;
            }
            PageAction::Type { selector, text } => {
                let element = self.element(selector).await?;
                element.click().await.map_err(cdp_failure)?;
                element.type_str(text).await.map_err(cdp_failure)?;
            }
            PageAction::Check { selector } | PageAction::Uncheck { selector } => {
                let located = self.wait_for(selector).await?;
                let wanted = matches!(action, PageAction::Check { .. });
                self.call_with_frames(CHECK_SCRIPT, &json!([located, wanted]))
                    .await?;
            }
            PageAction::Press { key } => {
                let focused = match self.page.find_element(":focus").await {
                    Ok(element) => element,
                    Err(_) => self.page.find_element("body").await.map_err(cdp_failure)?,
                };
                focused.press_key(key).await.map_err(|error| {
                    BrowseFailure::new(
                        BrowseFailureKind::Script,
                        format!("the key {key} could not be pressed: {error}"),
                    )
                })?;
                self.settle().await;
            }
            PageAction::Hover { selector } => {
                self.element(selector)
                    .await?
                    .hover()
                    .await
                    .map_err(cdp_failure)?;
            }
            PageAction::ScrollToBottom {} => {
                self.call(SCROLL_SCRIPT, &Value::Null).await?;
            }
            PageAction::ScrollTo { selector } => {
                self.element(selector).await?;
            }
            PageAction::WaitFor { selector } => {
                self.wait_for(selector).await?;
            }
            PageAction::WaitForUrl { contains } => self.wait_for_address(contains).await?,
            PageAction::GoBack {} => {
                let _ = self.call("() => { history.back(); }", &Value::Null).await;
                sleep(POLL_INTERVAL).await;
                self.settle().await;
            }
            PageAction::Reload {} => {
                self.page.reload().await.map_err(cdp_failure)?;
                self.settle().await;
            }
            PageAction::Wait { milliseconds } => {
                sleep(Duration::from_millis(*milliseconds)).await;
            }
        }
        Ok(())
    }

    async fn screenshot(&self, should_capture_full_page: bool) -> BrowseResult<Bytes> {
        let params = ScreenshotParams::builder()
            .full_page(should_capture_full_page)
            .build();
        self.page
            .screenshot(params)
            .await
            .map(Bytes::from)
            .map_err(cdp_failure)
    }

    async fn accessibility(&self) -> BrowseResult<Vec<AccessibleNode>> {
        let tree = self
            .page
            .execute(GetFullAxTreeParams::default())
            .await
            .map_err(cdp_failure)?;
        let text =
            |value: &Option<chromiumoxide::cdp::browser_protocol::accessibility::AxValue>| {
                value
                    .as_ref()
                    .and_then(|value| value.value.as_ref())
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .filter(|text| !text.is_empty())
            };
        let nodes = tree
            .result
            .nodes
            .iter()
            .filter(|node| !node.ignored)
            .filter_map(|node| {
                let role = text(&node.role)?;
                let name = text(&node.name);
                if name.is_none()
                    && matches!(
                        role.as_str(),
                        "generic" | "none" | "InlineTextBox" | "StaticText"
                    )
                {
                    return None;
                }
                Some(AccessibleNode {
                    role,
                    name,
                    value: text(&node.value),
                })
            })
            .take(MAX_ACCESSIBILITY_NODES)
            .collect();
        Ok(nodes)
    }

    async fn exchanges(&self) -> Vec<PageExchange> {
        let deadline = Instant::now() + MAX_WAIT_FOR_BODIES;
        while self.due_bodies.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
            sleep(POLL_INTERVAL).await;
        }
        self.exchanges
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    async fn cookies(&self) -> BrowseResult<Vec<BrowserCookie>> {
        let params = GetCookiesParams::builder()
            .browser_context_id(self.context.clone())
            .build();
        let cookies = self
            .connection
            .browser
            .execute(params)
            .await
            .map_err(cdp_failure)?;
        Ok(cookies
            .result
            .cookies
            .iter()
            .map(|cookie| BrowserCookie {
                name: cookie.name.clone(),
                value: cookie.value.clone(),
                domain: cookie.domain.clone(),
                path: cookie.path.clone(),
                expires: (!cookie.session && cookie.expires > 0.0).then_some(cookie.expires as i64),
                http_only: cookie.http_only,
                secure: cookie.secure,
                same_site: cookie
                    .same_site
                    .as_ref()
                    .map(|same_site| same_site.as_ref().to_owned()),
            })
            .collect())
    }

    async fn close(&self) -> BrowseResult<()> {
        if self.is_closed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        for task in self.recorder.iter().chain(&self.header_writer) {
            task.abort();
        }
        self.landing_watcher.abort();
        let closed = self.page.clone().close().await;
        let disposed = self
            .connection
            .browser
            .dispose_browser_context(self.context.clone())
            .await;
        closed.and(disposed).map_err(cdp_failure)
    }
}

impl Drop for CdpBrowserPage {
    fn drop(&mut self) {
        for task in self.recorder.iter().chain(&self.header_writer) {
            task.abort();
        }
        self.landing_watcher.abort();
        if self.is_closed.load(Ordering::SeqCst) {
            return;
        }
        let connection = Arc::clone(&self.connection);
        let context = self.context.clone();
        let page = self.page.clone();
        tokio::spawn(async move {
            let _ = page.close().await;
            let _ = connection.browser.dispose_browser_context(context).await;
        });
    }
}

async fn watch_landing(
    page: &Page,
    landing: Arc<Mutex<Landing>>,
    answered: Arc<Mutex<Vec<String>>>,
) -> BrowseResult<JoinHandle<()>> {
    let main_frame = page.mainframe().await.map_err(cdp_failure)?;
    let mut requests = page
        .event_listener::<EventRequestWillBeSent>()
        .await
        .map_err(cdp_failure)?;
    let mut responses = page
        .event_listener::<EventResponseReceived>()
        .await
        .map_err(cdp_failure)?;
    Ok(tokio::spawn(async move {
        loop {
            tokio::select! {
                Some(request) = requests.next() => {
                    let is_main_redirect = request.r#type == Some(ResourceType::Document)
                        && request.frame_id == main_frame
                        && request.redirect_response.is_some();
                    if is_main_redirect {
                        landing.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).redirects += 1;
                    }
                }
                Some(response) = responses.next() => {
                    let mut answered = answered.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    if answered.len() < MAX_EXCHANGES {
                        answered.push(response.response.url.clone());
                    }
                    drop(answered);
                    if response.r#type != ResourceType::Document || response.frame_id != main_frame {
                        continue;
                    }
                    let mut landing = landing.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    landing.status = u16::try_from(response.response.status).unwrap_or_default();
                    landing.headers = response
                        .response
                        .headers
                        .inner()
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter_map(|(name, value)| Some((name.to_ascii_lowercase(), value.as_str()?.to_owned())))
                        .collect();
                }
                else => break,
            }
        }
    }))
}

struct Recording {
    exchanges: Arc<Mutex<Vec<PageExchange>>>,
    due_bodies: Arc<AtomicUsize>,
}

async fn record_exchanges(
    page: &Page,
    filter: NetworkFilter,
    recording: Recording,
) -> BrowseResult<JoinHandle<()>> {
    let mut requests = page
        .event_listener::<EventRequestWillBeSent>()
        .await
        .map_err(cdp_failure)?;
    let mut responses = page
        .event_listener::<EventResponseReceived>()
        .await
        .map_err(cdp_failure)?;
    let mut finished = page
        .event_listener::<EventLoadingFinished>()
        .await
        .map_err(cdp_failure)?;
    let page = page.clone();
    Ok(tokio::spawn(async move {
        let mut method_by_request = HashMap::new();
        let mut awaited = HashMap::new();
        let mut finished_early = HashSet::new();
        let Recording {
            exchanges: recorded,
            due_bodies,
        } = recording;
        let mut body_shares = BodyShares::new(MAX_CAPTURED_BODIES, filter.bodies_of.clone());
        loop {
            let ready = tokio::select! {
                biased;
                Some(event) = requests.next() => {
                    method_by_request.insert(event.request_id.clone(), event.request.method.clone());
                    continue;
                }
                Some(event) = responses.next() => {
                    let method = method_by_request.remove(&event.request_id);
                    if !filter.admits(&event.response.url) {
                        continue;
                    }
                    let mut recorded = recorded.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    if recorded.len() >= MAX_EXCHANGES {
                        continue;
                    }
                    let index = recorded.len();
                    recorded.push(PageExchange {
                        address: event.response.url.clone(),
                        method: method.unwrap_or_else(|| "GET".to_owned()),
                        status: u16::try_from(event.response.status).ok(),
                        resource_kind: event.r#type.as_ref().to_ascii_lowercase(),
                        content_type: Some(event.response.mime_type.clone()).filter(|kind| !kind.is_empty()),
                        body: None,
                        is_truncated: false,
                    });
                    if !body_shares.take(&event.response.url) {
                        continue;
                    }
                    due_bodies.fetch_add(1, Ordering::SeqCst);
                    if !finished_early.remove(&event.request_id) {
                        awaited.insert(event.request_id.clone(), index);
                        continue;
                    }
                    (event.request_id.clone(), index)
                }
                Some(event) = finished.next() => {
                    let Some(index) = awaited.remove(&event.request_id) else {
                        if finished_early.len() < MAX_EXCHANGES {
                            finished_early.insert(event.request_id.clone());
                        }
                        continue;
                    };
                    (event.request_id.clone(), index)
                }
                else => break,
            };
            let (request_id, index) = ready;
            let body = page
                .execute(GetResponseBodyParams::new(request_id))
                .await
                .ok()
                .filter(|body| !body.base64_encoded);
            let mut recorded = recorded
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let (Some(exchange), Some(body)) = (recorded.get_mut(index), body) {
                exchange.is_truncated = body.body.chars().count() > MAX_CAPTURED_CHARS;
                exchange.body = Some(body.body.chars().take(MAX_CAPTURED_CHARS).collect());
            }
            due_bodies.fetch_sub(1, Ordering::SeqCst);
        }
    }))
}

fn is_blocked(blocked: &[BlockedResource], kind: &ResourceType) -> bool {
    blocked.iter().any(|blocked| match blocked {
        BlockedResource::Image => *kind == ResourceType::Image,
        BlockedResource::Font => *kind == ResourceType::Font,
        BlockedResource::Media => *kind == ResourceType::Media,
        BlockedResource::Stylesheet => *kind == ResourceType::Stylesheet,
    })
}

async fn intercept_requests(
    page: &Page,
    headers: ScopedHeaders,
    blocked: Vec<BlockedResource>,
) -> BrowseResult<JoinHandle<()>> {
    let mut paused = page
        .event_listener::<EventRequestPaused>()
        .await
        .map_err(cdp_failure)?;
    page.execute(InterceptParams::default())
        .await
        .map_err(cdp_failure)?;
    let page = page.clone();
    Ok(tokio::spawn(async move {
        while let Some(event) = paused.next().await {
            if is_blocked(&blocked, &event.resource_type) {
                let refused =
                    FailRequestParams::new(event.request_id.clone(), ErrorReason::BlockedByClient);
                let _ = page.execute(refused).await;
                continue;
            }
            let mut resumed = ContinueRequestParams::new(event.request_id.clone());
            resumed.headers = WebAddress::new(&event.request.url)
                .ok()
                .map(|destination| headers.reaching(&destination))
                .filter(|added| !added.is_empty())
                .map(|added| merged_headers(event.request.headers.inner(), &added));
            let _ = page.execute(resumed).await;
        }
    }))
}

fn merged_headers(sent: &Value, added: &[(&str, &str)]) -> Vec<HeaderEntry> {
    let kept = sent
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| {
            !added
                .iter()
                .any(|(other, _)| name.eq_ignore_ascii_case(other))
        })
        .filter_map(|(name, value)| Some(HeaderEntry::new(name.clone(), value.as_str()?)));
    kept.chain(
        added
            .iter()
            .map(|(name, value)| HeaderEntry::new(*name, *value)),
    )
    .collect()
}

fn cookie_param(cookie: &BrowserCookie) -> BrowseResult<CookieParam> {
    let mut document = json!({
        "name": cookie.name,
        "value": cookie.value,
        "domain": cookie.domain,
        "path": cookie.path,
        "secure": cookie.secure,
        "httpOnly": cookie.http_only,
    });
    if let Some(expires) = cookie.expires.filter(|expires| *expires > 0) {
        document["expires"] = json!(expires);
    }
    if let Some(same_site) = cookie
        .same_site
        .as_deref()
        .filter(|same_site| matches!(*same_site, "Strict" | "Lax" | "None"))
    {
        document["sameSite"] = json!(same_site);
    }
    serde_json::from_value(document).map_err(|_| {
        unavailable(format!(
            "the cookie {} cannot be given to the browser",
            cookie.name
        ))
    })
}

fn unavailable(detail: impl Into<String>) -> BrowseFailure {
    BrowseFailure::new(BrowseFailureKind::Unavailable, detail)
}

fn is_between_documents(error: &CdpError) -> bool {
    error
        .to_string()
        .contains("Cannot find context with specified id")
}

fn cdp_failure(error: CdpError) -> BrowseFailure {
    match error {
        CdpError::Timeout => BrowseFailure::new(
            BrowseFailureKind::Timeout,
            "the browser did not answer in time",
        ),
        CdpError::JavascriptException(details) => {
            BrowseFailure::new(BrowseFailureKind::Script, exception_text(&details))
        }
        CdpError::NotFound => {
            BrowseFailure::new(BrowseFailureKind::ElementNotFound, "the element is gone")
        }
        other => BrowseFailure::new(
            BrowseFailureKind::Unavailable,
            format!("the browser failed: {other}"),
        ),
    }
}

fn script_failure(error: CdpError) -> BrowseFailure {
    match error {
        CdpError::JavascriptException(details) => {
            BrowseFailure::new(BrowseFailureKind::Script, exception_text(&details))
        }
        CdpError::Timeout => BrowseFailure::new(
            BrowseFailureKind::Timeout,
            "the script did not finish in time",
        ),
        other => BrowseFailure::new(BrowseFailureKind::Script, other.to_string()),
    }
}

fn exception_text(details: &chromiumoxide::cdp::js_protocol::runtime::ExceptionDetails) -> String {
    details
        .exception
        .as_ref()
        .and_then(|exception| exception.description.clone())
        .unwrap_or_else(|| details.text.clone())
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn navigation_failure(address: &WebAddress, error: &CdpError) -> BrowseFailure {
    let text = error.to_string();
    if text.contains("ERR_TUNNEL_CONNECTION_FAILED") || text.contains("ERR_PROXY") {
        return BrowseFailure::new(
            BrowseFailureKind::BlockedAddress,
            format!("{} was refused by the destination policy", address.host()),
        );
    }
    if matches!(error, CdpError::Timeout) {
        return BrowseFailure::new(
            BrowseFailureKind::Timeout,
            format!("{address} did not load in time"),
        );
    }
    BrowseFailure::new(
        BrowseFailureKind::Navigation,
        format!("{address} could not be loaded: {text}"),
    )
}
