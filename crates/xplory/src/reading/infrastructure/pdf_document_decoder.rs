use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::Semaphore;
use tokio::task::spawn_blocking;
use tokio::time::timeout;

use crate::reading::domain::{
    DocumentDecoder, DocumentKind, FailureCode, FetchedDocument, PageDocument, ReadFailure,
};

const SIGNATURE: &[u8] = b"%PDF-";
const TIME_LIMIT: Duration = Duration::from_secs(20);
const FILES_AT_ONCE: usize = 2;

pub struct PdfDocumentDecoder {
    other_kinds: Arc<dyn DocumentDecoder>,
    slots: Arc<Semaphore>,
}

impl PdfDocumentDecoder {
    pub fn new(other_kinds: Arc<dyn DocumentDecoder>) -> Self {
        Self {
            other_kinds,
            slots: Arc::new(Semaphore::new(FILES_AT_ONCE)),
        }
    }

    async fn text_of(&self, document: &FetchedDocument) -> Result<String, ReadFailure> {
        let unreadable =
            |reason: &str| ReadFailure::new(FailureCode::UnsupportedContent, reason.to_owned());
        if document.is_truncated {
            return Err(unreadable(
                "the PDF is larger than what was read of it; raise limits.max_bytes",
            ));
        }
        let permit = Arc::clone(&self.slots)
            .acquire_owned()
            .await
            .map_err(|_| unreadable("the server is stopping"))?;
        let body = document.body.clone();
        let extraction = spawn_blocking(move || {
            let _permit = permit;
            pdf_extract::extract_text_from_mem(&body)
        });
        match timeout(TIME_LIMIT, extraction).await {
            Ok(Ok(Ok(text))) if text.trim().is_empty() => Err(unreadable(
                "the PDF holds no text; it is probably made of scanned images",
            )),
            Ok(Ok(Ok(text))) => Ok(tidied(&text)),
            Ok(_) => Err(unreadable("the PDF could not be parsed")),
            Err(_) => Err(unreadable("the PDF took too long to parse")),
        }
    }
}

#[async_trait]
impl DocumentDecoder for PdfDocumentDecoder {
    async fn decode(&self, document: &FetchedDocument) -> Result<PageDocument, ReadFailure> {
        if !document.body.starts_with(SIGNATURE) {
            return self.other_kinds.decode(document).await;
        }
        Ok(PageDocument {
            address: document.final_address.clone(),
            content: self.text_of(document).await?,
            kind: DocumentKind::PlainText,
        })
    }
}

fn tidied(text: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim_end) {
        let is_repeated_blank = line.is_empty() && lines.last().is_none_or(|last| last.is_empty());
        if !is_repeated_blank {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use xplory_address::WebAddress;

    use crate::reading::infrastructure::EncodingDocumentDecoder;

    use super::*;

    fn pdf(text: &str) -> Vec<u8> {
        let stream = format!("BT /F1 24 Tf 72 700 Td ({text}) Tj ET");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_owned(),
            format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_owned(),
        ];
        let mut file = "%PDF-1.4\n".to_owned();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(file.len());
            file.push_str(&format!("{} 0 obj\n{object}\nendobj\n", index + 1));
        }
        let table = file.len();
        file.push_str("xref\n0 6\n0000000000 65535 f \n");
        for offset in offsets {
            file.push_str(&format!("{offset:010} 00000 n \n"));
        }
        file.push_str(&format!(
            "trailer << /Size 6 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF"
        ));
        file.into_bytes()
    }

    async fn decode(body: &[u8], is_truncated: bool) -> Result<PageDocument, ReadFailure> {
        PdfDocumentDecoder::new(Arc::new(EncodingDocumentDecoder))
            .decode(&FetchedDocument {
                final_address: WebAddress::new("https://example.com/paper.pdf").unwrap(),
                status: 200,
                headers: vec![("content-type".to_owned(), "application/pdf".to_owned())],
                body: Bytes::copy_from_slice(body),
                redirects: 0,
                elapsed: Duration::ZERO,
                is_truncated,
                reuse: crate::reading::domain::Reuse::Anyone,
            })
            .await
    }

    #[tokio::test]
    async fn the_text_of_a_pdf_is_read() {
        let page = decode(&pdf("Hello paper"), false).await.unwrap();
        assert_eq!(page.kind, DocumentKind::PlainText);
        assert_eq!(page.content, "Hello paper");
    }

    #[tokio::test]
    async fn a_pdf_without_text_or_cut_short_says_why_it_cannot_be_read() {
        let empty = decode(&pdf(""), false).await.unwrap_err();
        assert!(empty.detail().contains("no text"), "{}", empty.detail());
        let cut = decode(&pdf("Hello"), true).await.unwrap_err();
        assert!(cut.detail().contains("max_bytes"));
        assert!(decode(b"%PDF-1.4 garbage", false).await.is_err());
    }
}
