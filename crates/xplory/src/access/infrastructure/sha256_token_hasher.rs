use sha2::{Digest, Sha256};

use crate::access::domain::{KeyToken, KeyTokenHash, TokenHasher};

#[derive(Debug, Default, Clone, Copy)]
pub struct Sha256TokenHasher;

impl TokenHasher for Sha256TokenHasher {
    fn hash(&self, token: &KeyToken) -> KeyTokenHash {
        let digest = hex::encode(Sha256::digest(token.reveal().as_bytes()));
        KeyTokenHash::new(&digest)
            .unwrap_or_else(|_| unreachable!("a hex digest is a valid token hash"))
    }
}
