use super::read_record::RequestHash;

pub trait RequestFingerprinter: Send + Sync {
    fn fingerprint(&self, canonical_request: &str) -> RequestHash;
}
