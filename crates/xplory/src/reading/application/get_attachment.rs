use std::str::FromStr;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::access::contract::{Caller, Capability};
use crate::kernel::{DomainError, Result};
use crate::reading::contract::ReadId;
use crate::reading::domain::{BodyStore, ReadRecordRepository};

use super::read_dto::ReadContentDto;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    Screenshot,
    File,
}

#[derive(Debug, Clone)]
pub struct GetAttachmentQuery {
    pub caller: Caller,
    pub read_id: String,
    pub kind: AttachmentKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentDto {
    pub name: String,
    pub media_type: String,
    pub bytes: Vec<u8>,
}

pub struct GetAttachment {
    records: Arc<dyn ReadRecordRepository>,
    bodies: Arc<dyn BodyStore>,
}

impl GetAttachment {
    pub fn new(records: Arc<dyn ReadRecordRepository>, bodies: Arc<dyn BodyStore>) -> Self {
        Self { records, bodies }
    }

    pub async fn execute(&self, query: GetAttachmentQuery) -> Result<AttachmentDto> {
        query.caller.require(Capability::Read)?;
        let id = ReadId::from_str(&query.read_id)
            .map_err(|_| DomainError::validation("id", "is not a read id"))?;
        let missing = || {
            let named = match query.kind {
                AttachmentKind::Screenshot => "screenshot",
                AttachmentKind::File => "file",
            };
            DomainError::not_found(named, id)
        };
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
        let content = serde_json::from_slice::<ReadContentDto>(&body).map_err(|_| missing())?;
        let (name, media_type, encoded) = match query.kind {
            AttachmentKind::Screenshot => content
                .screenshot
                .map(|image| ("screenshot.png".to_owned(), image.media_type, image.base64)),
            AttachmentKind::File => content
                .file
                .map(|file| (file.name, file.media_type, file.base64)),
        }
        .ok_or_else(missing)?;
        let bytes = encoded
            .and_then(|encoded| STANDARD.decode(encoded).ok())
            .ok_or_else(missing)?;
        Ok(AttachmentDto {
            name,
            media_type,
            bytes,
        })
    }
}
