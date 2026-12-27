use std::sync::Arc;

use bytes::Bytes;

use crate::kernel::{Clock, DomainError, Result};
use crate::reading::domain::{BodyDigest, BodyStore, StoredContent};

use super::read_dto::ReadContentDto;

pub(super) struct ContentArchive {
    bodies: Arc<dyn BodyStore>,
    clock: Arc<dyn Clock>,
}

pub(super) struct KeptContent {
    pub(super) digest: BodyDigest,
    pub(super) bytes: u64,
}

impl ContentArchive {
    pub(super) fn new(bodies: Arc<dyn BodyStore>, clock: Arc<dyn Clock>) -> Self {
        Self { bodies, clock }
    }

    pub(super) async fn keep(&self, content: &ReadContentDto) -> Result<KeptContent> {
        let body = serde_json::to_vec(content)
            .map_err(|_| DomainError::unavailable("the read content could not be stored"))?;
        let bytes = body.len() as u64;
        let digest = self.bodies.put(Bytes::from(body), self.clock.now()).await?;
        Ok(KeptContent { digest, bytes })
    }

    pub(super) async fn reuse(&self, stored: &StoredContent) -> Result<ReadContentDto> {
        self.bodies.renew(&stored.digest, self.clock.now()).await?;
        self.open(stored).await
    }

    pub(super) async fn open(&self, stored: &StoredContent) -> Result<ReadContentDto> {
        let body = self.bodies.get(&stored.digest).await?.ok_or_else(|| {
            DomainError::unavailable("the stored content of this read is missing")
        })?;
        serde_json::from_slice(&body)
            .map_err(|_| DomainError::unavailable("the stored content of this read is damaged"))
    }
}
