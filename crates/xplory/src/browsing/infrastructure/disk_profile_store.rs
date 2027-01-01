use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use async_trait::async_trait;
use tokio::fs;

use crate::access::contract::ProfileName;
use crate::browsing::domain::{BrowserCookie, ProfileStore};
use crate::kernel::{DomainError, Result};

const EXTENSION: &str = "cookies.json";

#[derive(Debug, Clone)]
pub struct DiskProfileStore {
    root: PathBuf,
}

impl DiskProfileStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path_of(&self, name: &ProfileName) -> PathBuf {
        self.root.join(format!("{name}.{EXTENSION}"))
    }
}

#[async_trait]
impl ProfileStore for DiskProfileStore {
    async fn load(&self, name: &ProfileName) -> Result<Option<Vec<BrowserCookie>>> {
        match fs::read(self.path_of(name)).await {
            Ok(content) => serde_json::from_slice(&content).map(Some).map_err(|_| {
                DomainError::validation("profile", format!("the stored profile {name} is corrupt"))
            }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(storage_error(error)),
        }
    }

    async fn save(&self, name: &ProfileName, cookies: &[BrowserCookie]) -> Result<()> {
        fs::create_dir_all(&self.root)
            .await
            .map_err(storage_error)?;
        let content = serde_json::to_vec(cookies)
            .map_err(|_| DomainError::unavailable("the profile could not be written"))?;
        let partial = self.root.join(format!(".{name}.partial"));
        fs::write(&partial, content).await.map_err(storage_error)?;
        fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600))
            .await
            .map_err(storage_error)?;
        fs::rename(&partial, self.path_of(name))
            .await
            .map_err(storage_error)
    }

    async fn list(&self) -> Result<Vec<ProfileName>> {
        let mut entries = match fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(storage_error(error)),
        };
        let mut names = Vec::new();
        while let Some(entry) = entries.next_entry().await.map_err(storage_error)? {
            let file_name = entry.file_name();
            let Some(stem) = file_name
                .to_str()
                .and_then(|name| name.strip_suffix(&format!(".{EXTENSION}")))
            else {
                continue;
            };
            if let Ok(name) = ProfileName::new(stem) {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    async fn remove(&self, name: &ProfileName) -> Result<()> {
        match fs::remove_file(self.path_of(name)).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(storage_error(error)),
        }
    }
}

fn storage_error(error: std::io::Error) -> DomainError {
    DomainError::unavailable(format!("the profile store failed: {error}"))
}
