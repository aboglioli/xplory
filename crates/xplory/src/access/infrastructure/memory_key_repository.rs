use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use eventuary::AggregateVersion;

use crate::access::contract::KeyId;
use crate::access::domain::{Key, KeyPrefix, KeyRepository, RestoreKey};
use crate::event_log::MemoryEventLog;
use crate::kernel::{DomainError, Result};

pub struct MemoryKeyRepository {
    rows: Mutex<BTreeMap<KeyId, RestoreKey>>,
    events: Arc<MemoryEventLog>,
}

impl MemoryKeyRepository {
    pub fn new(events: Arc<MemoryEventLog>) -> Self {
        Self {
            rows: Mutex::new(BTreeMap::new()),
            events,
        }
    }

    fn restore(row: &RestoreKey) -> Result<Key> {
        Key::new(RestoreKey {
            id: row.id,
            name: row.name.clone(),
            prefix: row.prefix.clone(),
            token_hash: row.token_hash.clone(),
            capabilities: row.capabilities.clone(),
            profiles: row.profiles.clone(),
            limits: row.limits,
            expires_at: row.expires_at,
            issued_at: row.issued_at,
            revoked_at: row.revoked_at,
            version: row.version,
        })
    }
}

#[async_trait]
impl KeyRepository for MemoryKeyRepository {
    async fn find(&self, id: &KeyId) -> Result<Option<Key>> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        rows.get(id).map(Self::restore).transpose()
    }

    async fn find_by_prefix(&self, prefix: &KeyPrefix) -> Result<Option<Key>> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        rows.values()
            .find(|row| row.prefix == *prefix)
            .map(Self::restore)
            .transpose()
    }

    async fn list(&self) -> Result<Vec<Key>> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        rows.values().map(Self::restore).collect()
    }

    async fn save(&self, key: &mut Key) -> Result<()> {
        let mut rows = self
            .rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(changes) = key.take_changes() else {
            return Ok(());
        };
        let stored: Option<AggregateVersion> = rows.get(&key.id()).map(|row| row.version);
        if stored != changes.expected() {
            return Err(DomainError::conflict("the key changed since it was loaded"));
        }
        if changes.is_creation() && rows.values().any(|row| row.prefix == *key.prefix()) {
            return Err(DomainError::conflict(
                "a key with this prefix already exists",
            ));
        }
        rows.insert(
            key.id(),
            RestoreKey {
                id: key.id(),
                name: key.name().clone(),
                prefix: key.prefix().clone(),
                token_hash: key.token_hash().clone(),
                capabilities: key.capabilities().clone(),
                profiles: key.profiles().clone(),
                limits: *key.limits(),
                expires_at: key.expires_at(),
                issued_at: key.issued_at(),
                revoked_at: key.revoked_at(),
                version: changes.version(),
            },
        );
        self.events.append(changes.events());
        Ok(())
    }
}
