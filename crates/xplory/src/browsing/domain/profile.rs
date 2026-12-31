use async_trait::async_trait;

use crate::access::contract::ProfileName;
use crate::kernel::Result;

use super::browser_engine::BrowserCookie;

#[async_trait]
pub trait ProfileStore: Send + Sync {
    async fn load(&self, name: &ProfileName) -> Result<Option<Vec<BrowserCookie>>>;
    async fn save(&self, name: &ProfileName, cookies: &[BrowserCookie]) -> Result<()>;
    async fn list(&self) -> Result<Vec<ProfileName>>;
    async fn remove(&self, name: &ProfileName) -> Result<()>;
}
