use crate::kernel::Result;

use super::key_token::KeyToken;

pub trait TokenGenerator: Send + Sync {
    fn generate(&self) -> Result<KeyToken>;
}
