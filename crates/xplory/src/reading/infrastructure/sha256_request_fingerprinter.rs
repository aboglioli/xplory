use sha2::{Digest, Sha256};

use crate::reading::domain::{RequestFingerprinter, RequestHash};

#[derive(Debug, Default, Clone, Copy)]
pub struct Sha256RequestFingerprinter;

impl RequestFingerprinter for Sha256RequestFingerprinter {
    fn fingerprint(&self, canonical_request: &str) -> RequestHash {
        let digest = hex::encode(Sha256::digest(canonical_request.as_bytes()));
        RequestHash::new(&digest)
            .unwrap_or_else(|_| unreachable!("a hex digest is a valid request hash"))
    }
}
