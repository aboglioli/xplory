use sha2::{Digest, Sha256};

use crate::scripting::domain::{ProgramSource, SourceVersion, SourceVersioner};

#[derive(Debug, Default, Clone, Copy)]
pub struct Sha256SourceVersioner;

impl SourceVersioner for Sha256SourceVersioner {
    fn version(&self, source: &ProgramSource) -> SourceVersion {
        let digest = hex::encode(Sha256::digest(source.as_str().as_bytes()));
        SourceVersion::new(&digest[..16])
            .unwrap_or_else(|_| unreachable!("a hex digest is a valid source version"))
    }
}
