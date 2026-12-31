use std::sync::Arc;

use async_trait::async_trait;

use crate::reading::domain::{
    AcquiredPage, DocumentDecoder, DocumentExtent, DocumentFetcher, DocumentNeed, DocumentRequest,
    PageCut, PageRequest, PageSource, ReadFailure, ReadStep,
};

pub struct FetchPageSource {
    fetcher: Arc<dyn DocumentFetcher>,
    decoder: Arc<dyn DocumentDecoder>,
}

impl FetchPageSource {
    pub fn new(fetcher: Arc<dyn DocumentFetcher>, decoder: Arc<dyn DocumentDecoder>) -> Self {
        Self { fetcher, decoder }
    }
}

#[async_trait]
impl PageSource for FetchPageSource {
    fn takes(&self, step: ReadStep) -> bool {
        matches!(step, ReadStep::Partial | ReadStep::Fetch)
    }

    fn name(&self) -> Option<String> {
        None
    }

    async fn acquire(
        &self,
        step: ReadStep,
        request: &PageRequest,
    ) -> Result<AcquiredPage, ReadFailure> {
        let fetched = self
            .fetcher
            .fetch(&DocumentRequest {
                address: request.address.clone(),
                scope: request.scope.clone(),
                extent: if step == ReadStep::Partial {
                    DocumentExtent::Partial
                } else {
                    DocumentExtent::Whole
                },
                headers: request.headers.clone(),
                cookies: request.cookies.clone(),
                timeout: request.timeout,
                max_bytes: Some(request.allowance.page_bytes()),
                robots: request.robots,
                proxy: request.proxy.clone(),
            })
            .await?;
        if !fetched.is_success() {
            return Err(ReadFailure::refused_with_status(fetched.status));
        }
        let document = match request.document {
            DocumentNeed::Required => Some(self.decoder.decode(&fetched).await?),
            DocumentNeed::IfReadable => self.decoder.decode(&fetched).await.ok(),
            DocumentNeed::Nothing => None,
        };
        let page = AcquiredPage::landed(fetched.final_address, fetched.status)?
            .answering(fetched.headers, fetched.redirects, fetched.elapsed)
            .reusable_by(fetched.reuse)
            .cut_in(if fetched.is_truncated {
                PageCut::Answer
            } else {
                PageCut::Nothing
            })
            .with_what_was_sent(fetched.body);
        Ok(match document {
            Some(document) => page.with_document(document.kind, document.content),
            None => page,
        })
    }
}
