use async_trait::async_trait;
use xplory_address::WebAddress;

use super::page::PageMetadata;
use super::read_failure::ReadFailure;

#[async_trait]
pub trait SiteMetadataResolver: Send + Sync {
    fn name(&self) -> &str;
    async fn resolve(&self, address: &WebAddress) -> Result<Option<PageMetadata>, ReadFailure>;
}
