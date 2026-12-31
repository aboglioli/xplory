use std::result::Result as StdResult;
use std::sync::Arc;

use async_trait::async_trait;
use xplory_address::WebAddress;

use crate::kernel::Result;
use crate::reading::domain::{
    DocumentExtractor, DocumentKind, ExtractedParts, ExtractionRequest, PageDocument, PageMetadata,
    PageScope, Part, ReadFailure, RequestedParts,
};

use super::HtmlDocumentExtractor;

const PAGE: &str = "<html><head><title>Nova</title></head><body><main><h1>Nova</h1>\
    <p>Headphones for the road.</p><a href=\"/next\">Next</a>\
    <script src=\"/app.js\"></script></main></body></html>";

struct RepresentativeExtractor;

#[async_trait]
impl DocumentExtractor for RepresentativeExtractor {
    fn check(&self, _request: &ExtractionRequest) -> Result<()> {
        Ok(())
    }

    async fn extract(
        &self,
        _document: &PageDocument,
        request: &ExtractionRequest,
    ) -> StdResult<ExtractedParts, ReadFailure> {
        let wants = |part| request.parts.contains(part);
        Ok(ExtractedParts {
            metadata: wants(Part::Metadata).then(PageMetadata::default),
            text: wants(Part::Text).then(|| "Nova".to_owned()),
            markdown: wants(Part::Markdown).then(|| "# Nova".to_owned()),
            html: wants(Part::Html).then(|| "<h1>Nova</h1>".to_owned()),
            links: wants(Part::Links).then(Vec::new),
            data: wants(Part::Data).then(Default::default),
            assets: wants(Part::Assets).then(Vec::new),
            ..ExtractedParts::default()
        })
    }
}

fn document(kind: DocumentKind) -> PageDocument {
    PageDocument {
        address: WebAddress::new("https://shop.example/").unwrap(),
        content: PAGE.to_owned(),
        kind,
    }
}

fn request(part: Part) -> ExtractionRequest {
    ExtractionRequest {
        parts: RequestedParts::only(part),
        scope: PageScope::default(),
        regions: Vec::new(),
        article_parts: Vec::new(),
        passages: None,
        fields: None,
        trail: None,
    }
}

async fn document_extractor_scenarios(
    extractor: Arc<dyn DocumentExtractor>,
    document: &PageDocument,
) {
    for part in [
        Part::Metadata,
        Part::Text,
        Part::Markdown,
        Part::Html,
        Part::Links,
        Part::Data,
        Part::Assets,
    ] {
        let request = request(part);
        extractor.check(&request).unwrap();
        let extracted = extractor.extract(document, &request).await.unwrap();
        let admitted = request.admit(extracted).unwrap();
        match part {
            Part::Metadata => assert!(admitted.metadata.is_some()),
            Part::Text => assert!(admitted.text.is_some()),
            Part::Markdown => assert!(admitted.markdown.is_some()),
            Part::Html => assert!(admitted.html.is_some()),
            Part::Links => assert!(admitted.links.is_some()),
            Part::Data => assert!(admitted.data.is_some()),
            Part::Assets => assert!(admitted.assets.is_some()),
            _ => unreachable!(),
        }
        if part != Part::Metadata {
            assert!(admitted.metadata.is_none(), "{part:?}");
        }
        if part != Part::Text {
            assert!(admitted.text.is_none(), "{part:?}");
        }
        if part != Part::Markdown {
            assert!(admitted.markdown.is_none(), "{part:?}");
        }
        if part != Part::Html {
            assert!(admitted.html.is_none(), "{part:?}");
        }
        if part != Part::Links {
            assert!(admitted.links.is_none(), "{part:?}");
        }
        if part != Part::Data {
            assert!(admitted.data.is_none(), "{part:?}");
        }
        if part != Part::Assets {
            assert!(admitted.assets.is_none(), "{part:?}");
        }
        assert!(admitted.fields.is_none() && admitted.matches.is_none());
        assert!(admitted.trail.is_none());
    }
}

#[tokio::test]
async fn the_html_document_extractor_conforms() {
    for kind in [DocumentKind::Markup, DocumentKind::PlainText] {
        document_extractor_scenarios(Arc::new(HtmlDocumentExtractor), &document(kind)).await;
    }
}

#[tokio::test]
async fn a_representative_embeddable_document_extractor_conforms() {
    document_extractor_scenarios(
        Arc::new(RepresentativeExtractor),
        &document(DocumentKind::Markup),
    )
    .await;
}
