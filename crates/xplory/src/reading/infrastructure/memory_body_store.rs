use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use crate::kernel::Result;
use crate::reading::domain::{BodyDigest, BodyStore, StaleBodies};

#[derive(Debug, Default)]
pub struct MemoryBodyStore {
    body_by_digest: Mutex<HashMap<BodyDigest, KeptBody>>,
}

#[derive(Debug, Clone)]
struct KeptBody {
    bytes: Bytes,
    renewed_at: DateTime<Utc>,
}

impl MemoryBodyStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.bodies().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn damage_every_body(&self) {
        for body in self.bodies().values_mut() {
            body.bytes = body.bytes.slice(..body.bytes.len() / 2);
        }
    }

    fn bodies(&self) -> MutexGuard<'_, HashMap<BodyDigest, KeptBody>> {
        self.body_by_digest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[async_trait]
impl BodyStore for MemoryBodyStore {
    async fn put(&self, body: Bytes, now: DateTime<Utc>) -> Result<BodyDigest> {
        let digest = BodyDigest::new(&hex::encode(Sha256::digest(&body)))?;
        self.bodies().insert(
            digest.clone(),
            KeptBody {
                bytes: body,
                renewed_at: now,
            },
        );
        Ok(digest)
    }

    async fn get(&self, digest: &BodyDigest) -> Result<Option<Bytes>> {
        Ok(self.bodies().get(digest).map(|body| body.bytes.clone()))
    }

    async fn renew(&self, digest: &BodyDigest, now: DateTime<Utc>) -> Result<()> {
        if let Some(body) = self.bodies().get_mut(digest) {
            body.renewed_at = now;
        }
        Ok(())
    }
}

#[async_trait]
impl StaleBodies for MemoryBodyStore {
    async fn collect_stale(&self, before: DateTime<Utc>) -> Result<Vec<BodyDigest>> {
        Ok(self
            .bodies()
            .iter()
            .filter(|(_, body)| body.renewed_at < before)
            .map(|(digest, _)| digest.clone())
            .collect())
    }

    async fn remove_stale(&self, digest: &BodyDigest, before: DateTime<Utc>) -> Result<bool> {
        let mut bodies = self.bodies();
        let is_stale = bodies
            .get(digest)
            .is_some_and(|body| body.renewed_at < before);
        if is_stale {
            bodies.remove(digest);
        }
        Ok(is_stale)
    }
}
