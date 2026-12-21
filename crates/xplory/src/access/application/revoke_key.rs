use std::str::FromStr;
use std::sync::Arc;

use crate::access::contract::KeyId;
use crate::access::domain::KeyRepository;
use crate::kernel::{Clock, DomainError, Result};

use super::key_dto::KeyDto;

#[derive(Debug, Clone)]
pub struct RevokeKeyCommand {
    pub key_id: String,
}

pub struct RevokeKey {
    keys: Arc<dyn KeyRepository>,
    clock: Arc<dyn Clock>,
}

impl RevokeKey {
    pub fn new(keys: Arc<dyn KeyRepository>, clock: Arc<dyn Clock>) -> Self {
        Self { keys, clock }
    }

    pub async fn execute(&self, command: RevokeKeyCommand) -> Result<KeyDto> {
        let id = KeyId::from_str(&command.key_id)
            .map_err(|_| DomainError::validation("key_id", "is not a key id"))?;
        let mut key = self.keys.get(&id).await?;
        key.revoke(&*self.clock)?;
        self.keys.save(&mut key).await?;
        Ok(KeyDto::from(&key))
    }
}
