use std::sync::Arc;

use async_trait::async_trait;

use crate::reading::domain::{
    AcquiredPage, DocumentDecoder, DocumentExtent, DocumentFetcher, DocumentNeed, DocumentRequest,
    PageRequest, PageSource, ReadFailure, ReadStep,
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
        Ok(AcquiredPage {
            final_address: fetched.final_address,
            status: fetched.status,
            headers: fetched.headers,
            redirects: fetched.redirects,
            elapsed: fetched.elapsed,
            reuse: fetched.reuse,
            document,
            is_document_cut: false,
            is_truncated: fetched.is_truncated,
            sent: Some(fetched.body),
            screenshot: None,
            network: None,
            accessibility: None,
        })
    }
}
