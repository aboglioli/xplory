use async_trait::async_trait;
use bytes::Bytes;
use xplory_address::WebAddress;

use crate::access::contract::Caller;
use crate::kernel::Result;

#[async_trait]
pub trait OpenPageReader: Send + Sync {
    async fn snapshot(
        &self,
        caller: &Caller,
        page: &str,
        picture: Option<PagePicture>,
    ) -> Result<OpenPageSnapshot>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagePicture {
    Visible,
    Whole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPageSnapshot {
    pub address: WebAddress,
    pub markup: String,
    pub is_truncated: bool,
    pub picture: Option<Bytes>,
}
