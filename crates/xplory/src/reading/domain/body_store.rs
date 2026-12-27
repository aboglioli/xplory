use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};

use crate::kernel::{DomainError, Result};

#[async_trait]
pub trait BodyStore: StaleBodies {
    async fn put(&self, body: Bytes, now: DateTime<Utc>) -> Result<BodyDigest>;
    async fn get(&self, digest: &BodyDigest) -> Result<Option<Bytes>>;
    async fn renew(&self, digest: &BodyDigest, now: DateTime<Utc>) -> Result<()>;
}

#[async_trait]
pub trait StaleBodies: Send + Sync {
    async fn collect_stale(&self, before: DateTime<Utc>) -> Result<Vec<BodyDigest>>;
    async fn remove_stale(&self, digest: &BodyDigest, before: DateTime<Utc>) -> Result<bool>;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BodyDigest(String);

impl BodyDigest {
    pub fn new(text: &str) -> Result<Self> {
        let is_valid = (32..=128).contains(&text.len())
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if !is_valid {
            return Err(DomainError::validation("digest", "is not a content digest"));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
