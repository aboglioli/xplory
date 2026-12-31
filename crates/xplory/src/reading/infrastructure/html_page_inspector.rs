use std::result::Result as StdResult;

use async_trait::async_trait;
use scraper::Html;
use tokio::task::spawn_blocking;

use crate::reading::domain::{
    DocumentKind, FailureCode, PageDocument, PageInspector, PageSignals, ReadFailure,
};

use super::html_signals::{plain_text_signals, signals};

#[derive(Debug, Default, Clone, Copy)]
pub struct HtmlPageInspector;

#[async_trait]
impl PageInspector for HtmlPageInspector {
    async fn inspect(&self, document: &PageDocument) -> StdResult<PageSignals, ReadFailure> {
        if document.kind == DocumentKind::PlainText {
            return Ok(plain_text_signals(&document.content));
        }
        let content = document.content.clone();
        spawn_blocking(move || signals(&Html::parse_document(&content)))
            .await
            .map_err(|_| {
                ReadFailure::new(
                    FailureCode::UnsupportedContent,
                    "the document could not be parsed",
                )
            })
    }
}
