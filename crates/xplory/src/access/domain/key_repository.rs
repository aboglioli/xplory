use async_trait::async_trait;

use crate::access::contract::KeyId;
use crate::kernel::{DomainError, Result};

use super::key::Key;
use super::key_token::KeyPrefix;

#[async_trait]
pub trait KeyRepository: Send + Sync {
    async fn find(&self, id: &KeyId) -> Result<Option<Key>>;
    async fn find_by_prefix(&self, prefix: &KeyPrefix) -> Result<Option<Key>>;
    async fn list(&self) -> Result<Vec<Key>>;
    async fn save(&self, key: &mut Key) -> Result<()>;

    async fn get(&self, id: &KeyId) -> Result<Key> {
        self.find(id)
            .await?
            .ok_or_else(|| DomainError::not_found("key", id))
    }
}
