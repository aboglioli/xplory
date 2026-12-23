use std::str::FromStr;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::access::contract::{Caller, Capability};
use crate::kernel::{DomainError, Result};
use crate::reading::contract::ReadId;
use crate::reading::domain::{BodyStore, ReadRecordRepository};

use super::read_dto::ReadContentDto;

#[derive(Debug, Clone)]
pub struct GetScreenshotQuery {
    pub caller: Caller,
    pub read_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenshotImage {
    pub media_type: String,
    pub bytes: Vec<u8>,
}

pub struct GetScreenshot {
    records: Arc<dyn ReadRecordRepository>,
    bodies: Arc<dyn BodyStore>,
}

impl GetScreenshot {
    pub fn new(records: Arc<dyn ReadRecordRepository>, bodies: Arc<dyn BodyStore>) -> Self {
        Self { records, bodies }
    }

    pub async fn execute(&self, query: GetScreenshotQuery) -> Result<ScreenshotImage> {
        query.caller.require(Capability::Read)?;
        let id = ReadId::from_str(&query.read_id)
            .map_err(|_| DomainError::validation("id", "is not a read id"))?;
        let missing = || DomainError::not_found("screenshot", id);
        let record = self
            .records
            .find(&id)
            .await?
            .filter(|record| {
                record.is_readable_by(query.caller.key_id(), query.caller.can(Capability::Admin))
            })
            .ok_or_else(missing)?;
        let stored = record.content().ok_or_else(missing)?;
        let body = self.bodies.get(&stored.digest).await?.ok_or_else(missing)?;
        let screenshot = serde_json::from_slice::<ReadContentDto>(&body)
            .ok()
            .and_then(|content| content.screenshot)
            .ok_or_else(missing)?;
        let bytes = screenshot
            .base64
            .and_then(|encoded| STANDARD.decode(encoded).ok())
            .ok_or_else(missing)?;
        Ok(ScreenshotImage {
            media_type: screenshot.media_type,
            bytes,
        })
    }
}
