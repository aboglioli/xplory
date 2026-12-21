use std::io::ErrorKind;
use std::path::PathBuf;

use async_trait::async_trait;
use bytes::Bytes;
use sha2::{Digest, Sha256};
use tokio::fs;
use uuid::Uuid;

use crate::kernel::{DomainError, Result};
use crate::reading::domain::{BodyDigest, BodyStore};

#[derive(Debug, Clone)]
pub struct DiskBodyStore {
    root: PathBuf,
}

impl DiskBodyStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path_of(&self, digest: &BodyDigest) -> PathBuf {
        let text = digest.as_str();
        self.root.join(&text[..2]).join(&text[2..4]).join(text)
    }
}

#[async_trait]
impl BodyStore for DiskBodyStore {
    async fn put(&self, body: Bytes) -> Result<BodyDigest> {
        let digest = BodyDigest::new(&hex::encode(Sha256::digest(&body)))?;
        let path = self.path_of(&digest);
        if fs::try_exists(&path).await.map_err(storage_error)? {
            return Ok(digest);
        }
        let folder = path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| self.root.clone());
        fs::create_dir_all(&folder).await.map_err(storage_error)?;
        let partial = folder.join(format!(".{}.partial", Uuid::now_v7()));
        fs::write(&partial, &body).await.map_err(storage_error)?;
        fs::rename(&partial, &path).await.map_err(storage_error)?;
        Ok(digest)
    }

    async fn get(&self, digest: &BodyDigest) -> Result<Option<Bytes>> {
        match fs::read(self.path_of(digest)).await {
            Ok(body) => Ok(Some(Bytes::from(body))),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(storage_error(error)),
        }
    }

    async fn remove(&self, digest: &BodyDigest) -> Result<()> {
        match fs::remove_file(self.path_of(digest)).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(storage_error(error)),
        }
    }
}

fn storage_error(error: std::io::Error) -> DomainError {
    DomainError::unavailable(format!("the body store failed: {error}"))
}
