use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

use crate::browsing::domain::{
    BrowseFailure, BrowseFailureKind, BrowseResult, BrowserEngine, BrowserPage, PageOptions,
    ProfileName, ProfileStore,
};
use crate::kernel::DomainError;

pub struct PagePool {
    engine: Arc<dyn BrowserEngine>,
    profiles: Arc<dyn ProfileStore>,
    slots: Arc<Semaphore>,
    busy_profiles: Arc<Mutex<HashSet<ProfileName>>>,
}

#[must_use = "dropping an open page without closing it leaves its tab open in the browser"]
pub struct OpenPage {
    page: Box<dyn BrowserPage>,
    profile: Option<ProfileName>,
    profiles: Arc<dyn ProfileStore>,
    busy_profiles: Arc<Mutex<HashSet<ProfileName>>>,
    _slot: OwnedSemaphorePermit,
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
        if let Some(name) = &profile {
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
            let mut busy = self
                .busy_profiles
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !busy.insert(name.clone()) {
                return Err(BrowseFailure::new(
                    BrowseFailureKind::ProfileBusy,
                    format!("the profile {name} is in use by another page"),
                ));
            }
            options.cookies.extend(stored);
        }
        match self.engine.open(&options).await {
            Ok(page) => Ok(OpenPage {
                page,
                profile,
                profiles: Arc::clone(&self.profiles),
                busy_profiles: Arc::clone(&self.busy_profiles),
                _slot: slot,
            }),
            Err(failure) => {
                if let Some(name) = &profile {
                    self.busy_profiles
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .remove(name);
                }
                Err(failure)
            }
        }
    }
}

impl OpenPage {
    pub fn page(&self) -> &dyn BrowserPage {
        &*self.page
    }

    pub fn profile(&self) -> Option<&ProfileName> {
        self.profile.as_ref()
    }

    pub async fn close(self) -> BrowseResult<()> {
        if let Some(name) = &self.profile
            && let Ok(cookies) = self.page.cookies().await
        {
            self.profiles
                .save(name, &cookies)
                .await
                .map_err(unavailable)?;
        }
        self.page.close().await
    }
}

impl Drop for OpenPage {
    fn drop(&mut self) {
        if let Some(name) = &self.profile {
            self.busy_profiles
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(name);
        }
    }
}

fn unavailable(error: DomainError) -> BrowseFailure {
    BrowseFailure::new(BrowseFailureKind::Unavailable, error.to_string())
}
