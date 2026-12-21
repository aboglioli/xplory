use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::access::domain::{KeyToken, TokenGenerator};
use crate::kernel::Result;

#[derive(Debug, Default, Clone, Copy)]
pub struct RandomTokenGenerator;

impl TokenGenerator for RandomTokenGenerator {
    fn generate(&self) -> Result<KeyToken> {
        let prefix = hex::encode(rand::random::<[u8; 4]>());
        let secret = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
        KeyToken::compose(&prefix, &secret)
    }
}
