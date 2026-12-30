use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::Value;

use crate::access::contract::Caller;
use crate::kernel::Result;
use crate::watching::domain::{AnsweredContent, SourceAnswer, WatchedSource, WatchedSourceReader};

pub struct MemoryWatchedSourceReader {
    page: Mutex<std::result::Result<String, String>>,
}

impl MemoryWatchedSourceReader {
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
impl WatchedSourceReader for MemoryWatchedSourceReader {
    async fn ask(&self, _caller: &Caller, _source: &WatchedSource) -> Result<SourceAnswer> {
        let page = self
            .page
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        Ok(SourceAnswer {
            read_id: Some("read".to_owned()),
            cost: 1,
            outcome: page.map(|text| AnsweredContent {
                value: Some(Value::from(text)),
                ..AnsweredContent::default()
            }),
        })
    }
}
