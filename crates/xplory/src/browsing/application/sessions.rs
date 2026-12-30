use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::timeout;
use xplory_address::WebAddress;

use crate::access::contract::{Budget, Caller, Capability, Cost, KeyId};
use crate::browsing::contract::{
    RunSessionCommand, SessionDto, SessionRunDto, SessionStep, SessionStepCommand, SessionStepDto,
    SessionView, SessionViewDto, Viewport, check_filled,
};
use crate::browsing::domain::{
    BrowseFailure, BrowseFailureKind, BrowseResult, DestinationGuard, PageOptions, ProfileName,
    ScopedHeaders,
};
use crate::kernel::{Clock, DomainError, IdGenerator, Result};

use super::browsing_settings::BrowsingSettings;
use super::kept_text::KeptText;
use super::page_pool::{OpenPage, PagePool};
use super::render_page::{browse_error, preflight};

pub const MAX_STEPS: usize = 50;
const FIND_SCRIPT: &str = r#"(needle) => {
  const lowered = needle.toLowerCase();
  const matches = [];
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_ELEMENT);
  while (walker.nextNode() && matches.length < 50) {
    const element = walker.currentNode;
    if (['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE'].includes(element.tagName)) continue;
    const own = Array.from(element.childNodes)
      .filter((node) => node.nodeType === Node.TEXT_NODE)
      .map((node) => node.textContent)
      .join(' ')
      .trim();
    const label = own || element.getAttribute('aria-label') || element.getAttribute('placeholder') || '';
    if (!label.toLowerCase().includes(lowered)) continue;
    let selector = element.tagName.toLowerCase();
    if (element.id) selector += '#' + CSS.escape(element.id);
    else if (element.getAttribute('name')) selector += '[name="' + element.getAttribute('name') + '"]';
    matches.push({ selector, tag: element.tagName.toLowerCase(), text: label.slice(0, 200), ...(element.href ? { href: element.href } : {}) });
  }
  return matches;
}"#;
const TEXT_SCRIPT: &str = "() => document.body ? document.body.innerText : ''";

pub struct SessionRegistry {
    pool: Arc<PagePool>,
    guard: Arc<dyn DestinationGuard>,
    ids: Arc<dyn IdGenerator>,
    clock: Arc<dyn Clock>,
    settings: BrowsingSettings,
    book: Mutex<SessionBook>,
}

#[derive(Default)]
struct SessionBook {
    session_by_id: HashMap<String, Arc<Session>>,
    opening_by_owner: HashMap<KeyId, usize>,
}

struct SessionPlace {
    registry: Arc<SessionRegistry>,
    owner: KeyId,
}

struct Session {
    id: String,
    owner: KeyId,
    profile: Option<ProfileName>,
    opened_at: DateTime<Utc>,
    last_used_at: Mutex<DateTime<Utc>>,
    url: Mutex<Option<String>>,
    open: AsyncMutex<Option<OpenPage>>,
}

pub struct OpenSession {
    registry: Arc<SessionRegistry>,
    budget: Budget,
}

pub struct RunSession {
    registry: Arc<SessionRegistry>,
}

pub struct RunSessionStep {
    registry: Arc<SessionRegistry>,
}

pub struct CloseSession {
    registry: Arc<SessionRegistry>,
}

pub struct ListSessions {
    registry: Arc<SessionRegistry>,
}

pub struct CloseIdleSessions {
    registry: Arc<SessionRegistry>,
    closed: AtomicU64,
    failed: AtomicU64,
}

impl SessionRegistry {
    pub fn new(
        pool: Arc<PagePool>,
        guard: Arc<dyn DestinationGuard>,
        ids: Arc<dyn IdGenerator>,
        clock: Arc<dyn Clock>,
        settings: BrowsingSettings,
    ) -> Self {
        Self {
            pool,
            guard,
            ids,
            clock,
            settings,
            book: Mutex::new(SessionBook::default()),
        }
    }

    fn book(&self) -> MutexGuard<'_, SessionBook> {
        self.book
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn reserve(self: &Arc<Self>, owner: KeyId) -> Result<SessionPlace> {
        let mut book = self.book();
        let opening = book.opening_by_owner.get(&owner).copied().unwrap_or(0);
        let owned = opening
            + book
                .session_by_id
                .values()
                .filter(|session| session.owner == owner)
                .count();
        if owned >= self.settings.max_sessions_per_key {
            return Err(DomainError::conflict(format!(
                "this key already has {owned} open sessions; close one first"
            )));
        }
        book.opening_by_owner.insert(owner, opening + 1);
        Ok(SessionPlace {
            registry: Arc::clone(self),
            owner,
        })
    }

    fn sessions(&self) -> Vec<Arc<Session>> {
        self.book().session_by_id.values().map(Arc::clone).collect()
    }

    fn find(&self, caller: &Caller, session_id: &str) -> Result<Arc<Session>> {
        self.book()
            .session_by_id
            .get(session_id)
            .filter(|session| session.owner == caller.key_id() || caller.can(Capability::Admin))
            .map(Arc::clone)
            .ok_or_else(|| DomainError::not_found("session", session_id))
    }

    fn forget(&self, session_id: &str) -> Option<Arc<Session>> {
        self.book().session_by_id.remove(session_id)
    }
}

impl SessionPlace {
    fn fill(self, session: Arc<Session>) {
        self.registry
            .book()
            .session_by_id
            .insert(session.id.clone(), session);
    }
}

impl Drop for SessionPlace {
    fn drop(&mut self) {
        let mut book = self.registry.book();
        if let Some(opening) = book.opening_by_owner.get_mut(&self.owner) {
            *opening -= 1;
            if *opening == 0 {
                book.opening_by_owner.remove(&self.owner);
            }
        }
    }
}

impl Session {
    fn touch(&self, now: DateTime<Utc>) {
        *self
            .last_used_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = now;
    }

    fn last_used_at(&self) -> DateTime<Utc> {
        *self
            .last_used_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn land(&self, url: Option<String>) {
        *self
            .url
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = url;
    }

    fn dto(&self) -> SessionDto {
        SessionDto {
            id: self.id.clone(),
            profile: self.profile.as_ref().map(ToString::to_string),
            url: self
                .url
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            opened_at: self.opened_at.to_rfc3339(),
            last_used_at: self.last_used_at().to_rfc3339(),
        }
    }

    async fn close(&self) -> BrowseResult<()> {
        match self.open.lock().await.take() {
            Some(open) => open.close().await,
            None => Ok(()),
        }
    }
}

impl OpenSession {
    pub fn new(registry: Arc<SessionRegistry>, budget: Budget) -> Self {
        Self { registry, budget }
    }

    pub fn cost(&self) -> Cost {
        self.registry.settings.session_cost
    }

    pub async fn execute(
        &self,
        caller: Caller,
        profile: Option<String>,
        viewport: Option<Viewport>,
    ) -> Result<SessionDto> {
        caller.require(Capability::Render)?;
        let profile = profile
            .map(|name| {
                caller.require_profile(&name)?;
                ProfileName::new(&name)
            })
            .transpose()?;
        let registry = &self.registry;
        let place = registry.reserve(caller.key_id())?;
        let mut hold = self.budget.hold_exactly(&caller, self.cost()).await?;
        hold.spend(self.cost());
        let opened = registry
            .pool
            .open(
                PageOptions {
                    viewport: viewport.unwrap_or(Viewport::DESKTOP),
                    timeout: registry.settings.page_timeout,
                    headers: ScopedHeaders::none(),
                    cookies: Vec::new(),
                    blocked: Vec::new(),
                    network: None,
                    should_include_frames: false,
                    proxy: None,
                },
                profile.clone(),
                registry.settings.page_timeout,
            )
            .await;
        let open = match opened {
            Ok(open) => open,
            Err(failure) => {
                hold.take_back(self.cost());
                hold.settle().await;
                return Err(browse_error(failure));
            }
        };
        hold.settle().await;
        let now = registry.clock.now();
        let session = Arc::new(Session {
            id: registry.ids.generate().to_string(),
            owner: caller.key_id(),
            profile,
            opened_at: now,
            last_used_at: Mutex::new(now),
            url: Mutex::new(None),
            open: AsyncMutex::new(Some(open)),
        });
        place.fill(Arc::clone(&session));
        Ok(session.dto())
    }
}

impl SessionRegistry {
    async fn perform(
        &self,
        session: &Session,
        open: &OpenPage,
        step: &SessionStep,
    ) -> Result<SessionStepDto> {
        session.touch(self.clock.now());
        let deadline = self.settings.page_timeout;
        let outcome = match timeout(deadline, self.run(open, step)).await {
            Ok(outcome) => outcome,
            Err(_) => Err(BrowseFailure::new(
                BrowseFailureKind::Timeout,
                format!("the step took longer than {} ms", deadline.as_millis()),
            )),
        };
        if let Ok(answer) = &outcome {
            session.land(answer.url.clone());
        }
        outcome.map_err(browse_error)
    }

    async fn show(
        &self,
        session: &Session,
        open: &OpenPage,
        view: SessionView,
    ) -> Result<SessionViewDto> {
        let is_blank = open
            .page()
            .map_err(browse_error)?
            .address()
            .await
            .map_err(browse_error)?
            .is_none();
        if is_blank {
            return Err(DomainError::conflict(
                "the session has not opened a page yet; send a goto step first",
            ));
        }
        let shown = self.perform(session, open, &SessionStep::Content).await?;
        let full_page = match view {
            SessionView::Markup => None,
            SessionView::WithViewportPicture => Some(false),
            SessionView::WithWholePicture => Some(true),
        };
        let screenshot_base64 = match full_page {
            None => None,
            Some(full_page) => {
                self.perform(session, open, &SessionStep::Screenshot { full_page })
                    .await?
                    .screenshot_base64
            }
        };
        Ok(SessionViewDto {
            url: shown.url.unwrap_or_default(),
            content: shown.content.unwrap_or_default(),
            is_truncated: shown.is_truncated,
            screenshot_base64,
        })
    }

    async fn run(&self, open: &OpenPage, step: &SessionStep) -> BrowseResult<SessionStepDto> {
        let page = open.page()?;
        let mut answer = SessionStepDto {
            url: None,
            status: None,
            value: None,
            content: None,
            is_truncated: false,
            screenshot_base64: None,
        };
        match step {
            SessionStep::Goto { url, ignore_robots } => {
                let address = WebAddress::new(url).map_err(|error| {
                    BrowseFailure::new(BrowseFailureKind::Navigation, error.to_string())
                })?;
                self.guard
                    .admit_navigation(&address, !ignore_robots)
                    .await?;
                answer.status = Some(page.goto(&address).await?.status);
            }
            SessionStep::Act { action } => page.perform(action).await?,
            SessionStep::Evaluate { script, argument } => {
                answer.value = Some(page.evaluate(script, argument).await?)
            }
            SessionStep::Content => {
                let kept = KeptText::within(page.content().await?, self.settings.max_content_chars);
                answer.is_truncated = kept.is_truncated;
                answer.content = Some(kept.text);
            }
            SessionStep::Text => {
                let text = page.evaluate(TEXT_SCRIPT, &Value::Null).await?;
                let kept = KeptText::within(
                    text.as_str().unwrap_or_default().to_owned(),
                    self.settings.max_content_chars,
                );
                answer.is_truncated = kept.is_truncated;
                answer.content = Some(kept.text);
            }
            SessionStep::Find { text } => {
                answer.value = Some(page.evaluate(FIND_SCRIPT, &json!(text)).await?)
            }
            SessionStep::Screenshot { full_page } => {
                answer.screenshot_base64 =
                    Some(STANDARD.encode(page.screenshot(*full_page).await?));
            }
        }
        answer.url = page
            .address()
            .await?
            .map(|address| address.as_str().to_owned());
        Ok(answer)
    }
}

impl RunSession {
    pub fn new(registry: Arc<SessionRegistry>) -> Self {
        Self { registry }
    }

    pub async fn execute(&self, command: RunSessionCommand) -> Result<SessionRunDto> {
        let RunSessionCommand {
            caller,
            session_id,
            steps,
            view,
        } = command;
        caller.require(Capability::Render)?;
        if steps.len() > MAX_STEPS {
            return Err(DomainError::validation(
                "steps",
                format!("takes at most {MAX_STEPS} steps"),
            ));
        }
        for (index, step) in steps.iter().enumerate() {
            step.check(&caller).map_err(|error| in_step(index, error))?;
        }
        let session = self.registry.find(&caller, &session_id)?;
        let held = session.open.lock().await;
        let Some(open) = held.as_ref() else {
            return Err(DomainError::not_found("session", &session_id));
        };
        let selectors = steps
            .iter()
            .enumerate()
            .filter_map(|(index, step)| match step {
                SessionStep::Act { action } => action
                    .selector()
                    .map(|selector| (format!("steps[{index}].selector"), selector)),
                _ => None,
            });
        timeout(
            self.registry.settings.page_timeout,
            preflight(open, selectors),
        )
        .await
        .map_err(|_| DomainError::unavailable("checking the selectors timed out"))??;
        let mut answers = Vec::with_capacity(steps.len());
        for (index, step) in steps.iter().enumerate() {
            let answer = self
                .registry
                .perform(&session, open, step)
                .await
                .map_err(|error| at_step(index, error))?;
            answers.push(answer);
        }
        let view = match view {
            Some(view) => Some(self.registry.show(&session, open, view).await?),
            None => None,
        };
        Ok(SessionRunDto {
            steps: answers,
            view,
        })
    }
}

impl RunSessionStep {
    pub fn new(registry: Arc<SessionRegistry>) -> Self {
        Self { registry }
    }

    pub async fn execute(&self, command: SessionStepCommand) -> Result<SessionStepDto> {
        command.caller.require(Capability::Render)?;
        command.step.check(&command.caller)?;
        let session = self.registry.find(&command.caller, &command.session_id)?;
        let held = session.open.lock().await;
        let Some(open) = held.as_ref() else {
            return Err(DomainError::not_found("session", &command.session_id));
        };
        self.registry.perform(&session, open, &command.step).await
    }
}

impl SessionStep {
    fn check(&self, caller: &Caller) -> Result<()> {
        match self {
            Self::Goto { url, ignore_robots } => {
                if *ignore_robots {
                    caller.require(Capability::IgnoreRobots)?;
                }
                WebAddress::new(url)
                    .map(|_| ())
                    .map_err(|error| DomainError::validation("url", error.to_string()))
            }
            Self::Act { action } => action.check(),
            Self::Evaluate { script, .. } => check_filled("script", script),
            Self::Find { text } => check_filled("text", text),
            Self::Content | Self::Text | Self::Screenshot { .. } => Ok(()),
        }
    }
}

fn in_step(index: usize, error: DomainError) -> DomainError {
    match &error {
        DomainError::Validation { field, .. } => {
            let place = format!("steps[{index}].{field}");
            error.at(place)
        }
        _ => at_step(index, error),
    }
}

fn at_step(index: usize, error: DomainError) -> DomainError {
    let place = format!("steps[{index}]");
    let named = |detail: String| format!("{place}: {detail}");
    match error {
        DomainError::Validation { message, .. } => DomainError::validation(place, message),
        DomainError::Conflict(detail) => DomainError::Conflict(named(detail)),
        DomainError::Forbidden(detail) => DomainError::Forbidden(named(detail)),
        DomainError::Unavailable(detail) => DomainError::Unavailable(named(detail)),
        other => other,
    }
}

impl CloseSession {
    pub fn new(registry: Arc<SessionRegistry>) -> Self {
        Self { registry }
    }

    pub async fn execute(&self, caller: Caller, session_id: String) -> Result<()> {
        let session = self.registry.find(&caller, &session_id)?;
        self.registry.forget(&session.id);
        session.close().await.map_err(browse_error)
    }
}

impl ListSessions {
    pub fn new(registry: Arc<SessionRegistry>) -> Self {
        Self { registry }
    }

    pub async fn execute(&self, caller: Caller) -> Result<Vec<SessionDto>> {
        caller.require(Capability::Render)?;
        let mut sessions: Vec<SessionDto> = self
            .registry
            .sessions()
            .iter()
            .filter(|session| session.owner == caller.key_id() || caller.can(Capability::Admin))
            .map(|session| session.dto())
            .collect();
        sessions.sort_by(|left, right| left.opened_at.cmp(&right.opened_at));
        Ok(sessions)
    }
}

impl CloseIdleSessions {
    pub fn new(registry: Arc<SessionRegistry>) -> Self {
        Self {
            registry,
            closed: AtomicU64::default(),
            failed: AtomicU64::default(),
        }
    }

    pub fn closed(&self) -> u64 {
        self.closed.load(Ordering::Relaxed)
    }

    pub fn failed(&self) -> u64 {
        self.failed.load(Ordering::Relaxed)
    }

    pub async fn execute(&self) -> Result<usize> {
        let registry = &self.registry;
        let limit = registry
            .clock
            .before_now(registry.settings.session_idle_time);
        let mut closed = 0;
        for session in registry.sessions() {
            if session.last_used_at() > limit {
                continue;
            }
            if registry.forget(&session.id).is_none() {
                continue;
            }
            if session.close().await.is_ok() {
                self.closed.fetch_add(1, Ordering::Relaxed);
                closed += 1;
            } else {
                self.failed.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(closed)
    }

    pub async fn close_all(&self) -> usize {
        let mut closed = 0;
        for session in self.registry.sessions() {
            self.registry.forget(&session.id);
            if session.close().await.is_ok() {
                closed += 1;
            }
        }
        closed
    }
}
