use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use bytes::Bytes;

use crate::access::contract::Caller;
use crate::kernel::{DomainError, Result};
use crate::reading::domain::{OpenPageReader, OpenPageSnapshot, PagePicture};

#[derive(Default)]
pub struct MemoryOpenPageReader {
    snapshot_by_page: Mutex<HashMap<String, OpenPageSnapshot>>,
}

impl MemoryOpenPageReader {
    pub fn open(&self, page: &str, snapshot: OpenPageSnapshot) {
        if let Ok(mut pages) = self.snapshot_by_page.lock() {
            pages.insert(page.to_owned(), snapshot);
        }
    }
}

#[async_trait]
impl OpenPageReader for MemoryOpenPageReader {
    async fn snapshot(
        &self,
        _caller: &Caller,
        page: &str,
        picture: Option<PagePicture>,
    ) -> Result<OpenPageSnapshot> {
        let pages = self
            .snapshot_by_page
            .lock()
            .map_err(|_| DomainError::unavailable("the open pages cannot be read"))?;
        let mut snapshot = pages
            .get(page)
            .cloned()
            .ok_or_else(|| DomainError::not_found("session", page))?;
        snapshot.picture = picture.map(|_| {
            snapshot
                .picture
                .unwrap_or_else(|| Bytes::from_static(b"png"))
        });
        Ok(snapshot)
    }
}
