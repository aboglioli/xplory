use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use xplory_address::WebAddress;

use crate::access::contract::Caller;
use crate::browsing::contract::{BrowsingFacade, RunSessionCommand, SessionView, SessionViewDto};
use crate::kernel::{DomainError, Result};
use crate::reading::domain::{
    DrivenPage, OpenPageReader, OpenPageSnapshot, PagePicture, PageVisit,
};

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
    async fn drive(&self, caller: &Caller, page: &str, visit: PageVisit) -> Result<DrivenPage> {
        let view = visit.should_take_a_snapshot.then_some(match visit.picture {
            None => SessionView::Markup,
            Some(PagePicture::Visible) => SessionView::WithViewportPicture,
            Some(PagePicture::Whole) => SessionView::WithWholePicture,
        });
        let run = self
            .browsing
            .run_session(RunSessionCommand {
                caller: caller.clone(),
                session_id: page.to_owned(),
                steps: visit.steps,
                view,
            })
            .await?;
        Ok(DrivenPage {
            steps: run.steps,
            snapshot: run.view.map(snapshot).transpose()?,
        })
    }
}

fn snapshot(view: SessionViewDto) -> Result<OpenPageSnapshot> {
    let unreadable = |what: &str| DomainError::unavailable(format!("the browser returned {what}"));
    Ok(OpenPageSnapshot {
        address: WebAddress::new(&view.url)
            .map_err(|_| unreadable("an address that cannot be read"))?,
        markup: view.content,
        is_truncated: view.is_truncated,
        picture: view
            .screenshot_base64
            .map(|encoded| STANDARD.decode(encoded).map(Bytes::from))
            .transpose()
            .map_err(|_| unreadable("a screenshot that cannot be decoded"))?,
    })
}
