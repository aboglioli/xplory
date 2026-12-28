use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use bytes::Bytes;

use crate::access::contract::Caller;
use crate::browsing::contract::SessionStepDto;
use crate::kernel::{DomainError, Result};
use crate::reading::domain::{DrivenPage, OpenPageReader, OpenPageSnapshot, PageVisit};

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
    async fn drive(&self, _caller: &Caller, page: &str, visit: PageVisit) -> Result<DrivenPage> {
        let pages = self
            .snapshot_by_page
            .lock()
            .map_err(|_| DomainError::unavailable("the open pages cannot be read"))?;
        let mut snapshot = pages
            .get(page)
            .cloned()
            .ok_or_else(|| DomainError::not_found("session", page))?;
        snapshot.picture = visit.picture.map(|_| {
            snapshot
                .picture
                .unwrap_or_else(|| Bytes::from_static(b"png"))
        });
        let answered = SessionStepDto {
            url: Some(snapshot.address.as_str().to_owned()),
            status: None,
            value: None,
            content: None,
            is_truncated: false,
            screenshot_base64: None,
        };
        Ok(DrivenPage {
            steps: vec![answered; visit.steps.len()],
            snapshot: visit.should_take_a_snapshot.then_some(snapshot),
        })
    }
}
