use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use xplory_address::WebAddress;

use crate::access::contract::Caller;
use crate::browsing::contract::{BrowsingFacade, SessionStep, SessionStepCommand};
use crate::kernel::{DomainError, Result};
use crate::reading::domain::{OpenPageReader, OpenPageSnapshot, PagePicture};

pub struct LocalOpenPageReader {
    browsing: Arc<dyn BrowsingFacade>,
}

impl LocalOpenPageReader {
    pub fn new(browsing: Arc<dyn BrowsingFacade>) -> Self {
        Self { browsing }
    }
}

#[async_trait]
impl OpenPageReader for LocalOpenPageReader {
    async fn snapshot(
        &self,
        caller: &Caller,
        page: &str,
        picture: Option<PagePicture>,
    ) -> Result<OpenPageSnapshot> {
        let step = |step: SessionStep| SessionStepCommand {
            caller: caller.clone(),
            session_id: page.to_owned(),
            step,
        };
        let shown = self
            .browsing
            .run_session_step(step(SessionStep::Content))
            .await?;
        let address = shown
            .url
            .as_deref()
            .and_then(|url| WebAddress::new(url).ok())
            .ok_or_else(|| {
                DomainError::conflict(
                    "the session has not opened a page yet; send a goto step first",
                )
            })?;
        let picture = match picture {
            None => None,
            Some(picture) => self
                .browsing
                .run_session_step(step(SessionStep::Screenshot {
                    full_page: picture == PagePicture::Whole,
                }))
                .await?
                .screenshot_base64
                .and_then(|encoded| STANDARD.decode(encoded).ok())
                .map(Bytes::from),
        };
        Ok(OpenPageSnapshot {
            address,
            markup: shown.content.unwrap_or_default(),
            is_truncated: shown.is_truncated,
            picture,
        })
    }
}
