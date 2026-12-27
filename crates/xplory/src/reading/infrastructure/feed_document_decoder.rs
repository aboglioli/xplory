use std::fmt::Write;
use std::sync::Arc;

use async_trait::async_trait;
use feed_rs::model::{Entry, Feed};
use feed_rs::parser;
use serde_json::{Value, json};

use crate::reading::domain::{
    DocumentDecoder, DocumentKind, FetchedDocument, PageDocument, ReadFailure,
};

const SNIFF_WINDOW: usize = 1024;

pub struct FeedDocumentDecoder {
    other_kinds: Arc<dyn DocumentDecoder>,
}

impl FeedDocumentDecoder {
    pub fn new(other_kinds: Arc<dyn DocumentDecoder>) -> Self {
        Self { other_kinds }
    }
}

#[async_trait]
impl DocumentDecoder for FeedDocumentDecoder {
    async fn decode(&self, document: &FetchedDocument) -> Result<PageDocument, ReadFailure> {
        if is_feed(document)
            && let Ok(feed) = parser::parse(document.body.as_ref())
        {
            return Ok(PageDocument {
                address: document.final_address.clone(),
                content: markup(&feed),
                kind: DocumentKind::Markup,
            });
        }
        self.other_kinds.decode(document).await
    }
}

fn is_feed(document: &FetchedDocument) -> bool {
    let media_type = document
        .content_type()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if media_type.contains("html") {
        return false;
    }
    if ["rss+xml", "atom+xml", "rdf+xml", "feed+json"]
        .iter()
        .any(|kind| media_type.contains(kind))
    {
        return true;
    }
    let start = String::from_utf8_lossy(&document.body[..document.body.len().min(SNIFF_WINDOW)])
        .to_string();
    start.contains("<rss")
        || start.contains("http://www.w3.org/2005/Atom")
        || start.contains("<rdf:RDF")
        || start.contains("https://jsonfeed.org/version/")
}

fn markup(feed: &Feed) -> String {
    let title = feed.title.as_ref().map_or("", |text| text.content.trim());
    let description = feed
        .description
        .as_ref()
        .map_or("", |text| text.content.trim());
    let language = feed.language.as_deref().unwrap_or_default();
    let mut page = format!(
        "<html lang=\"{}\"><head><title>{}</title><meta name=\"description\" content=\"{}\">",
        escaped(language),
        escaped(title),
        escaped(description),
    );
    if let Some(image) = feed.logo.as_ref().or(feed.icon.as_ref()) {
        let _ = write!(
            page,
            "<meta property=\"og:image\" content=\"{}\">",
            escaped(&image.uri)
        );
    }
    let _ = write!(
        page,
        "<script type=\"application/ld+json\">{}</script></head><body><main><h1>{}</h1><p>{}</p>",
        linked_data(feed).to_string().replace("</", "<\\/"),
        escaped(title),
        escaped(description),
    );
    for entry in &feed.entries {
        let _ = write!(
            page,
            "<article><h2><a href=\"{}\">{}</a></h2>",
            escaped(address(entry).unwrap_or_default()),
            escaped(entry_title(entry)),
        );
        if let Some(published) = published(entry) {
            let _ = write!(
                page,
                "<p><time datetime=\"{published}\">{published}</time></p>"
            );
        }
        let _ = write!(page, "<div>{}</div></article>", entry_content(entry));
    }
    page.push_str("</main></body></html>");
    page
}

fn linked_data(feed: &Feed) -> Value {
    let posts: Vec<Value> = feed
        .entries
        .iter()
        .map(|entry| {
            json!({
                "@type": "Article",
                "headline": entry_title(entry),
                "url": address(entry),
                "datePublished": published(entry),
                "identifier": entry.id,
                "author": entry.authors.iter().filter_map(|author| author.name.as_deref()).collect::<Vec<_>>(),
                "keywords": entry.categories.iter().map(|category| category.term.as_str()).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "@context": "https://schema.org",
        "@type": "DataFeed",
        "name": feed.title.as_ref().map(|text| text.content.trim()),
        "dataFeedElement": posts,
    })
}

fn entry_title(entry: &Entry) -> &str {
    entry
        .title
        .as_ref()
        .map(|text| text.content.trim())
        .filter(|title| !title.is_empty())
        .or_else(|| address(entry))
        .unwrap_or("Untitled")
}

fn entry_content(entry: &Entry) -> &str {
    entry
        .content
        .as_ref()
        .and_then(|content| content.body.as_deref())
        .or_else(|| entry.summary.as_ref().map(|text| text.content.as_str()))
        .unwrap_or_default()
}

fn address(entry: &Entry) -> Option<&str> {
    entry
        .links
        .iter()
        .find(|link| link.rel.as_deref().is_none_or(|rel| rel == "alternate"))
        .or_else(|| entry.links.first())
        .map(|link| link.href.as_str())
}

fn published(entry: &Entry) -> Option<String> {
    entry
        .published
        .as_ref()
        .or(entry.updated.as_ref())
        .map(|instant| instant.timestamp().to_string())
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bytes::Bytes;
    use xplory_address::WebAddress;

    use crate::reading::infrastructure::EncodingDocumentDecoder;

    use super::*;

    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>News &amp; more</title>
        <link>https://example.com/</link><description>What happened</description>
        <item><title>First</title><link>https://example.com/first</link>
        <pubDate>Mon, 21 Dec 2026 10:00:00 GMT</pubDate><description>&lt;p&gt;Body &lt;b&gt;one&lt;/b&gt;&lt;/p&gt;</description></item>
        <item><title>Second &lt;/script&gt;</title><link>https://example.com/second</link></item></channel></rss>"#;

    async fn decode(content_type: &str, body: &str) -> PageDocument {
        FeedDocumentDecoder::new(Arc::new(EncodingDocumentDecoder))
            .decode(&FetchedDocument {
                final_address: WebAddress::new("https://example.com/feed").unwrap(),
                status: 200,
                headers: vec![("content-type".to_owned(), content_type.to_owned())],
                body: Bytes::copy_from_slice(body.as_bytes()),
                redirects: 0,
                elapsed: Duration::ZERO,
                is_truncated: false,
                reuse: crate::reading::domain::Reuse::Anyone,
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_feed_becomes_a_page_with_an_article_per_entry() {
        for content_type in ["application/rss+xml", "text/xml", "application/xml"] {
            let page = decode(content_type, RSS).await;
            assert_eq!(page.kind, DocumentKind::Markup);
            assert!(page.content.contains("<title>News &amp; more</title>"));
            assert!(
                page.content
                    .contains("<h2><a href=\"https://example.com/first\">First</a></h2>")
            );
            assert!(page.content.contains("<p>Body <b>one</b></p>"));
            assert!(page.content.contains("2026-12-21T10:00:00Z"));
            assert_eq!(page.content.matches("</script>").count(), 1);
        }
    }

    #[tokio::test]
    async fn an_atom_feed_is_read_too() {
        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Notes</title><id>n</id>
            <updated>2026-12-01T00:00:00Z</updated><entry><title>One</title><id>1</id>
            <updated>2026-12-01T00:00:00Z</updated><link href="https://example.com/one"/></entry></feed>"#;
        let page = decode("application/atom+xml", atom).await;
        assert!(page.content.contains("https://example.com/one"));
    }

    #[tokio::test]
    async fn xml_that_is_not_a_feed_stays_plain_text() {
        let page = decode("application/xml", "<urlset><url/></urlset>").await;
        assert_eq!(page.kind, DocumentKind::PlainText);
        let broken = decode("application/rss+xml", "<rss").await;
        assert_eq!(broken.kind, DocumentKind::PlainText);
    }
}
