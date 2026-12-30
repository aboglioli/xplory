use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::time::{Instant, timeout_at};
use xplory_address::WebAddress;

use crate::browsing::contract::{
    PageAction, PageExchangeDto, RenderPageCommand, RenderedPageDto, selector_parts,
};
use crate::browsing::domain::{
    BrowseFailure, BrowseFailureKind, BrowseResult, BrowserCookie, DestinationGuard, PageExchange,
    PageOptions, ProfileName, ScopedHeaders,
};
use crate::kernel::{DomainError, OriginScope, Result};

use super::browsing_settings::BrowsingSettings;
use super::kept_text::KeptText;
use super::page_pool::{OpenPage, PagePool};

pub struct RenderPage {
    pool: Arc<PagePool>,
    guard: Arc<dyn DestinationGuard>,
    settings: BrowsingSettings,
}

impl RenderPage {
    pub fn new(
        pool: Arc<PagePool>,
        guard: Arc<dyn DestinationGuard>,
        settings: BrowsingSettings,
    ) -> Self {
        Self {
            pool,
            guard,
            settings,
        }
    }

    pub fn is_available(&self) -> bool {
        self.pool.is_available()
    }

    pub fn free_slots(&self) -> usize {
        self.pool.free_slots()
    }

    pub fn engine(&self) -> Option<String> {
        self.pool.engine_name()
    }

    pub async fn execute(&self, command: RenderPageCommand) -> Result<RenderedPageDto> {
        let address = WebAddress::new(&command.url)
            .map_err(|error| DomainError::validation("url", error.to_string()))?;
        let scope = OriginScope::new(
            WebAddress::new(&command.home_url)
                .map_err(|error| DomainError::validation("home_url", error.to_string()))?,
        );
        let profile = command
            .profile
            .as_deref()
            .map(ProfileName::new)
            .transpose()?;
        let allowed = Duration::from_millis(command.timeout_ms).min(self.settings.page_timeout);
        let started = Instant::now();
        let deadline = started + allowed;
        let took_too_long = || {
            BrowseFailure::new(
                BrowseFailureKind::Timeout,
                format!("the page took longer than {} ms", allowed.as_millis()),
            )
        };
        timeout_at(
            deadline,
            self.guard
                .admit_navigation(&address, command.should_obey_robots),
        )
        .await
        .unwrap_or_else(|_| Err(took_too_long()))
        .map_err(browse_error)?;
        let cookies = command
            .cookies
            .iter()
            .filter(|_| scope.is_home(&address))
            .map(|(name, value)| BrowserCookie {
                name: name.clone(),
                value: value.clone(),
                domain: address.host().to_owned(),
                path: "/".to_owned(),
                expires: None,
                http_only: false,
                secure: !address.is_insecure(),
                same_site: None,
            })
            .collect();
        let open = self
            .pool
            .open(
                PageOptions {
                    viewport: command.viewport,
                    timeout: allowed,
                    headers: ScopedHeaders::new(scope, command.headers.clone()),
                    cookies,
                    blocked: command.blocked.clone(),
                    network: command.network.clone(),
                    should_include_frames: command.should_include_frames,
                    proxy: command.proxy.clone(),
                },
                profile,
                deadline.saturating_duration_since(Instant::now()),
            )
            .await
            .map_err(browse_error)?;
        let outcome = timeout_at(deadline, async {
            let waiting = command
                .wait_for
                .as_deref()
                .map(|selector| ("page.wait_for".to_owned(), selector));
            let actions = command
                .actions
                .iter()
                .enumerate()
                .filter_map(|(index, action)| {
                    action
                        .selector()
                        .map(|selector| (format!("page.actions[{index}].selector"), selector))
                });
            preflight(&open, waiting.into_iter().chain(actions)).await?;
            self.drive(&open, &address, &command)
                .await
                .map_err(browse_error)
        })
        .await
        .unwrap_or_else(|_| Err(browse_error(took_too_long())));
        let closed = open.close().await;
        let mut rendered = outcome?;
        closed.map_err(browse_error)?;
        rendered.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(rendered)
    }

    async fn drive(
        &self,
        open: &OpenPage,
        address: &WebAddress,
        command: &RenderPageCommand,
    ) -> BrowseResult<RenderedPageDto> {
        let page = open.page()?;
        let landing = page.goto(address).await?;
        if let Some(selector) = &command.wait_for {
            page.perform(&PageAction::WaitFor {
                selector: selector.clone(),
            })
            .await?;
        }
        for action in &command.actions {
            page.perform(action).await?;
        }
        let content = KeptText::within(page.content().await?, self.settings.max_content_chars);
        let screenshot_base64 = if command.should_capture_screenshot {
            Some(STANDARD.encode(page.screenshot(command.should_capture_full_page).await?))
        } else {
            None
        };
        let accessibility = if command.should_capture_accessibility {
            Some(page.accessibility().await?)
        } else {
            None
        };
        let network = match &command.network {
            Some(_) => Some(page.exchanges().await.into_iter().map(shown).collect()),
            None => None,
        };
        let final_url = page.address().await?.map_or_else(
            || address.as_str().to_owned(),
            |current| current.as_str().to_owned(),
        );
        Ok(RenderedPageDto {
            final_url,
            status: landing.status,
            headers: landing.headers,
            redirects: landing.redirects,
            content: content.text,
            is_truncated: content.is_truncated,
            screenshot_base64,
            network,
            accessibility,
            elapsed_ms: 0,
        })
    }
}

pub(super) async fn preflight<'a>(
    open: &OpenPage,
    selectors: impl Iterator<Item = (String, &'a str)>,
) -> Result<()> {
    let mut fields = Vec::new();
    let mut parts = Vec::new();
    for (field, selector) in selectors {
        for part in selector_parts(selector) {
            fields.push(field.clone());
            parts.push(part);
        }
    }
    if parts.is_empty() {
        return Ok(());
    }
    let page = open.page().map_err(browse_error)?;
    if let Some(index) = page.invalid_selector(&parts).await.map_err(browse_error)? {
        return Err(DomainError::validation(
            &fields[index],
            "is not a valid CSS selector",
        ));
    }
    Ok(())
}

fn shown(exchange: PageExchange) -> PageExchangeDto {
    PageExchangeDto {
        url: exchange.address,
        method: exchange.method,
        status: exchange.status,
        resource_kind: exchange.resource_kind,
        content_type: exchange.content_type,
        body: exchange.body,
        is_truncated: exchange.is_truncated,
    }
}

pub(crate) fn browse_error(failure: BrowseFailure) -> DomainError {
    let message = failure.to_string();
    match failure.kind() {
        BrowseFailureKind::Unavailable => DomainError::unavailable(message),
        BrowseFailureKind::BlockedAddress | BrowseFailureKind::RobotsDisallowed => {
            DomainError::forbidden(message)
        }
        BrowseFailureKind::ProfileBusy => DomainError::conflict(message),
        BrowseFailureKind::Timeout => DomainError::unavailable(message),
        BrowseFailureKind::Navigation
        | BrowseFailureKind::ElementNotFound
        | BrowseFailureKind::Script => DomainError::validation("page", message),
    }
}
