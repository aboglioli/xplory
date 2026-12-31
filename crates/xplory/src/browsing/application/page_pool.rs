use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;
use tracing::warn;

use crate::access::contract::ProfileName;
use crate::browsing::contract::{BrowseFailure, BrowseFailureKind, BrowseResult};
use crate::browsing::domain::{BrowserEngine, BrowserPage, PageOptions, ProfileStore};
use crate::kernel::DomainError;

pub struct PagePool {
    engine: Arc<dyn BrowserEngine>,
    profiles: Arc<dyn ProfileStore>,
    slots: Arc<Semaphore>,
    busy_profiles: Arc<Mutex<HashSet<ProfileName>>>,
}

#[must_use = "dropping an open page without closing it does not save its profile"]
pub struct OpenPage {
    held: Option<HeldPage>,
    profiles: Arc<dyn ProfileStore>,
}

struct HeldPage {
    page: Box<dyn BrowserPage>,
    lease: Option<ProfileLease>,
    _slot: OwnedSemaphorePermit,
}

struct ProfileLease {
    name: ProfileName,
    busy_profiles: Arc<Mutex<HashSet<ProfileName>>>,
}

impl PagePool {
    pub fn new(
        engine: Arc<dyn BrowserEngine>,
        profiles: Arc<dyn ProfileStore>,
        max_pages: usize,
    ) -> Self {
        Self {
            engine,
            profiles,
            slots: Arc::new(Semaphore::new(max_pages.max(1))),
            busy_profiles: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub(super) fn free_slots(&self) -> usize {
        self.slots.available_permits()
    }

    pub fn is_available(&self) -> bool {
        self.engine.is_available()
    }

    pub fn engine_name(&self) -> Option<String> {
        self.engine
            .is_available()
            .then(|| self.engine.name().to_owned())
    }

    pub async fn open(
        &self,
        mut options: PageOptions,
        profile: Option<ProfileName>,
        wait: Duration,
    ) -> BrowseResult<OpenPage> {
        if !self.engine.is_available() {
            return Err(BrowseFailure::new(
                BrowseFailureKind::Unavailable,
                "no browser is configured",
            ));
        }
        let slot = timeout(wait, Arc::clone(&self.slots).acquire_owned())
            .await
            .map_err(|_| {
                BrowseFailure::new(BrowseFailureKind::Timeout, "every browser page is in use")
            })?
            .map_err(|_| {
                BrowseFailure::new(
                    BrowseFailureKind::Unavailable,
                    "the browser is shutting down",
                )
            })?;
        let lease = profile
            .map(|name| ProfileLease::take(name, &self.busy_profiles))
            .transpose()?;
        if let Some(ProfileLease { name, .. }) = &lease {
            let stored = self
                .profiles
                .load(name)
                .await
                .map_err(unavailable)?
                .ok_or_else(|| {
                    BrowseFailure::new(
                        BrowseFailureKind::Unavailable,
                        format!("the profile {name} does not exist"),
                    )
                })?;
            options.cookies.extend(stored);
        }
        let engine = Arc::clone(&self.engine);
        let profiles = Arc::clone(&self.profiles);
        let opening = tokio::spawn(async move {
            let page = engine.open(&options).await?;
            Ok(OpenPage {
                held: Some(HeldPage {
                    page,
                    lease,
                    _slot: slot,
                }),
                profiles,
            })
        });
        opening.await.unwrap_or_else(|_| {
            Err(BrowseFailure::new(
                BrowseFailureKind::Unavailable,
                "the browser failed while opening a page",
            ))
        })
    }
}

impl OpenPage {
    pub fn page(&self) -> BrowseResult<&dyn BrowserPage> {
        self.held
            .as_ref()
            .map(|held| &*held.page)
            .ok_or_else(|| BrowseFailure::new(BrowseFailureKind::Unavailable, "the page is closed"))
    }

    pub async fn close(mut self) -> BrowseResult<()> {
        let saved = self.save_profile().await;
        let closed = self.page()?.close().await;
        self.held = None;
        saved.and(closed)
    }

    async fn save_profile(&self) -> BrowseResult<()> {
        let Some(HeldPage {
            page,
            lease: Some(lease),
            ..
        }) = &self.held
        else {
            return Ok(());
        };
        let cookies = page.cookies().await?;
        self.profiles
            .save(&lease.name, &cookies)
            .await
            .map_err(unavailable)
    }
}

impl Drop for OpenPage {
    fn drop(&mut self) {
        if let Some(held) = self.held.take()
            && let Ok(runtime) = Handle::try_current()
        {
            runtime.spawn(async move {
                if let Err(failure) = held.page.close().await {
                    warn!(%failure, "an abandoned page could not be closed");
                }
            });
        }
    }
}

impl ProfileLease {
    fn take(
        name: ProfileName,
        busy_profiles: &Arc<Mutex<HashSet<ProfileName>>>,
    ) -> BrowseResult<Self> {
        let is_free = busy_profiles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(name.clone());
        if !is_free {
            return Err(BrowseFailure::new(
                BrowseFailureKind::ProfileBusy,
                format!("the profile {name} is in use by another page"),
            ));
        }
        Ok(Self {
            name,
            busy_profiles: Arc::clone(busy_profiles),
        })
    }
}

impl Drop for ProfileLease {
    fn drop(&mut self) {
        self.busy_profiles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.name);
    }
}

fn unavailable(error: DomainError) -> BrowseFailure {
    BrowseFailure::new(BrowseFailureKind::Unavailable, error.to_string())
}
