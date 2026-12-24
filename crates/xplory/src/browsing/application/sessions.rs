use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::timeout;
use xplory_address::WebAddress;

use crate::access::contract::{Caller, Capability, KeyId};
use crate::browsing::contract::{
    SessionDto, SessionStep, SessionStepCommand, SessionStepDto, Viewport,
};
use crate::browsing::domain::{
    BrowseFailure, BrowseFailureKind, BrowseResult, DestinationGuard, PageOptions, ProfileName,
    ScopedHeaders,
};
use crate::kernel::{Clock, DomainError, IdGenerator, Result};

use super::browsing_settings::BrowsingSettings;
use super::page_pool::{OpenPage, PagePool};
use super::render_page::browse_error;

const FIND_SCRIPT: &str = r#"(needle) => {
  const lowered = needle.toLowerCase();
  const matches = [];
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_ELEMENT);
  while (walker.nextNode() && matches.length < 50) {
    const element = walker.currentNode;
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
    matches.push({ selector, tag: element.tagName.toLowerCase(), text: label.slice(0, 200), href: element.href || null });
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
    session_by_id: Mutex<HashMap<String, Arc<Session>>>,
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
            session_by_id: Mutex::new(HashMap::new()),
        }
    }

    fn sessions(&self) -> Vec<Arc<Session>> {
        self.session_by_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .map(Arc::clone)
            .collect()
    }

    fn find(&self, caller: &Caller, session_id: &str) -> Result<Arc<Session>> {
        self.session_by_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(session_id)
            .filter(|session| session.owner == caller.key_id() || caller.can(Capability::Admin))
            .map(Arc::clone)
            .ok_or_else(|| DomainError::not_found("session", session_id))
    }

    fn forget(&self, session_id: &str) -> Option<Arc<Session>> {
        self.session_by_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(session_id)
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
    pub fn new(registry: Arc<SessionRegistry>) -> Self {
        Self { registry }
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
        let owned = registry
            .sessions()
            .iter()
            .filter(|session| session.owner == caller.key_id())
            .count();
        if owned >= registry.settings.max_sessions_per_key {
            return Err(DomainError::conflict(format!(
                "this key already has {owned} open sessions; close one first"
            )));
        }
        let open = registry
            .pool
            .open(
                PageOptions {
                    viewport: viewport.unwrap_or(Viewport::DESKTOP),
                    timeout: registry.settings.page_timeout,
                    headers: ScopedHeaders::none(),
                    cookies: Vec::new(),
                    blocked: Vec::new(),
                    captures: Vec::new(),
                    should_include_frames: false,
                    proxy: None,
                    should_record_exchanges: false,
                },
                profile.clone(),
                registry.settings.page_timeout,
            )
            .await
            .map_err(browse_error)?;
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
        registry
            .session_by_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(session.id.clone(), Arc::clone(&session));
        Ok(session.dto())
    }
}

impl RunSessionStep {
    pub fn new(registry: Arc<SessionRegistry>) -> Self {
        Self { registry }
    }

    pub async fn execute(&self, command: SessionStepCommand) -> Result<SessionStepDto> {
        command.caller.require(Capability::Render)?;
        if command.should_ignore_robots {
            command.caller.require(Capability::IgnoreRobots)?;
        }
        let registry = &self.registry;
        let session = registry.find(&command.caller, &command.session_id)?;
        let guard = session.open.lock().await;
        let Some(open) = guard.as_ref() else {
            return Err(DomainError::not_found("session", &command.session_id));
        };
        session.touch(registry.clock.now());
        let deadline = registry.settings.page_timeout;
        let step = self.run(open, &command.step, !command.should_ignore_robots);
        let outcome = match timeout(deadline, step).await {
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

    async fn run(
        &self,
        open: &OpenPage,
        step: &SessionStep,
        should_obey_robots: bool,
    ) -> BrowseResult<SessionStepDto> {
        let page = open.page();
        let mut answer = SessionStepDto {
            url: None,
            status: None,
            value: None,
            content: None,
            screenshot_base64: None,
        };
        match step {
            SessionStep::Goto { url } => {
                let address = WebAddress::new(url).map_err(|error| {
                    BrowseFailure::new(BrowseFailureKind::Navigation, error.to_string())
                })?;
                self.registry
                    .guard
                    .admit_navigation(&address, should_obey_robots)
                    .await?;
                answer.status = Some(page.goto(&address).await?.status);
            }
            SessionStep::Act { action } => page.perform(action).await?,
            SessionStep::Evaluate { script, argument } => {
                answer.value = Some(page.evaluate(script, argument).await?)
            }
            SessionStep::Content => {
                answer.content = Some(
                    page.content()
                        .await?
                        .chars()
                        .take(self.registry.settings.max_content_chars)
                        .collect(),
                );
            }
            SessionStep::Text => {
                let text = page.evaluate(TEXT_SCRIPT, &Value::Null).await?;
                answer.content = Some(
                    text.as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(self.registry.settings.max_content_chars)
                        .collect(),
                );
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
        Self { registry }
    }

    pub async fn execute(&self) -> Result<usize> {
        let registry = &self.registry;
        let idle_time =
            TimeDelta::from_std(registry.settings.session_idle_time).unwrap_or(TimeDelta::MAX);
        let limit = registry.clock.now() - idle_time;
        let mut closed = 0;
        for session in registry.sessions() {
            if session.last_used_at() > limit {
                continue;
            }
            registry.forget(&session.id);
            if session.close().await.is_ok() {
                closed += 1;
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
