use std::collections::BTreeMap;
use std::sync::Mutex;

use async_trait::async_trait;

use crate::access::contract::ProfileName;
use crate::browsing::domain::{BrowserCookie, ProfileStore};
use crate::kernel::Result;

#[derive(Debug, Default)]
pub struct MemoryProfileStore {
    cookies_by_name: Mutex<BTreeMap<ProfileName, Vec<BrowserCookie>>>,
}

impl MemoryProfileStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl ProfileStore for MemoryProfileStore {
    async fn load(&self, name: &ProfileName) -> Result<Option<Vec<BrowserCookie>>> {
        Ok(self
            .cookies_by_name
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(name)
            .cloned())
    }

    async fn save(&self, name: &ProfileName, cookies: &[BrowserCookie]) -> Result<()> {
        self.cookies_by_name
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(name.clone(), cookies.to_vec());
        Ok(())
    }

    async fn list(&self) -> Result<Vec<ProfileName>> {
        Ok(self
            .cookies_by_name
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keys()
            .cloned()
            .collect())
    }

    async fn remove(&self, name: &ProfileName) -> Result<()> {
        self.cookies_by_name
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(name);
        Ok(())
    }
}
