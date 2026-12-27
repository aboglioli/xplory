use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use tokio::task::spawn_blocking;
use uuid::Uuid;

use crate::kernel::{DomainError, Result};
use crate::reading::domain::{BodyDigest, BodyStore, StaleBodies};

const PARTIAL_ENDING: &str = ".partial";

#[derive(Debug, Clone)]
pub struct DiskBodyStore {
    shelf: Arc<Shelf>,
}

#[derive(Debug)]
struct Shelf {
    root: PathBuf,
    changes: Mutex<()>,
}

impl DiskBodyStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            shelf: Arc::new(Shelf {
                root: root.into(),
                changes: Mutex::new(()),
            }),
        }
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Shelf) -> io::Result<T> + Send + 'static,
    ) -> Result<T> {
        let shelf = Arc::clone(&self.shelf);
        spawn_blocking(move || work(&shelf))
            .await
            .map_err(|_| DomainError::unavailable("the body store stopped"))?
            .map_err(storage_error)
    }
}

impl Shelf {
    fn changing(&self) -> MutexGuard<'_, ()> {
        self.changes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn path_of(&self, digest: &BodyDigest) -> PathBuf {
        let text = digest.as_str();
        self.root.join(&text[..2]).join(&text[2..4]).join(text)
    }

    fn put(&self, digest: &BodyDigest, body: &[u8], now: SystemTime) -> io::Result<()> {
        let path = self.path_of(digest);
        let _changing = self.changing();
        let is_kept = std::fs::read(&path).is_ok_and(|kept| kept == body);
        if is_kept {
            return date(&path, now);
        }
        let folder = path.parent().unwrap_or(&self.root);
        std::fs::create_dir_all(folder)?;
        let partial = folder.join(format!(".{}{PARTIAL_ENDING}", Uuid::now_v7()));
        std::fs::write(&partial, body)?;
        date(&partial, now)?;
        std::fs::rename(&partial, &path)
    }

    fn renew(&self, digest: &BodyDigest, now: SystemTime) -> io::Result<()> {
        let _changing = self.changing();
        absent_as(date(&self.path_of(digest), now), ())
    }

    fn collect_stale(&self, before: SystemTime) -> io::Result<Vec<BodyDigest>> {
        let mut stale = Vec::new();
        for outer in folders_in(&self.root)? {
            for inner in folders_in(&outer)? {
                for entry in absent_as(std::fs::read_dir(&inner).map(Some), None)?
                    .into_iter()
                    .flatten()
                {
                    let entry = entry?;
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if !is_older(&entry.path(), before)? {
                        continue;
                    }
                    if name.ends_with(PARTIAL_ENDING) {
                        absent_as(std::fs::remove_file(entry.path()), ())?;
                    } else if let Ok(digest) = BodyDigest::new(&name) {
                        stale.push(digest);
                    }
                }
            }
        }
        Ok(stale)
    }

    fn remove_stale(&self, digest: &BodyDigest, before: SystemTime) -> io::Result<bool> {
        let path = self.path_of(digest);
        let _changing = self.changing();
        if !is_older(&path, before)? {
            return Ok(false);
        }
        std::fs::remove_file(path).map(|()| true)
    }
}

#[async_trait]
impl BodyStore for DiskBodyStore {
    async fn put(&self, body: Bytes, now: DateTime<Utc>) -> Result<BodyDigest> {
        let digest = digest_of(&body)?;
        let kept = digest.clone();
        self.run(move |shelf| shelf.put(&kept, &body, now.into()))
            .await?;
        Ok(digest)
    }

    async fn get(&self, digest: &BodyDigest) -> Result<Option<Bytes>> {
        let asked = digest.clone();
        let body = self
            .run(move |shelf| absent_as(std::fs::read(shelf.path_of(&asked)).map(Some), None))
            .await?
            .map(Bytes::from);
        match body {
            Some(body) if digest_of(&body)? != *digest => {
                Err(DomainError::unavailable("a stored body is damaged"))
            }
            body => Ok(body),
        }
    }

    async fn renew(&self, digest: &BodyDigest, now: DateTime<Utc>) -> Result<()> {
        let digest = digest.clone();
        self.run(move |shelf| shelf.renew(&digest, now.into()))
            .await
    }
}

#[async_trait]
impl StaleBodies for DiskBodyStore {
    async fn collect_stale(&self, before: DateTime<Utc>) -> Result<Vec<BodyDigest>> {
        self.run(move |shelf| shelf.collect_stale(before.into()))
            .await
    }

    async fn remove_stale(&self, digest: &BodyDigest, before: DateTime<Utc>) -> Result<bool> {
        let digest = digest.clone();
        self.run(move |shelf| shelf.remove_stale(&digest, before.into()))
            .await
    }
}

fn digest_of(body: &[u8]) -> Result<BodyDigest> {
    BodyDigest::new(&hex::encode(Sha256::digest(body)))
}

fn date(path: &Path, now: SystemTime) -> io::Result<()> {
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_modified(now)
}

fn is_older(path: &Path, before: SystemTime) -> io::Result<bool> {
    absent_as(
        std::fs::metadata(path)
            .and_then(|kept| kept.modified())
            .map(|modified| modified < before),
        false,
    )
}

fn folders_in(path: &Path) -> io::Result<Vec<PathBuf>> {
    let Some(entries) = absent_as(std::fs::read_dir(path).map(Some), None)? else {
        return Ok(Vec::new());
    };
    let mut folders = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            folders.push(entry.path());
        }
    }
    Ok(folders)
}

fn absent_as<T>(outcome: io::Result<T>, absent: T) -> io::Result<T> {
    match outcome {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(absent),
        outcome => outcome,
    }
}

fn storage_error(error: std::io::Error) -> DomainError {
    DomainError::unavailable(format!("the body store failed: {error}"))
}
