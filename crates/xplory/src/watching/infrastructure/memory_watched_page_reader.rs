use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::Value;

use crate::access::contract::Caller;
use crate::kernel::Result;
use crate::watching::domain::{Observation, PageObservation, WatchedPageReader};

pub struct MemoryWatchedPageReader {
    page: Mutex<std::result::Result<String, String>>,
}

impl MemoryWatchedPageReader {
    pub fn showing(text: &str) -> Self {
        Self {
            page: Mutex::new(Ok(text.to_owned())),
        }
    }

    pub fn show(&self, page: std::result::Result<&str, &str>) {
        *self
            .page
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            page.map(str::to_owned).map_err(str::to_owned);
    }
}

#[async_trait]
impl WatchedPageReader for MemoryWatchedPageReader {
    async fn observe(&self, _caller: &Caller, _request: &Value) -> Result<PageObservation> {
        let page = self
            .page
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        Ok(PageObservation {
            read_id: Some("read".to_owned()),
            cost: 1,
            outcome: page.map(|text| Observation::of_text(&text)),
        })
    }
}
