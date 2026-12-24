use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use xplory_address::WebAddress;

use crate::reading::domain::{
    DocumentExtent, DocumentFetcher, DocumentRequest, MetadataSource, PageMetadata, ReadFailure,
    RobotsRule, SiteMetadataResolver, Sourced,
};

const NAME: &str = "oembed";
const MAX_ANSWER_BYTES: u64 = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OembedProvider {
    pub hosts: Vec<String>,
    pub endpoint: String,
}

pub struct OembedSiteMetadataResolver {
    fetcher: Arc<dyn DocumentFetcher>,
    providers: Vec<OembedProvider>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct OembedAnswer {
    title: Option<String>,
    author_name: Option<String>,
    provider_name: Option<String>,
    thumbnail_url: Option<String>,
}

impl OembedProvider {
    pub fn well_known() -> Vec<Self> {
        let provider = |hosts: &[&str], endpoint: &str| Self {
            hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
            endpoint: endpoint.to_owned(),
        };
        vec![
            provider(
                &["youtube.com", "youtu.be"],
                "https://www.youtube.com/oembed?format=json",
            ),
            provider(&["vimeo.com"], "https://vimeo.com/api/oembed.json"),
            provider(&["open.spotify.com"], "https://open.spotify.com/oembed"),
            provider(
                &["soundcloud.com"],
                "https://soundcloud.com/oembed?format=json",
            ),
            provider(&["reddit.com"], "https://www.reddit.com/oembed"),
            provider(
                &["flickr.com", "flic.kr"],
                "https://www.flickr.com/services/oembed/?format=json",
            ),
            provider(&["ted.com"], "https://www.ted.com/services/v1/oembed.json"),
            provider(&["speakerdeck.com"], "https://speakerdeck.com/oembed.json"),
        ]
    }

    fn serves(&self, host: &str) -> bool {
        self.hosts.iter().any(|served| {
            host == served
                || host
                    .strip_suffix(served.as_str())
                    .is_some_and(|rest| rest.ends_with('.'))
        })
    }
}

impl OembedSiteMetadataResolver {
    pub fn new(fetcher: Arc<dyn DocumentFetcher>, providers: Vec<OembedProvider>) -> Self {
        Self { fetcher, providers }
    }
}

#[async_trait]
impl SiteMetadataResolver for OembedSiteMetadataResolver {
    fn name(&self) -> &str {
        NAME
    }

    async fn resolve(&self, address: &WebAddress) -> Result<Option<PageMetadata>, ReadFailure> {
        let Some(provider) = self
            .providers
            .iter()
            .find(|provider| provider.serves(address.host()))
        else {
            return Ok(None);
        };
        let separator = if provider.endpoint.contains('?') {
            '&'
        } else {
            '?'
        };
        let encoded: String = address
            .as_str()
            .bytes()
            .map(|byte| match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    char::from(byte).to_string()
                }
                other => format!("%{other:02X}"),
            })
            .collect();
        let Ok(endpoint) =
            WebAddress::new(&format!("{}{separator}url={encoded}", provider.endpoint))
        else {
            return Ok(None);
        };
        let answer = self
            .fetcher
            .fetch(&DocumentRequest {
                address: endpoint,
                extent: DocumentExtent::Whole,
                headers: Vec::new(),
                cookies: Vec::new(),
                timeout: Some(TIMEOUT),
                max_bytes: Some(MAX_ANSWER_BYTES),
                robots: RobotsRule::Ignore,
                proxy: None,
            })
            .await?;
        if !(200..300).contains(&answer.status) {
            return Ok(None);
        }
        let Ok(answer) = serde_json::from_slice::<OembedAnswer>(&answer.body) else {
            return Ok(None);
        };
        let text = |value: Option<String>| {
            value
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
                .map(|value| Sourced {
                    value,
                    source: MetadataSource::site_resolver(NAME),
                })
        };
        Ok(Some(PageMetadata {
            title: text(answer.title),
            author: text(answer.author_name),
            site_name: text(answer.provider_name),
            image: answer
                .thumbnail_url
                .and_then(|url| WebAddress::new(&url).ok())
                .map(|value| Sourced {
                    value,
                    source: MetadataSource::site_resolver(NAME),
                }),
            ..PageMetadata::default()
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use bytes::Bytes;

    use crate::reading::domain::{FailureCode, FetchedDocument};

    use super::*;

    struct AnsweringFetcher {
        status: u16,
        body: &'static str,
        asked: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl DocumentFetcher for AnsweringFetcher {
        async fn fetch(&self, request: &DocumentRequest) -> Result<FetchedDocument, ReadFailure> {
            self.asked
                .lock()
                .unwrap()
                .push(request.address.as_str().to_owned());
            if self.status == 0 {
                return Err(ReadFailure::new(FailureCode::Unreachable, "down"));
            }
            Ok(FetchedDocument {
                final_address: request.address.clone(),
                status: self.status,
                headers: Vec::new(),
                body: Bytes::from_static(self.body.as_bytes()),
                redirects: 0,
                elapsed: Duration::ZERO,
                is_truncated: false,
            })
        }

        async fn admit(
            &self,
            _address: &WebAddress,
            _robots: RobotsRule,
        ) -> Result<(), ReadFailure> {
            Ok(())
        }
    }

    fn resolver(
        status: u16,
        body: &'static str,
    ) -> (OembedSiteMetadataResolver, Arc<AnsweringFetcher>) {
        let fetcher = Arc::new(AnsweringFetcher {
            status,
            body,
            asked: Mutex::new(Vec::new()),
        });
        let resolver = OembedSiteMetadataResolver::new(
            Arc::clone(&fetcher) as _,
            OembedProvider::well_known(),
        );
        (resolver, fetcher)
    }

    #[tokio::test]
    async fn a_known_site_is_asked_and_its_answer_becomes_metadata() {
        let (resolver, fetcher) = resolver(
            200,
            r#"{"title":" A talk ","author_name":"Someone","provider_name":"YouTube","thumbnail_url":"https://i.ytimg.com/vi/x/hq.jpg","html":"<iframe>"}"#,
        );
        let address = WebAddress::new("https://m.youtube.com/watch?v=abc&t=1").unwrap();
        let metadata = resolver.resolve(&address).await.unwrap().unwrap();
        assert_eq!(metadata.title.as_ref().unwrap().value, "A talk");
        assert_eq!(
            metadata.title.unwrap().source,
            MetadataSource::site_resolver("oembed")
        );
        assert_eq!(metadata.author.unwrap().value, "Someone");
        assert_eq!(metadata.site_name.unwrap().value, "YouTube");
        assert_eq!(
            metadata.image.unwrap().value.as_str(),
            "https://i.ytimg.com/vi/x/hq.jpg"
        );
        assert_eq!(
            fetcher.asked.lock().unwrap()[0],
            "https://www.youtube.com/oembed?format=json&url=https%3A%2F%2Fm.youtube.com%2Fwatch%3Fv%3Dabc%26t%3D1"
        );
    }

    #[tokio::test]
    async fn other_sites_are_not_asked_and_a_useless_answer_is_no_metadata() {
        let (unknown, fetcher) = resolver(200, "{}");
        for url in [
            "https://example.com/watch",
            "https://notyoutube.com/watch",
            "https://youtube.com.evil.example/",
        ] {
            assert!(
                unknown
                    .resolve(&WebAddress::new(url).unwrap())
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        assert!(fetcher.asked.lock().unwrap().is_empty());
        let video = WebAddress::new("https://vimeo.com/1").unwrap();
        assert!(
            resolver(404, "Not Found")
                .0
                .resolve(&video)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            resolver(200, "<html>")
                .0
                .resolve(&video)
                .await
                .unwrap()
                .is_none()
        );
        assert!(resolver(0, "").0.resolve(&video).await.is_err());
        let empty = resolver(200, r#"{"title":"  "}"#)
            .0
            .resolve(&video)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(empty, PageMetadata::default());
    }
}
