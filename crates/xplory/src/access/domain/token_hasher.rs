use super::key_token::{KeyToken, KeyTokenHash};

pub trait TokenHasher: Send + Sync {
    fn hash(&self, token: &KeyToken) -> KeyTokenHash;
}
