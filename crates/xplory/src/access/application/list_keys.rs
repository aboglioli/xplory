use std::sync::Arc;

use crate::access::domain::KeyRepository;
use crate::kernel::Result;

use super::key_dto::KeyDto;

pub struct ListKeys {
    keys: Arc<dyn KeyRepository>,
}

impl ListKeys {
    pub fn new(keys: Arc<dyn KeyRepository>) -> Self {
        Self { keys }
    }

    pub async fn execute(&self) -> Result<Vec<KeyDto>> {
        Ok(self.keys.list().await?.iter().map(KeyDto::from).collect())
    }
}
