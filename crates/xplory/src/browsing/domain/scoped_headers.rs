use xplory_address::WebAddress;

use crate::kernel::OriginScope;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScopedHeaders {
    scope: Option<OriginScope>,
    headers: Vec<(String, String)>,
}

impl ScopedHeaders {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn new(scope: OriginScope, headers: Vec<(String, String)>) -> Self {
        Self {
            scope: Some(scope),
            headers: headers
                .into_iter()
                .map(|(name, value)| (name.to_ascii_lowercase(), value))
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.headers.is_empty()
    }

    pub fn reaching(&self, destination: &WebAddress) -> Vec<(&str, &str)> {
        let Some(scope) = &self.scope else {
            return Vec::new();
        };
        self.headers
            .iter()
            .filter(|(name, _)| scope.admits_header(name, destination))
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> WebAddress {
        WebAddress::new(text).unwrap()
    }

    fn headers() -> ScopedHeaders {
        ScopedHeaders::new(
            OriginScope::new(address("https://shop.example.com/p/1")),
            vec![
                ("Authorization".to_owned(), "Bearer secret".to_owned()),
                ("X-Api-Key".to_owned(), "secret".to_owned()),
                ("Accept-Language".to_owned(), "es".to_owned()),
            ],
        )
    }

    #[test]
    fn the_origin_asked_for_receives_every_header() {
        assert_eq!(
            headers().reaching(&address("https://shop.example.com/cart")),
            [
                ("authorization", "Bearer secret"),
                ("x-api-key", "secret"),
                ("accept-language", "es")
            ]
        );
    }

    #[test]
    fn another_origin_receives_only_what_describes_the_reader() {
        for other in [
            "https://cdn.example.com/a.js",
            "http://shop.example.com/",
            "https://tracker.net/pixel",
        ] {
            assert_eq!(
                headers().reaching(&address(other)),
                [("accept-language", "es")],
                "{other}"
            );
        }
    }

    #[test]
    fn no_headers_reach_nobody() {
        assert!(
            ScopedHeaders::none()
                .reaching(&address("https://shop.example.com/"))
                .is_empty()
        );
    }
}
