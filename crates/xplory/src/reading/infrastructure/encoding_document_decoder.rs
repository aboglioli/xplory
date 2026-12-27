use async_trait::async_trait;
use encoding_rs::{Encoding, UTF_8};

use crate::reading::domain::{
    DocumentDecoder, DocumentKind, FailureCode, FetchedDocument, PageDocument, ReadFailure,
};

const SNIFF_WINDOW: usize = 4096;

#[derive(Debug, Default, Clone, Copy)]
pub struct EncodingDocumentDecoder;

#[async_trait]
impl DocumentDecoder for EncodingDocumentDecoder {
    async fn decode(&self, document: &FetchedDocument) -> Result<PageDocument, ReadFailure> {
        let content_type = document
            .content_type()
            .unwrap_or("text/html")
            .to_ascii_lowercase();
        let media_type = content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let kind = kind_of(&media_type, &document.body).ok_or_else(|| {
            ReadFailure::new(
                FailureCode::UnsupportedContent,
                format!("{media_type} is not a readable document"),
            )
        })?;
        let encoding = Encoding::for_bom(&document.body)
            .map(|(encoding, _)| encoding)
            .or_else(|| {
                charset_of(&content_type).and_then(|label| Encoding::for_label(label.as_bytes()))
            })
            .or_else(|| declared_charset(&document.body))
            .unwrap_or(UTF_8);
        let (content, _, _) = encoding.decode(&document.body);
        Ok(PageDocument {
            address: document.final_address.clone(),
            content: content.into_owned(),
            kind,
        })
    }
}

fn kind_of(media_type: &str, body: &[u8]) -> Option<DocumentKind> {
    match media_type {
        "text/html" | "application/xhtml+xml" => Some(DocumentKind::Markup),
        "application/json" | "application/xml" | "text/xml" => Some(DocumentKind::PlainText),
        other if other.starts_with("text/") => Some(DocumentKind::PlainText),
        other if other.ends_with("+json") || other.ends_with("+xml") => {
            Some(DocumentKind::PlainText)
        }
        "" | "application/octet-stream" if looks_like_markup(body) => Some(DocumentKind::Markup),
        _ => None,
    }
}

fn looks_like_markup(body: &[u8]) -> bool {
    let start = String::from_utf8_lossy(&body[..body.len().min(512)]).to_ascii_lowercase();
    start.contains("<!doctype html") || start.contains("<html")
}

fn charset_of(content_type: &str) -> Option<String> {
    content_type
        .split(';')
        .skip(1)
        .filter_map(|parameter| parameter.trim().strip_prefix("charset="))
        .map(|label| label.trim_matches(|c| c == '"' || c == '\'').to_owned())
        .next()
}

fn declared_charset(body: &[u8]) -> Option<&'static Encoding> {
    let window =
        String::from_utf8_lossy(&body[..body.len().min(SNIFF_WINDOW)]).to_ascii_lowercase();
    let position = window.find("charset=")?;
    let label: String = window[position + "charset=".len()..]
        .trim_start_matches(['"', '\''])
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    Encoding::for_label(label.as_bytes())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bytes::Bytes;
    use xplory_address::WebAddress;

    use super::*;

    fn document(content_type: Option<&str>, body: &[u8]) -> FetchedDocument {
        FetchedDocument {
            final_address: WebAddress::new("https://example.com/").unwrap(),
            status: 200,
            headers: content_type
                .map(|value| vec![("content-type".to_owned(), value.to_owned())])
                .unwrap_or_default(),
            body: Bytes::copy_from_slice(body),
            redirects: 0,
            elapsed: Duration::ZERO,
            is_truncated: false,
            reuse: crate::reading::domain::Reuse::Anyone,
        }
    }

    async fn decode(content_type: Option<&str>, body: &[u8]) -> Result<PageDocument, ReadFailure> {
        EncodingDocumentDecoder
            .decode(&document(content_type, body))
            .await
    }

    #[tokio::test]
    async fn the_charset_of_the_response_decides_the_decoding() {
        let page = decode(Some("text/html; charset=ISO-8859-1"), b"<p>caf\xe9</p>")
            .await
            .unwrap();
        assert_eq!(page.content, "<p>café</p>");
        assert_eq!(page.kind, DocumentKind::Markup);
    }

    #[tokio::test]
    async fn a_byte_order_mark_wins_over_the_declared_charset() {
        let page = decode(
            Some("text/html; charset=ISO-8859-1"),
            b"\xef\xbb\xbf<p>caf\xc3\xa9</p>",
        )
        .await
        .unwrap();
        assert_eq!(page.content, "<p>café</p>");
    }

    #[tokio::test]
    async fn a_charset_declared_in_the_document_is_used_when_the_response_names_none() {
        let page = decode(
            Some("text/html"),
            b"<meta charset=\"windows-1252\"><p>caf\xe9</p>",
        )
        .await
        .unwrap();
        assert!(page.content.contains("café"));
    }

    #[tokio::test]
    async fn invalid_bytes_are_replaced_instead_of_failing() {
        let page = decode(Some("text/html; charset=utf-8"), b"<p>bad \xff byte</p>")
            .await
            .unwrap();
        assert!(page.content.contains('\u{fffd}'));
    }

    #[tokio::test]
    async fn json_and_plain_text_are_readable_as_text() {
        for content_type in [
            "application/json",
            "text/plain",
            "application/ld+json",
            "application/rss+xml",
        ] {
            let page = decode(Some(content_type), b"{}").await.unwrap();
            assert_eq!(page.kind, DocumentKind::PlainText, "{content_type}");
        }
    }

    #[tokio::test]
    async fn binary_content_is_refused() {
        for content_type in ["image/png", "application/pdf", "application/zip"] {
            let failure = decode(Some(content_type), b"\x89PNG").await.unwrap_err();
            assert_eq!(
                failure.code(),
                FailureCode::UnsupportedContent,
                "{content_type}"
            );
        }
    }

    #[tokio::test]
    async fn a_response_without_a_type_is_markup_only_when_it_looks_like_it() {
        assert!(
            decode(None, b"<!DOCTYPE html><title>x</title>")
                .await
                .is_ok()
        );
        let unlabelled = document(Some("application/octet-stream"), b"\x00\x01\x02");
        assert!(EncodingDocumentDecoder.decode(&unlabelled).await.is_err());
    }
}
