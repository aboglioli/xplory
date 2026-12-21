use async_trait::async_trait;
use bytes::Bytes;

use crate::kernel::{DomainError, Result};

#[async_trait]
pub trait BodyStore: Send + Sync {
    async fn put(&self, body: Bytes) -> Result<BodyDigest>;
    async fn get(&self, digest: &BodyDigest) -> Result<Option<Bytes>>;
    async fn remove(&self, digest: &BodyDigest) -> Result<()>;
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
