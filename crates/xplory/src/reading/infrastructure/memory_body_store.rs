use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use bytes::Bytes;
use sha2::{Digest, Sha256};

use crate::kernel::Result;
use crate::reading::domain::{BodyDigest, BodyStore};

#[derive(Debug, Default)]
pub struct MemoryBodyStore {
    body_by_digest: Mutex<HashMap<BodyDigest, Bytes>>,
}

impl MemoryBodyStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.body_by_digest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[async_trait]
impl BodyStore for MemoryBodyStore {
    async fn put(&self, body: Bytes) -> Result<BodyDigest> {
        let digest = BodyDigest::new(&hex::encode(Sha256::digest(&body)))?;
        self.body_by_digest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(digest.clone(), body);
        Ok(digest)
    }

    async fn get(&self, digest: &BodyDigest) -> Result<Option<Bytes>> {
        Ok(self
            .body_by_digest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(digest)
            .cloned())
    }

    async fn remove(&self, digest: &BodyDigest) -> Result<()> {
        self.body_by_digest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(digest);
        Ok(())
    }
}
